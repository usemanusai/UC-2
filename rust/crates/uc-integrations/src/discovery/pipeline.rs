//! The two-mode discovery pipeline.
//!
//! Port of `run_and_validate` and `run_and_validate_cached`. The accessibility
//! path is attempted first: the agent-browser capture produces a tree, the model
//! maps it to selectors, and any failure falls back to the HTML extractor. The
//! cached variant reads and writes the seven-day SQLite cache around a run.

use std::sync::{Arc, Mutex};

use serde_json::{json, Value};
use uc_core::discovery::{parse_result, DiscoveryResult};

use crate::discovery::agent_browser::{capture_accessibility_tree, AgentBrowserRunner, CaptureOptions};
use crate::discovery::ask::{ask_ai, AiSettings};
use crate::discovery::cache::DiscoveryCache;
use crate::discovery::html::{extract_dom_elements, fetch_page_html};
use crate::discovery::prompts::{accessibility_prompt, html_prompt};
use crate::error::{IntegrationError, IntegrationResult};

/// One pipeline run.
pub struct PipelineRequest<'a> {
    /// Login page to analyse.
    pub target_url: &'a str,
    /// AI credentials and provider selection.
    pub ai: &'a AiSettings,
    /// Accessibility capture settings; `None` skips the preferred path.
    pub capture: Option<&'a CaptureOptions>,
    /// Runner used by the capture.
    pub runner: &'a AgentBrowserRunner,
}

impl PipelineRequest<'_> {
    fn safe_log(log: &dyn Fn(&str), message: impl AsRef<str>) {
        let message = message.as_ref();
        log(message);
        tracing::info!("{message}");
    }
}

/// Run the accessibility path, then the HTML fallback, and validate the result.
///
/// A capture or model failure in the accessibility path falls through to the
/// HTML mode with a log line, exactly like the reference; an HTML-mode model
/// failure is fatal, and a schema violation is returned as
/// [`IntegrationError::Validation`].
pub async fn run_and_validate(
    request: &PipelineRequest<'_>,
    log: &dyn Fn(&str),
) -> IntegrationResult<DiscoveryResult> {
    let target_url = request.target_url;
    PipelineRequest::safe_log(
        log,
        format!("[Bridge] Starting discovery for: {target_url}"),
    );

    if let Some(capture) = request.capture {
        PipelineRequest::safe_log(log, "[Bridge] Attempting Rust Agent-Browser Mode...");
        // The capture spawns blocking subprocesses with 30-60 s timeouts; run it
        // on a blocking worker so other tasks keep making progress and an
        // enclosing Tokio timeout can still fire.
        let captured: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&captured);
        let owned_capture = capture.clone();
        let owned_runner = request.runner.clone();
        let tree = tokio::task::spawn_blocking(move || {
            let replay = move |message: &str| {
                sink.lock().expect("capture log poisoned").push(message.to_string());
            };
            capture_accessibility_tree(&owned_capture, &owned_runner, &replay)
        })
        .await
        .ok()
        .flatten();
        for message in captured.lock().expect("capture log poisoned").drain(..) {
            log(&message);
        }
        if let Some(tree) = tree {
            PipelineRequest::safe_log(
                log,
                "[Bridge] Accessibility tree captured. Querying AI...",
            );
            let prompt = accessibility_prompt(target_url, &tree);
            match ask_ai(&request.ai.request(prompt)).await {
                Ok(raw) => match parse_result(raw) {
                    Ok(result) => {
                        PipelineRequest::safe_log(
                            log,
                            "[Bridge] Rust Agent-Browser Discovery validated successfully.",
                        );
                        return Ok(result);
                    }
                    Err(error) => PipelineRequest::safe_log(
                        log,
                        format!(
                            "[Bridge] AI query or validation failed in Rust mode: {error}. Falling back to standard mode..."
                        ),
                    ),
                },
                Err(error) => PipelineRequest::safe_log(
                    log,
                    format!(
                        "[Bridge] AI query or validation failed in Rust mode: {error}. Falling back to standard mode..."
                    ),
                ),
            }
        } else {
            PipelineRequest::safe_log(
                log,
                "[Bridge] Rust Agent-Browser Mode unavailable/failed. Falling back to standard mode...",
            );
        }
    }

    PipelineRequest::safe_log(log, "[Bridge] Initiating Standard HTML Mode fallback...");

    let html = fetch_page_html(target_url, log).await;
    let dom_elements = if html.is_empty() {
        Vec::new()
    } else {
        extract_dom_elements(&html)
    };
    PipelineRequest::safe_log(
        log,
        format!(
            "[Bridge] Extracted {} interactive DOM elements.",
            dom_elements.len()
        ),
    );

    let dom_elements_json = if dom_elements.is_empty() {
        serde_json::to_string_pretty(&json!([{
            "tag": "NOTE",
            "text": "Could not fetch page HTML. Please analyze the URL pattern and common login form structures for this domain.",
        }]))
        .unwrap_or_else(|_| "[]".to_string())
    } else {
        serde_json::to_string_pretty(&Value::Array(dom_elements))
            .unwrap_or_else(|_| "[]".to_string())
    };

    let prompt = html_prompt(target_url, &dom_elements_json);
    PipelineRequest::safe_log(log, "[Bridge] Sending DOM snapshot to AI for analysis...");
    let raw = ask_ai(&request.ai.request(prompt)).await.map_err(|error| {
        tracing::error!("[Bridge] AI query raised: {error}");
        IntegrationError::Pipeline(format!("Discovery pipeline failed for {target_url}: {error}"))
    })?;

    let keys = raw
        .as_object()
        .map(|object| object.len())
        .unwrap_or_default();
    PipelineRequest::safe_log(log, format!("[Bridge] Raw output received ({keys} keys). Validating..."));
    let received_keys = raw_keys(&raw);
    parse_result(raw).map_err(|error| {
        tracing::warn!(
            "[Bridge] Schema validation failed. Raw keys: {received_keys}. Errors forwarded to caller."
        );
        IntegrationError::Validation(error.to_string())
    })
}

fn raw_keys(raw: &Value) -> String {
    match raw {
        Value::Object(map) => map.keys().cloned().collect::<Vec<_>>().join(", "),
        other => type_name(other).to_string(),
    }
}

fn type_name(value: &Value) -> &'static str {
    match value {
        Value::Null => "NoneType",
        Value::Bool(_) => "bool",
        Value::Number(_) => "int",
        Value::String(_) => "str",
        Value::Array(_) => "list",
        Value::Object(_) => "dict",
    }
}

/// [`run_and_validate`] with the SQLite cache around it.
///
/// A fresh entry is returned without any capture or model call; a successful run
/// is written back. Cache failures are logged and never fail the pipeline, like
/// the Python `try/except` wrappers.
pub async fn run_and_validate_cached(
    request: &PipelineRequest<'_>,
    cache: Option<&DiscoveryCache>,
    log: &dyn Fn(&str),
) -> IntegrationResult<DiscoveryResult> {
    if let Some(cache) = cache {
        if let Some(cached) = cache.load(request.target_url) {
            log(&format!(
                "[Bridge] Loaded cached discovery result for {}",
                request.target_url
            ));
            return Ok(cached);
        }
    }

    let result = run_and_validate(request, log).await?;

    if let Some(cache) = cache {
        match cache.save(request.target_url, &result) {
            Ok(()) => log("[Bridge] Discovery result cached to database."),
            Err(error) => tracing::warn!("[Bridge] Cache write failed: {error}"),
        }
    }

    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::discovery::ask::BRIDGE_OPENROUTER_URL;
    use crate::test_support::MockHttpServer;
    use std::path::{Path, PathBuf};

    fn discovery_payload() -> String {
        json!({
            "email_field": "#email",
            "password_field": "#password",
            "submit_button": "#submit",
            "auth_pattern": 1,
            "login_url": "https://login.test/",
        })
        .to_string()
    }

    fn agent_reply(content: &str) -> String {
        json!({"choices": [{"message": {"role": "assistant", "content": content}}]}).to_string()
    }

    fn shim(dir: &Path) -> PathBuf {
        if cfg!(windows) {
            let path = dir.join("npx.cmd");
            std::fs::write(
                &path,
                "@echo off\r\nif not \"%SNAPSHOT_OUT%\"==\"\" echo %SNAPSHOT_OUT%\r\nexit /b 0\r\n",
            )
            .expect("shim");
            path
        } else {
            let path = dir.join("npx");
            std::fs::write(
                &path,
                "#!/bin/sh\nif [ -n \"$SNAPSHOT_OUT\" ]; then printf '%s' \"$SNAPSHOT_OUT\"; fi\nexit 0\n",
            )
            .expect("shim");
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let mut permissions = std::fs::metadata(&path).expect("meta").permissions();
                permissions.set_mode(0o755);
                std::fs::set_permissions(&path, permissions).expect("chmod");
            }
            path
        }
    }

    fn runner(dir: &Path, snapshot: Option<&str>) -> AgentBrowserRunner {
        let separator = if cfg!(windows) { ";" } else { ":" };
        let existing = std::env::var("PATH").unwrap_or_default();
        let mut runner = AgentBrowserRunner::native()
            .with_env("PATH", format!("{}{separator}{existing}", dir.display()));
        if let Some(snapshot) = snapshot {
            runner = runner.with_env("SNAPSHOT_OUT", snapshot);
        }
        runner
    }

    fn capture_for(target: &str) -> CaptureOptions {
        CaptureOptions {
            target_url: target.to_string(),
            proxy: None,
            user_agent: None,
            headless: true,
            extensions: Vec::new(),
            developer_mode: false,
            fields_sequence: Vec::new(),
        }
    }

    async fn ai_settings_for(server: &MockHttpServer) -> AiSettings {
        AiSettings {
            api_keys: Vec::new(),
            preferred_model: String::new(),
            claude_proxy_url: server.base_url(),
            claude_proxy_model: String::new(),
            claude_proxy_enabled: true,
            openrouter_url: Some(BRIDGE_OPENROUTER_URL.to_string()),
        }
    }

    #[tokio::test]
    async fn accessibility_path_returns_validated_selectors() {
        let shim_dir = tempfile::tempdir().expect("shim dir");
        shim(shim_dir.path());
        let ai = MockHttpServer::start(vec![(200, agent_reply(&discovery_payload()))]).await;
        let settings = ai_settings_for(&ai).await;
        let capture = capture_for("https://login.test/");
        let runner = runner(shim_dir.path(), Some("@e1 textbox \"Email\""));

        let messages = std::sync::Mutex::new(Vec::new());
        let log = |message: &str| messages.lock().expect("lock").push(message.to_string());
        let request = PipelineRequest {
            target_url: "https://login.test/",
            ai: &settings,
            capture: Some(&capture),
            runner: &runner,
        };
        let result = run_and_validate(&request, &log).await.expect("discovery");
        assert_eq!(result.email_field.as_deref(), Some("#email"));
        assert_eq!(result.auth_pattern, Some(1));
        assert_eq!(ai.requests().len(), 1);
        let messages = messages.lock().expect("lock");
        assert!(messages
            .iter()
            .any(|message| message.contains("Rust Agent-Browser Discovery validated")));
        // Capture logs are produced on the blocking worker and replayed in order.
        let cleanup = messages
            .iter()
            .position(|message| message.contains("Cleaning up background browser daemons"))
            .expect("cleanup log");
        let snapshot = messages
            .iter()
            .position(|message| message.contains("Taking accessibility tree snapshot"))
            .expect("snapshot log");
        assert!(cleanup < snapshot);
    }

    #[tokio::test]
    async fn html_fallback_runs_when_the_tree_is_missing() {
        let shim_dir = tempfile::tempdir().expect("shim dir");
        shim(shim_dir.path());
        let page = MockHttpServer::start(vec![(
            200,
            "<form><input id=\"email\" name=\"email\" type=\"email\"><input id=\"password\" type=\"password\"><button id=\"submit\">Sign in</button></form>".to_string(),
        )])
        .await;
        let ai = MockHttpServer::start(vec![(200, agent_reply(&discovery_payload()))]).await;
        let settings = ai_settings_for(&ai).await;
        let capture = capture_for("https://login.test/");
        let runner = runner(shim_dir.path(), None);

        let messages = std::sync::Mutex::new(Vec::new());
        let log = |message: &str| messages.lock().expect("lock").push(message.to_string());
        let request = PipelineRequest {
            target_url: &page.base_url(),
            ai: &settings,
            capture: Some(&capture),
            runner: &runner,
        };
        let result = run_and_validate(&request, &log).await.expect("discovery");
        assert_eq!(result.password_field.as_deref(), Some("#password"));
        assert!(messages
            .lock()
            .expect("lock")
            .iter()
            .any(|message| message.contains("Falling back to standard mode")));
        assert!(messages
            .lock()
            .expect("lock")
            .iter()
            .any(|message| message.contains("interactive DOM elements")));
    }

    #[tokio::test]
    async fn schema_violations_are_reported_without_falling_back() {
        let shim_dir = tempfile::tempdir().expect("shim dir");
        shim(shim_dir.path());
        let ai = MockHttpServer::start(vec![(200, agent_reply("{\"email_field\": \"http://evil\"}"))]).await;
        let settings = ai_settings_for(&ai).await;
        let capture = capture_for("https://login.test/");
        // No snapshot: the capture fails and the HTML path is used, where the
        // invalid payload is fatal.
        let runner = runner(shim_dir.path(), None);
        let page = MockHttpServer::start(vec![(200, "<input id=\"email\">".to_string())]).await;

        let log = |_message: &str| {};
        let request = PipelineRequest {
            target_url: &page.base_url(),
            ai: &settings,
            capture: Some(&capture),
            runner: &runner,
        };
        let error = run_and_validate(&request, &log).await.expect_err("schema");
        assert!(matches!(error, IntegrationError::Validation(_)));
        assert!(error.to_string().contains("schema validation"));
    }

    #[tokio::test]
    async fn cached_runs_reuse_the_stored_result() {
        let shim_dir = tempfile::tempdir().expect("shim dir");
        shim(shim_dir.path());
        let ai = MockHttpServer::start(vec![(200, agent_reply(&discovery_payload()))]).await;
        let settings = ai_settings_for(&ai).await;
        let capture = capture_for("https://login.test/");
        let runner = runner(shim_dir.path(), Some("@e1 textbox"));
        let cache_dir = tempfile::tempdir().expect("cache dir");
        let cache = DiscoveryCache::new(cache_dir.path().join("discovery.db"));

        let messages = std::sync::Mutex::new(Vec::new());
        let log = |message: &str| messages.lock().expect("lock").push(message.to_string());
        let request = PipelineRequest {
            target_url: "https://login.test/",
            ai: &settings,
            capture: Some(&capture),
            runner: &runner,
        };

        let first = run_and_validate_cached(&request, Some(&cache), &log)
            .await
            .expect("first");
        assert_eq!(first.email_field.as_deref(), Some("#email"));
        let requests_after_first = ai.requests().len();

        let second = run_and_validate_cached(&request, Some(&cache), &log)
            .await
            .expect("second");
        assert_eq!(second, first);
        assert_eq!(ai.requests().len(), requests_after_first);
        assert!(messages
            .lock()
            .expect("lock")
            .iter()
            .any(|message| message.contains("Loaded cached discovery result")));
        assert!(messages
            .lock()
            .expect("lock")
            .iter()
            .any(|message| message.contains("cached to database")));
    }

    #[test]
    fn type_names_match_the_python_repr() {
        assert_eq!(type_name(&json!({})), "dict");
        assert_eq!(type_name(&json!([])), "list");
        assert_eq!(type_name(&json!("x")), "str");
        assert_eq!(type_name(&json!(1)), "int");
        assert_eq!(type_name(&json!(null)), "NoneType");
    }
}
