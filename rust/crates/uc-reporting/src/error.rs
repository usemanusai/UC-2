//! Error type for reporting operations.

use thiserror::Error;

/// Failures raised while exporting statistics or table snapshots.
#[derive(Debug, Error)]
pub enum ReportingError {
    /// The requested table name is not a safe SQL identifier.
    #[error(
        "invalid table name {0:?}; table names must match [A-Za-z_][A-Za-z0-9_]*"
    )]
    InvalidTableName(String),

    /// SQLite rejected the connection or the query.
    #[error("database error: {0}")]
    Database(#[from] rusqlite::Error),

    /// A filesystem read or write failed.
    #[error("io error at {path}: {source}")]
    Io {
        /// Path involved in the failing operation.
        path: String,
        /// Underlying OS error.
        #[source]
        source: std::io::Error,
    },

    /// Statistics JSON could not be serialized.
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
}

impl ReportingError {
    /// Wrap an [`std::io::Error`] with the path that produced it.
    pub fn io(path: impl std::fmt::Display, source: std::io::Error) -> Self {
        ReportingError::Io {
            path: path.to_string(),
            source,
        }
    }
}

/// Convenience alias for reporting results.
pub type ReportingResult<T> = Result<T, ReportingError>;
