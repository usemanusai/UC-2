//! AI query helper for the discovery pipeline.
//!
//! Port of `discovery_bridge._ask_ai`. The bridge predates the shared
//! `OpenRouterClient` and has its own contract: it tries the Claude proxy first
//! when enabled, then walks the OpenRouter keys once (no rotation state, no
//! backoff), appends every failure, and raises one combined error. The model,
//! site headers, and error strings differ from the integration client, so it is
//! ported as-is rather than routed through it.

use serde_json::{json, Value};

use crate::discovery::prompts;
use crate::error::{IntegrationError, IntegrationResult};
use crate::openrouter::parse_json_content;

/// Legacy OpenRouter default model used by the bridge.
pub const BRIDGE_DEFAULT_MODEL: &str = "google/gemini-2.0-flash-lite-preview-02-05:free";
/// Default model forwarded to the Claude proxy.
pub const BRIDGE_PROXY_DEFAULT_MODEL: &str = "gemini-3-flash";
/// `HTTP-Referer` value used by the bridge.
pub const BRIDGE_SITE_URL: &str = "https://github.com/usemanusai/UC";
/// `X-Title` value used by the bridge.
pub const BRIDGE_SITE_NAME: &str = "Universal Checker";
/// Per-request timeout.
pub const BRIDGE_TIMEOUT_SECS: u64 = 60;
/// Endpoint the bridge posts to.
pub const BRIDGE_OPENROUTER_URL: &str = "https://openrouter.ai/api/v1/chat/completions";

/// One bridge AI request.
#[derive(Debug, Clone, Default)]
pub struct AiRequest {
    /// Prompt sent as a single user message.
    pub prompt: String,
    /// OpenRouter keys, tried in order; blank keys are skipped.
    pub api_keys: Vec<String>,
    /// Preferred OpenRouter model; empty falls back to [`BRIDGE_DEFAULT_MODEL`].
    pub preferred_model: String,
    /// Claude proxy base URL.
    pub claude_proxy_url: String,
    /// Claude proxy model; empty falls back to [`BRIDGE_PROXY_DEFAULT_MODEL`].
    pub claude_proxy_model: String,
    /// Try the Claude proxy before the OpenRouter keys.
    pub claude_proxy_enabled: bool,
}

impl AiRequest {
    /// Request with a prompt and no credentials configured.
    pub fn new(prompt: impl Into<String>) -> Self {
        AiRequest {
            prompt: prompt.into(),
            ..AiRequest::default()
        }
    }
}

/// Send `request` and return the parsed JSON reply.
///
/// Failures are collected; the returned error carries every attempt's message
/// joined with `; `, matching the Python `RuntimeError`.
pub async fn ask_ai(request: &AiRequest) -> IntegrationResult<Value> {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(BRIDGE_TIMEOUT_SECS))
        .build()?;

    if request.claude_proxy_enabled && !request.claude_proxy_url.is_empty() {
        if let Some(value) = ask_claude_proxy(&client, request).await {
            return Ok(value);
        }
    }

    let mut errors: Vec<String> = Vec::new();
    for key in request.api_keys.iter().filter(|key| !key.is_empty()) {
        let payload = json!({
            "model": if request.preferred_model.is_empty() {
                BRIDGE_DEFAULT_MODEL
            } else {
                request.preferred_model.as_str()
            },
            "messages": [{"role": "user", "content": request.prompt}],
            "temperature": 0.1,
            "response_format": {"type": "json_object"},
        });

        let response = match client
            .post(BRIDGE_OPENROUTER_URL)
            .header("Authorization", format!("Bearer {key}"))
            .header("Content-Type", "application/json")
            .header("HTTP-Referer", BRIDGE_SITE_URL)
            .header("X-Title", BRIDGE_SITE_NAME)
            .json(&payload)
            .send()
            .await
        {
            Ok(response) => response,
            Err(error) => {
                errors.push(error.to_string());
                continue;
            }
        };

        if response.status().as_u16() != 200 {
            let status = response.status();
            let body = response.text().await.unwrap_or_default();
            errors.push(format!(
                "OpenRouter {status}: {}",
                body.chars().take(200).collect::<String>()
            ));
            continue;
        }

        let body: Value = match response.json().await {
            Ok(body) => body,
            Err(error) => {
                errors.push(error.to_string());
                continue;
            }
        };
        match bridge_content(&body) {
            Some(content) => match parse_json_content(content) {
                Ok(value) => return Ok(value),
                Err(error) => errors.push(error.to_string()),
            },
            None => errors.push("missing choices[0].message.content".to_string()),
        }
    }

    Err(IntegrationError::AiQuery(errors.join("; ")))
}

async fn ask_claude_proxy(client: &reqwest::Client, request: &AiRequest) -> Option<Value> {
    let mut url = request.claude_proxy_url.clone();
    if !url.ends_with("/chat/completions") && !url.ends_with("/v1/chat/completions") {
        url = format!("{}/v1/chat/completions", url.trim_end_matches('/'));
    }
    let payload = json!({
        "model": if request.claude_proxy_model.is_empty() {
            BRIDGE_PROXY_DEFAULT_MODEL
        } else {
            request.claude_proxy_model.as_str()
        },
        "messages": [{"role": "user", "content": request.prompt}],
        "temperature": 0.1,
    });

    let response = client
        .post(&url)
        .header("Content-Type", "application/json")
        .json(&payload)
        .send()
        .await
        .ok()?;
    if response.status().as_u16() != 200 {
        tracing::warn!(
            "[Bridge] Claude proxy returned {}; trying OpenRouter.",
            response.status()
        );
        return None;
    }
    let body: Value = response.json().await.ok()?;
    match bridge_content(&body).map(parse_json_content) {
        Some(Ok(value)) => Some(value),
        Some(Err(error)) => {
            tracing::warn!("[Bridge] Claude proxy failed, trying OpenRouter: {error}");
            None
        }
        None => {
            tracing::warn!("[Bridge] Claude proxy failed, trying OpenRouter: missing content");
            None
        }
    }
}

fn bridge_content(body: &Value) -> Option<&str> {
    body.get("choices")?
        .get(0)?
        .get("message")?
        .get("content")?
        .as_str()
}

/// Prompt builder that keeps the template module in one place.
pub fn prompt_for_html(target_url: &str, dom_elements_json: &str) -> String {
    prompts::html_prompt(target_url, dom_elements_json)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::MockHttpServer;

    fn fenced(payload: &str) -> String {
        json!({
            "choices": [{"message": {"role": "assistant", "content": payload}}]
        })
        .to_string()
    }

    #[tokio::test]
    async fn returns_parsed_json_from_the_first_working_key() {
        let server = MockHttpServer::start(vec![(200, fenced("```json\n{\"confidence\": 0.7}\n```"))]).await;
        let mut request = AiRequest::new("discover");
        request.api_keys = vec![String::new(), "key-111111".to_string()];
        // Point the bridge at the mock by using the proxy hook: OpenRouter's URL
        // is a constant, so exercise the same parsing path through the proxy.
        request.claude_proxy_url = server.base_url();
        request.claude_proxy_enabled = true;

        let value = ask_ai(&request).await.expect("proxy reply");
        assert_eq!(value["confidence"], 0.7);
        assert!(server.port() > 0);

        let requests = server.requests();
        assert_eq!(requests.len(), 1);
        assert!(requests[0].path.ends_with("/v1/chat/completions"));
        assert_eq!(requests[0].header("content-type"), Some("application/json"));
        assert!(requests[0].body.contains("\"discover\""));
    }

    #[tokio::test]
    async fn combines_every_openrouter_failure_into_one_error() {
        let mut request = AiRequest::new("discover");
        request.api_keys = vec!["key-222222".to_string()];
        request.claude_proxy_enabled = false;

        let error = ask_ai(&request).await.expect_err("no server");
        assert!(matches!(error, IntegrationError::AiQuery(_)));
        assert!(error.to_string().starts_with("AI query failed. Errors:"));
    }

    #[tokio::test]
    async fn proxy_non_200_falls_through_to_the_key_loop() {
        let server = MockHttpServer::start(vec![(500, "{}".to_string())]).await;
        let mut request = AiRequest::new("discover");
        request.api_keys = vec!["key-333333".to_string()];
        request.claude_proxy_url = server.base_url();
        request.claude_proxy_enabled = true;

        let error = ask_ai(&request).await.expect_err("proxy and keys fail");
        assert!(error.to_string().contains("AI query failed"));
        assert_eq!(server.requests().len(), 1);
    }
}
