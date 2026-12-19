//! AI service integrations for the UC engine.
//!
//! Port of `engine/integrations/openrouter_integration.py` and the cached
//! orchestration that `engine/integrations/discovery_manager.py` performs over
//! the discovery bridge. The OpenRouter client is the single HTTP surface for
//! structured model calls: `discovery_bridge.py` and `discovery_manager.py`
//! both delegate here instead of building their own requests.

pub mod discovery;
pub mod error;
pub mod openrouter;
#[cfg(test)]
pub(crate) mod test_support;

pub use error::{IntegrationError, IntegrationResult};
pub use openrouter::{
    parse_json_content, OpenRouterClient, OpenRouterIntegration, DEFAULT_MODEL, DEFAULT_TIMEOUT,
    MAX_RETRIES, OPENROUTER_BASE, RETRY_BASE_DELAY, SITE_NAME, SITE_URL,
};
