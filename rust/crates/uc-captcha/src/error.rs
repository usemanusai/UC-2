//! Error type for CAPTCHA solving.

use thiserror::Error;

/// Failures raised while creating or polling a CAPTCHA task.
#[derive(Debug, Error)]
pub enum CaptchaError {
    /// The service rejected the task (`errorId != 0`).
    #[error(
        "captcha task rejected: errorId={error_id} code={code:?} description={description:?}"
    )]
    Api {
        /// Numeric error identifier from the service.
        error_id: i64,
        /// Symbolic error code, when the service supplies one.
        code: Option<String>,
        /// Human-readable description.
        description: String,
    },

    /// The task never reached `ready` before the poll budget ran out.
    #[error("captcha task {task_id:?} did not become ready after {attempts} polls")]
    Timeout {
        /// Task identifier assigned by the service.
        task_id: String,
        /// Number of polls attempted.
        attempts: u32,
    },

    /// A required field was absent from the service response.
    #[error("captcha response missing field '{field}'")]
    MissingField {
        /// Field the client required.
        field: &'static str,
    },

    /// The HTTP request failed.
    #[error("captcha transport error: {0}")]
    Transport(#[from] reqwest::Error),

    /// A response body was not valid JSON.
    #[error("captcha json error: {0}")]
    Json(#[from] serde_json::Error),

    /// The configured service has no client implementation.
    #[error("unsupported captcha service '{0}'")]
    UnsupportedService(String),

    /// The model's action sequence failed SMT verification.
    #[error("UNSAT: {0}")]
    Unsatisfiable(String),
}

/// Convenience alias for CAPTCHA results.
pub type CaptchaResult<T> = Result<T, CaptchaError>;
