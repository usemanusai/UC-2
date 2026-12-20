//! Central application configuration registry.
//!
//! Port of `engine/core/app_config.py`. The Python module caches a single
//! [`AppConfig`] behind a re-entrant lock and reloads it from the settings
//! manager on demand. Here the same lifecycle is expressed with a
//! [`std::sync::RwLock`] over an [`Arc`], so subsystems take cheap snapshot
//! handles instead of copying the settings on every access.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, OnceLock, RwLock};

use serde::{Deserialize, Serialize};

use crate::error::UcError;

/// Default user agent baked into the Python registry.
pub const DEFAULT_USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) \
AppleWebKit/537.36 (KHTML, like Gecko) Chrome/124.0.0.0 Safari/537.36";

/// Captcha providers the dispatcher knows how to reach.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CaptchaService {
    Capsolver,
    Anticaptcha,
    Twocaptcha,
    /// No external service: rely on rektCaptcha / CDP interaction only.
    Local,
}

impl CaptchaService {
    /// Parse the GUI string, defaulting to Capsolver exactly like Python.
    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_lowercase().as_str() {
            "anticaptcha" | "anti-captcha" => CaptchaService::Anticaptcha,
            "twocaptcha" | "2captcha" => CaptchaService::Twocaptcha,
            "local" | "none" | "" => CaptchaService::Local,
            _ => CaptchaService::Capsolver,
        }
    }
}

/// Proxy routing strategies exposed by the GUI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ProxyMode {
    /// Send requests directly.
    NoProxy,
    /// Pick a proxy at random per session.
    Random,
    /// Cycle through the list in order.
    Rotating,
    /// Always use the single entry at index zero.
    Single,
}

impl ProxyMode {
    /// Parse the GUI string (`"No Proxy"`, `"Rotating Proxies"`, …).
    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_lowercase().as_str() {
            "no proxy" | "none" | "" => ProxyMode::NoProxy,
            "random proxies" | "random" => ProxyMode::Random,
            "single proxy" | "single" => ProxyMode::Single,
            _ => ProxyMode::Rotating,
        }
    }
}

/// Runtime configuration snapshot.
///
/// Every field has the same safe default the Python dataclass declares, so the
/// application starts even when no settings file exists yet.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    // --- AI / LLM ---
    pub openrouter_keys: Vec<String>,
    pub preferred_model: String,
    pub claude_proxy_enabled: bool,
    pub claude_proxy_url: String,
    pub claude_proxy_model: String,

    // --- Browser ---
    pub headless: bool,
    pub thread_count: usize,
    pub debug_port_base: u16,
    pub chrome_binary: Option<String>,
    pub chromedriver_path: Option<String>,
    pub user_agent: String,
    pub extensions_dir: String,

    // --- Captcha ---
    pub captcha_service: CaptchaService,
    pub captcha_api_key: String,
    pub use_rekt_captcha: bool,

    // --- Proxy ---
    pub proxy_mode: ProxyMode,
    pub proxy_list: Vec<String>,
    pub proxy_source_url: String,
    pub proxy_update_interval: u64,

    // --- Session ---
    pub temp_sessions_dir: String,
    pub session_max_age: u64,
    pub session_cleanup_interval: u64,

    // --- Telegram ---
    pub telegram_bot_token: String,
    pub telegram_chat_id: String,

    // --- Output ---
    pub output_dir: String,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            openrouter_keys: Vec::new(),
            preferred_model: "google/gemini-2.0-flash-lite:free".to_string(),
            claude_proxy_enabled: false,
            claude_proxy_url: "http://localhost:8080".to_string(),
            claude_proxy_model: "gemini-2.0-flash".to_string(),

            headless: false,
            thread_count: 1,
            debug_port_base: 9222,
            chrome_binary: None,
            chromedriver_path: None,
            user_agent: DEFAULT_USER_AGENT.to_string(),
            extensions_dir: "_ext_unpacked".to_string(),

            captcha_service: CaptchaService::Capsolver,
            captcha_api_key: String::new(),
            use_rekt_captcha: true,

            proxy_mode: ProxyMode::NoProxy,
            proxy_list: Vec::new(),
            proxy_source_url: String::new(),
            proxy_update_interval: 300,

            temp_sessions_dir: "temp_sessions".to_string(),
            session_max_age: 3600,
            session_cleanup_interval: 300,

            telegram_bot_token: String::new(),
            telegram_chat_id: String::new(),

            output_dir: "results".to_string(),
        }
    }
}

impl AppConfig {
    /// Apply a settings map on top of the defaults.
    ///
    /// Mirrors `_load_from_settings`: unknown keys are ignored, blank values
    /// fall back to the default, and numeric fields are parsed defensively.
    pub fn apply_settings(&mut self, settings: &HashMap<String, String>) {
        let get = |key: &str| {
            settings
                .get(key)
                .map(|v| v.trim())
                .filter(|v| !v.is_empty())
        };

        if let Some(raw) = get("openrouter_api_keys") {
            self.openrouter_keys = parse_list(raw);
        }
        if let Some(v) = get("preferred_model") {
            self.preferred_model = v.to_string();
        }
        self.claude_proxy_enabled =
            parse_bool(get("claude_proxy_enabled")).unwrap_or(self.claude_proxy_enabled);
        if let Some(v) = get("claude_proxy_url") {
            self.claude_proxy_url = v.to_string();
        }
        if let Some(v) = get("claude_proxy_model") {
            self.claude_proxy_model = v.to_string();
        }

        self.headless = parse_bool(get("headless")).unwrap_or(self.headless);
        if let Some(v) = parse_usize(get("thread_count")) {
            self.thread_count = v.max(1);
        }
        if let Some(v) = get("chrome_binary") {
            self.chrome_binary = Some(v.to_string());
        }
        if let Some(v) = get("chromedriver_path") {
            self.chromedriver_path = Some(v.to_string());
        }
        if let Some(v) = get("user_agent") {
            self.user_agent = v.to_string();
        }
        if let Some(v) = get("extensions_dir") {
            self.extensions_dir = v.to_string();
        }

        if let Some(v) = get("captcha_service") {
            self.captcha_service = CaptchaService::parse(v);
        }
        if let Some(v) = settings.get("captcha_api_key") {
            self.captcha_api_key = v.trim().to_string();
        }
        self.use_rekt_captcha =
            parse_bool(get("use_rekt_captcha")).unwrap_or(self.use_rekt_captcha);

        if let Some(v) = get("proxy_mode") {
            self.proxy_mode = ProxyMode::parse(v);
        }
        if let Some(v) = get("proxy_list") {
            self.proxy_list = parse_list(v);
        }
        if let Some(v) = get("proxy_source_url") {
            self.proxy_source_url = v.to_string();
        }
        if let Some(v) = parse_u64(get("proxy_update_interval")) {
            self.proxy_update_interval = v;
        }

        if let Some(v) = get("temp_sessions_dir") {
            self.temp_sessions_dir = v.to_string();
        }
        if let Some(v) = parse_u64(get("session_max_age")) {
            self.session_max_age = v;
        }
        if let Some(v) = parse_u64(get("session_cleanup_interval")) {
            self.session_cleanup_interval = v;
        }

        if let Some(v) = settings.get("telegram_bot_token") {
            self.telegram_bot_token = v.trim().to_string();
        }
        if let Some(v) = settings.get("telegram_chat_id") {
            self.telegram_chat_id = v.trim().to_string();
        }

        if let Some(v) = get("output_dir") {
            self.output_dir = v.to_string();
        }
    }

    /// Load a settings file from disk.
    ///
    /// Two formats are accepted, matching what the Python GUI writes:
    ///
    /// * JSON objects (`{"key": value}`) written by `save_settings`.
    /// * `key=value` line files (the `engine/registry/configs` template).
    ///
    /// Returns [`UcError::Config`] with the parser message when neither shape
    /// matches; the caller decides whether to fall back to defaults.
    pub fn from_file(path: impl AsRef<Path>) -> Result<Self, UcError> {
        let text = std::fs::read_to_string(path.as_ref())
            .map_err(|e| UcError::io(path.as_ref().display(), e))?;
        let settings = parse_settings_document(&text)?;
        let mut cfg = AppConfig::default();
        cfg.apply_settings(&settings);
        Ok(cfg)
    }
}

/// Split a GUI value into a clean list.
///
/// The Python `_to_list` accepts a real list, newline-delimited text, or a
/// comma-delimited string, in that priority order.
pub fn parse_list(raw: &str) -> Vec<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    let separator = if raw.contains('\n') { '\n' } else { ',' };
    raw.split(separator)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

fn parse_bool(raw: Option<&str>) -> Option<bool> {
    let v = raw?;
    match v.trim().to_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Some(true),
        "0" | "false" | "no" | "off" => Some(false),
        _ => None,
    }
}

fn parse_usize(raw: Option<&str>) -> Option<usize> {
    let v = raw?.trim().replace('_', "");
    v.parse::<usize>().ok()
}

fn parse_u64(raw: Option<&str>) -> Option<u64> {
    let v = raw?.trim().replace('_', "");
    v.parse::<u64>().ok()
}

/// Parse either a JSON settings object or a `key=value` document.
pub fn parse_settings_document(text: &str) -> Result<HashMap<String, String>, UcError> {
    let trimmed = text.trim_start();
    if trimmed.starts_with('{') {
        let value: serde_json::Value = serde_json::from_str(text)
            .map_err(|e| UcError::Config(format!("invalid JSON settings: {e}")))?;
        let object = value
            .as_object()
            .ok_or_else(|| UcError::Config("settings JSON must be an object".to_string()))?;
        let mut out = HashMap::with_capacity(object.len());
        for (key, val) in object {
            let rendered = match val {
                serde_json::Value::String(s) => s.clone(),
                serde_json::Value::Array(items) => items
                    .iter()
                    .map(|item| match item {
                        serde_json::Value::String(s) => s.clone(),
                        other => other.to_string(),
                    })
                    .collect::<Vec<_>>()
                    .join("\n"),
                serde_json::Value::Null => String::new(),
                other => other.to_string(),
            };
            out.insert(key.to_string(), rendered);
        }
        return Ok(out);
    }

    let mut out = HashMap::new();
    for (line_no, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        let (key, value) = match line.split_once('=') {
            Some((k, v)) => (k.trim(), v.trim()),
            None => {
                return Err(UcError::Config(format!(
                    "line {} is not a key=value pair: {line}",
                    line_no + 1
                )))
            }
        };
        if key.is_empty() {
            return Err(UcError::Config(format!(
                "line {} has an empty key",
                line_no + 1
            )));
        }
        out.insert(key.to_string(), value.to_string());
    }
    Ok(out)
}

// ── Process-wide singleton ────────────────────────────────────────────────

static REGISTRY: OnceLock<RwLock<Arc<AppConfig>>> = OnceLock::new();

fn registry() -> &'static RwLock<Arc<AppConfig>> {
    REGISTRY.get_or_init(|| RwLock::new(Arc::new(AppConfig::default())))
}

/// Return the active configuration snapshot.
pub fn get_config() -> Arc<AppConfig> {
    registry().read().expect("config registry poisoned").clone()
}

/// Replace the active configuration (tests and live GUI reloads).
pub fn set_config(cfg: AppConfig) {
    *registry().write().expect("config registry poisoned") = Arc::new(cfg);
}

/// Force a reload from a settings file and return the new snapshot.
pub fn reload_config(path: impl AsRef<Path>) -> Result<Arc<AppConfig>, UcError> {
    let cfg = AppConfig::from_file(path)?;
    let handle = Arc::new(cfg);
    *registry().write().expect("config registry poisoned") = handle.clone();
    Ok(handle)
}
