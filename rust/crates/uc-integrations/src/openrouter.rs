//! OpenRouter chat-completions client.
//!
//! Port of `engine/integrations/openrouter_integration.py`. One client owns the
//! API keys and cycles through them on `429`/`401`, retries transient failures
//! with exponential backoff, enforces `response_format: json_object` for
//! structured calls, and strips markdown fences from model output.
//!
//! The Python client sleeps 2 s, 4 s, then 8 s between attempts. That is the
//! default here too; [`OpenRouterClient::with_retry_base_delay`] exists so tests
//! can exercise the retry and rotation paths without waiting.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};
use uc_core::ai::{ByokConfig, ChatMessage};

use crate::error::{IntegrationError, IntegrationResult};

/// Chat-completions endpoint.
pub const OPENROUTER_BASE: &str = "https://openrouter.ai/api/v1/chat/completions";
/// Model used when the caller does not name one.
pub const DEFAULT_MODEL: &str = "google/gemini-3.5-flash-lite";
/// Per-request timeout, in seconds, matching the Python `_DEFAULT_TIMEOUT`.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(60);
/// Attempts per call before the client gives up.
pub const MAX_RETRIES: usize = 3;
/// First backoff delay; later attempts double it.
pub const RETRY_BASE_DELAY: Duration = Duration::from_secs(2);
/// `HTTP-Referer` header value.
pub const SITE_URL: &str = "https://github.com/usemanusai/UC-2";
/// `X-Title` header value.
///
/// The Python constant spells this with an em dash, which is not encodable in
/// an HTTP header; the ASCII hyphen keeps the request valid.
pub const SITE_NAME: &str = "UC - Undetected Checker";

/// OpenRouter chat client with round-robin keys, retries, and JSON enforcement.
#[derive(Debug, Clone)]
pub struct OpenRouterClient {
    keys: Vec<String>,
    key_index: Arc<AtomicUsize>,
    default_model: String,
    timeout: Duration,
    site_url: String,
    site_name: String,
    base_url: String,
    retry_base_delay: Duration,
    http: reqwest::Client,
    byok: Vec<ByokConfig>,
    catalog: Option<uc_core::ai_catalog::ModelCatalog>,
}

impl OpenRouterClient {
    /// Create a client for `api_keys`; blank keys are dropped.
    pub fn new(api_keys: Vec<String>) -> Self {
        OpenRouterClient {
            keys: api_keys
                .into_iter()
                .filter_map(|key| {
                    let trimmed = key.trim();
                    if trimmed.is_empty() {
                        None
                    } else {
                        Some(trimmed.to_string())
                    }
                })
                .collect(),
            key_index: Arc::new(AtomicUsize::new(0)),
            default_model: DEFAULT_MODEL.to_string(),
            timeout: DEFAULT_TIMEOUT,
            site_url: SITE_URL.to_string(),
            site_name: SITE_NAME.to_string(),
            base_url: OPENROUTER_BASE.to_string(),
            retry_base_delay: RETRY_BASE_DELAY,
            http: reqwest::Client::new(),
            byok: Vec::new(),
            catalog: None,
        }
    }

    /// Override the default model.
    pub fn with_default_model(mut self, model: impl Into<String>) -> Self {
        self.default_model = model.into();
        self
    }

    /// Override the per-request timeout.
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// Override the site headers OpenRouter records.
    pub fn with_site(mut self, url: impl Into<String>, name: impl Into<String>) -> Self {
        self.site_url = url.into();
        self.site_name = name.into();
        self
    }

    /// Override the endpoint (used by local test servers).
    pub fn with_base_url(mut self, base_url: impl Into<String>) -> Self {
        self.base_url = base_url.into();
        self
    }

    /// Override the backoff base delay.
    pub fn with_retry_base_delay(mut self, delay: Duration) -> Self {
        self.retry_base_delay = delay;
        self
    }

    /// Configured keys, in rotation order.
    pub fn keys(&self) -> &[String] {
        &self.keys
    }

    /// Attach a BYOK provider chain used when no OpenRouter key is configured.
    pub fn with_byok(mut self, chain: Vec<ByokConfig>) -> Self {
        self.byok = chain;
        self
    }

    /// Attach the provider chain discovered from the environment.
    pub fn with_byok_from_env(self) -> Self {
        let chain = ByokConfig::chain_from_env();
        if !chain.is_empty() {
            let names: Vec<String> = chain.iter().map(uc_core::ai::describe).collect();
            tracing::info!(
                "[BYOK] {} provider(s) available: {}",
                chain.len(),
                names.join(", ")
            );
        }
        self.with_byok(chain)
    }

    /// Configured BYOK chain.
    pub fn byok(&self) -> &[ByokConfig] {
        &self.byok
    }

    /// Attach the discovered model catalogue.
    ///
    /// With a catalogue, a BYOK provider left on `auto` resolves from the cached
    /// document instead of calling the provider's `/models` endpoint on every
    /// request; without one, `auto` falls back to a live listing.
    pub fn with_model_catalog(mut self, catalog: uc_core::ai_catalog::ModelCatalog) -> Self {
        self.catalog = Some(catalog);
        self
    }

    /// The attached model catalogue, when there is one.
    pub fn model_catalog(&self) -> Option<&uc_core::ai_catalog::ModelCatalog> {
        self.catalog.as_ref()
    }

    /// Resolve a BYOK provider's `auto` model from the catalogue.
    fn materialise(&self, mut config: ByokConfig, vision: bool) -> ByokConfig {
        let Some(catalog) = self.catalog.as_ref() else {
            return config;
        };
        if !config.model.eq_ignore_ascii_case("auto") {
            return config;
        }
        let resolution = catalog.resolve(
            &config,
            None,
            vision,
            uc_core::ai_catalog::unix_now(),
            uc_core::ai_catalog::DEFAULT_TTL,
        );
        if resolution.source == uc_core::ai_catalog::ModelSource::Discovered {
            tracing::info!(
                "[BYOK] {} model resolved from the catalogue: {}",
                config.provider_id(),
                resolution.model
            );
            config.model = resolution.model;
        }
        config
    }

    /// True when the client can reach a model: OpenRouter keys or BYOK chain.
    pub fn has_credentials(&self) -> bool {
        !self.keys.is_empty() || !self.byok.is_empty()
    }

    /// Default model for calls that do not name one.
    pub fn default_model(&self) -> &str {
        &self.default_model
    }

    /// Index of the key the next attempt will use.
    pub fn key_index(&self) -> usize {
        self.key_index.load(Ordering::Relaxed) % self.keys.len().max(1)
    }

    /// Send one user message and parse the reply as JSON.
    ///
    /// The request always sets `response_format: {"type": "json_object"}`.
    /// Markdown fences are stripped before parsing. A response body that is not
    /// valid JSON is not retried — the same key would repeat the same malformed
    /// output — matching the Python `JSONDecodeError` break.
    pub async fn chat_json(
        &self,
        prompt: &str,
        model: Option<&str>,
        temperature: f64,
        max_retries: Option<usize>,
    ) -> IntegrationResult<Value> {
        if !self.has_credentials() {
            return Err(IntegrationError::NoKeys);
        }
        if self.keys.is_empty() {
            return self.byok_json(prompt, model).await;
        }
        let requested_model = model;
        let model = model.unwrap_or(&self.default_model);
        let attempts = max_retries.unwrap_or(MAX_RETRIES).max(1);
        let mut last_error = "Unknown error".to_string();

        for attempt in 0..attempts {
            let key = self.current_key();
            let payload = json!({
                "model": model,
                "messages": [{"role": "user", "content": prompt}],
                "temperature": temperature,
                "response_format": {"type": "json_object"},
            });
            let response = match self.post(&key, &payload).await {
                Ok(response) => response,
                Err(error) => {
                    last_error = format!("Request error on attempt {}: {error}", attempt + 1);
                    tracing::warn!("[OpenRouter] {last_error}");
                    self.backoff(attempt).await;
                    continue;
                }
            };
            let status = response.status();
            if matches!(status.as_u16(), 429 | 401) {
                tracing::warn!(
                    "[OpenRouter] Key {} returned {status}; rotating key.",
                    mask_key(&key)
                );
                self.rotate_key();
                self.backoff(attempt).await;
                continue;
            }
            if !status.is_success() {
                last_error = format!("HTTP {status} on attempt {}", attempt + 1);
                tracing::warn!("[OpenRouter] {last_error}");
                self.backoff(attempt).await;
                continue;
            }

            // Reading the body and decoding it are separate failures: a
            // truncated or timed-out body retries (Python reads the body inside
            // post()), while bytes that are not JSON break the loop the way
            // JSONDecodeError does.
            let bytes = match response.bytes().await {
                Ok(bytes) => bytes,
                Err(error) => {
                    last_error = format!("Body read error on attempt {}: {error}", attempt + 1);
                    tracing::warn!("[OpenRouter] {last_error}");
                    self.backoff(attempt).await;
                    continue;
                }
            };
            let body: Value = match serde_json::from_slice(&bytes) {
                Ok(body) => body,
                Err(error) => {
                    return Err(IntegrationError::BodyJson(error.to_string()));
                }
            };
            let Some(content) = body
                .get("choices")
                .and_then(|choices| choices.get(0))
                .and_then(|choice| choice.get("message"))
                .and_then(|message| message.get("content"))
                .and_then(Value::as_str)
            else {
                last_error = format!(
                    "Missing choices[0].message.content on attempt {}",
                    attempt + 1
                );
                tracing::warn!("[OpenRouter] {last_error}");
                self.backoff(attempt).await;
                continue;
            };
            return parse_json_content(content).map_err(IntegrationError::JsonContent);
        }

        if !self.byok.is_empty() {
            tracing::warn!("[OpenRouter] Falling back to BYOK after: {last_error}");
            return self.byok_json(prompt, requested_model).await;
        }
        Err(IntegrationError::AllAttemptsFailed(last_error))
    }

    /// Send one user message and return the raw text reply.
    ///
    /// Unlike [`OpenRouterClient::chat_json`] this does not enforce a JSON
    /// response format.
    pub async fn chat_text(
        &self,
        prompt: &str,
        model: Option<&str>,
        temperature: f64,
        max_retries: Option<usize>,
    ) -> IntegrationResult<String> {
        if !self.has_credentials() {
            return Err(IntegrationError::NoKeys);
        }
        if self.keys.is_empty() {
            return self.byok_text(prompt, model).await;
        }
        let requested_model = model;
        let model = model.unwrap_or(&self.default_model);
        let attempts = max_retries.unwrap_or(MAX_RETRIES).max(1);
        let mut last_error = "Unknown error".to_string();

        for attempt in 0..attempts {
            let key = self.current_key();
            let payload = json!({
                "model": model,
                "messages": [{"role": "user", "content": prompt}],
                "temperature": temperature,
            });

            match self.post(&key, &payload).await {
                Ok(response) if matches!(response.status().as_u16(), 429 | 401) => {
                    tracing::warn!(
                        "[OpenRouter] Key {} returned {}; rotating key.",
                        mask_key(&key),
                        response.status()
                    );
                    self.rotate_key();
                    self.backoff(attempt).await;
                }
                Ok(response) if response.status().is_success() => {
                    let body: Value = match response.json().await {
                        Ok(body) => body,
                        Err(error) => {
                            last_error =
                                format!("Bad response JSON on attempt {}: {error}", attempt + 1);
                            self.backoff(attempt).await;
                            continue;
                        }
                    };
                    match body
                        .get("choices")
                        .and_then(|choices| choices.get(0))
                        .and_then(|choice| choice.get("message"))
                        .and_then(|message| message.get("content"))
                        .and_then(Value::as_str)
                    {
                        Some(content) => return Ok(content.to_string()),
                        None => {
                            last_error = format!(
                                "Missing choices[0].message.content on attempt {}",
                                attempt + 1
                            );
                        }
                    }
                    self.backoff(attempt).await;
                }
                Ok(response) => {
                    last_error = format!("HTTP {} on attempt {}", response.status(), attempt + 1);
                    self.backoff(attempt).await;
                }
                Err(error) => {
                    last_error = format!("Request error on attempt {}: {error}", attempt + 1);
                    self.backoff(attempt).await;
                }
            }
        }

        if !self.byok.is_empty() {
            tracing::warn!("[OpenRouter] Falling back to BYOK after: {last_error}");
            return self.byok_text(prompt, requested_model).await;
        }
        Err(IntegrationError::AllAttemptsFailed(last_error))
    }

    /// Send a prepared `messages` array and return the assistant text.
    ///
    /// `messages` may use multimodal content parts (text plus `image_url`), so
    /// this is the entry point for the vision workflow action.
    pub async fn chat_messages(
        &self,
        messages: Value,
        model: Option<&str>,
        temperature: f64,
        max_tokens: Option<u32>,
        max_retries: Option<usize>,
    ) -> IntegrationResult<String> {
        if !self.has_credentials() {
            return Err(IntegrationError::NoKeys);
        }
        if self.keys.is_empty() {
            return self.byok_chat_messages(&messages, model).await;
        }
        let requested_model = model;
        let chosen_model = model.unwrap_or(&self.default_model);
        let attempts = max_retries.unwrap_or(MAX_RETRIES).max(1);
        let mut last_error = "Unknown error".to_string();

        for attempt in 0..attempts {
            let key = self.current_key();
            let mut payload = json!({
                "model": chosen_model,
                "messages": messages,
                "temperature": temperature,
            });
            if let Some(max_tokens) = max_tokens {
                payload["max_tokens"] = json!(max_tokens);
            }
            let response = match self.post(&key, &payload).await {
                Ok(response) => response,
                Err(error) => {
                    last_error = format!("Request error on attempt {}: {error}", attempt + 1);
                    tracing::warn!("[OpenRouter] {last_error}");
                    self.backoff(attempt).await;
                    continue;
                }
            };
            let status = response.status();
            if matches!(status.as_u16(), 429 | 401) {
                tracing::warn!(
                    "[OpenRouter] Key {} returned {status}; rotating key.",
                    mask_key(&key)
                );
                self.rotate_key();
                self.backoff(attempt).await;
                continue;
            }
            if !status.is_success() {
                last_error = format!("HTTP {status} on attempt {}", attempt + 1);
                tracing::warn!("[OpenRouter] {last_error}");
                self.backoff(attempt).await;
                continue;
            }
            let body: Value = match response.json().await {
                Ok(body) => body,
                Err(error) => {
                    last_error = format!("Bad response JSON on attempt {}: {error}", attempt + 1);
                    self.backoff(attempt).await;
                    continue;
                }
            };
            if let Some(content) = body
                .get("choices")
                .and_then(|choices| choices.get(0))
                .and_then(|choice| choice.get("message"))
                .and_then(|message| message.get("content"))
                .and_then(Value::as_str)
            {
                return Ok(content.to_string());
            }
            last_error = format!(
                "Missing choices[0].message.content on attempt {}",
                attempt + 1
            );
            self.backoff(attempt).await;
        }

        if !self.byok.is_empty() {
            tracing::warn!("[OpenRouter] Falling back to BYOK after: {last_error}");
            return self.byok_chat_messages(&messages, requested_model).await;
        }
        Err(IntegrationError::AllAttemptsFailed(last_error))
    }

    /// Read text from an image: OpenRouter keys first, then the BYOK chain.
    pub async fn vision(
        &self,
        prompt: &str,
        image_png_base64: &str,
        model: Option<&str>,
        temperature: f64,
        max_tokens: u32,
    ) -> IntegrationResult<String> {
        if !self.has_credentials() {
            return Err(IntegrationError::NoKeys);
        }
        if !self.keys.is_empty() {
            let messages = json!([{
                "role": "user",
                "content": [
                    {"type": "image_url", "image_url": {"url": format!(
                        "data:image/png;base64,{image_png_base64}"
                    )}},
                    {"type": "text", "text": prompt},
                ]
            }]);
            return self
                .chat_messages(messages, model, temperature, Some(max_tokens), None)
                .await;
        }
        let mut last_error = "no BYOK provider configured".to_string();
        for config in &self.byok {
            let config = self.materialise(with_model(config, model), true);
            let provider = config.provider_id();
            match config
                .vision_completion(&self.http, prompt, image_png_base64, max_tokens)
                .await
            {
                Ok(text) => return Ok(text),
                Err(error) => {
                    tracing::warn!("[BYOK] {provider} vision failed: {error}");
                    last_error = format!("{provider}: {error}");
                }
            }
        }
        Err(IntegrationError::AllAttemptsFailed(last_error))
    }

    async fn byok_text_call(
        &self,
        messages: &[ChatMessage],
        model: Option<&str>,
        json_mode: bool,
    ) -> IntegrationResult<String> {
        let mut last_error = "no BYOK provider configured".to_string();
        for config in &self.byok {
            let config = self.materialise(with_model(config, model), false);
            let provider = config.provider_id();
            match config.chat(&self.http, messages, json_mode).await {
                Ok(text) => return Ok(text),
                Err(error) => {
                    tracing::warn!("[BYOK] {provider} failed: {error}");
                    last_error = format!("{provider}: {error}");
                }
            }
        }
        Err(IntegrationError::AllAttemptsFailed(last_error))
    }

    async fn byok_json(&self, prompt: &str, model: Option<&str>) -> IntegrationResult<Value> {
        let text = self
            .byok_text_call(&[ChatMessage::user(prompt)], model, true)
            .await?;
        parse_json_content(&text).map_err(IntegrationError::JsonContent)
    }

    async fn byok_text(&self, prompt: &str, model: Option<&str>) -> IntegrationResult<String> {
        self.byok_text_call(&[ChatMessage::user(prompt)], model, false)
            .await
    }

    async fn byok_chat_messages(
        &self,
        messages: &Value,
        model: Option<&str>,
    ) -> IntegrationResult<String> {
        let Some(items) = messages.as_array() else {
            return Err(IntegrationError::Validation(
                "messages must be a JSON array".to_string(),
            ));
        };
        let mut converted = Vec::with_capacity(items.len());
        for item in items {
            let role = item
                .get("role")
                .and_then(Value::as_str)
                .unwrap_or("user")
                .to_string();
            let Some(content) = item.get("content").and_then(Value::as_str) else {
                return Err(IntegrationError::Validation(
                    "the BYOK chain only accepts text messages; use vision() for images"
                        .to_string(),
                ));
            };
            converted.push(ChatMessage {
                role,
                content: content.to_string(),
            });
        }
        self.byok_text_call(&converted, model, false).await
    }

    async fn post(&self, key: &str, payload: &Value) -> IntegrationResult<reqwest::Response> {
        let response = self
            .http
            .post(&self.base_url)
            .header("Authorization", format!("Bearer {key}"))
            .header("Content-Type", "application/json")
            .header("HTTP-Referer", &self.site_url)
            .header("X-Title", &self.site_name)
            .timeout(self.timeout)
            .json(payload)
            .send()
            .await?;
        Ok(response)
    }

    async fn backoff(&self, attempt: usize) {
        let delay = self
            .retry_base_delay
            .saturating_mul(1u32 << attempt.min(16) as u32);
        tokio::time::sleep(delay).await;
    }

    fn current_key(&self) -> String {
        let index = self.key_index.load(Ordering::Relaxed) % self.keys.len();
        self.keys[index].clone()
    }

    fn rotate_key(&self) {
        let index = (self.key_index.load(Ordering::Relaxed) + 1) % self.keys.len();
        self.key_index.store(index, Ordering::Relaxed);
        tracing::info!(
            "[OpenRouter] Rotated to key index {index} / {}",
            self.keys.len()
        );
    }
}

fn with_model(config: &ByokConfig, model: Option<&str>) -> ByokConfig {
    let mut config = config.clone();
    if let Some(model) = model {
        if !model.trim().is_empty() {
            config.model = model.trim().to_string();
        }
    }
    config
}

/// Render a key for logs without exposing it: an 8-character prefix and
/// 4-character suffix, or a placeholder for short keys.
pub fn mask_key(key: &str) -> String {
    if key.chars().count() <= 12 {
        return "***".to_string();
    }
    let prefix: String = key.chars().take(8).collect();
    let suffix: String = key
        .chars()
        .rev()
        .take(4)
        .collect::<String>()
        .chars()
        .rev()
        .collect();
    format!("{prefix}...{suffix}")
}

/// Strip markdown fences from model output and parse it as JSON.
pub fn parse_json_content(content: &str) -> Result<Value, serde_json::Error> {
    let stripped = content.trim();
    let candidate = if let Some(rest) = stripped.split_once("```json") {
        rest.1.split("```").next().unwrap_or_default().trim()
    } else if let Some(rest) = stripped.split_once("```") {
        rest.1.split("```").next().unwrap_or_default().trim()
    } else {
        stripped
    };
    serde_json::from_str(candidate)
}

/// Orchestrated integration surface: OpenRouter plus the behavioural persona.
#[derive(Debug, Clone)]
pub struct OpenRouterIntegration {
    client: OpenRouterClient,
}

impl OpenRouterIntegration {
    /// Create the integration for `api_keys`.
    pub fn new(api_keys: Vec<String>) -> Self {
        OpenRouterIntegration {
            client: OpenRouterClient::new(api_keys),
        }
    }

    /// Underlying client.
    pub fn client(&self) -> &OpenRouterClient {
        &self.client
    }

    /// Generate a stealth persona, falling back to the Python default document
    /// when generation fails.
    pub fn generate_stealth_persona_sync(&self) -> Value {
        match serde_json::to_value(uc_personas::StealthPersonaGenerator::generate()) {
            Ok(persona) => persona,
            Err(error) => {
                tracing::error!(
                    "[OpenRouterIntegration] Fallback to default persona due to: {error}"
                );
                json!({
                    "type": "systematic_researcher",
                    "wpm": 60,
                    "hesitation": 0.05,
                    "curve_offset": 50,
                    "scroll_aggressiveness": 0.3,
                })
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    struct MockServer {
        port: u16,
        authorizations: Arc<Mutex<Vec<String>>>,
        requests: Arc<Mutex<Vec<String>>>,
    }

    impl MockServer {
        fn base_url(&self) -> String {
            format!("http://127.0.0.1:{}/api/v1/chat/completions", self.port)
        }

        fn authorizations(&self) -> Vec<String> {
            self.authorizations.lock().expect("lock").clone()
        }

        fn requests(&self) -> Vec<String> {
            self.requests.lock().expect("lock").clone()
        }
    }

    async fn mock_server(responses: Vec<(u16, String)>) -> MockServer {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let authorizations = Arc::new(Mutex::new(Vec::new()));
        let recorded = Arc::clone(&authorizations);
        let requests = Arc::new(Mutex::new(Vec::new()));
        let captured = Arc::clone(&requests);

        tokio::spawn(async move {
            for (status, body) in responses {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let mut buffer = Vec::new();
                let mut chunk = [0u8; 1024];
                loop {
                    let read = socket.read(&mut chunk).await.unwrap_or(0);
                    if read == 0 {
                        break;
                    }
                    buffer.extend_from_slice(&chunk[..read]);
                    if buffer.windows(4).any(|window| window == b"\r\n\r\n") {
                        break;
                    }
                }
                let request = String::from_utf8_lossy(&buffer).to_ascii_lowercase();
                let authorization = request
                    .lines()
                    .find(|line| line.starts_with("authorization:"))
                    .map(|line| line.trim().to_string())
                    .unwrap_or_default();
                recorded.lock().expect("lock").push(authorization);
                captured
                    .lock()
                    .expect("lock")
                    .push(String::from_utf8_lossy(&buffer).to_string());

                let response = format!(
                    "HTTP/1.1 {status} Status\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = socket.write_all(response.as_bytes()).await;
                let _ = socket.shutdown().await;
            }
        });

        MockServer {
            port,
            authorizations,
            requests,
        }
    }

    async fn raw_mock_server(responses: Vec<String>) -> MockServer {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let authorizations = Arc::new(Mutex::new(Vec::new()));
        let recorded = Arc::clone(&authorizations);
        let requests = Arc::new(Mutex::new(Vec::new()));
        let captured = Arc::clone(&requests);

        tokio::spawn(async move {
            for response in responses {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let mut buffer = Vec::new();
                let mut chunk = [0u8; 1024];
                loop {
                    let read = socket.read(&mut chunk).await.unwrap_or(0);
                    if read == 0 {
                        break;
                    }
                    buffer.extend_from_slice(&chunk[..read]);
                    if buffer.windows(4).any(|window| window == b"\r\n\r\n") {
                        break;
                    }
                }
                let request = String::from_utf8_lossy(&buffer).to_ascii_lowercase();
                let authorization = request
                    .lines()
                    .find(|line| line.starts_with("authorization:"))
                    .map(|line| line.trim().to_string())
                    .unwrap_or_default();
                recorded.lock().expect("lock").push(authorization);
                captured
                    .lock()
                    .expect("lock")
                    .push(String::from_utf8_lossy(&buffer).to_string());
                let _ = socket.write_all(response.as_bytes()).await;
                let _ = socket.shutdown().await;
            }
        });

        MockServer {
            port,
            authorizations,
            requests,
        }
    }

    fn chat_completion(content: &str) -> String {
        json!({
            "choices": [{"message": {"role": "assistant", "content": content}}]
        })
        .to_string()
    }

    fn fast_client(keys: Vec<String>, server: &MockServer) -> OpenRouterClient {
        OpenRouterClient::new(keys)
            .with_base_url(server.base_url())
            .with_retry_base_delay(Duration::from_millis(1))
    }

    #[test]
    fn strips_json_and_plain_fences() {
        assert_eq!(
            parse_json_content("```json\n{\"a\": 1}\n```").expect("json"),
            json!({"a": 1})
        );
        assert_eq!(
            parse_json_content("```\n{\"b\": 2}\n```").expect("json"),
            json!({"b": 2})
        );
        assert_eq!(
            parse_json_content(" {\"c\": 3} ").expect("json"),
            json!({"c": 3})
        );
        assert!(parse_json_content("not json").is_err());
        assert!(parse_json_content("").is_err());
    }

    #[test]
    fn masks_keys_without_revealing_them() {
        assert_eq!(mask_key("short"), "***");
        assert_eq!(mask_key("sk-or-v1-abcdef123456"), "sk-or-v1...3456");
    }

    fn byok_config(provider_id: &str, base_url: &str, api_key: &str) -> uc_core::ai::ByokConfig {
        let provider = uc_core::ai::provider_by_id(provider_id).expect("provider");
        uc_core::ai::ByokConfig {
            provider,
            api_key: api_key.to_string(),
            base_url: base_url.to_string(),
            model: provider.default_model.to_string(),
            api_version: None,
            account_id: None,
            region: None,
        }
    }

    #[test]
    fn byok_only_client_reports_credentials_without_openrouter_keys() {
        let client = OpenRouterClient::new(vec![]);
        assert!(!client.has_credentials());
        let client = client.with_byok(vec![byok_config("openai", "http://127.0.0.1:1", "sk-test")]);
        assert!(client.has_credentials());
        assert_eq!(client.byok().len(), 1);
        assert_eq!(client.byok()[0].provider_id(), "openai");
    }

    #[test]
    fn byok_chain_answers_text_and_json_without_openrouter_keys() {
        let runtime = tokio::runtime::Runtime::new().expect("runtime");
        let server = runtime.block_on(mock_server(vec![
            (200, chat_completion("read the image")),
            (200, chat_completion("{\"confidence\": 0.75}")),
        ]));
        let client = OpenRouterClient::new(vec![]).with_byok(vec![byok_config(
            "openai",
            &server.base_url(),
            "sk-byok-000000",
        )]);

        let text = runtime
            .block_on(client.chat_text("hello", None, 0.1, Some(1)))
            .expect("text reply");
        assert_eq!(text, "read the image");
        let value = runtime
            .block_on(client.chat_json("hello", None, 0.1, Some(1)))
            .expect("json reply");
        assert_eq!(value["confidence"], 0.75);

        let authorizations = server.authorizations();
        assert_eq!(authorizations.len(), 2);
        assert!(authorizations
            .iter()
            .all(|header| header.contains("sk-byok-000000")));
    }

    #[test]
    fn a_catalogued_auto_model_is_sent_without_a_listing_call() {
        let runtime = tokio::runtime::Runtime::new().expect("runtime");
        let server = runtime.block_on(mock_server(vec![(200, chat_completion("ok"))]));
        let mut catalog = uc_core::ai_catalog::ModelCatalog::default();
        catalog.set(uc_core::ai_catalog::ProviderModels {
            provider: "openai".to_string(),
            fetched_at: uc_core::ai_catalog::unix_now(),
            source: "https://api.openai.com/v1/models".to_string(),
            models: vec![uc_core::ai_catalog::ModelEntry::new("gpt-6.3-astra", None)],
            error: None,
        });
        let mut config = byok_config("openai", &server.base_url(), "sk-byok-000000");
        config.model = "auto".to_string();
        let client = OpenRouterClient::new(vec![])
            .with_byok(vec![config])
            .with_model_catalog(catalog);

        let text = runtime
            .block_on(client.chat_text("hello", None, 0.1, Some(1)))
            .expect("text reply");
        assert_eq!(text, "ok");

        let requests = server.requests();
        assert_eq!(
            requests.len(),
            1,
            "the catalogue answers `auto`, so no /models call is made"
        );
        assert!(
            requests[0].contains("gpt-6.3-astra"),
            "the resolved model is what the provider receives: {}",
            requests[0]
        );
        assert!(!requests[0].contains("\"auto\""));
    }

    #[test]
    fn openrouter_keys_win_over_the_byok_chain() {
        let runtime = tokio::runtime::Runtime::new().expect("runtime");
        let server = runtime.block_on(mock_server(vec![(200, chat_completion("from openrouter"))]));
        let client = fast_client(vec!["key-aaaaaaaaaaaa".to_string()], &server).with_byok(vec![
            byok_config("openai", "http://127.0.0.1:1", "sk-unused"),
        ]);

        let text = runtime
            .block_on(client.chat_text("hello", None, 0.1, Some(1)))
            .expect("text reply");
        assert_eq!(text, "from openrouter");
        assert!(server.authorizations()[0].contains("key-aaaaaaaaaaaa"));
    }

    #[test]
    fn byok_vision_uses_the_native_anthropic_adapter() {
        let runtime = tokio::runtime::Runtime::new().expect("runtime");
        let server = runtime.block_on(mock_server(vec![(
            200,
            json!({"content": [{"type": "text", "text": "AB12"}]}).to_string(),
        )]));
        let base = format!("http://127.0.0.1:{}/v1/messages", server.port);
        let client = OpenRouterClient::new(vec![]).with_byok(vec![byok_config(
            "anthropic",
            &base,
            "sk-ant-000000",
        )]);

        let text = runtime
            .block_on(client.vision("read it", "aGVsbG8=", None, 0.0, 64))
            .expect("vision reply");
        assert_eq!(text, "AB12");
    }

    #[test]
    fn vision_without_credentials_reports_no_keys() {
        let runtime = tokio::runtime::Runtime::new().expect("runtime");
        let client = OpenRouterClient::new(vec![]);
        let error = runtime
            .block_on(client.vision("read it", "aGVsbG8=", None, 0.0, 64))
            .expect_err("no credentials");
        assert!(matches!(error, IntegrationError::NoKeys));
    }

    #[test]
    fn fallback_to_byok_keeps_the_callers_model() {
        let runtime = tokio::runtime::Runtime::new().expect("runtime");
        let openrouter = runtime.block_on(mock_server(vec![(500, "{}".to_string())]));
        let byok = runtime.block_on(mock_server(vec![(200, chat_completion("ok"))]));
        let client = OpenRouterClient::new(vec!["key-aaaaaaaaaaaa".to_string()])
            .with_base_url(openrouter.base_url())
            .with_retry_base_delay(Duration::from_millis(1))
            .with_byok(vec![byok_config("openai", &byok.base_url(), "sk-byok")]);

        let text = runtime
            .block_on(client.chat_text("hello", Some("vendor-model"), 0.1, Some(1)))
            .expect("fallback reply");
        assert_eq!(text, "ok");
        let requests = byok.requests();
        assert_eq!(requests.len(), 1);
        assert!(requests[0].contains("vendor-model"));
        assert!(!requests[0].contains(DEFAULT_MODEL));
    }

    #[test]
    fn rejects_clients_without_keys() {
        let runtime = tokio::runtime::Runtime::new().expect("runtime");
        let client = OpenRouterClient::new(vec!["  ".to_string()]);
        let error = runtime
            .block_on(client.chat_json("hi", None, 0.1, Some(1)))
            .expect_err("no keys");
        assert!(matches!(error, IntegrationError::NoKeys));
        assert_eq!(error.to_string(), "[OpenRouter] No API keys configured.");
    }

    #[test]
    fn rotates_keys_on_rate_limit_and_parses_fenced_reply() {
        let runtime = tokio::runtime::Runtime::new().expect("runtime");
        let server = runtime.block_on(mock_server(vec![
            (429, "{\"error\":\"rate limited\"}".to_string()),
            (200, chat_completion("```json\n{\"confidence\": 0.9}\n```")),
        ]));
        let client = fast_client(
            vec!["key-one-000000".to_string(), "key-two-111111".to_string()],
            &server,
        );

        let value = runtime
            .block_on(client.chat_json("discover", None, 0.1, Some(2)))
            .expect("json reply");
        assert_eq!(value["confidence"], 0.9);
        assert_eq!(client.key_index(), 1);

        let authorizations = server.authorizations();
        assert_eq!(authorizations.len(), 2);
        assert!(authorizations[0].contains("key-one-000000"));
        assert!(authorizations[1].contains("key-two-111111"));
    }

    #[test]
    fn malformed_model_json_is_not_retried() {
        let runtime = tokio::runtime::Runtime::new().expect("runtime");
        let server = runtime.block_on(mock_server(vec![(
            200,
            chat_completion("definitely not json"),
        )]));
        let client = fast_client(vec!["key-aaaaaaaaaaaa".to_string()], &server);

        let error = runtime
            .block_on(client.chat_json("x", None, 0.1, Some(3)))
            .expect_err("bad json");
        assert!(matches!(error, IntegrationError::JsonContent(_)));
        assert_eq!(server.authorizations().len(), 1);
    }

    #[test]
    fn truncated_response_bodies_are_retried() {
        let runtime = tokio::runtime::Runtime::new().expect("runtime");
        let complete = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            chat_completion("{\"ok\": true}").len(),
            chat_completion("{\"ok\": true}")
        );
        let truncated = "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 500\r\nConnection: close\r\n\r\n{\"ok\":".to_string();
        let server = runtime.block_on(raw_mock_server(vec![truncated, complete]));
        let client = fast_client(vec!["key-dddddddddddd".to_string()], &server);

        let value = runtime
            .block_on(client.chat_json("x", None, 0.1, Some(2)))
            .expect("retried body");
        assert_eq!(value["ok"], true);
        assert_eq!(server.authorizations().len(), 2);
    }

    #[test]
    fn chat_text_returns_raw_content_and_retries_missing_choices() {
        let runtime = tokio::runtime::Runtime::new().expect("runtime");
        let server = runtime.block_on(mock_server(vec![
            (200, "{\"choices\": []}".to_string()),
            (200, chat_completion("plain answer")),
        ]));
        let client = fast_client(vec!["key-bbbbbbbbbbbb".to_string()], &server);

        let text = runtime
            .block_on(client.chat_text("question", None, 0.3, Some(2)))
            .expect("text");
        assert_eq!(text, "plain answer");
        assert_eq!(server.authorizations().len(), 2);
    }

    #[test]
    fn exhausts_retries_and_reports_the_last_error() {
        let runtime = tokio::runtime::Runtime::new().expect("runtime");
        let server = runtime.block_on(mock_server(vec![
            (500, "{}".to_string()),
            (500, "{}".to_string()),
        ]));
        let client = fast_client(vec!["key-cccccccccccc".to_string()], &server);

        let error = runtime
            .block_on(client.chat_json("x", None, 0.1, Some(2)))
            .expect_err("exhausted");
        assert!(matches!(error, IntegrationError::AllAttemptsFailed(_)));
        assert!(error.to_string().contains("HTTP 500"));
        assert_eq!(server.authorizations().len(), 2);
    }

    #[test]
    fn integration_generates_a_persona_with_expected_fields() {
        let integration = OpenRouterIntegration::new(Vec::new());
        let persona = integration.generate_stealth_persona_sync();
        assert!(persona["type"].is_string());
        assert!(persona["wpm"].is_i64());
        assert!(persona["curve_offset"].is_i64());
        assert!(integration.client().keys().is_empty());
    }
}
