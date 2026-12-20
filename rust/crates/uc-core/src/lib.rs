//! Core runtime primitives shared by every UC subsystem.
//!
//! The crate mirrors the Python `engine/core` package plus the memory-safe
//! credential primitives from `engine/kernel/secure_string.py`:
//!
//! | Python module              | Rust module        |
//! |----------------------------|--------------------|
//! | `engine/core/app_config`   | [`config`]         |
//! | `engine/core/event_bus`    | [`event_bus`]      |
//! | `engine/core/db_pool`      | [`db`]             |
//! | `engine/core/proxy_worker` | [`proxy`]          |
//! | `engine/core/cleanup_daemon` | [`cleanup`]      |
//! | `engine/core/discovery_schema` | [`discovery`]  |
//! | `engine/kernel/secure_string` | [`secure_string`] |

pub mod ai;
pub mod ai_catalog;
pub mod cleanup;
pub mod config;
pub mod db;
pub mod discovery;
pub mod error;
pub mod event_bus;
pub mod ingestion;
pub mod proxy;
pub mod secure_string;
pub mod settings;

pub use ai::{
    provider_by_id, AiError, AiProvider, ByokConfig, ChatMessage, PreparedRequest, WireProtocol,
    API_KEY_ENV, BASE_URL_ENV, CAPTCHA_PROMPT, DEFAULT_TIMEOUT, MODEL_ENV, PROVIDERS, PROVIDER_ENV,
};
pub use error::{UcError, UcResult};
pub use settings::{
    backup_path, load_document, save_document, GuiSettings, LoadedSettings, PlainCipher,
    SettingsCipher, SettingsError, SettingsOrigin, BACKUP_SUFFIX, SETTINGS_RELATIVE,
};
