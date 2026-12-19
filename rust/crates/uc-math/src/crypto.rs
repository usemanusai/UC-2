//! Zero-trust cryptographic module.
//!
//! Port of `engine/kernel/math_engine/crypto.py`. Enforces memory-hard
//! Argon2id key derivation scaled to available RAM, AES-256-GCM authenticated
//! encryption, and hardware-bound key sealing through the OS store (DPAPI on
//! Windows, locked anonymous mapping plus AES envelope elsewhere).

use std::sync::Arc;

use aes_gcm::aes::cipher::consts::U12;
use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use argon2::{Algorithm, Argon2, Params, Version};
use rand::RngCore;
use sysinfo::System;
use zeroize::Zeroizing;

use uc_core::secure_string::{
    base64_decode, base64_encode, hardware_fingerprint, TpmKeyStore, volume_serial,
};

use crate::MathError;

/// Lower bound of the adaptive Argon2id memory cost, in KiB (64 MiB).
pub const MIN_MEMORY_COST_KIB: u32 = 65_536;

/// Upper bound of the adaptive Argon2id memory cost, in KiB (512 MiB).
pub const MAX_MEMORY_COST_KIB: u32 = 524_288;

/// Fraction of available RAM used for Argon2id.
pub const MEMORY_FRACTION: f64 = 0.05;

/// Derived key length in bytes.
pub const KEY_LENGTH: usize = 32;

/// Total physical RAM in MiB.
pub fn get_total_ram_mib() -> u64 {
    let mut system = System::new();
    system.refresh_memory();
    system.total_memory() / (1024 * 1024)
}

/// Volume serial of the system volume, used as immutable host entropy.
pub fn get_volume_serial() -> String {
    volume_serial()
}

/// SHA-256 digest over stable host characteristics.
pub fn get_hardware_fingerprint() -> Vec<u8> {
    hardware_fingerprint()
}

/// Audit host capability: `(available physical RAM in KiB, logical cores)`.
pub fn audit_host_capabilities() -> (u64, usize) {
    let mut system = System::new();
    system.refresh_memory();
    let available_kb = system.available_memory() / 1024;
    (available_kb, system.cpus().len().max(1))
}

/// Derive a 32-byte key with Argon2id, scaling memory cost to host RAM.
///
/// `m_cost = min(512 MiB, max(64 MiB, 5% of available RAM))` and
/// `p = min(max(1, cores - 1), 4)` — exactly the Python formula.
pub fn derive_key_argon2id(password: &[u8], salt: &[u8]) -> Result<Zeroizing<Vec<u8>>, MathError> {
    let (available_kb, cores) = audit_host_capabilities();
    let scaled = (MEMORY_FRACTION * available_kb as f64) as u64;
    let memory_cost = scaled
        .clamp(MIN_MEMORY_COST_KIB as u64, MAX_MEMORY_COST_KIB as u64) as u32;
    let parallelism = (cores.saturating_sub(1).max(1)).min(4) as u32;
    let params = Params::new(memory_cost, 2, parallelism, Some(KEY_LENGTH))
        .map_err(|e| MathError::Capability(format!("invalid Argon2 parameters: {e}")))?;
    let argon = Argon2::new(Algorithm::Argon2id, Version::V0x13, params);
    let mut output = Zeroizing::new(vec![0u8; KEY_LENGTH]);
    argon
        .hash_password_into(password, salt, &mut output)
        .map_err(|e| MathError::Capability(format!("Argon2id derivation failed: {e}")))?;
    Ok(output)
}

/// Encrypt bytes with AES-256-GCM; the 12-byte nonce prefixes the ciphertext.
pub fn encrypt_data(data: &[u8], key: &[u8]) -> Result<Vec<u8>, MathError> {
    let cipher = Aes256Gcm::new_from_slice(key)
        .map_err(|e| MathError::Capability(format!("invalid AES-256 key: {e}")))?;
    let mut nonce_bytes = [0u8; 12];
    rand::rng().fill_bytes(&mut nonce_bytes);
    let nonce = Nonce::<U12>::try_from(&nonce_bytes[..])
        .map_err(|_| MathError::Capability("nonce must be 12 bytes".to_string()))?;
    let ciphertext = cipher
        .encrypt(&nonce, data)
        .map_err(|_| MathError::Capability("AES-GCM encryption failed".to_string()))?;
    let mut envelope = Vec::with_capacity(12 + ciphertext.len());
    envelope.extend_from_slice(&nonce_bytes);
    envelope.extend_from_slice(&ciphertext);
    Ok(envelope)
}

/// Decrypt a nonce-prefixed AES-256-GCM envelope.
pub fn decrypt_data(ciphertext: &[u8], key: &[u8]) -> Result<Zeroizing<Vec<u8>>, MathError> {
    if ciphertext.len() < 12 {
        return Err(MathError::Capability(
            "ciphertext too short (must be at least 12 bytes nonce + tag/payload)".to_string(),
        ));
    }
    let cipher = Aes256Gcm::new_from_slice(key)
        .map_err(|e| MathError::Capability(format!("invalid AES-256 key: {e}")))?;
    let nonce = Nonce::<U12>::try_from(&ciphertext[..12])
        .map_err(|_| MathError::Capability("nonce must be 12 bytes".to_string()))?;
    let plaintext = cipher
        .decrypt(&nonce, &ciphertext[12..])
        .map_err(|_| MathError::Capability("AES-GCM decryption failed".to_string()))?;
    Ok(Zeroizing::new(plaintext))
}

/// Seal key material with the OS-backed store.
pub fn seal_key(key: &[u8]) -> Result<Arc<TpmKeyStore>, MathError> {
    let store = TpmKeyStore::new();
    if store.backend() == uc_core::secure_string::KeyBackend::Unavailable {
        return Err(MathError::Capability(
            "no secure key backend is available on this host".to_string(),
        ));
    }
    store
        .seal(key)
        .map_err(|e| MathError::Capability(format!("sealing failed: {e}")))?;
    Ok(Arc::new(store))
}

/// Unseal key material from a store created by [`seal_key`].
pub fn unseal_key(store: &TpmKeyStore) -> Result<Zeroizing<Vec<u8>>, MathError> {
    if !verify_identity_integrity() {
        return Err(MathError::Capability(
            "CRITICAL SYSTEM ALTERATION DETECTED: Hardware fingerprint mismatch. Aborting decryption."
                .to_string(),
        ));
    }
    store
        .unseal()
        .map_err(|e| MathError::Capability(format!("unsealing failed: {e}")))
}

/// Verify that the immutable host identity still resolves.
pub fn verify_identity_integrity() -> bool {
    uc_core::secure_string::verify_identity_integrity()
}

/// Encrypt a string with the host fingerprint key and base64-encode it.
pub fn encrypt_string(plain_text: &str) -> Result<String, MathError> {
    if plain_text.is_empty() {
        return Ok(String::new());
    }
    if !verify_identity_integrity() {
        return Err(MathError::Capability(
            "Identity integrity validation failed. Aborting encryption.".to_string(),
        ));
    }
    let key = Zeroizing::new(get_hardware_fingerprint());
    let envelope = encrypt_data(plain_text.as_bytes(), &key)?;
    Ok(base64_encode(&envelope))
}

/// Decrypt a base64 envelope; unencrypted input is returned verbatim.
pub fn decrypt_string(cipher_text: &str) -> Result<String, MathError> {
    if cipher_text.is_empty() {
        return Ok(String::new());
    }
    if !verify_identity_integrity() {
        return Err(MathError::Capability(
            "Identity integrity validation failed. Aborting decryption.".to_string(),
        ));
    }
    let Some(decoded) = base64_decode(cipher_text) else {
        return Ok(cipher_text.to_string());
    };
    if decoded.len() <= 12 {
        return Ok(cipher_text.to_string());
    }
    let key = Zeroizing::new(get_hardware_fingerprint());
    match decrypt_data(&decoded, &key) {
        Ok(plaintext) => Ok(String::from_utf8_lossy(&plaintext).into_owned()),
        Err(_) => Ok(cipher_text.to_string()),
    }
}

/// Encrypt a credential field into raw bytes for SQLite BLOB columns.
pub fn encrypt_field(plaintext: &str) -> Result<Vec<u8>, MathError> {
    let key = Zeroizing::new(get_hardware_fingerprint());
    encrypt_data(plaintext.as_bytes(), &key)
}

/// Decrypt a credential field previously produced by [`encrypt_field`].
pub fn decrypt_field(blob: &[u8]) -> Result<String, MathError> {
    let key = Zeroizing::new(get_hardware_fingerprint());
    let plaintext = decrypt_data(blob, &key)?;
    Ok(String::from_utf8_lossy(&plaintext).into_owned())
}
