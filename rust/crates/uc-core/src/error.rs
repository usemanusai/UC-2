//! Unified error hierarchy for the UC validator.
//!
//! The Python original raised bare `Exception`, `OSError`, `PermissionError`,
//! `ValueError` and `sqlite3.OperationalError` from dozens of call sites. A
//! typed hierarchy keeps every failure mode distinguishable while preserving
//! the original user-facing messages, which the reporting layer forwards to
//! Telegram and the terminal.

use std::fmt;

/// Every recoverable failure the engine can surface.
#[derive(Debug, thiserror::Error)]
pub enum UcError {
    /// Configuration files or runtime settings were missing or malformed.
    #[error("configuration error: {0}")]
    Config(String),

    /// A settings key was absent where the caller required a concrete value.
    #[error("missing setting '{0}'")]
    MissingSetting(String),

    /// Filesystem-level failure (session directories, cookie files, exports).
    #[error("io error at {path}: {source}")]
    Io {
        path: String,
        #[source]
        source: std::io::Error,
    },

    /// SQLite failure, including the `busy`/`locked` collisions that the
    /// Python pool retried with exponential backoff.
    #[error("database error: {0}")]
    Database(String),

    /// The connection pool was used before `initialize()`.
    #[error("database pool has not been initialised; call init_pool() first")]
    PoolNotInitialised,

    /// A concurrent write exhausted its retry budget.
    #[error("concurrent transaction failed: {0}")]
    TransactionExhausted(String),

    /// Outbound HTTP failure (proxy lists, telemetry probes, captcha APIs).
    #[error("network error: {0}")]
    Network(String),

    /// A remote service answered with a non-success status.
    #[error("service '{service}' returned status {status}: {message}")]
    Service {
        service: String,
        status: u16,
        message: String,
    },

    /// Cryptographic sealing, unsealing, or identity verification failed.
    #[error("cryptographic error: {0}")]
    Crypto(String),

    /// Hardware identity no longer matches the sealed fingerprint.
    #[error(
        "CRITICAL SYSTEM ALTERATION DETECTED: Hardware fingerprint mismatch. Aborting decryption."
    )]
    IdentityMismatch,

    /// LLM discovery output failed schema validation.
    #[error("LLM discovery output failed schema validation: {0}")]
    DiscoveryValidation(String),

    /// A selector or action sequence violated the formal constraint model.
    #[error("formal verification failed: {0}")]
    Verification(String),

    /// The scheduler rejected a task (unknown domain, circuit open).
    #[error("scheduler error: {0}")]
    Scheduler(String),

    /// A worker thread failed to start or stop within its deadline.
    #[error("worker '{name}' error: {message}")]
    Worker { name: String, message: String },
}

impl UcError {
    /// Wrap an [`std::io::Error`] together with the path that produced it.
    pub fn io(path: impl fmt::Display, source: std::io::Error) -> Self {
        UcError::Io {
            path: path.to_string(),
            source,
        }
    }

    /// True when the database error is a transient lock/busy collision.
    ///
    /// The Python pool retried exactly these errors, so callers depend on the
    /// same classification to decide between backoff and hard failure.
    pub fn is_transient_lock(&self) -> bool {
        match self {
            UcError::Database(message) => {
                let lower = message.to_lowercase();
                lower.contains("locked") || lower.contains("busy")
            }
            _ => false,
        }
    }
}

/// Convenience alias used across the workspace.
pub type UcResult<T> = Result<T, UcError>;
