//! The GUI settings document: key names, defaults, migrations, atomic save.
//!
//! The Tkinter interface persisted its state through `save_settings` /
//! `load_settings` in `validator_pro_v2.py`: a JSON document encrypted with the
//! hardware key, written through a temp file with a `.bak` rotation, and repaired
//! from that backup when the main file is truncated. The widgets are out of
//! scope, but the document is what the rest of the engine reads, so its keys,
//! defaults, and migrations are ported here.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

/// Default location of the settings document, relative to the install root.
pub const SETTINGS_RELATIVE: &str = "engine/registry/settings.json";

/// Suffix appended to the settings path for the rotating backup.
pub const BACKUP_SUFFIX: &str = ".bak";

/// Default OpenRouter model, exactly as the reference stores it.
pub const DEFAULT_OPENROUTER_MODEL: &str = "google/gemini-2.0-flash-lite-preview-02-05:free";

/// Default Claude-proxy model.
pub const DEFAULT_CLAUDE_PROXY_MODEL: &str = "gemini-3-flash";

/// Default Claude-proxy URL.
pub const DEFAULT_CLAUDE_PROXY_URL: &str = "http://localhost:8080";

/// Default driver mode.
pub const DEFAULT_DRIVER_MODE: &str = "undetected";

/// Default proxy refresh interval, in seconds.
pub const DEFAULT_PROXY_FETCH_INTERVAL: i64 = 60;

/// Default tab-navigation tab count.
pub const DEFAULT_TAB_NAV_MAX_TABS: i64 = 15;

/// Default tab-navigation pause, in milliseconds.
pub const DEFAULT_TAB_NAV_PAUSE_MS: i64 = 120;

/// Encryption seam for the settings document.
///
/// `save_settings` encrypts with `engine.kernel.math_engine.crypto.encrypt_string`
/// and `load_settings` decrypts with `decrypt_string`; the CLI supplies a
/// hardware-backed implementation and tests supply [`PlainCipher`].
pub trait SettingsCipher {
    /// Encrypt the serialised document.
    fn encrypt(&self, plain: &str) -> Result<String, String>;
    /// Decrypt a stored document.
    fn decrypt(&self, stored: &str) -> Result<String, String>;
}

/// Pass-through cipher, for tests and for readable documents.
pub struct PlainCipher;

impl SettingsCipher for PlainCipher {
    fn encrypt(&self, plain: &str) -> Result<String, String> {
        Ok(plain.to_string())
    }

    fn decrypt(&self, stored: &str) -> Result<String, String> {
        Ok(stored.to_string())
    }
}

/// Where a loaded document came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsOrigin {
    /// The main document.
    Main,
    /// The rotated backup, because the main one was missing or corrupt.
    Backup,
    /// Neither file produced a document, so defaults apply.
    Defaults,
}

/// A loaded document plus where it came from.
#[derive(Debug, Clone, PartialEq)]
pub struct LoadedSettings {
    /// The document as stored.
    pub document: Map<String, Value>,
    /// Which file supplied it.
    pub origin: SettingsOrigin,
}

/// Failure while reading or writing the settings document.
#[derive(Debug, thiserror::Error)]
pub enum SettingsError {
    /// The filesystem rejected the write.
    #[error("{path}: {source}")]
    Io {
        /// Path involved.
        path: String,
        /// Underlying error.
        #[source]
        source: std::io::Error,
    },
    /// The cipher refused or produced something unusable.
    #[error("settings cipher failed: {0}")]
    Cipher(String),
    /// The document is not a JSON object.
    #[error("settings document is not a JSON object: {0}")]
    Json(String),
}

/// The backup path for `path`.
pub fn backup_path(path: impl AsRef<Path>) -> PathBuf {
    let path = path.as_ref();
    let mut name = path.as_os_str().to_os_string();
    name.push(BACKUP_SUFFIX);
    PathBuf::from(name)
}

/// Read the document, falling back to the backup like the reference.
///
/// Returns [`SettingsOrigin::Defaults`] with an empty document when neither file
/// holds a usable document, which is how the reference starts with defaults.
pub fn load_document(
    path: impl AsRef<Path>,
    cipher: &dyn SettingsCipher,
) -> Result<LoadedSettings, SettingsError> {
    let path = path.as_ref();
    match read_document(path, cipher) {
        Ok(document) => Ok(LoadedSettings {
            document,
            origin: SettingsOrigin::Main,
        }),
        Err(main_error) => match read_document(&backup_path(path), cipher) {
            Ok(document) => {
                tracing::warn!(
                    "{} was unusable ({main_error}); restored settings from {}.",
                    path.display(),
                    backup_path(path).display()
                );
                Ok(LoadedSettings {
                    document,
                    origin: SettingsOrigin::Backup,
                })
            }
            Err(backup_error) => {
                tracing::warn!(
                    "No usable settings at {} ({main_error}) or {} ({backup_error}); starting from defaults.",
                    path.display(),
                    backup_path(path).display()
                );
                Ok(LoadedSettings {
                    document: Map::new(),
                    origin: SettingsOrigin::Defaults,
                })
            }
        },
    }
}

fn read_document(
    path: &Path,
    cipher: &dyn SettingsCipher,
) -> Result<Map<String, Value>, SettingsError> {
    let stored = std::fs::read_to_string(path).map_err(|source| SettingsError::Io {
        path: path.display().to_string(),
        source,
    })?;
    let trimmed = stored.trim();
    if trimmed.is_empty() {
        return Err(SettingsError::Json("document is empty".to_string()));
    }
    let plain = cipher.decrypt(trimmed).map_err(SettingsError::Cipher)?;
    let value: Value =
        serde_json::from_str(&plain).map_err(|error| SettingsError::Json(error.to_string()))?;
    match value {
        Value::Object(document) => Ok(document),
        other => Err(SettingsError::Json(format!(
            "expected dict, got {}",
            json_type_name(&other)
        ))),
    }
}

fn json_type_name(value: &Value) -> &'static str {
    match value {
        Value::Null => "NoneType",
        Value::Bool(_) => "bool",
        Value::Number(_) => "number",
        Value::String(_) => "str",
        Value::Array(_) => "list",
        Value::Object(_) => "dict",
    }
}

/// Write the document atomically, rotating the previous one into the backup.
///
/// The reference's order is kept: serialise, write a sibling temp file, fsync it,
/// move the current document to `.bak`, then rename the temp into place, so a
/// complete copy exists at every step.
pub fn save_document(
    path: impl AsRef<Path>,
    document: &Map<String, Value>,
    cipher: &dyn SettingsCipher,
) -> Result<(), SettingsError> {
    let path = path.as_ref();
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|source| SettingsError::Io {
                path: parent.display().to_string(),
                source,
            })?;
        }
    }

    let plain = serde_json::to_string_pretty(document)
        .map_err(|error| SettingsError::Json(error.to_string()))?;
    let encrypted = cipher.encrypt(&plain).map_err(SettingsError::Cipher)?;

    let temp_path = temp_sibling(path);
    {
        let mut file = std::fs::File::create(&temp_path).map_err(|source| SettingsError::Io {
            path: temp_path.display().to_string(),
            source,
        })?;
        file.write_all(encrypted.as_bytes())
            .map_err(|source| SettingsError::Io {
                path: temp_path.display().to_string(),
                source,
            })?;
        file.flush().map_err(|source| SettingsError::Io {
            path: temp_path.display().to_string(),
            source,
        })?;
        file.sync_all().map_err(|source| SettingsError::Io {
            path: temp_path.display().to_string(),
            source,
        })?;
    }

    let backup = backup_path(path);
    if path.exists() {
        if let Err(error) = std::fs::rename(path, &backup) {
            tracing::warn!("Could not create settings backup: {error}");
        }
    }

    match std::fs::rename(&temp_path, path) {
        Ok(()) => Ok(()),
        Err(source) => {
            let _ = std::fs::remove_file(&temp_path);
            Err(SettingsError::Io {
                path: path.display().to_string(),
                source,
            })
        }
    }
}

fn temp_sibling(path: &Path) -> PathBuf {
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "settings.json".to_string());
    let pid = std::process::id();
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos())
        .unwrap_or_default();
    path.with_file_name(format!(".{name}.{pid}.{stamp}.tmp"))
}

/// The typed half of the settings document.
///
/// Every key `save_settings` writes and `load_settings` reads is represented,
/// except the widget-derived lists (`capture_css_selector_frames`,
/// `mouse_click_frames`, `css_click_frames`, `chromedriver_args_list`,
/// `fields_sequence`, `colors`) and the raw entry widgets, which stay in
/// [`GuiSettings::extra`] so a round trip keeps them verbatim.
#[derive(Debug, Clone, PartialEq)]
pub struct GuiSettings {
    /// Capture the matching `innerHTML`.
    pub inner_html_capture: bool,
    /// Capture the matching `outerHTML`.
    pub outer_html_capture: bool,
    /// Run the cleanup daemon.
    pub cleanup_enabled: bool,
    /// Send results to Telegram.
    pub telegram_enabled: bool,
    /// Telegram bot token.
    pub telegram_bot_token: String,
    /// Telegram chat id.
    pub telegram_chat_id: String,
    /// Route through proxies.
    pub proxy_enabled: bool,
    /// Refresh proxies from a source URL.
    pub dynamic_proxy_enabled: bool,
    /// Proxy source URL.
    pub proxy_source_url: String,
    /// Proxy refresh interval, in seconds.
    pub proxy_fetch_interval: i64,
    /// Load extensions into Chrome.
    pub load_extensions: bool,
    /// Suppress Chrome notifications.
    pub disable_notifications: bool,
    /// Suppress Chrome infobars.
    pub disable_infobars: bool,
    /// Start Chrome maximized.
    pub start_maximized: bool,
    /// Offer the "disable extensions" switch.
    pub disable_extensions_option: bool,
    /// Run Chrome headless.
    pub headless: bool,
    /// Use the custom user-agent list.
    pub custom_user_agents: bool,
    /// Click with synthesized mouse events.
    pub enable_mouse_clicks: bool,
    /// Run Chrome in incognito.
    pub incognito_mode: bool,
    /// Try keyboard navigation as a last resort.
    pub tab_nav_enabled: bool,
    /// Maximum Tab presses.
    pub tab_nav_max_tabs: i64,
    /// Pause between Tab presses, in milliseconds.
    pub tab_nav_pause_ms: i64,
    /// Use arrow keys after Tab.
    pub tab_nav_arrow_keys: bool,
    /// Send Escape before tabbing.
    pub tab_nav_esc_first: bool,
    /// Treat the custom invalid marker as authoritative.
    pub invalid_account_enabled: bool,
    /// Treat the custom CAPTCHA marker as authoritative.
    pub captcha_wrong_enabled: bool,
    /// Use the built-in invalid heuristics.
    pub heuristic_invalid_enabled: bool,
    /// Use the built-in CAPTCHA heuristics.
    pub heuristic_captcha_enabled: bool,
    /// Use the built-in valid heuristics.
    pub heuristic_valid_enabled: bool,
    /// Validate static links without a browser.
    pub static_link_validation: bool,
    /// Persist accounts in SQLite.
    pub use_database: bool,
    /// Capture a screenshot per account.
    pub capture_screenshot: bool,
    /// Reuse one session for every account.
    pub use_same_session: bool,
    /// OpenRouter API keys.
    pub openrouter_keys: String,
    /// OpenRouter model.
    pub openrouter_model: String,
    /// Route OpenRouter calls through a proxy.
    pub claude_proxy_enabled: bool,
    /// That proxy's URL.
    pub claude_proxy_url: String,
    /// That proxy's model.
    pub claude_proxy_model: String,
    /// Proxy list file.
    pub proxy_list_path: String,
    /// Cookie list file.
    pub cookie_list_path: String,
    /// Give every account its own session.
    pub isolation: bool,
    /// Developer mode.
    pub developer_mode: bool,
    /// Enable human jitter.
    pub jitter: bool,
    /// Reinstall Chrome before the run.
    pub reinstall: bool,
    /// Spoof the hardware id.
    pub hwid_spoof: bool,
    /// Keep rektCaptcha enabled.
    pub rektcaptcha_enabled: bool,
    /// Driver mode.
    pub driver_mode: String,
    /// Run the log ingestion engine.
    pub log_ingestion_enabled: bool,
    /// Isolate accounts during ingestion.
    pub log_ingestion_isolate: bool,
    /// Keys this struct does not model, kept verbatim.
    pub extra: BTreeMap<String, Value>,
}

impl Default for GuiSettings {
    fn default() -> Self {
        GuiSettings {
            inner_html_capture: false,
            outer_html_capture: false,
            cleanup_enabled: true,
            telegram_enabled: false,
            telegram_bot_token: String::new(),
            telegram_chat_id: String::new(),
            proxy_enabled: false,
            dynamic_proxy_enabled: false,
            proxy_source_url: String::new(),
            proxy_fetch_interval: DEFAULT_PROXY_FETCH_INTERVAL,
            load_extensions: true,
            disable_notifications: false,
            disable_infobars: false,
            start_maximized: false,
            disable_extensions_option: false,
            headless: false,
            custom_user_agents: false,
            enable_mouse_clicks: false,
            incognito_mode: false,
            tab_nav_enabled: false,
            tab_nav_max_tabs: DEFAULT_TAB_NAV_MAX_TABS,
            tab_nav_pause_ms: DEFAULT_TAB_NAV_PAUSE_MS,
            tab_nav_arrow_keys: false,
            tab_nav_esc_first: true,
            invalid_account_enabled: false,
            captcha_wrong_enabled: false,
            heuristic_invalid_enabled: true,
            heuristic_captcha_enabled: true,
            heuristic_valid_enabled: true,
            static_link_validation: false,
            use_database: true,
            capture_screenshot: true,
            use_same_session: false,
            openrouter_keys: String::new(),
            openrouter_model: DEFAULT_OPENROUTER_MODEL.to_string(),
            claude_proxy_enabled: false,
            claude_proxy_url: DEFAULT_CLAUDE_PROXY_URL.to_string(),
            claude_proxy_model: DEFAULT_CLAUDE_PROXY_MODEL.to_string(),
            proxy_list_path: String::new(),
            cookie_list_path: String::new(),
            isolation: true,
            developer_mode: true,
            jitter: false,
            reinstall: false,
            hwid_spoof: false,
            rektcaptcha_enabled: true,
            driver_mode: DEFAULT_DRIVER_MODE.to_string(),
            log_ingestion_enabled: false,
            log_ingestion_isolate: true,
            extra: BTreeMap::new(),
        }
    }
}

impl GuiSettings {
    /// Read a stored document, applying the reference's defaults and migrations.
    pub fn from_document(document: &Map<String, Value>) -> Self {
        let mut settings = GuiSettings::default();
        let mut extra: BTreeMap<String, Value> = BTreeMap::new();
        for (key, value) in document {
            match key.as_str() {
                "var_inner_html_capture" => {
                    settings.inner_html_capture = as_bool(value, settings.inner_html_capture)
                }
                "var_outer_html_capture" => {
                    settings.outer_html_capture = as_bool(value, settings.outer_html_capture)
                }
                "var_cleanup_enabled" => {
                    settings.cleanup_enabled = as_bool(value, settings.cleanup_enabled)
                }
                "var_telegram_enabled" => {
                    settings.telegram_enabled = as_bool(value, settings.telegram_enabled)
                }
                "capture_telegram_bot_token" => settings.telegram_bot_token = as_string(value),
                "capture_telegram_chat_id" => settings.telegram_chat_id = as_string(value),
                "var_proxy_enabled" => {
                    settings.proxy_enabled = as_bool(value, settings.proxy_enabled)
                }
                "var_dynamic_proxy_enabled" => {
                    settings.dynamic_proxy_enabled = as_bool(value, settings.dynamic_proxy_enabled)
                }
                "var_proxy_source_url" => settings.proxy_source_url = as_string(value),
                "var_proxy_fetch_interval" => {
                    settings.proxy_fetch_interval = as_int(value, settings.proxy_fetch_interval)
                }
                "var_load_extensions" => {
                    settings.load_extensions = as_bool(value, settings.load_extensions)
                }
                "var_disable_notifications" => {
                    settings.disable_notifications = as_bool(value, settings.disable_notifications)
                }
                "var_disable_infobars" => {
                    settings.disable_infobars = as_bool(value, settings.disable_infobars)
                }
                "var_start_maximized" => {
                    settings.start_maximized = as_bool(value, settings.start_maximized)
                }
                "var_disable_extensions_option" => {
                    settings.disable_extensions_option =
                        as_bool(value, settings.disable_extensions_option)
                }
                "var_headless" => settings.headless = as_bool(value, settings.headless),
                "var_custom_user_agents" => {
                    settings.custom_user_agents = as_bool(value, settings.custom_user_agents)
                }
                "var_enable_mouse_clicks" => {
                    settings.enable_mouse_clicks = as_bool(value, settings.enable_mouse_clicks)
                }
                "var_incognito_mode" => {
                    settings.incognito_mode = as_bool(value, settings.incognito_mode)
                }
                "var_tab_nav_enabled" => {
                    settings.tab_nav_enabled = as_bool(value, settings.tab_nav_enabled)
                }
                "var_tab_nav_max_tabs" => {
                    settings.tab_nav_max_tabs = as_int(value, settings.tab_nav_max_tabs)
                }
                "var_tab_nav_pause_ms" => {
                    settings.tab_nav_pause_ms = as_int(value, settings.tab_nav_pause_ms)
                }
                "var_tab_nav_arrow_keys" => {
                    settings.tab_nav_arrow_keys = as_bool(value, settings.tab_nav_arrow_keys)
                }
                "var_tab_nav_esc_first" => {
                    settings.tab_nav_esc_first = as_bool(value, settings.tab_nav_esc_first)
                }
                "var_invalid_account_enabled" => {
                    settings.invalid_account_enabled =
                        as_bool(value, settings.invalid_account_enabled)
                }
                "var_captcha_wrong_enabled" => {
                    settings.captcha_wrong_enabled = as_bool(value, settings.captcha_wrong_enabled)
                }
                "var_heuristic_invalid_enabled" => {
                    settings.heuristic_invalid_enabled =
                        as_bool(value, settings.heuristic_invalid_enabled)
                }
                "var_heuristic_captcha_enabled" => {
                    settings.heuristic_captcha_enabled =
                        as_bool(value, settings.heuristic_captcha_enabled)
                }
                "var_heuristic_valid_enabled" => {
                    settings.heuristic_valid_enabled =
                        as_bool(value, settings.heuristic_valid_enabled)
                }
                "var_static_link_validation" => {
                    settings.static_link_validation =
                        as_bool(value, settings.static_link_validation)
                }
                "var_use_database" => settings.use_database = as_bool(value, settings.use_database),
                "var_capture_screenshot" => {
                    settings.capture_screenshot = as_bool(value, settings.capture_screenshot)
                }
                "var_use_same_session" => {
                    settings.use_same_session = as_bool(value, settings.use_same_session)
                }
                "var_openrouter_keys" => settings.openrouter_keys = as_string(value),
                "var_openrouter_model" => settings.openrouter_model = as_string(value),
                "var_claude_proxy_enabled" => {
                    settings.claude_proxy_enabled = as_bool(value, settings.claude_proxy_enabled)
                }
                "var_claude_proxy_url" => settings.claude_proxy_url = as_string(value),
                "var_claude_proxy_model" => settings.claude_proxy_model = as_string(value),
                "var_proxy_list_path" => settings.proxy_list_path = as_string(value),
                "var_cookie_list_path" => settings.cookie_list_path = as_string(value),
                "var_isolation" => settings.isolation = as_bool(value, settings.isolation),
                "var_developer_mode" => {
                    settings.developer_mode = as_bool(value, settings.developer_mode)
                }
                "var_jitter" => settings.jitter = as_bool(value, settings.jitter),
                "var_reinstall" => settings.reinstall = as_bool(value, settings.reinstall),
                "var_hwid_spoof" => settings.hwid_spoof = as_bool(value, settings.hwid_spoof),
                "var_rektcaptcha_enabled" => {
                    settings.rektcaptcha_enabled = as_bool(value, settings.rektcaptcha_enabled)
                }
                "var_driver_mode" => settings.driver_mode = as_string(value),
                "var_log_ingestion_enabled" => {
                    settings.log_ingestion_enabled = as_bool(value, settings.log_ingestion_enabled)
                }
                "var_log_ingestion_isolate" => {
                    settings.log_ingestion_isolate = as_bool(value, settings.log_ingestion_isolate)
                }
                _ => {
                    extra.insert(key.clone(), value.clone());
                }
            }
        }
        settings.extra = extra;

        // Developer mode forces extension loading, repairing stale documents.
        if settings.developer_mode {
            settings.load_extensions = true;
        }
        // The legacy `[1m]` suffix was never a valid model id.
        if let Some((head, _)) = settings.claude_proxy_model.split_once('[') {
            settings.claude_proxy_model = head.to_string();
        }
        settings
    }

    /// The document this settings value writes.
    pub fn to_document(&self) -> Map<String, Value> {
        let mut document: Map<String, Value> = self
            .extra
            .iter()
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect();
        let mut set = |key: &str, value: Value| {
            document.insert(key.to_string(), value);
        };
        set("var_inner_html_capture", self.inner_html_capture.into());
        set("var_outer_html_capture", self.outer_html_capture.into());
        set("var_cleanup_enabled", self.cleanup_enabled.into());
        set("var_telegram_enabled", self.telegram_enabled.into());
        set(
            "capture_telegram_bot_token",
            self.telegram_bot_token.clone().into(),
        );
        set(
            "capture_telegram_chat_id",
            self.telegram_chat_id.clone().into(),
        );
        set("var_proxy_enabled", self.proxy_enabled.into());
        set(
            "var_dynamic_proxy_enabled",
            self.dynamic_proxy_enabled.into(),
        );
        set("var_proxy_source_url", self.proxy_source_url.clone().into());
        set("var_proxy_fetch_interval", self.proxy_fetch_interval.into());
        set("var_load_extensions", self.load_extensions.into());
        set(
            "var_disable_notifications",
            self.disable_notifications.into(),
        );
        set("var_disable_infobars", self.disable_infobars.into());
        set("var_start_maximized", self.start_maximized.into());
        set(
            "var_disable_extensions_option",
            self.disable_extensions_option.into(),
        );
        set("var_headless", self.headless.into());
        set("var_custom_user_agents", self.custom_user_agents.into());
        set("var_enable_mouse_clicks", self.enable_mouse_clicks.into());
        set("var_incognito_mode", self.incognito_mode.into());
        set("var_tab_nav_enabled", self.tab_nav_enabled.into());
        set("var_tab_nav_max_tabs", self.tab_nav_max_tabs.into());
        set("var_tab_nav_pause_ms", self.tab_nav_pause_ms.into());
        set("var_tab_nav_arrow_keys", self.tab_nav_arrow_keys.into());
        set("var_tab_nav_esc_first", self.tab_nav_esc_first.into());
        set(
            "var_invalid_account_enabled",
            self.invalid_account_enabled.into(),
        );
        set(
            "var_captcha_wrong_enabled",
            self.captcha_wrong_enabled.into(),
        );
        set(
            "var_heuristic_invalid_enabled",
            self.heuristic_invalid_enabled.into(),
        );
        set(
            "var_heuristic_captcha_enabled",
            self.heuristic_captcha_enabled.into(),
        );
        set(
            "var_heuristic_valid_enabled",
            self.heuristic_valid_enabled.into(),
        );
        set(
            "var_static_link_validation",
            self.static_link_validation.into(),
        );
        set("var_use_database", self.use_database.into());
        set("var_capture_screenshot", self.capture_screenshot.into());
        set("var_use_same_session", self.use_same_session.into());
        set("var_openrouter_keys", self.openrouter_keys.clone().into());
        set("var_openrouter_model", self.openrouter_model.clone().into());
        set("var_claude_proxy_enabled", self.claude_proxy_enabled.into());
        set("var_claude_proxy_url", self.claude_proxy_url.clone().into());
        set(
            "var_claude_proxy_model",
            self.claude_proxy_model.clone().into(),
        );
        set("var_proxy_list_path", self.proxy_list_path.clone().into());
        set("var_cookie_list_path", self.cookie_list_path.clone().into());
        set("var_isolation", self.isolation.into());
        set("var_developer_mode", self.developer_mode.into());
        set("var_jitter", self.jitter.into());
        set("var_reinstall", self.reinstall.into());
        set("var_hwid_spoof", self.hwid_spoof.into());
        set("var_rektcaptcha_enabled", self.rektcaptcha_enabled.into());
        set("var_driver_mode", self.driver_mode.clone().into());
        set(
            "var_log_ingestion_enabled",
            self.log_ingestion_enabled.into(),
        );
        set(
            "var_log_ingestion_isolate",
            self.log_ingestion_isolate.into(),
        );
        document
    }
}

fn as_bool(value: &Value, fallback: bool) -> bool {
    value.as_bool().unwrap_or(fallback)
}

fn as_int(value: &Value, fallback: i64) -> i64 {
    value
        .as_i64()
        .or_else(|| value.as_f64().map(|number| number as i64))
        .unwrap_or(fallback)
}

fn as_string(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_the_reference() {
        let settings = GuiSettings::default();
        assert!(settings.cleanup_enabled);
        assert!(settings.load_extensions);
        assert!(settings.developer_mode);
        assert!(settings.isolation);
        assert!(settings.use_database);
        assert!(settings.capture_screenshot);
        assert!(settings.rektcaptcha_enabled);
        assert!(settings.heuristic_invalid_enabled);
        assert!(settings.tab_nav_esc_first);
        assert!(settings.log_ingestion_isolate);
        assert!(!settings.headless);
        assert!(!settings.telegram_enabled);
        assert_eq!(settings.proxy_fetch_interval, 60);
        assert_eq!(settings.tab_nav_max_tabs, 15);
        assert_eq!(settings.tab_nav_pause_ms, 120);
        assert_eq!(settings.openrouter_model, DEFAULT_OPENROUTER_MODEL);
        assert_eq!(settings.claude_proxy_url, DEFAULT_CLAUDE_PROXY_URL);
        assert_eq!(settings.driver_mode, "undetected");
    }

    #[test]
    fn developer_mode_forces_extension_loading() {
        let mut document = Map::new();
        document.insert("var_developer_mode".to_string(), Value::Bool(true));
        document.insert("var_load_extensions".to_string(), Value::Bool(false));
        let settings = GuiSettings::from_document(&document);
        assert!(
            settings.load_extensions,
            "developer mode repairs the stale flag"
        );

        let mut document = Map::new();
        document.insert("var_developer_mode".to_string(), Value::Bool(false));
        document.insert("var_load_extensions".to_string(), Value::Bool(false));
        assert!(!GuiSettings::from_document(&document).load_extensions);
    }

    #[test]
    fn the_legacy_model_suffix_is_stripped() {
        let mut document = Map::new();
        document.insert(
            "var_claude_proxy_model".to_string(),
            Value::String("gemini-3-flash[1m]".to_string()),
        );
        assert_eq!(
            GuiSettings::from_document(&document).claude_proxy_model,
            "gemini-3-flash"
        );
    }

    #[test]
    fn unknown_keys_survive_a_round_trip() {
        let mut document = Map::new();
        document.insert("var_headless".to_string(), Value::Bool(true));
        document.insert(
            "capture_css_selector_frames".to_string(),
            serde_json::json!([{"key": "Balance", "selector": "#balance"}]),
        );
        document.insert("colors".to_string(), serde_json::json!({"bg": "#111111"}));

        let settings = GuiSettings::from_document(&document);
        assert!(settings.headless);
        let written = settings.to_document();
        assert_eq!(written["var_headless"], Value::Bool(true));
        assert_eq!(
            written["capture_css_selector_frames"],
            serde_json::json!([{"key": "Balance", "selector": "#balance"}])
        );
        assert_eq!(written["colors"], serde_json::json!({"bg": "#111111"}));
        assert_eq!(written["var_proxy_fetch_interval"], 60);
    }

    #[test]
    fn a_document_round_trip_keeps_every_modelled_key() {
        let settings = GuiSettings {
            headless: true,
            telegram_enabled: true,
            telegram_chat_id: "42".to_string(),
            tab_nav_max_tabs: 7,
            ..GuiSettings::default()
        };
        let document = settings.to_document();
        let reloaded = GuiSettings::from_document(&document);
        assert_eq!(reloaded, settings);
    }

    #[test]
    fn saving_rotates_the_previous_document_into_the_backup() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("settings.json");
        let cipher = PlainCipher;

        let mut first = Map::new();
        first.insert("var_headless".to_string(), Value::Bool(false));
        save_document(&path, &first, &cipher).expect("first save");

        let mut second = Map::new();
        second.insert("var_headless".to_string(), Value::Bool(true));
        save_document(&path, &second, &cipher).expect("second save");

        let backup = backup_path(&path);
        assert!(backup.exists(), "the previous document rotates into .bak");
        let stored_backup: Value =
            serde_json::from_str(&std::fs::read_to_string(&backup).expect("backup")).expect("json");
        assert_eq!(stored_backup["var_headless"], Value::Bool(false));
        let stored: Value =
            serde_json::from_str(&std::fs::read_to_string(&path).expect("main")).expect("json");
        assert_eq!(stored["var_headless"], Value::Bool(true));
    }

    #[test]
    fn a_corrupt_document_is_repaired_from_the_backup() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("settings.json");
        let cipher = PlainCipher;

        let mut document = Map::new();
        document.insert("var_headless".to_string(), Value::Bool(true));
        save_document(&path, &document, &cipher).expect("first save");
        save_document(&path, &document, &cipher).expect("second save");

        std::fs::write(&path, "{ truncated").expect("corrupt");
        let loaded = load_document(&path, &cipher).expect("load");
        assert_eq!(loaded.origin, SettingsOrigin::Backup);
        assert_eq!(loaded.document["var_headless"], Value::Bool(true));
    }

    #[test]
    fn no_document_at_all_loads_as_defaults() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("absent.json");
        let loaded = load_document(&path, &PlainCipher).expect("load");
        assert_eq!(loaded.origin, SettingsOrigin::Defaults);
        assert!(loaded.document.is_empty());
        assert_eq!(
            GuiSettings::from_document(&loaded.document),
            GuiSettings::default()
        );
    }

    #[test]
    fn a_document_that_is_not_an_object_is_rejected() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("settings.json");
        std::fs::write(&path, "[1, 2, 3]").expect("write");
        let error = read_document(&path, &PlainCipher).expect_err("shape");
        assert!(matches!(error, SettingsError::Json(_)));
    }

    /// Cipher that marks the stored text, so the encryption seam is exercised.
    struct PrefixCipher;

    impl SettingsCipher for PrefixCipher {
        fn encrypt(&self, plain: &str) -> Result<String, String> {
            Ok(format!("enc:{plain}"))
        }

        fn decrypt(&self, stored: &str) -> Result<String, String> {
            stored
                .strip_prefix("enc:")
                .map(str::to_string)
                .ok_or_else(|| "missing prefix".to_string())
        }
    }

    #[test]
    fn the_cipher_seam_wraps_the_stored_document() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("settings.json");
        let mut document = Map::new();
        document.insert("var_jitter".to_string(), Value::Bool(true));
        save_document(&path, &document, &PrefixCipher).expect("save");
        let stored = std::fs::read_to_string(&path).expect("stored");
        assert!(stored.starts_with("enc:"), "stored text was {stored}");

        let loaded = load_document(&path, &PrefixCipher).expect("load");
        assert_eq!(loaded.document["var_jitter"], Value::Bool(true));

        // The plain-text cipher cannot read a wrapped document.
        let error = read_document(&path, &PlainCipher).expect_err("cipher mismatch");
        assert!(matches!(error, SettingsError::Json(_)));
    }
}
