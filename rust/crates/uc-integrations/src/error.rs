//! Errors raised by the integration clients.

use thiserror::Error;

/// Failure modes for AI service calls.
#[derive(Debug, Error)]
pub enum IntegrationError {
    /// The client was constructed without any usable API key.
    #[error("[OpenRouter] No API keys configured.")]
    NoKeys,

    /// Every attempt failed; carries the last failure text.
    #[error("[OpenRouter] All attempts failed. Last error: {0}")]
    AllAttemptsFailed(String),

    /// The model returned content that is not valid JSON.
    #[error("model response was not valid JSON: {0}")]
    JsonContent(#[from] serde_json::Error),

    /// The completion envelope itself could not be decoded.
    #[error("completion body is not valid JSON: {0}")]
    BodyJson(String),

    /// The HTTP call itself failed.
    #[error("openrouter request failed: {0}")]
    Http(#[from] reqwest::Error),

    /// Every AI provider attempt failed; carries the joined messages.
    #[error("AI query failed. Errors: {0}")]
    AiQuery(String),

    /// The discovery cache could not be read or written.
    #[error("discovery cache error: {0}")]
    Cache(String),

    /// The HTML-mode model call failed, which is fatal for the pipeline.
    #[error("{0}")]
    Pipeline(String),

    /// The model output failed schema validation.
    #[error("{0}")]
    Validation(String),
}

/// Convenience alias for integration results.
pub type IntegrationResult<T> = Result<T, IntegrationError>;
