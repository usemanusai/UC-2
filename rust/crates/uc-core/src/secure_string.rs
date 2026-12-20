//! Memory-safe credential handling.
//!
//! Port of `engine/kernel/secure_string.py`.
//!
//! * [`SecureStringBuffer`] keeps credentials in a fixed-capacity byte buffer
//!   that is overwritten with zeros on consume, replace, and drop.
//! * [`TpmKeyStore`] seals key material with Windows DPAPI when available,
//!   falling back to an AES-256-GCM envelope whose wrapping key lives in a
//!   page-locked anonymous mapping (`VirtualLock` / `mlock`).

use std::sync::Mutex;

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::aes::cipher::consts::U12;
use aes_gcm::{Aes256Gcm, Nonce};
use rand::RngCore;
use zeroize::{Zeroize, Zeroizing};

use crate::error::{UcError, UcResult};

/// Fixed-capacity credential buffer.
///
/// The Python class allocated a `ctypes.c_char[capacity]` and zeroed it after
/// each read. Here the allocation is a `Vec<u8>` whose length is kept at
/// `capacity`, so the bytes are never reallocated while a secret is inside;
/// [`zeroize`] wipes them in place.
#[derive(Debug)]
pub struct SecureStringBuffer {
    capacity: usize,
    bytes: Vec<u8>,
    length: usize,
}

impl SecureStringBuffer {
    /// Allocate a zero-filled buffer. Capacity is clamped to at least one byte
    /// so the NUL terminator slot always exists.
    pub fn new(capacity: usize) -> Self {
        let capacity = capacity.max(1);
        Self {
            capacity,
            bytes: vec![0u8; capacity],
            length: 0,
        }
    }

    /// Configured byte capacity.
    pub fn capacity(&self) -> usize {
        self.capacity
    }

    /// Store a value, truncating to `capacity - 1` bytes to preserve the NUL
    /// terminator, exactly like the Python implementation.
    pub fn set(&mut self, value: &str) {
        self.zero();
        let encoded = value.as_bytes();
        let usable = self.capacity - 1;
        let count = encoded.len().min(usable);
        self.bytes[..count].copy_from_slice(&encoded[..count]);
        self.length = count;
    }

    /// Read the credential and zero the buffer immediately.
    pub fn consume(&mut self) -> Zeroizing<String> {
        if self.length == 0 {
            return Zeroizing::new(String::new());
        }
        let raw = String::from_utf8_lossy(&self.bytes[..self.length]).into_owned();
        self.zero();
        Zeroizing::new(raw)
    }

    /// Number of stored bytes (content is not exposed).
    pub fn peek_length(&self) -> usize {
        self.length
    }

    /// True when nothing is stored.
    pub fn is_empty(&self) -> bool {
        self.length == 0
    }

    /// Overwrite every byte with zero.
    pub fn zero(&mut self) {
        // `Zeroize` on `Vec<u8>` also truncates the vector, which would shrink
        // the fixed-capacity allocation; overwrite in place to keep the buffer
        // stable for the lifetime of the secret.
        self.bytes.fill(0);
        self.length = 0;
    }
}

impl Drop for SecureStringBuffer {
    fn drop(&mut self) {
        self.zero();
    }
}

impl Clone for SecureStringBuffer {
    fn clone(&self) -> Self {
        let mut clone = SecureStringBuffer::new(self.capacity);
        clone.bytes[..self.length].copy_from_slice(&self.bytes[..self.length]);
        clone.length = self.length;
        clone
    }
}

/// Which sealing backend is active.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyBackend {
    /// Windows DPAPI: key material is sealed to the current user account.
    Dpapi,
    /// AES-256-GCM envelope with a wrapping key in a locked anonymous map.
    LockedMapAesGcm,
    /// No backend available; sealing fails loudly instead of degrading.
    Unavailable,
}

impl std::fmt::Display for KeyBackend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let name = match self {
            KeyBackend::Dpapi => "dpapi",
            KeyBackend::LockedMapAesGcm => "mmap_aesgcm",
            KeyBackend::Unavailable => "none",
        };
        f.write_str(name)
    }
}

/// OS-level secure key storage.
#[derive(Debug)]
pub struct TpmKeyStore {
    backend: KeyBackend,
    sealed: Mutex<Option<SealedKey>>,
}

#[derive(Debug)]
struct SealedKey {
    /// DPAPI blob or AES-GCM ciphertext (nonce prefix included).
    blob: Vec<u8>,
    /// Wrapping key mapping for the AES backend.
    wrap_key: Option<LockedKeyPage>,
}

impl Default for TpmKeyStore {
    fn default() -> Self {
        Self::new()
    }
}

impl TpmKeyStore {
    /// Detect the strongest available backend and build the store.
    pub fn new() -> Self {
        let backend = detect_backend();
        tracing::info!("[TPMKeyStore] backend selected: {:?}", backend);
        Self {
            backend,
            sealed: Mutex::new(None),
        }
    }

    /// Active backend.
    pub fn backend(&self) -> KeyBackend {
        self.backend
    }

    /// Seal key material.
    pub fn seal(&self, plaintext_key: &[u8]) -> UcResult<()> {
        let sealed = match self.backend {
            KeyBackend::Dpapi => {
                let blob = dpapi_protect(plaintext_key)?;
                SealedKey {
                    blob,
                    wrap_key: None,
                }
            }
            KeyBackend::LockedMapAesGcm => {
                let mut page = LockedKeyPage::new_zeroized(32)?;
                let mut wrap = Zeroizing::new([0u8; 32]);
                rand::rng().fill_bytes(&mut wrap[..]);
                page.write(&wrap[..]);
                let cipher = Aes256Gcm::new_from_slice(&wrap[..])
                    .map_err(|e| UcError::Crypto(format!("invalid AES key: {e}")))?;
                let mut nonce_bytes = [0u8; 12];
                rand::rng().fill_bytes(&mut nonce_bytes);
                let nonce = Nonce::<U12>::try_from(&nonce_bytes[..])
                    .map_err(|_| UcError::Crypto("nonce must be 12 bytes".to_string()))?;
                let ciphertext = cipher
                    .encrypt(&nonce, plaintext_key)
                    .map_err(|e| UcError::Crypto(format!("AES-GCM seal failed: {e}")))?;
                let mut blob = Vec::with_capacity(nonce_bytes.len() + ciphertext.len());
                blob.extend_from_slice(&nonce_bytes);
                blob.extend_from_slice(&ciphertext);
                SealedKey {
                    blob,
                    wrap_key: Some(page),
                }
            }
            KeyBackend::Unavailable => {
                return Err(UcError::Crypto(
                    "no secure key backend is available on this host".to_string(),
                ));
            }
        };
        *self.sealed.lock().expect("key store mutex poisoned") = Some(sealed);
        Ok(())
    }

    /// Unseal key material. The caller stays responsible for wiping the result.
    pub fn unseal(&self) -> UcResult<Zeroizing<Vec<u8>>> {
        let guard = self.sealed.lock().expect("key store mutex poisoned");
        let sealed = guard
            .as_ref()
            .ok_or_else(|| UcError::Crypto("no key has been sealed yet".to_string()))?;

        match (&self.backend, &sealed.wrap_key) {
            (KeyBackend::Dpapi, _) => Ok(Zeroizing::new(dpapi_unprotect(&sealed.blob)?)),
            (KeyBackend::LockedMapAesGcm, Some(page)) => {
                if sealed.blob.len() < 12 {
                    return Err(UcError::Crypto(
                        "sealed envelope is shorter than its nonce".to_string(),
                    ));
                }
                let wrap = Zeroizing::new(page.read(32));
                let cipher = Aes256Gcm::new_from_slice(&wrap[..])
                    .map_err(|e| UcError::Crypto(format!("invalid AES key: {e}")))?;
                let nonce = Nonce::<U12>::try_from(&sealed.blob[..12])
                    .map_err(|_| UcError::Crypto("nonce must be 12 bytes".to_string()))?;
                let plaintext = cipher
                    .decrypt(&nonce, &sealed.blob[12..])
                    .map_err(|e| UcError::Crypto(format!("AES-GCM unseal failed: {e}")))?;
                Ok(Zeroizing::new(plaintext))
            }
            _ => Err(UcError::Crypto(
                "sealed envelope does not match the active backend".to_string(),
            )),
        }
    }

    /// Drop sealed material and wipe the wrapping key page.
    pub fn clear(&self) {
        let mut guard = self.sealed.lock().expect("key store mutex poisoned");
        if let Some(mut sealed) = guard.take() {
            sealed.blob.zeroize();
            if let Some(mut page) = sealed.wrap_key {
                page.wipe();
            }
        }
    }
}

impl Drop for TpmKeyStore {
    fn drop(&mut self) {
        self.clear();
    }
}

fn detect_backend() -> KeyBackend {
    #[cfg(windows)]
    {
        KeyBackend::Dpapi
    }
    #[cfg(not(windows))]
    {
        KeyBackend::LockedMapAesGcm
    }
}

/// Page-locked anonymous mapping holding wrapping key material.
#[derive(Debug)]
struct LockedKeyPage {
    map: memmap2::MmapMut,
}

impl LockedKeyPage {
    fn new_zeroized(len: usize) -> UcResult<Self> {
        let map = memmap2::MmapOptions::new()
            .len(len)
            .map_anon()
            .map_err(|e| UcError::Crypto(format!("anonymous mapping failed: {e}")))?;
        let page = Self { map };
        page.lock();
        Ok(page)
    }

    fn write(&mut self, bytes: &[u8]) {
        let len = bytes.len().min(self.map.len());
        self.map[..len].copy_from_slice(&bytes[..len]);
    }

    fn read(&self, len: usize) -> Vec<u8> {
        let count = len.min(self.map.len());
        self.map[..count].to_vec()
    }

    fn lock(&self) {
        let ptr = self.map.as_ptr() as *mut std::ffi::c_void;
        let len = self.map.len();
        #[cfg(windows)]
        {
            use windows_sys::Win32::System::Memory::VirtualLock;
            // SAFETY: the pointer and length describe the live mapping owned
            // by this struct; VirtualLock does not dereference contents.
            let _ = unsafe { VirtualLock(ptr, len) };
        }
        #[cfg(unix)]
        {
            // SAFETY: same contract as VirtualLock — the range is the live
            // mapping, and mlock does not read the bytes.
            unsafe {
                libc::mlock(ptr, len);
            }
        }
    }

    fn wipe(&mut self) {
        self.map.fill(0);
    }
}

// ── Windows DPAPI ──────────────────────────────────────────────────────────

#[cfg(windows)]
fn dpapi_protect(plaintext: &[u8]) -> UcResult<Vec<u8>> {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{
        CryptProtectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };

    let input = CRYPT_INTEGER_BLOB {
        cbData: plaintext.len() as u32,
        pbData: plaintext.as_ptr() as *mut u8,
    };
    let description: Vec<u16> = "uc_session_key\0".encode_utf16().collect();
    let mut output = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: std::ptr::null_mut(),
    };
    let mut entropy_bytes = Zeroizing::new(hardware_fingerprint());
    let entropy = CRYPT_INTEGER_BLOB {
        cbData: entropy_bytes.len() as u32,
        pbData: entropy_bytes.as_mut_ptr(),
    };

    // SAFETY: `input` and `entropy` describe live slices; DPAPI only reads
    // them during the call. `output` is filled by the API and freed below.
    let ok = unsafe {
        CryptProtectData(
            &input,
            description.as_ptr(),
            &entropy,
            std::ptr::null(),
            std::ptr::null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output,
        )
    };
    if ok == 0 {
        return Err(UcError::Crypto(
            "DPAPI CryptProtectData failed (win32crypt/pywin32 equivalent)".to_string(),
        ));
    }
    // SAFETY: DPAPI filled `output` with a buffer of `cbData` bytes.
    let blob =
        unsafe { std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec() };
    // SAFETY: `output.pbData` was allocated by DPAPI and must be released with
    // LocalFree exactly once.
    unsafe {
        LocalFree(output.pbData as *mut std::ffi::c_void);
    }
    Ok(blob)
}

#[cfg(windows)]
fn dpapi_unprotect(blob: &[u8]) -> UcResult<Vec<u8>> {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{
        CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };

    let input = CRYPT_INTEGER_BLOB {
        cbData: blob.len() as u32,
        pbData: blob.as_ptr() as *mut u8,
    };
    let mut output = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: std::ptr::null_mut(),
    };
    let mut entropy_bytes = Zeroizing::new(hardware_fingerprint());
    let entropy = CRYPT_INTEGER_BLOB {
        cbData: entropy_bytes.len() as u32,
        pbData: entropy_bytes.as_mut_ptr(),
    };

    // SAFETY: `input` describes a live slice and `output` is filled by DPAPI.
    let ok = unsafe {
        CryptUnprotectData(
            &input,
            std::ptr::null_mut(),
            &entropy,
            std::ptr::null(),
            std::ptr::null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output,
        )
    };
    if ok == 0 {
        return Err(UcError::Crypto(
            "DPAPI CryptUnprotectData failed: sealed blob does not belong to this host/user"
                .to_string(),
        ));
    }
    // SAFETY: DPAPI filled `output` with a buffer of `cbData` bytes.
    let plaintext =
        unsafe { std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec() };
    // SAFETY: DPAPI-owned buffer released exactly once.
    unsafe {
        LocalFree(output.pbData as *mut std::ffi::c_void);
    }
    Ok(plaintext)
}

#[cfg(not(windows))]
fn dpapi_protect(_plaintext: &[u8]) -> UcResult<Vec<u8>> {
    Err(UcError::Crypto(
        "DPAPI is only available on Windows".to_string(),
    ))
}

#[cfg(not(windows))]
fn dpapi_unprotect(_blob: &[u8]) -> UcResult<Vec<u8>> {
    Err(UcError::Crypto(
        "DPAPI is only available on Windows".to_string(),
    ))
}

/// SHA-256 over stable host characteristics.
///
/// Mirrors `get_hardware_fingerprint`: processor, user, platform, node,
/// volume serial, and CPU count joined with `|`.
pub fn hardware_fingerprint() -> Vec<u8> {
    use sha2::{Digest, Sha256};

    let components = [
        std::env::var("PROCESSOR_IDENTIFIER").unwrap_or_else(|_| "unknown_proc".to_string()),
        std::env::var("USERNAME")
            .or_else(|_| std::env::var("USER"))
            .unwrap_or_else(|_| "unknown_user".to_string()),
        format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH),
        hostname(),
        volume_serial(),
        std::thread::available_parallelism()
            .map(|n| n.get().to_string())
            .unwrap_or_else(|_| "4".to_string()),
    ];
    let joined = components.join("|");
    Sha256::digest(joined.as_bytes()).to_vec()
}

fn hostname() -> String {
    std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .unwrap_or_else(|_| "unknown_node".to_string())
}

/// Volume serial of the system drive, used as immutable host entropy.
pub fn volume_serial() -> String {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Storage::FileSystem::GetVolumeInformationW;

        let root: Vec<u16> = std::ffi::OsStr::new("C:\\")
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let mut volume_name = vec![0u16; 1024];
        let mut fs_name = vec![0u16; 1024];
        let mut serial: u32 = 0;
        let mut max_component: u32 = 0;
        let mut flags: u32 = 0;
        // SAFETY: every buffer is writable for its declared capacity and the
        // root path is NUL-terminated.
        let ok = unsafe {
            GetVolumeInformationW(
                root.as_ptr(),
                volume_name.as_mut_ptr(),
                volume_name.len() as u32,
                &mut serial,
                &mut max_component,
                &mut flags,
                fs_name.as_mut_ptr(),
                fs_name.len() as u32,
            )
        };
        if ok != 0 {
            return serial.to_string();
        }
        "fallback_serial".to_string()
    }
    #[cfg(not(windows))]
    {
        "non_windows_volume".to_string()
    }
}

/// Verify that the host identity still resolves (32-byte SHA-256 digest).
pub fn verify_identity_integrity() -> bool {
    hardware_fingerprint().len() == 32
}

/// Encrypt a string with AES-256-GCM keyed by the host fingerprint.
pub fn encrypt_string(plaintext: &str) -> UcResult<String> {
    if plaintext.is_empty() {
        return Ok(String::new());
    }
    if !verify_identity_integrity() {
        return Err(UcError::Crypto(
            "Identity integrity validation failed. Aborting encryption.".to_string(),
        ));
    }
    let key = Zeroizing::new(hardware_fingerprint());
    let cipher = Aes256Gcm::new_from_slice(&key[..])
        .map_err(|e| UcError::Crypto(format!("invalid fingerprint key: {e}")))?;
    let mut nonce_bytes = [0u8; 12];
    rand::rng().fill_bytes(&mut nonce_bytes);
    let nonce = Nonce::<U12>::try_from(&nonce_bytes[..])
        .map_err(|_| UcError::Crypto("nonce must be 12 bytes".to_string()))?;
    let ciphertext = cipher
        .encrypt(&nonce, plaintext.as_bytes())
        .map_err(|e| UcError::Crypto(format!("AES-GCM encryption failed: {e}")))?;
    let mut envelope = Vec::with_capacity(12 + ciphertext.len());
    envelope.extend_from_slice(&nonce_bytes);
    envelope.extend_from_slice(&ciphertext);
    Ok(base64_encode(&envelope))
}

/// Decrypt a base64 AES-256-GCM envelope produced by [`encrypt_string`].
///
/// Unencrypted inputs are returned verbatim, matching the Python
/// `except: return cipher_text` behaviour that protects legacy settings files.
pub fn decrypt_string(cipher_text: &str) -> UcResult<String> {
    if cipher_text.is_empty() {
        return Ok(String::new());
    }
    if !verify_identity_integrity() {
        return Err(UcError::Crypto(
            "Identity integrity validation failed. Aborting decryption.".to_string(),
        ));
    }
    let decoded = match base64_decode(cipher_text) {
        Some(bytes) => bytes,
        None => return Ok(cipher_text.to_string()),
    };
    if decoded.len() <= 12 {
        return Ok(cipher_text.to_string());
    }
    let key = Zeroizing::new(hardware_fingerprint());
    let cipher = Aes256Gcm::new_from_slice(&key[..])
        .map_err(|e| UcError::Crypto(format!("invalid fingerprint key: {e}")))?;
    let nonce = match Nonce::<U12>::try_from(&decoded[..12]) {
        Ok(nonce) => nonce,
        Err(_) => return Ok(cipher_text.to_string()),
    };
    match cipher.decrypt(&nonce, &decoded[12..]) {
        Ok(plaintext) => Ok(String::from_utf8_lossy(&plaintext).into_owned()),
        Err(_) => Ok(cipher_text.to_string()),
    }
}

const BASE64_ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Encode bytes as standard base64 with padding.
pub fn base64_encode(input: &[u8]) -> String {
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    let mut index = 0usize;
    while index + 3 <= input.len() {
        let chunk = ((input[index] as u32) << 16)
            | ((input[index + 1] as u32) << 8)
            | input[index + 2] as u32;
        out.push(BASE64_ALPHABET[(chunk >> 18) as usize & 63] as char);
        out.push(BASE64_ALPHABET[(chunk >> 12) as usize & 63] as char);
        out.push(BASE64_ALPHABET[(chunk >> 6) as usize & 63] as char);
        out.push(BASE64_ALPHABET[chunk as usize & 63] as char);
        index += 3;
    }
    let remainder = input.len() - index;
    if remainder == 1 {
        let chunk = (input[index] as u32) << 16;
        out.push(BASE64_ALPHABET[(chunk >> 18) as usize & 63] as char);
        out.push(BASE64_ALPHABET[(chunk >> 12) as usize & 63] as char);
        out.push('=');
        out.push('=');
    } else if remainder == 2 {
        let chunk = ((input[index] as u32) << 16) | ((input[index + 1] as u32) << 8);
        out.push(BASE64_ALPHABET[(chunk >> 18) as usize & 63] as char);
        out.push(BASE64_ALPHABET[(chunk >> 12) as usize & 63] as char);
        out.push(BASE64_ALPHABET[(chunk >> 6) as usize & 63] as char);
        out.push('=');
    }
    out
}

/// Decode standard base64, returning `None` on invalid input.
pub fn base64_decode(input: &str) -> Option<Vec<u8>> {
    let cleaned: Vec<u8> = input.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    if !cleaned.len().is_multiple_of(4) {
        return None;
    }
    let mut out = Vec::with_capacity(cleaned.len() / 4 * 3);
    for chunk in cleaned.chunks(4) {
        let mut values = [0u32; 4];
        for (position, byte) in chunk.iter().enumerate() {
            values[position] = if *byte == b'=' {
                0
            } else {
                {
                    let index = BASE64_ALPHABET
                        .iter()
                        .position(|candidate| candidate == byte)?;
                    index as u32
                }
            };
        }
        let packed = (values[0] << 18) | (values[1] << 12) | (values[2] << 6) | values[3];
        out.push((packed >> 16) as u8);
        if chunk[2] != b'=' {
            out.push((packed >> 8) as u8);
        }
        if chunk[3] != b'=' {
            out.push(packed as u8);
        }
    }
    Some(out)
}
