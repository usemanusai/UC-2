//! Coverage for `uc_core::secure_string`.
//!
//! The sealing tests use the real backend the host selects (DPAPI on Windows), so
//! a seal/unseal round trip proves the envelope is genuinely decryptable rather
//! than mocked.

use uc_core::secure_string::{
    base64_decode, base64_encode, decrypt_string, encrypt_string, hardware_fingerprint,
    verify_identity_integrity, volume_serial, KeyBackend, SecureStringBuffer, TpmKeyStore,
};

// ── Fixed-capacity buffer ─────────────────────────────────────────────────

#[test]
fn buffer_clamps_capacity_and_reports_state() {
    let buffer = SecureStringBuffer::new(0);
    assert_eq!(buffer.capacity(), 1);
    assert!(buffer.is_empty());
    assert_eq!(buffer.peek_length(), 0);

    let sized = SecureStringBuffer::new(64);
    assert_eq!(sized.capacity(), 64);
}

#[test]
fn buffer_stores_and_consumes_a_secret_once() {
    let mut buffer = SecureStringBuffer::new(32);
    buffer.set("hunter2");
    assert_eq!(buffer.peek_length(), 7);
    assert!(!buffer.is_empty());

    let consumed = buffer.consume();
    assert_eq!(consumed.as_str(), "hunter2");
    assert!(buffer.is_empty(), "consume must wipe the buffer");
    assert_eq!(buffer.consume().as_str(), "", "second read yields nothing");
}

#[test]
fn buffer_truncates_to_leave_the_terminator_slot() {
    let mut buffer = SecureStringBuffer::new(5);
    buffer.set("abcdefgh");
    assert_eq!(buffer.peek_length(), 4);
    assert_eq!(buffer.consume().as_str(), "abcd");
}

#[test]
fn buffer_zero_clears_content_and_clone_is_independent() {
    let mut buffer = SecureStringBuffer::new(16);
    buffer.set("secret");
    let mut copy = buffer.clone();
    assert_eq!(copy.peek_length(), 6);

    buffer.zero();
    assert!(buffer.is_empty());
    assert_eq!(
        copy.consume().as_str(),
        "secret",
        "clone keeps its own bytes"
    );
}

// ── Backend selection ─────────────────────────────────────────────────────

#[test]
fn key_backend_display_names_are_stable() {
    assert_eq!(KeyBackend::Dpapi.to_string(), "dpapi");
    assert_eq!(KeyBackend::LockedMapAesGcm.to_string(), "mmap_aesgcm");
    assert_eq!(KeyBackend::Unavailable.to_string(), "none");
}

#[test]
fn key_store_selects_a_backend_and_round_trips_key_material() {
    let store = TpmKeyStore::new();
    assert_ne!(
        store.backend(),
        KeyBackend::Unavailable,
        "host must offer a backend"
    );

    let material = b"0123456789abcdef0123456789abcdef";
    store.seal(material).expect("seal");
    let unsealed = store.unseal().expect("unseal");
    assert_eq!(unsealed.as_slice(), material);

    store.clear();
    assert!(store.unseal().is_err(), "cleared store must not unseal");
}

#[test]
fn key_store_rejects_unseal_before_seal() {
    let store = TpmKeyStore::default();
    let error = store.unseal().expect_err("nothing sealed yet");
    assert!(
        error.to_string().contains("no key has been sealed"),
        "{error}"
    );
}

#[test]
fn key_store_reseals_and_replaces_previous_material() {
    let store = TpmKeyStore::new();
    store.seal(b"first").expect("seal first");
    store.seal(b"second").expect("seal second");
    assert_eq!(store.unseal().expect("unseal").as_slice(), b"second");
}

// ── Host identity ─────────────────────────────────────────────────────────

#[test]
fn hardware_fingerprint_is_a_stable_sha256_digest() {
    let first = hardware_fingerprint();
    let second = hardware_fingerprint();
    assert_eq!(first.len(), 32);
    assert_eq!(first, second, "fingerprint must be deterministic");
    assert!(verify_identity_integrity());
}

#[test]
fn volume_serial_is_reported_for_the_system_drive() {
    let serial = volume_serial();
    assert!(!serial.is_empty());
    #[cfg(windows)]
    assert!(
        serial.chars().all(|c| c.is_ascii_digit()) || serial == "fallback_serial",
        "{serial}"
    );
}

// ── String encryption ─────────────────────────────────────────────────────

#[test]
fn encrypt_decrypt_round_trip_preserves_unicode() {
    let plaintext = "token-Ω-42-ключ";
    let envelope = encrypt_string(plaintext).expect("encrypt");
    assert_ne!(envelope, plaintext);
    assert_eq!(decrypt_string(&envelope).expect("decrypt"), plaintext);
}

#[test]
fn empty_strings_short_circuit_both_directions() {
    assert_eq!(encrypt_string("").expect("encrypt empty"), "");
    assert_eq!(decrypt_string("").expect("decrypt empty"), "");
}

#[test]
fn decrypt_returns_plaintext_verbatim_for_legacy_values() {
    assert_eq!(
        decrypt_string("not-base64-at-all").expect("legacy"),
        "not-base64-at-all"
    );
    assert_eq!(decrypt_string("c2hvcnQ=").expect("short"), "c2hvcnQ=");
}

#[test]
fn decrypt_returns_ciphertext_when_the_envelope_is_tampered() {
    let envelope = encrypt_string("sensitive").expect("encrypt");
    let mut bytes = base64_decode(&envelope).expect("decode");
    let last = bytes.len() - 1;
    bytes[last] ^= 0xff;
    let tampered = base64_encode(&bytes);
    assert_eq!(decrypt_string(&tampered).expect("tampered"), tampered);
}

#[test]
fn each_encryption_uses_a_fresh_nonce() {
    let first = encrypt_string("same input").expect("first");
    let second = encrypt_string("same input").expect("second");
    assert_ne!(first, second);
    assert_eq!(decrypt_string(&first).expect("first"), "same input");
    assert_eq!(decrypt_string(&second).expect("second"), "same input");
}

// ── Base64 ────────────────────────────────────────────────────────────────

#[test]
fn base64_matches_the_rfc_4648_vectors() {
    for (input, expected) in [
        ("", ""),
        ("f", "Zg=="),
        ("fo", "Zm8="),
        ("foo", "Zm9v"),
        ("foob", "Zm9vYg=="),
        ("fooba", "Zm9vYmE="),
        ("foobar", "Zm9vYmFy"),
    ] {
        assert_eq!(base64_encode(input.as_bytes()), expected, "encode {input}");
        assert_eq!(
            base64_decode(expected).expect("decode"),
            input.as_bytes(),
            "decode {input}"
        );
    }
}

#[test]
fn base64_round_trips_every_byte_value() {
    let payload: Vec<u8> = (0..=255u8).collect();
    let encoded = base64_encode(&payload);
    assert_eq!(base64_decode(&encoded).expect("decode"), payload);
}

#[test]
fn base64_decode_ignores_whitespace_and_rejects_bad_input() {
    assert_eq!(base64_decode("Zm9v\nYmFy").expect("wrapped"), b"foobar");
    assert!(
        base64_decode("Zm9").is_none(),
        "length must be a multiple of four"
    );
    assert!(
        base64_decode("Zm9v!").is_none(),
        "invalid alphabet character"
    );
}
