//! Errors raised by host integration helpers.

use thiserror::Error;

/// Failure modes for path resolution, Chrome discovery, and profile seeding.
#[derive(Debug, Error)]
pub enum EnvError {
    /// A filesystem operation failed.
    #[error("io error at {path}: {source}")]
    Io {
        /// Path involved in the failing operation.
        path: String,
        /// Underlying OS error.
        #[source]
        source: std::io::Error,
    },

    /// A JSON document could not be parsed or serialized.
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),

    /// An HTTP request to a driver or release endpoint failed.
    #[error("http error: {0}")]
    Http(#[from] reqwest::Error),

    /// A downloaded archive could not be read.
    #[error("archive error: {0}")]
    Archive(#[from] zip::result::ZipError),

    /// A driver manifest was malformed or had no matching build.
    #[error("driver manifest error: {0}")]
    Manifest(String),

    /// An external command could not be spawned.
    #[error("command '{command}' failed: {message}")]
    Command {
        /// Command line that failed.
        command: String,
        /// Failure detail.
        message: String,
    },
}

impl EnvError {
    /// Wrap an [`std::io::Error`] with the path that produced it.
    pub fn io(path: impl std::fmt::Display, source: std::io::Error) -> Self {
        EnvError::Io {
            path: path.to_string(),
            source,
        }
    }
}

/// Convenience alias for environment results.
pub type EnvResult<T> = Result<T, EnvError>;
