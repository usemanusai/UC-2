//! Message and classification contract for [`UcError`].
//!
//! The reporting layer forwards these strings verbatim to Telegram and the
//! terminal, so the exact wording is part of the public contract.

use std::error::Error;

use uc_core::error::UcError;

#[test]
fn every_variant_renders_its_documented_message() {
    let cases = [
        (
            UcError::Config("missing config.json".into()),
            "configuration error: missing config.json",
        ),
        (
            UcError::MissingSetting("captcha_key".into()),
            "missing setting 'captcha_key'",
        ),
        (
            UcError::Database("disk I/O error".into()),
            "database error: disk I/O error",
        ),
        (
            UcError::PoolNotInitialised,
            "database pool has not been initialised; call init_pool() first",
        ),
        (
            UcError::TransactionExhausted("5 attempts".into()),
            "concurrent transaction failed: 5 attempts",
        ),
        (
            UcError::Network("connection reset".into()),
            "network error: connection reset",
        ),
        (
            UcError::Service {
                service: "capsolver".into(),
                status: 429,
                message: "rate limited".into(),
            },
            "service 'capsolver' returned status 429: rate limited",
        ),
        (
            UcError::Crypto("seal failed".into()),
            "cryptographic error: seal failed",
        ),
        (
            UcError::IdentityMismatch,
            "CRITICAL SYSTEM ALTERATION DETECTED: Hardware fingerprint mismatch. Aborting decryption.",
        ),
        (
            UcError::DiscoveryValidation("missing selector".into()),
            "LLM discovery output failed schema validation: missing selector",
        ),
        (
            UcError::Verification("unreachable target".into()),
            "formal verification failed: unreachable target",
        ),
        (
            UcError::Scheduler("circuit open".into()),
            "scheduler error: circuit open",
        ),
        (
            UcError::Worker {
                name: "poller".into(),
                message: "did not stop".into(),
            },
            "worker 'poller' error: did not stop",
        ),
    ];

    for (error, expected) in cases {
        assert_eq!(error.to_string(), expected);
    }
}

#[test]
fn io_wraps_the_path_and_keeps_the_source() {
    let source = std::io::Error::new(std::io::ErrorKind::PermissionDenied, "denied");
    let error = UcError::io("C:/profiles/one", source);

    assert_eq!(
        error.to_string(),
        "io error at C:/profiles/one: denied",
        "the path is part of the message"
    );
    let source = error.source().expect("io errors expose their source");
    assert_eq!(
        source.downcast_ref::<std::io::Error>().map(|io| io.kind()),
        Some(std::io::ErrorKind::PermissionDenied)
    );
}

#[test]
fn io_accepts_any_displayable_path() {
    let path = std::path::Path::new("profiles/two");
    let error = UcError::io(path.display(), std::io::Error::other("boom"));
    assert_eq!(error.to_string(), "io error at profiles/two: boom");
}

#[test]
fn transient_lock_classifies_only_locked_and_busy_database_errors() {
    for message in [
        "database is locked",
        "database table is LOCKED",
        "resource busy",
        "BUSY",
    ] {
        assert!(
            UcError::Database(message.into()).is_transient_lock(),
            "{message:?} must be retried"
        );
    }

    for message in [
        "disk I/O error",
        "no such table: sessions",
        "constraint failed",
        "",
    ] {
        assert!(
            !UcError::Database(message.into()).is_transient_lock(),
            "{message:?} must fail hard"
        );
    }
}

#[test]
fn transient_lock_ignores_every_other_variant() {
    for error in [
        UcError::Config("locked".into()),
        UcError::Network("busy".into()),
        UcError::PoolNotInitialised,
        UcError::IdentityMismatch,
    ] {
        assert!(!error.is_transient_lock(), "{error} is not a database lock");
    }
}

#[test]
fn errors_are_send_and_sync() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<UcError>();
}
