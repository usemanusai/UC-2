//! Claude proxy bridge for solver and discovery HTTP calls.
//!
//! Port of `ai_captcha/claude_proxy_bridge.py`. When the local
//! `antigravity-claude-proxy` is running, solver traffic can be routed through
//! its OpenAI-compatible chat endpoint instead of OpenRouter. The bridge also
//! pipes model-produced action sequences through the formal verifier before
//! they are returned to the caller.
//!
//! Defaults come from the environment exactly like the Python module:
//! `ANTHROPIC_BASE_URL` (default `http://localhost:8080`), `CLAUDE_PROXY_MODEL`
//! (an explicit pin; unset resolves the best vision model the proxy currently
//! serves from its `/v1/models` listing), and `ANTHROPIC_AUTH_TOKEN` (default
//! `test`).

use std::path::PathBuf;
use std::time::Duration;

use serde_json::{json, Map, Value};

use uc_math::verification::{ActionVerifier, UiAction};

use crate::error::{CaptchaError, CaptchaResult};

/// Where the discovered model catalogue lives for this install.
fn catalog_path() -> PathBuf {
    uc_core::ai_catalog::catalog_path_in(&uc_env::install_root())
}

/// Resolve the proxy model from a catalogue and an explicit pin.
fn resolve_proxy_model_at(
    base_url: &str,
    pin: Option<&str>,
    catalog: &uc_core::ai_catalog::ModelCatalog,
    now: i64,
) -> String {
    if let Some(pin) = pin.map(str::trim).filter(|pin| !pin.is_empty()) {
        if !pin.eq_ignore_ascii_case("auto") {
            return pin.to_string();
        }
    }
    let source = uc_core::ai_catalog::models_url_for_base(base_url);
    catalog
        .fresh_entry(
            uc_core::ai_catalog::CLAUDE_PROXY_PROVIDER,
            now,
            uc_core::ai_catalog::DEFAULT_TTL,
        )
        .filter(|entry| entry.source == source)
        .and_then(|entry| entry.best(true))
        .map(|entry| entry.id.clone())
        .unwrap_or_default()
}

/// Resolve the proxy model from the live catalogue.
///
/// `CLAUDE_PROXY_MODEL` is an explicit pin; otherwise the best vision model in
/// a fresh catalogue entry for the proxy endpoint is used. Returns an empty
/// string when nothing resolves, so no retired id is sent.
fn resolve_proxy_model(base_url: &str) -> String {
    let pin = std::env::var("CLAUDE_PROXY_MODEL").ok();
    let catalog = uc_core::ai_catalog::ModelCatalog::load(&catalog_path());
    resolve_proxy_model_at(
        base_url,
        pin.as_deref(),
        &catalog,
        uc_core::ai_catalog::unix_now(),
    )
}

/// Refresh the proxy's catalogue entry from `{base_url}/v1/models`.
///
/// A fresh entry for the same endpoint is left alone; a failed refresh keeps
/// the previous models and records the error.
pub async fn refresh_proxy_catalog(
    client: &reqwest::Client,
    base_url: &str,
    auth_token: &str,
) -> uc_core::ai_catalog::ModelCatalog {
    let path = catalog_path();
    let mut catalog = uc_core::ai_catalog::ModelCatalog::load(&path);
    let now = uc_core::ai_catalog::unix_now();
    if catalog
        .refresh_gateway(
            client,
            uc_core::ai_catalog::CLAUDE_PROXY_PROVIDER,
            base_url,
            auth_token,
            now,
            uc_core::ai_catalog::DEFAULT_TTL,
        )
        .await
    {
        if let Err(error) = catalog.save(&path) {
            tracing::warn!(
                "[CaptchaProxyBridge] could not persist {}: {error}",
                path.display()
            );
        }
    }
    catalog
}

/// Proxy connection settings resolved from the environment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProxyDefaults {
    /// Proxy base URL, without a trailing slash.
    pub base_url: String,
    /// Model identifier sent to the proxy.
    pub model: String,
    /// Bearer token the proxy expects.
    pub auth_token: String,
}

impl ProxyDefaults {
    /// Resolve defaults from the environment.
    pub fn from_env() -> Self {
        let base_url = std::env::var("ANTHROPIC_BASE_URL")
            .ok()
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| "http://localhost:8080".to_string());
        let model = resolve_proxy_model(&base_url);
        let auth_token = std::env::var("ANTHROPIC_AUTH_TOKEN")
            .ok()
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| "test".to_string());
        ProxyDefaults {
            base_url,
            model,
            auth_token,
        }
    }

    /// OpenAI-compatible chat completions endpoint on this proxy.
    pub fn chat_endpoint(&self) -> String {
        format!(
            "{}/v1/chat/completions",
            self.base_url.trim_end_matches('/')
        )
    }

    /// Health endpoint on this proxy.
    pub fn health_url(&self) -> String {
        format!("{}/health", self.base_url.trim_end_matches('/'))
    }
}

/// Resolve the proxy defaults from the environment.
pub fn proxy_defaults() -> ProxyDefaults {
    ProxyDefaults::from_env()
}

/// Return `true` when the proxy health endpoint answers `200 OK`.
pub async fn is_proxy_healthy(client: &reqwest::Client, timeout: Duration) -> bool {
    is_proxy_healthy_at(client, &proxy_defaults().base_url, timeout).await
}

/// Health probe against an explicit base URL.
pub async fn is_proxy_healthy_at(
    client: &reqwest::Client,
    base_url: &str,
    timeout: Duration,
) -> bool {
    let url = format!("{}/health", base_url.trim_end_matches('/'));
    match client.get(&url).timeout(timeout).send().await {
        Ok(response) => response.status().is_success(),
        Err(error) => {
            tracing::debug!("[CaptchaProxyBridge] Health probe failed for {url}: {error}");
            false
        }
    }
}

/// Build the solver configuration that points every workflow at the proxy.
///
/// `extra` overrides individual keys, matching the Python `cfg.update(extra)`.
pub fn build_proxy_config(
    model: Option<&str>,
    base_url: Option<&str>,
    auth_token: Option<&str>,
    extra: Option<&Map<String, Value>>,
) -> Value {
    let defaults = proxy_defaults();
    let resolved_base_url = base_url.unwrap_or(&defaults.base_url);
    let resolved_token = auth_token.unwrap_or(&defaults.auth_token);
    let resolved_model = model
        .map(str::to_string)
        .unwrap_or_else(|| resolve_proxy_model(resolved_base_url));
    let endpoint = format!(
        "{}/v1/chat/completions",
        resolved_base_url.trim_end_matches('/')
    );

    let mut config = json!({
        "OPENROUTER_API_KEY": resolved_token,
        "OPENROUTER_API_ENDPOINT": endpoint,
        "AI_VISION_MODEL": resolved_model.as_str(),
        "AI_AUDIO_MODEL": resolved_model.as_str(),
        "OPENROUTER_TIMEOUT": 60,
        "RETRY_DELAY": 3.0,
        "ENABLE_CACHING": true,
        "CACHE_TTL": 3600,
        "_via_claude_proxy": true,
    });

    if let (Some(extra), Some(object)) = (extra, config.as_object_mut()) {
        for (key, value) in extra {
            object.insert(key.clone(), value.clone());
        }
    }

    tracing::info!(
        "[CaptchaProxyBridge] Config built → endpoint={}  model={}",
        resolved_base_url.trim_end_matches('/'),
        resolved_model
    );
    config
}

/// Decide whether to use the proxy, returning its configuration when healthy.
///
/// The proxy is considered only when forced or when no OpenRouter key is
/// configured, mirroring the Python decision tree.
pub async fn get_proxy_config_if_available(
    client: &reqwest::Client,
    openrouter_keys: &[String],
    force_proxy: bool,
) -> Option<Value> {
    let base_url = proxy_defaults().base_url;
    get_proxy_config_if_available_at(client, &base_url, openrouter_keys, force_proxy).await
}

/// Decision helper against an explicit proxy base URL.
pub async fn get_proxy_config_if_available_at(
    client: &reqwest::Client,
    base_url: &str,
    openrouter_keys: &[String],
    force_proxy: bool,
) -> Option<Value> {
    let has_openrouter_keys = openrouter_keys.iter().any(|key| !key.trim().is_empty());

    if !force_proxy && has_openrouter_keys {
        return None;
    }

    if is_proxy_healthy_at(client, base_url, Duration::from_secs(3)).await {
        let defaults = proxy_defaults();
        refresh_proxy_catalog(client, base_url, &defaults.auth_token).await;
        let config = build_proxy_config(None, Some(base_url), None, None);
        if config
            .get("AI_VISION_MODEL")
            .and_then(Value::as_str)
            .map(str::is_empty)
            .unwrap_or(true)
        {
            tracing::warn!(
                "[CaptchaProxyBridge] Proxy healthy at {base_url} but no live vision model resolved; declining the proxy config."
            );
            return None;
        }
        tracing::info!("[CaptchaProxyBridge] Proxy healthy — captcha will use claude proxy.");
        return Some(config);
    }

    if force_proxy {
        tracing::error!(
            "[CaptchaProxyBridge] Proxy forced but NOT reachable at {base_url}. Captcha solving may fail."
        );
    } else {
        tracing::warn!(
            "[CaptchaProxyBridge] No OpenRouter keys and proxy not reachable — captcha solving will likely fail."
        );
    }
    None
}

/// Verify a model-produced action sequence against the formal constraints.
///
/// Returns `false` only when the sequence is provably invalid; a verifier that
/// cannot run is treated as pass-through, as in Python.
pub fn verify_llm_action_sequence(actions: &[UiAction]) -> bool {
    let verifier = ActionVerifier::new(1920, 1080);
    let report = verifier.verify_sequence(actions);
    if report.is_valid {
        tracing::info!("[CaptchaProxyBridge] Action sequence verified.");
        true
    } else {
        tracing::warn!(
            "[CaptchaProxyBridge] Action sequence SMT check failed: {}",
            report.message
        );
        false
    }
}

/// Validate the action sequence contained in an LLM completion.
///
/// Returns the untouched response when it carries nothing to verify, and
/// [`CaptchaError::Unsatisfiable`] when the embedded sequence violates the
/// verifier — the Python `ValueError("UNSAT: …")` path.
pub fn intercept_and_verify_response(response: &Value) -> CaptchaResult<Value> {
    let Some(content) = response
        .get("choices")
        .and_then(|choices| choices.get(0))
        .and_then(|choice| choice.get("message"))
        .and_then(|message| message.get("content"))
        .and_then(Value::as_str)
    else {
        return Ok(response.clone());
    };

    let content = strip_markdown_fences(content);
    let Ok(data) = serde_json::from_str::<Value>(&content) else {
        tracing::warn!("[CaptchaProxyBridge] Response interception check skipped: not JSON.");
        return Ok(response.clone());
    };

    let actions_value = match &data {
        Value::Array(actions) => Some(actions.clone()),
        Value::Object(object) => ["actions", "steps", "sequence", "action_sequence"]
            .iter()
            .find_map(|key| object.get(*key).and_then(Value::as_array).cloned()),
        _ => None,
    };

    let Some(actions_value) = actions_value.filter(|actions| !actions.is_empty()) else {
        return Ok(response.clone());
    };

    let actions: Vec<UiAction> = match serde_json::from_value(Value::Array(actions_value)) {
        Ok(actions) => actions,
        Err(error) => {
            tracing::warn!("[CaptchaProxyBridge] Response interception check skipped: {error}");
            return Ok(response.clone());
        }
    };

    let verifier = ActionVerifier::new(1920, 1080);
    let report = verifier.verify_sequence(&actions);
    if report.is_valid {
        Ok(response.clone())
    } else {
        tracing::error!(
            "[CaptchaProxyBridge] SMT verification failed for actions: {}",
            report.message
        );
        Err(CaptchaError::Unsatisfiable(report.message))
    }
}

fn strip_markdown_fences(content: &str) -> String {
    if content.contains("```json") {
        content
            .split("```json")
            .nth(1)
            .and_then(|rest| rest.split("```").next())
            .unwrap_or(content)
            .trim()
            .to_string()
    } else if content.contains("```") {
        content
            .split("```")
            .nth(1)
            .and_then(|rest| rest.split("```").next())
            .unwrap_or(content)
            .trim()
            .to_string()
    } else {
        content.trim().to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::providers::test_support::scripted_server;

    #[test]
    fn proxy_config_has_python_keys_and_values() {
        let config =
            build_proxy_config(Some("model-x"), Some("http://proxy:9/"), Some("tok"), None);
        assert_eq!(config["OPENROUTER_API_KEY"], "tok");
        assert_eq!(
            config["OPENROUTER_API_ENDPOINT"],
            "http://proxy:9/v1/chat/completions"
        );
        assert_eq!(config["AI_VISION_MODEL"], "model-x");
        assert_eq!(config["AI_AUDIO_MODEL"], "model-x");
        assert_eq!(config["OPENROUTER_TIMEOUT"], 60);
        assert_eq!(config["RETRY_DELAY"], 3.0);
        assert_eq!(config["ENABLE_CACHING"], true);
        assert_eq!(config["CACHE_TTL"], 3600);
        assert_eq!(config["_via_claude_proxy"], true);
    }

    #[test]
    fn extra_overrides_proxy_config() {
        let mut extra = Map::new();
        extra.insert("CACHE_TTL".to_string(), json!(10));
        extra.insert("CUSTOM".to_string(), json!("yes"));
        let config = build_proxy_config(None, None, None, Some(&extra));
        assert_eq!(config["CACHE_TTL"], 10);
        assert_eq!(config["CUSTOM"], "yes");
        assert!(config["OPENROUTER_API_KEY"].is_string());
    }

    #[test]
    fn defaults_have_documented_fallbacks() {
        // Only assert the shape; environment variables and the live catalogue
        // decide the model.
        let defaults = proxy_defaults();
        assert!(defaults.chat_endpoint().ends_with("/v1/chat/completions"));
        assert!(defaults.health_url().ends_with("/health"));
        assert!(!defaults.auth_token.is_empty());
    }

    #[test]
    fn proxy_model_resolves_from_the_live_catalogue() {
        let mut catalog = uc_core::ai_catalog::ModelCatalog::default();
        catalog.set(uc_core::ai_catalog::ProviderModels {
            provider: uc_core::ai_catalog::CLAUDE_PROXY_PROVIDER.to_string(),
            fetched_at: 1_000,
            source: "http://localhost:8080/v1/models".to_string(),
            models: vec![
                uc_core::ai_catalog::ModelEntry::listed(
                    "openai/gpt-oss-20b",
                    None,
                    Some(1),
                    Some(90),
                    Some("healthy".to_string()),
                ),
                uc_core::ai_catalog::ModelEntry::listed(
                    "qwen/qwen3.8-27b",
                    None,
                    Some(1),
                    Some(87),
                    Some("healthy".to_string()),
                ),
            ],
            error: None,
        });

        assert_eq!(
            resolve_proxy_model_at("http://localhost:8080", None, &catalog, 1_010),
            "qwen/qwen3.8-27b"
        );
        assert_eq!(
            resolve_proxy_model_at(
                "http://localhost:8080",
                Some("pinned/model"),
                &catalog,
                1_010
            ),
            "pinned/model"
        );
        assert_eq!(
            resolve_proxy_model_at("http://localhost:8080", Some("auto"), &catalog, 1_010),
            "qwen/qwen3.8-27b"
        );
        assert_eq!(
            resolve_proxy_model_at("http://localhost:8080", None, &catalog, 100_000),
            "",
            "a stale entry resolves to nothing rather than a retired id"
        );
        assert_eq!(
            resolve_proxy_model_at("http://other:9", None, &catalog, 1_010),
            "",
            "an entry for another endpoint is not used"
        );
    }

    #[tokio::test]
    async fn health_probe_requires_success_status() {
        let (base_url, _captured, handle) = scripted_server(vec!["{}"]).await;
        let client = reqwest::Client::new();
        assert!(is_proxy_healthy_at(&client, &base_url, Duration::from_secs(2)).await);
        handle.await.expect("server task");

        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let address = listener.local_addr().expect("address");
        drop(listener);
        assert!(
            !is_proxy_healthy_at(
                &client,
                &format!("http://{address}"),
                Duration::from_millis(200)
            )
            .await
        );
    }

    #[tokio::test]
    async fn proxy_config_only_returned_when_needed_and_healthy() {
        let directory = tempfile::tempdir().expect("tempdir");
        let catalog = directory.path().join("ai_models.json");
        std::env::set_var(uc_core::ai_catalog::CATALOG_PATH_ENV, &catalog);
        let (base_url, _captured, handle) = scripted_server(vec![
            "{}",
            r#"{"data":[{"id":"qwen/qwen3.8-27b","live_targets":1,"priority":87,"health":"healthy"}]}"#,
        ])
        .await;
        let client = reqwest::Client::new();
        let healthy = get_proxy_config_if_available_at(&client, &base_url, &[], false).await;
        handle.await.expect("server task");
        std::env::remove_var(uc_core::ai_catalog::CATALOG_PATH_ENV);

        let config = healthy.expect("healthy proxy should yield a config");
        assert_eq!(config["_via_claude_proxy"], true);
        assert_eq!(config["AI_VISION_MODEL"], "qwen/qwen3.8-27b");
        assert_eq!(
            config["OPENROUTER_API_ENDPOINT"],
            format!("{base_url}/v1/chat/completions")
        );
    }

    #[tokio::test]
    async fn openrouter_keys_skip_the_proxy() {
        let client = reqwest::Client::new();
        let keys = vec!["or-key".to_string()];
        assert!(get_proxy_config_if_available(&client, &keys, false)
            .await
            .is_none());
        assert!(get_proxy_config_if_available(&client, &[], false)
            .await
            .is_none());
    }

    #[test]
    fn strips_json_and_plain_fences() {
        assert_eq!(
            strip_markdown_fences("```json\n{\"a\":1}\n```"),
            "{\"a\":1}"
        );
        assert_eq!(strip_markdown_fences("```\n[1]\n```"), "[1]");
        assert_eq!(strip_markdown_fences("  {\"a\":1}  "), "{\"a\":1}");
    }

    #[test]
    fn intercepts_valid_action_sequence() {
        let response = json!({
            "choices": [{"message": {"content": "```json\n{\"actions\": [{\"type\": \"type\", \"x\": 100, \"y\": 300, \"width\": 300, \"height\": 40, \"text\": \"a@b.c\"}]}\n```"}}]
        });
        let verified = intercept_and_verify_response(&response).expect("passes");
        assert_eq!(verified, response);
    }

    #[test]
    fn rejects_out_of_bounds_action_sequence() {
        let response = json!({
            "choices": [{"message": {"content": "[{\"type\": \"type\", \"x\": 100, \"y\": 300, \"width\": 9000, \"height\": 40, \"text\": \"a\"}]"}}]
        });
        let error = intercept_and_verify_response(&response).expect_err("unsat");
        assert!(matches!(error, CaptchaError::Unsatisfiable(_)));
    }

    #[test]
    fn passes_through_non_json_and_missing_content() {
        let plain = json!({"choices": [{"message": {"content": "no actions here"}}]});
        assert_eq!(intercept_and_verify_response(&plain).expect("pass"), plain);

        let empty = json!({"choices": []});
        assert_eq!(intercept_and_verify_response(&empty).expect("pass"), empty);
    }

    #[test]
    fn verifies_sequences_directly() {
        let action: UiAction = serde_json::from_value(json!({
            "type": "type", "x": 10, "y": 10, "width": 9000, "height": 10, "text": "x"
        }))
        .expect("action");
        assert!(!verify_llm_action_sequence(&[action]));
    }
}
