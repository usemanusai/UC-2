//! Errors raised by the browser kernel.

use thiserror::Error;

/// Failure modes for profile preparation and Chrome launch.
#[derive(Debug, Error)]
pub enum BrowserError {
    /// A filesystem operation failed.
    #[error("io error at {path}: {source}")]
    Io {
        /// Path involved in the failing operation.
        path: String,
        /// Underlying OS error.
        #[source]
        source: std::io::Error,
    },

    /// A DevTools HTTP request failed.
    #[error("devtools transport error: {0}")]
    Http(#[from] reqwest::Error),

    /// DevTools answered with an unexpected status or payload.
    #[error("devtools error: {0}")]
    DevTools(String),

    /// Chrome did not expose its debugging port within the deadline.
    #[error("chrome debugging port {port} did not open within {seconds}s")]
    Timeout {
        /// Port Chrome was launched on.
        port: u16,
        /// Deadline in seconds.
        seconds: u64,
    },

    /// The Chrome binary could not be found or started.
    #[error("chrome launch failed: {0}")]
    Launch(String),

    /// A CDP command returned an error or timed out.
    #[error("cdp error in {method}: {message}")]
    Cdp {
        /// Protocol method that failed.
        method: String,
        /// Error text from Chrome or the transport.
        message: String,
    },

    /// The hardware identity gate rejected a session operation.
    #[error("identity check failed: {0}")]
    Identity(String),

    /// A JSON payload could not be parsed.
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
}

impl BrowserError {
    /// Wrap an [`std::io::Error`] with the path that produced it.
    pub fn io(path: impl std::fmt::Display, source: std::io::Error) -> Self {
        BrowserError::Io {
            path: path.to_string(),
            source,
        }
    }
}

/// Convenience alias for browser results.
pub type BrowserResult<T> = Result<T, BrowserError>;
