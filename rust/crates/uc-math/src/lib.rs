//! Numerical and structural engines of the UC validator.
//!
//! Ports the entire `engine/kernel/math_engine` package:
//!
//! | Python module | Rust module |
//! |---------------|-------------|
//! | `crypto.py`   | [`crypto`] |
//! | `entropy.py`  | [`entropy`], [`probability`] |
//! | `langevin.py` | [`langevin`] |
//! | `scheduler.py`| [`scheduler`] |
//! | `state.py`    | [`state`] |
//! | `tda.py`      | [`tda`] |
//! | `verification.py` | [`verification`] |
//! | `organic_baseline_scraper.py` | [`organic`] |

pub mod crypto;
pub mod entropy;
pub mod langevin;
pub mod organic;
pub mod probability;
pub mod scheduler;
pub mod state;
pub mod tda;
pub mod verification;

/// Failures surfaced by the numerical engines.
#[derive(Debug, thiserror::Error)]
pub enum MathError {
    /// A filesystem read or write failed.
    #[error("io error: {0}")]
    Io(String),

    /// A supported file could not be parsed.
    #[error("parse error: {0}")]
    Parse(String),

    /// SQLite interaction failed.
    #[error("database error: {0}")]
    Database(String),

    /// Outbound network interaction failed.
    #[error("network error: {0}")]
    Network(String),

    /// The host lacks the capabilities a primitive needs.
    #[error("capability error: {0}")]
    Capability(String),

    /// A matrix was singular or not positive definite.
    #[error("numerical error: {0}")]
    Numerical(String),

    /// Formal verification rejected a sequence.
    #[error("verification error: {0}")]
    Verification(String),

    /// A scheduler rejected the request.
    #[error("scheduler error: {0}")]
    Scheduler(String),
}
