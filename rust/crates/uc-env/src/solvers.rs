//! CAPTCHA solver extension catalogue, CRX acquisition, and launch planning.
//!
//! Replaces the two retired solver packages (`Moodle-Eacads-Captcha-Solver` and
//! `Shaparak-Captcha-Solver`) with the seven Chrome Web Store extensions the
//! operator selected. Every record here was taken from the published package
//! itself: the store ID from the listing URL, the version from `manifest.json`,
//! the capabilities from the manifest permission/host/content-script pair, and
//! the storage document from the extension's own settings reader.
//!
//! The catalogue is the single source of truth for three consumers:
//!
//! * [`crate::crx`] — directory classification, default patching, and the
//!   force-on storage injection applied at unpack time.
//! * `uc-browser::extension_config` — the post-launch `chrome.storage` pass.
//! * `uc-captcha::solver_rotation` — capability/host selection and per-solver
//!   attempt telemetry for the one-at-a-time rotation.
//!
//! Extensions that cannot function without operator secrets (the LLM solver)
//! publish their required fields through [`SolverExtension::secret_fields`];
//! activation refuses them until the fields are supplied, instead of loading a
//! solver that would silently do nothing.
//!
//! Most records are Chrome Web Store packages fetched as CRX. A record with
//! [`SolverExtension::local_path`] set is an unpacked extension already on this
//! machine: installation uses that directory in place and never touches the
//! store.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use uc_core::ai::{ByokConfig, CAPTCHA_PROMPT};

use crate::error::{EnvError, EnvResult};

/// Base URL of a Chrome Web Store listing.
pub const CHROME_WEB_STORE_DETAIL_BASE: &str = "https://chromewebstore.google.com/detail";

/// Chrome Web Store CRX download endpoint (`response=redirect`).
pub const CHROME_WEB_STORE_CRX_ENDPOINT: &str = "https://clients2.google.com/service/update2/crx";

/// Chrome product version sent to the update endpoint. The store serves the
/// newest package compatible with this version; any current desktop Chrome
/// accepts the result.
pub const CRX_PRODUCT_VERSION: &str = "120.0.6099.130";

/// Prefix for CRX files downloaded into `chrome_extensions/`.
pub const SOLVER_CRX_PREFIX: &str = "uc-solver-";

/// Minimum bytes a plausible CRX/ZIP payload must have.
pub const MIN_CRX_BYTES: usize = 1024;

/// `settings` document version the Raptor reCAPTCHA solver migrates to.
pub const RAPTOR_RECAPTCHA_SETTINGS_VERSION: u32 = 20;

/// `settings` document version the Raptor Turnstile solver migrates to.
pub const RAPTOR_TURNSTILE_SETTINGS_VERSION: u32 = 19;

/// `captcha-settings` document version Captcha Helper migrates to.
pub const CAPTCHA_HELPER_SETTINGS_VERSION: u32 = 9;

/// Environment variables consulted for the Gemini API key, in order.
///
/// Kept for the legacy Gemini-only path; the universal BYOK resolution in
/// [`uc_core::ai::ByokConfig`] covers every provider.
pub const GEMINI_KEY_ENV: [&str; 2] = ["UC_GEMINI_API_KEY", "GEMINI_API_KEY"];

/// Environment variables consulted for the Cloud Vision API key, in order.
pub const CLOUD_VISION_KEY_ENV: [&str; 2] =
    ["UC_CLOUD_VISION_API_KEY", "GOOGLE_CLOUD_VISION_API_KEY"];

/// Environment variable holding the Gemini model override.
pub const GEMINI_MODEL_ENV: &str = "UC_GEMINI_MODEL";

/// Default directory of the local REA capture extension.
///
/// The catalogue is static, so this records where the operator installed it;
/// [`REA_EXTENSION_DIR_ENV`] overrides it at install time. The leading
/// `%USERPROFILE%` token expands to the current account's home directory, so
/// the record is not pinned to one machine user.
pub const REA_EXTENSION_PATH: &str = r"%USERPROFILE%\.mcp\rea-chrome-extension";

/// Environment variable overriding [`REA_EXTENSION_PATH`].
pub const REA_EXTENSION_DIR_ENV: &str = "UC_REA_EXTENSION_DIR";

/// Default directory of the local inpainting slider solver.
///
/// The image ships the unpacked extension here; INPAINTING_SLIDER_EXTENSION_DIR_ENV
/// overrides it on a checkout or a workstation.
pub const INPAINTING_SLIDER_EXTENSION_PATH: &str = "/opt/uc-extensions/inpainting_slider";

/// Environment variable overriding INPAINTING_SLIDER_EXTENSION_PATH.
pub const INPAINTING_SLIDER_EXTENSION_DIR_ENV: &str = "UC_INPAINTING_SLIDER_EXTENSION_DIR";

/// Package format of a hosted extension archive.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SolverPackageFormat {
    /// A signed Chrome package.
    Crx,
    /// An unpacked extension archive.
    Zip,
}

impl SolverPackageFormat {
    /// File extension the archive is stored under.
    pub fn extension(self) -> &'static str {
        match self {
            SolverPackageFormat::Crx => "crx",
            SolverPackageFormat::Zip => "zip",
        }
    }
}

/// A hosted extension archive, pinned by digest.
///
/// This is the third source kind: an extension that is neither on the store nor
/// on this machine. The digest is the whole point — the download is refused
/// unless the bytes hash to it, so a replaced asset cannot be installed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SolverArtifact {
    /// Direct HTTPS download.
    pub url: &'static str,
    /// Lowercase hex SHA-256 of the archive.
    pub sha256: &'static str,
    /// Archive format.
    pub format: SolverPackageFormat,
}

/// CAPTCHA families the validator can meet on a login form.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CaptchaKind {
    /// reCAPTCHA v2 checkbox or image grid.
    Recaptcha,
    /// hCaptcha checkbox or image grid.
    Hcaptcha,
    /// Cloudflare Turnstile.
    Turnstile,
    /// Distorted text image (letters, digits, or mixed).
    ImageText,
    /// Multi-tile image selection grid.
    ImageGrid,
    /// Numeric-only image CAPTCHA.
    NumericText,
    /// Slider / puzzle-piece CAPTCHA.
    Slider,
    /// Site-specific login autofill flow.
    SiteLogin,
}

impl CaptchaKind {
    /// Capability an extension must declare to attempt this family.
    pub fn required_capability(self) -> SolverCapability {
        match self {
            CaptchaKind::Recaptcha => SolverCapability::Recaptcha,
            CaptchaKind::Hcaptcha => SolverCapability::Hcaptcha,
            CaptchaKind::Turnstile => SolverCapability::Turnstile,
            CaptchaKind::ImageText => SolverCapability::ImageText,
            CaptchaKind::ImageGrid => SolverCapability::ImageGrid,
            CaptchaKind::NumericText => SolverCapability::NumericText,
            CaptchaKind::Slider => SolverCapability::Slider,
            CaptchaKind::SiteLogin => SolverCapability::SiteAutofill,
        }
    }

    /// Stable CLI token (`recaptcha`, `image_text`, ...).
    pub fn as_str(self) -> &'static str {
        match self {
            CaptchaKind::Recaptcha => "recaptcha",
            CaptchaKind::Hcaptcha => "hcaptcha",
            CaptchaKind::Turnstile => "turnstile",
            CaptchaKind::ImageText => "image_text",
            CaptchaKind::ImageGrid => "image_grid",
            CaptchaKind::NumericText => "numeric_text",
            CaptchaKind::Slider => "slider",
            CaptchaKind::SiteLogin => "site_login",
        }
    }

    /// Parse a CLI token, accepting the hyphenated spellings too.
    pub fn parse(value: &str) -> Option<Self> {
        let normalized = value.trim().to_ascii_lowercase().replace('-', "_");
        match normalized.as_str() {
            "recaptcha" | "recaptcha_v2" | "recaptcha_v3" => Some(CaptchaKind::Recaptcha),
            "hcaptcha" => Some(CaptchaKind::Hcaptcha),
            "turnstile" | "cloudflare_turnstile" => Some(CaptchaKind::Turnstile),
            "image_text" | "text" | "text_image" | "ocr" => Some(CaptchaKind::ImageText),
            "image_grid" | "grid" | "recaptcha_grid" => Some(CaptchaKind::ImageGrid),
            "numeric_text" | "numeric" | "numbers" => Some(CaptchaKind::NumericText),
            "slider" | "puzzle" => Some(CaptchaKind::Slider),
            "site_login" | "site" | "autofill" => Some(CaptchaKind::SiteLogin),
            _ => None,
        }
    }

    /// Every family, in a stable order.
    pub fn all() -> &'static [CaptchaKind] {
        &[
            CaptchaKind::Recaptcha,
            CaptchaKind::Hcaptcha,
            CaptchaKind::Turnstile,
            CaptchaKind::ImageText,
            CaptchaKind::ImageGrid,
            CaptchaKind::NumericText,
            CaptchaKind::Slider,
            CaptchaKind::SiteLogin,
        ]
    }
}

/// What a solver extension can do, derived from its manifest and content code.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SolverCapability {
    /// reCAPTCHA v2/v3 challenges.
    Recaptcha,
    /// hCaptcha challenges.
    Hcaptcha,
    /// Cloudflare Turnstile challenges.
    Turnstile,
    /// Static text-image recognition.
    ImageText,
    /// Tile-selection image grids.
    ImageGrid,
    /// Numeric-only recognition.
    NumericText,
    /// Slider / puzzle-piece challenges.
    Slider,
    /// Detection and notification only; never fills a field.
    Detection,
    /// Site-specific login autofill.
    SiteAutofill,
    /// Evidence capture: selectors, HAR, API schemas, DOM and storage snapshots.
    Capture,
}

impl SolverCapability {
    /// Human label used by `uc solvers list`.
    pub fn label(self) -> &'static str {
        match self {
            SolverCapability::Recaptcha => "recaptcha",
            SolverCapability::Hcaptcha => "hcaptcha",
            SolverCapability::Turnstile => "turnstile",
            SolverCapability::ImageText => "image-text",
            SolverCapability::ImageGrid => "image-grid",
            SolverCapability::NumericText => "numeric-text",
            SolverCapability::Slider => "slider",
            SolverCapability::Detection => "detection",
            SolverCapability::SiteAutofill => "site-autofill",
            SolverCapability::Capture => "capture",
        }
    }

    /// Parse the registry's snake_case token.
    ///
    /// The registry spells a capability `image_text` where [`Self::label`]
    /// spells it `image-text`, so both forms are accepted here and the label
    /// stays the one the CLI prints.
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().replace('-', "_").as_str() {
            "recaptcha" => Some(SolverCapability::Recaptcha),
            "hcaptcha" => Some(SolverCapability::Hcaptcha),
            "turnstile" => Some(SolverCapability::Turnstile),
            "image_text" => Some(SolverCapability::ImageText),
            "image_grid" => Some(SolverCapability::ImageGrid),
            "numeric_text" => Some(SolverCapability::NumericText),
            "slider" => Some(SolverCapability::Slider),
            "detection" => Some(SolverCapability::Detection),
            "site_autofill" => Some(SolverCapability::SiteAutofill),
            "capture" => Some(SolverCapability::Capture),
            _ => None,
        }
    }
}

/// `chrome.storage` area a document belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StorageArea {
    /// `chrome.storage.local`.
    Local,
    /// `chrome.storage.sync`.
    Sync,
}

impl StorageArea {
    /// Area name used by the CDP `Extensions` domain and `chrome.storage`.
    pub fn chrome_area(self) -> &'static str {
        match self {
            StorageArea::Local => "local",
            StorageArea::Sync => "sync",
        }
    }
}

/// One `chrome.storage` write for an extension.
#[derive(Debug, Clone, PartialEq)]
pub struct SolverStorage {
    /// Area to write.
    pub area: StorageArea,
    /// Top-level keys merged into the area.
    pub values: Value,
}

impl SolverStorage {
    /// Local-area document.
    pub fn local(values: Value) -> Self {
        SolverStorage {
            area: StorageArea::Local,
            values,
        }
    }

    /// Sync-area document.
    pub fn sync(values: Value) -> Self {
        SolverStorage {
            area: StorageArea::Sync,
            values,
        }
    }

    /// Top-level keys this document writes.
    pub fn keys(&self) -> Vec<String> {
        match &self.values {
            Value::Object(map) => map.keys().cloned().collect(),
            _ => Vec::new(),
        }
    }
}

/// A literal rewrite applied to an extension's bundled JavaScript so its
/// built-in defaults start in autonomous mode. The rewrite is skipped when the
/// package already ships the target default.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BundlePatch {
    /// Exact source fragment to find.
    pub find: &'static str,
    /// Replacement fragment.
    pub replace: &'static str,
    /// Human description for logs.
    pub label: &'static str,
}

/// Operator-supplied secrets a solver may need.
///
/// The `Debug` implementation redacts every value so a logged
/// [`SolverSecrets`] can never leak a key or password.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct SolverSecrets {
    /// Gemini API key for the LLM solver.
    pub gemini_api_key: Option<String>,
    /// Google Cloud Vision API key for the LLM solver.
    pub cloud_vision_api_key: Option<String>,
    /// Gemini model override for the LLM solver.
    pub custom_model: Option<String>,
    /// Primary universal BYOK configuration (any provider).
    pub byok: Option<ByokConfig>,
    /// Every configured provider, tried in order by the extension adapter.
    pub byok_chain: Vec<ByokConfig>,
}

impl std::fmt::Debug for SolverSecrets {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let state = |value: &Option<String>| {
            if value.as_deref().is_some_and(|text| !text.is_empty()) {
                "<set>"
            } else {
                "<unset>"
            }
        };
        formatter
            .debug_struct("SolverSecrets")
            .field("gemini_api_key", &state(&self.gemini_api_key))
            .field("cloud_vision_api_key", &state(&self.cloud_vision_api_key))
            .field("custom_model", &state(&self.custom_model))
            .field(
                "byok",
                &self
                    .byok
                    .as_ref()
                    .map(|config| format!("{}/{}", config.provider.id, config.model)),
            )
            .field("byok_chain", &self.byok_chain.len())
            .finish()
    }
}

impl SolverSecrets {
    /// Read secrets from the process environment, dropping empty values.
    pub fn from_env() -> Self {
        SolverSecrets {
            gemini_api_key: first_env(&GEMINI_KEY_ENV),
            cloud_vision_api_key: first_env(&CLOUD_VISION_KEY_ENV),
            custom_model: first_env(&[GEMINI_MODEL_ENV]),
            byok: ByokConfig::from_env(),
            byok_chain: ByokConfig::chain_from_env(),
        }
    }

    /// Replace every `auto` model with the one the catalogue resolves.
    ///
    /// The extension cannot call a provider's `/models` endpoint from the page, so
    /// whatever is written into its storage document has to be a concrete model.
    /// Providers whose catalogue entry is stale or missing keep their configured
    /// value, and the extension then falls back to the static default.
    pub fn with_resolved_models(mut self, catalog: &uc_core::ai_catalog::ModelCatalog) -> Self {
        let now = uc_core::ai_catalog::unix_now();
        let resolve = |config: &ByokConfig| -> ByokConfig {
            let resolution = catalog.resolve(
                config,
                None,
                config.provider.supports_vision,
                now,
                uc_core::ai_catalog::DEFAULT_TTL,
            );
            if resolution.source != uc_core::ai_catalog::ModelSource::Discovered {
                return config.clone();
            }
            let mut resolved = config.clone();
            resolved.model = resolution.model;
            resolved
        };
        self.byok = self.byok.as_ref().map(resolve);
        self.byok_chain = self.byok_chain.iter().map(resolve).collect();
        self
    }

    /// Value for one catalogue field.
    pub fn get(&self, field: SolverSecretField) -> Option<&str> {
        let value = match field {
            SolverSecretField::GeminiApiKey => self.gemini_api_key.as_deref(),
            SolverSecretField::CloudVisionApiKey => self.cloud_vision_api_key.as_deref(),
            SolverSecretField::CustomModel => self.custom_model.as_deref(),
            SolverSecretField::ByokProvider => self.byok.as_ref().map(|config| config.provider.id),
            SolverSecretField::ByokApiKey => self
                .byok
                .as_ref()
                .map(|config| config.api_key.as_str())
                .filter(|key| !key.is_empty()),
            SolverSecretField::ByokModel => self.byok.as_ref().map(|config| config.model.as_str()),
            SolverSecretField::ByokBaseUrl => {
                self.byok.as_ref().map(|config| config.base_url.as_str())
            }
        };
        value.filter(|text| !text.is_empty())
    }

    /// True when no field is populated.
    pub fn is_empty(&self) -> bool {
        [
            SolverSecretField::GeminiApiKey,
            SolverSecretField::CloudVisionApiKey,
            SolverSecretField::CustomModel,
            SolverSecretField::ByokProvider,
            SolverSecretField::ByokApiKey,
            SolverSecretField::ByokModel,
        ]
        .iter()
        .all(|field| self.get(*field).is_none())
    }
}

fn first_env(names: &[&str]) -> Option<String> {
    for name in names {
        if let Ok(value) = std::env::var(name) {
            let trimmed = value.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

/// Expand a leading `%USERPROFILE%` or `~` token to the current home directory.
///
/// Separators inside the remainder are normalised to the platform's own, so a
/// Windows-style default still resolves on a Unix host. Paths without a token,
/// and paths on a machine that exposes no home directory, are returned
/// unchanged so the caller still sees what it configured.
fn expand_home(path: &str) -> PathBuf {
    let trimmed = path.trim();
    let Some(home) = first_env(&["USERPROFILE", "HOME"]).map(PathBuf::from) else {
        return PathBuf::from(trimmed);
    };
    for token in ["%USERPROFILE%", "~"] {
        if let Some(rest) = trimmed.strip_prefix(token) {
            let mut expanded = home;
            for part in rest.split(['\\', '/']).filter(|part| !part.is_empty()) {
                expanded.push(part);
            }
            return expanded;
        }
    }
    PathBuf::from(trimmed)
}

/// A configuration field a solver reads at run time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SolverSecretField {
    /// `geminiApiKey` in `chrome.storage.local`.
    GeminiApiKey,
    /// `cloudVisionApiKey` in `chrome.storage.local`.
    CloudVisionApiKey,
    /// `customModel` in `chrome.storage.local`.
    CustomModel,
    /// Universal BYOK provider id (`UC_AI_PROVIDER`).
    ByokProvider,
    /// Universal BYOK API key (`UC_AI_API_KEY` or `<PROVIDER>_API_KEY`).
    ByokApiKey,
    /// Universal BYOK model (`UC_AI_MODEL` or `<PROVIDER>_MODEL`).
    ByokModel,
    /// Universal BYOK endpoint (`UC_AI_BASE_URL` or `<PROVIDER>_BASE_URL`).
    ByokBaseUrl,
}

impl SolverSecretField {
    /// Human label for skip reasons and CLI output.
    pub fn label(self) -> &'static str {
        match self {
            SolverSecretField::GeminiApiKey => "Gemini API key (UC_GEMINI_API_KEY)",
            SolverSecretField::CloudVisionApiKey => {
                "Cloud Vision API key (UC_CLOUD_VISION_API_KEY)"
            }
            SolverSecretField::CustomModel => "Gemini model (UC_GEMINI_MODEL)",
            SolverSecretField::ByokProvider => {
                "AI provider (UC_AI_PROVIDER: openai, anthropic, gemini, openrouter, ...)"
            }
            SolverSecretField::ByokApiKey => {
                "AI provider key (UC_AI_API_KEY or <PROVIDER>_API_KEY, e.g. OPENAI_API_KEY)"
            }
            SolverSecretField::ByokModel => {
                "AI model (UC_AI_MODEL or <PROVIDER>_MODEL; defaults per provider, 'auto' discovers)"
            }
            SolverSecretField::ByokBaseUrl => {
                "AI endpoint (UC_AI_BASE_URL or <PROVIDER>_BASE_URL)"
            }
        }
    }

    /// Parse the registry's snake_case token.
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().replace('-', "_").as_str() {
            "gemini_api_key" => Some(SolverSecretField::GeminiApiKey),
            "cloud_vision_api_key" => Some(SolverSecretField::CloudVisionApiKey),
            "custom_model" => Some(SolverSecretField::CustomModel),
            "byok_provider" => Some(SolverSecretField::ByokProvider),
            "byok_api_key" => Some(SolverSecretField::ByokApiKey),
            "byok_model" => Some(SolverSecretField::ByokModel),
            "byok_base_url" => Some(SolverSecretField::ByokBaseUrl),
            _ => None,
        }
    }
}

/// Per-target selectors that make a learned solver (Auto CAPTCHA with LLM)
/// immediately usable. Only consulted when the solver needs them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ActivationContext {
    /// Host name of the page being validated.
    pub host: Option<String>,
    /// Path of the login page; defaults to `/` when a host is given.
    pub pathname: Option<String>,
    /// CSS selector of the CAPTCHA image.
    pub captcha_selector: Option<String>,
    /// CSS selector of the verification-code input.
    pub input_selector: Option<String>,
}

impl ActivationContext {
    /// Context for one host, with no learned selectors.
    pub fn for_host(host: impl Into<String>) -> Self {
        ActivationContext {
            host: Some(host.into()),
            ..ActivationContext::default()
        }
    }
}

/// One Chrome Web Store solver extension.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SolverExtension {
    /// 32-character Chrome Web Store ID.
    pub id: &'static str,
    /// Stable slug used by the rotation state and CLI.
    pub slug: &'static str,
    /// Display name from the store listing.
    pub name: &'static str,
    /// Canonical listing URL.
    pub store_url: &'static str,
    /// Version observed in the published package.
    pub version: &'static str,
    /// Normalized fragments matched against a manifest name, description, or
    /// directory name.
    pub fragments: &'static [&'static str],
    /// Capabilities the package actually implements.
    pub capabilities: &'static [SolverCapability],
    /// Rotation preference; lower values are attempted first.
    pub priority: u16,
    /// Host suffixes the extension works on; empty means every host.
    pub host_patterns: &'static [&'static str],
    /// Operator-provided fields the extension cannot run without.
    pub secret_fields: &'static [SolverSecretField],
    /// Default rewrites applied to the bundled JavaScript at unpack time.
    pub bundle_patches: &'static [BundlePatch],
    /// Unpacked directory on this machine for an extension that is not
    /// published to the store; installation uses it in place.
    pub local_path: Option<&'static str>,
    /// Hosted archive for an extension that is neither on the store nor on this
    /// machine; installation downloads it and checks the digest.
    pub artifact: Option<SolverArtifact>,
    /// Why the extension sits at this position, for operator context.
    pub notes: &'static str,
}

impl SolverExtension {
    /// Canonical listing URL from the stored ID.
    pub fn listing_url(&self) -> String {
        self.store_url.to_string()
    }

    /// True when the extension is loaded from a local directory.
    pub fn is_local(&self) -> bool {
        self.local_path.is_some()
    }

    /// True when the extension is downloaded from a pinned archive.
    pub fn is_artifact(&self) -> bool {
        self.artifact.is_some()
    }

    /// True when installation needs a download rather than a local directory.
    pub fn needs_download(&self) -> bool {
        !self.is_local()
    }

    /// Directory to load for a local extension, honouring
    /// [`REA_EXTENSION_DIR_ENV`].
    pub fn resolved_local_path(&self) -> Option<PathBuf> {
        let configured = self.local_path?;
        // A slug-specific variable wins; the REA variable stays honoured for
        // the REA capture suite it was named for.
        let slug_env = format!(
            "UC_{}_EXTENSION_DIR",
            self.slug.to_ascii_uppercase().replace('-', "_")
        );
        let override_dir = std::env::var(slug_env).ok().or_else(|| {
            (self.slug == "rea-extractor")
                .then(|| std::env::var(REA_EXTENSION_DIR_ENV).ok())
                .flatten()
        });
        let chosen = override_dir
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .unwrap_or(configured);
        Some(expand_home(chosen))
    }

    /// True when `host` is inside this extension's host scope.
    pub fn matches_host(&self, host: &str) -> bool {
        if self.host_patterns.is_empty() {
            return true;
        }
        self.host_patterns
            .iter()
            .any(|pattern| host_matches(pattern, host))
    }

    /// True when the extension declares `capability`.
    pub fn supports(&self, capability: SolverCapability) -> bool {
        self.capabilities.contains(&capability)
    }

    /// True when the extension can attempt `kind`.
    pub fn handles(&self, kind: CaptchaKind, host: Option<&str>) -> bool {
        self.supports(kind.required_capability())
            && host.map(|host| self.matches_host(host)).unwrap_or(true)
    }

    /// True when the extension only detects challenges.
    pub fn detection_only(&self) -> bool {
        self.capabilities
            .iter()
            .all(|capability| *capability == SolverCapability::Detection)
    }

    /// True when the extension needs operator secrets.
    pub fn requires_credentials(&self) -> bool {
        !self.secret_fields.is_empty()
    }

    /// True when every required secret is present.
    pub fn secrets_satisfied(&self, secrets: &SolverSecrets) -> bool {
        if self.secret_fields.is_empty() {
            return true;
        }
        match self.slug {
            "auto-captcha-llm" => {
                secrets.byok.is_some()
                    || !secrets.byok_chain.is_empty()
                    || secrets.gemini_api_key.is_some()
                    || secrets.cloud_vision_api_key.is_some()
            }
            _ => self
                .secret_fields
                .iter()
                .all(|field| secrets.get(*field).is_some()),
        }
    }

    /// Required fields that are still missing.
    pub fn missing_secrets(&self, secrets: &SolverSecrets) -> Vec<&'static str> {
        match self.slug {
            "auto-captcha-llm" => {
                if self.secrets_satisfied(secrets) {
                    Vec::new()
                } else {
                    vec![
                        SolverSecretField::ByokProvider.label(),
                        SolverSecretField::ByokApiKey.label(),
                    ]
                }
            }
            _ => self
                .secret_fields
                .iter()
                .filter(|field| secrets.get(**field).is_none())
                .map(|field| field.label())
                .collect(),
        }
    }

    /// Storage documents that put the extension into autonomous mode.
    ///
    /// Documents are ordered so the most important area is written first. An
    /// extension with no writable settings (the pure detector) returns an empty
    /// vector; an extension whose required secrets are absent also returns an
    /// empty vector so nothing half-configured is written.
    pub fn storage_documents(
        &self,
        secrets: &SolverSecrets,
        context: &ActivationContext,
    ) -> Vec<SolverStorage> {
        match self.slug {
            "raptor-recaptcha" => vec![SolverStorage::local(json!({
                "settings": {
                    "version": RAPTOR_RECAPTCHA_SETTINGS_VERSION,
                    "key": "",
                    "keys": [],
                    "enabled": true,
                    "disabled_hosts": [],
                    "recaptcha_auto_open": true,
                    "recaptcha_auto_solve": true,
                    "recaptcha_delay_between_clicks": 300,
                    "recaptcha_delay_dynamic_reveal": 850,
                    "recaptcha_delay_before_verify": 850
                }
            }))],
            "raptor-turnstile" => vec![SolverStorage::local(json!({
                "settings": {
                    "version": RAPTOR_TURNSTILE_SETTINGS_VERSION,
                    "key": "",
                    "keys": [],
                    "enabled": true,
                    "disabled_hosts": [],
                    "turnstile_auto_solve": true,
                    "turnstile_solve_delay_time": 2000,
                    "turnstile_solve_delay": true
                }
            }))],
            "captcha-helper" => vec![SolverStorage::local(json!({
                "captcha-settings": {
                    "version": CAPTCHA_HELPER_SETTINGS_VERSION,
                    "accessMode": "all",
                    "disabledHosts": [],
                    "selectedSites": [],
                    "siteRecognitionModes": [],
                    "sliderEnabledHosts": [],
                    "sliderDisabledHosts": [],
                    "sliderAccessMode": "all",
                    "lastSeenUpgradeGuide": null,
                    "copyOnNoField": true,
                    "autoFill": true,
                    "directFill": true,
                    "recognitionShortcut": "middle",
                    "interfaceLocale": "system",
                    "onboardingComplete": true
                }
            }))],
            "captchax" => vec![SolverStorage::local(json!({
                "lang": "eng",
                "theme": "system",
                "textCase": "original",
                "blacklistDoc": [],
                "history": []
            }))],
            "blazcaptcha" => vec![SolverStorage::local(json!({
                "autoDetect": true,
                "history": []
            }))],
            "auto-captcha-llm" => {
                let mut document = Map::new();
                if let Some(primary) = secrets.byok.as_ref() {
                    document.insert(
                        "ucProvider".to_string(),
                        Value::String(primary.provider.id.to_string()),
                    );
                    document.insert(
                        "ucApiKey".to_string(),
                        Value::String(primary.api_key.clone()),
                    );
                    document.insert(
                        "ucBaseUrl".to_string(),
                        Value::String(primary.base_url.clone()),
                    );
                    document.insert("ucModel".to_string(), Value::String(primary.model.clone()));
                    document.insert(
                        "ucProtocol".to_string(),
                        Value::String(primary.provider.protocol.as_str().to_string()),
                    );
                    document.insert(
                        "ucPrompt".to_string(),
                        Value::String(CAPTCHA_PROMPT.to_string()),
                    );
                }
                if !secrets.byok_chain.is_empty() {
                    let chain: Vec<Value> = secrets
                        .byok_chain
                        .iter()
                        .map(|config| {
                            json!({
                                "provider": config.provider.id,
                                "apiKey": config.api_key,
                                "baseUrl": config.base_url,
                                "model": config.model,
                                "protocol": config.provider.protocol.as_str()
                            })
                        })
                        .collect();
                    document.insert("ucProviderChain".to_string(), Value::Array(chain));
                }
                // Legacy fields keep an unpatched extension (or an older profile)
                // working with Gemini/Cloud Vision.
                if let Some(key) = secrets.get(SolverSecretField::GeminiApiKey) {
                    document.insert("geminiApiKey".to_string(), Value::String(key.to_string()));
                } else if secrets
                    .byok
                    .as_ref()
                    .is_some_and(|config| matches!(config.provider.id, "gemini" | "vertex"))
                {
                    if let Some(primary) = secrets.byok.as_ref() {
                        document.insert(
                            "geminiApiKey".to_string(),
                            Value::String(primary.api_key.clone()),
                        );
                    }
                }
                if let Some(key) = secrets.get(SolverSecretField::CloudVisionApiKey) {
                    document.insert(
                        "cloudVisionApiKey".to_string(),
                        Value::String(key.to_string()),
                    );
                }
                if let Some(model) = secrets.get(SolverSecretField::CustomModel) {
                    document.insert("customModel".to_string(), Value::String(model.to_string()));
                }
                if let (Some(host), Some(captcha_selector), Some(input_selector)) = (
                    context.host.as_deref(),
                    context.captcha_selector.as_deref(),
                    context.input_selector.as_deref(),
                ) {
                    if !host.trim().is_empty()
                        && !captcha_selector.trim().is_empty()
                        && !input_selector.trim().is_empty()
                    {
                        let pathname = context
                            .pathname
                            .as_deref()
                            .filter(|path| !path.trim().is_empty())
                            .unwrap_or("/");
                        document.insert(
                            host.to_ascii_lowercase(),
                            json!([{
                                "pathname": pathname,
                                "captchaSelector": captcha_selector,
                                "inputSelector": input_selector,
                                "captchaType": "auto"
                            }]),
                        );
                    }
                }
                if document.is_empty() {
                    Vec::new()
                } else {
                    vec![SolverStorage::local(Value::Object(document))]
                }
            }
            "inpainting-slider" => {
                let mut document = Map::new();
                document.insert("ucAutoSolve".to_string(), Value::Bool(true));
                // The MCP session drives the pointer through CDP so Chrome
                // marks the drag trusted; the extension finds the gap and
                // verifies the answer.
                document.insert(
                    "ucDragMode".to_string(),
                    Value::String("external".to_string()),
                );
                if let Some(host) = context
                    .host
                    .as_deref()
                    .filter(|host| !host.trim().is_empty())
                {
                    document.insert(
                        "ucTargetHost".to_string(),
                        Value::String(host.to_ascii_lowercase()),
                    );
                }
                if let Some(pathname) = context
                    .pathname
                    .as_deref()
                    .filter(|path| !path.trim().is_empty())
                {
                    document.insert(
                        "ucTargetPath".to_string(),
                        Value::String(pathname.to_string()),
                    );
                }
                vec![SolverStorage::local(Value::Object(document))]
            }
            "rea-extractor" => {
                let mut document = Map::new();
                if let Some(host) = context
                    .host
                    .as_deref()
                    .filter(|host| !host.trim().is_empty())
                {
                    document.insert(
                        "ucTargetHost".to_string(),
                        Value::String(host.to_ascii_lowercase()),
                    );
                }
                if let Some(pathname) = context
                    .pathname
                    .as_deref()
                    .filter(|path| !path.trim().is_empty())
                {
                    document.insert(
                        "ucTargetPath".to_string(),
                        Value::String(pathname.to_string()),
                    );
                }
                if document.is_empty() {
                    Vec::new()
                } else {
                    vec![SolverStorage::local(Value::Object(document))]
                }
            }
            _ => Vec::new(),
        }
    }

    /// Expression evaluated in the extension context to apply the documents
    /// that target `chrome.storage.local`.
    pub fn local_storage_script(
        &self,
        secrets: &SolverSecrets,
        context: &ActivationContext,
    ) -> String {
        let documents = self.storage_documents(secrets, context);
        let values: Vec<Value> = documents
            .into_iter()
            .filter(|document| document.area == StorageArea::Local)
            .map(|document| document.values)
            .collect();
        if values.is_empty() {
            return String::new();
        }
        storage_set_script(&values)
    }
}

/// `chrome.storage.local.set` promise for one or more documents, merging them.
pub fn storage_set_script(documents: &[Value]) -> String {
    let mut merged = Map::new();
    for document in documents {
        if let Value::Object(map) = document {
            for (key, value) in map {
                merged.insert(key.clone(), value.clone());
            }
        }
    }
    let payload =
        serde_json::to_string(&Value::Object(merged)).unwrap_or_else(|_| "{}".to_string());
    format!(
        "new Promise((resolve) => {{ chrome.storage.local.set({payload}, () => {{ resolve('OK'); }}); }})"
    )
}

/// Exact legacy `recognizeCaptcha` body shipped by Auto CAPTCHA with LLM 3.0.3.
const LLM_BYOK_FIND: &str = r#"async function recognizeCaptcha(image, captchaType, sendResponse) {
    const result = await chrome.storage.local.get(['geminiApiKey', 'cloudVisionApiKey', 'customModel']);
    const GeminiApiKey = result.geminiApiKey;
    const CloudVisionApiKey = result.cloudVisionApiKey;
    const customModel = result.customModel;

    if (CloudVisionApiKey) {
        sendResponse(await recognize_by_CloudVision(image, CloudVisionApiKey));
    } else if (GeminiApiKey) {
        sendResponse(await recognize_by_Gemini(image, captchaType, GeminiApiKey, customModel));
    } else {
        sendResponse({ isSuccess: false, error: "No API key found" });
    }
}
"#;

/// Universal BYOK dispatcher replacing that body: tries the configured provider
/// chain (23 providers, five wire protocols), then the legacy Gemini/Cloud
/// Vision path so an unconfigured profile keeps working.
const LLM_BYOK_REPLACE: &str = r#"async function recognizeCaptcha(image, captchaType, sendResponse) {
    try {
        const chain = await ucByokChain();
        if (!chain.length) {
            const legacy = await chrome.storage.local.get(['geminiApiKey', 'cloudVisionApiKey', 'customModel']);
            if (legacy.cloudVisionApiKey) {
                sendResponse(await recognize_by_CloudVision(image, legacy.cloudVisionApiKey));
                return;
            }
            if (legacy.geminiApiKey) {
                sendResponse(await recognize_by_Gemini(image, captchaType, legacy.geminiApiKey, legacy.customModel));
                return;
            }
            sendResponse({ isSuccess: false, error: "No API key found" });
            return;
        }
        let lastError = "No provider succeeded";
        for (const config of chain) {
            try {
                const text = await ucByokRecognize(image, captchaType, config);
                if (text) {
                    sendResponse({ isSuccess: true, verificationCode: text });
                    return;
                }
                lastError = config.provider + " returned no text";
            } catch (error) {
                lastError = config.provider + ": " + String((error && error.message) || error);
            }
        }
        sendResponse({ isSuccess: false, error: lastError });
    } catch (error) {
        sendResponse({ isSuccess: false, error: String((error && error.message) || error) });
    }
}

async function ucByokChain() {
    const data = await chrome.storage.local.get([
        "ucProviderChain", "ucProvider", "ucApiKey", "ucBaseUrl", "ucModel", "ucProtocol"
    ]);
    const chain = [];
    if (data.ucProvider && data.ucApiKey) {
        chain.push({
            provider: data.ucProvider,
            apiKey: data.ucApiKey,
            baseUrl: data.ucBaseUrl || "",
            model: data.ucModel || "",
            protocol: data.ucProtocol || ""
        });
    }
    if (Array.isArray(data.ucProviderChain)) {
        for (const entry of data.ucProviderChain) {
            if (!entry || !entry.provider || !entry.apiKey) continue;
            if (chain.some((seen) => seen.provider === entry.provider)) continue;
            chain.push(entry);
        }
    }
    return chain;
}

function ucProtocolFor(provider) {
    switch (provider) {
        case "anthropic": return "anthropic_messages";
        case "gemini":
        case "vertex": return "gemini_generate_content";
        case "cohere": return "cohere_chat";
        case "bedrock": return "bedrock_converse";
        default: return "openai_chat";
    }
}

function ucDefaultBase(provider) {
    const table = {
        "openai": "https://api.openai.com/v1/chat/completions",
        "anthropic": "https://api.anthropic.com/v1/messages",
        "gemini": "https://generativelanguage.googleapis.com/v1beta/models",
        "openrouter": "https://openrouter.ai/api/v1/chat/completions",
        "xai": "https://api.x.ai/v1/chat/completions",
        "azure-openai": "",
        "vertex": "",
        "groq": "https://api.groq.com/openai/v1/chat/completions",
        "mistral": "https://api.mistral.ai/v1/chat/completions",
        "cohere": "https://api.cohere.com",
        "deepseek": "https://api.deepseek.com/v1/chat/completions",
        "together": "https://api.together.xyz/v1/chat/completions",
        "fireworks": "https://api.fireworks.ai/inference/v1/chat/completions",
        "perplexity": "https://api.perplexity.ai/chat/completions",
        "cerebras": "https://api.cerebras.ai/v1/chat/completions",
        "sambanova": "https://api.sambanova.ai/v1/chat/completions",
        "hyperbolic": "https://api.hyperbolic.xyz/v1/chat/completions",
        "novita": "https://api.novita.ai/v3/openai/chat/completions",
        "cloudflare": "",
        "bedrock": "",
        "ollama": "http://127.0.0.1:11434/v1/chat/completions",
        "lmstudio": "http://127.0.0.1:1234/v1/chat/completions",
        "custom": ""
    };
    return table[provider] || "";
}

function ucDefaultModel(provider) {
    const table = {
        "openai": "gpt-6.1-terra",
        "anthropic": "claude-haiku-5-5",
        "gemini": "gemini-3.5-flash-lite",
        "openrouter": "google/gemini-3.5-flash-lite",
        "xai": "grok-4.7",
        "azure-openai": "",
        "vertex": "gemini-helium",
        "groq": "openai/gpt-oss-120b",
        "mistral": "mistral-large-4",
        "cohere": "command-a-vision-07-2025",
        "deepseek": "deepseek-chat",
        "together": "Qwen/Qwen3-VL-235B-A22B-Instruct",
        "fireworks": "accounts/fireworks/models/qwen3-vl-235b-a22b-instruct",
        "perplexity": "sonar-pro",
        "cerebras": "llama-3.3-70b",
        "sambanova": "Llama-4-Maverick-17B-128E-Instruct",
        "hyperbolic": "Qwen/Qwen2.5-VL-72B-Instruct",
        "novita": "qwen/qwen2.5-vl-72b-instruct",
        "cloudflare": "@cf/meta/llama-4-scout-17b-16e-instruct",
        "bedrock": "anthropic.claude-haiku-5-5",
        "ollama": "qwen3-vl:8b",
        "lmstudio": "local-model",
        "custom": ""
    };
    return table[provider] || "";
}

function ucPrompt(captchaType) {
    if (captchaType === "numbersOnly") {
        return "Read the digits in this CAPTCHA image. Return only the digits, without quotes or explanation.";
    }
    if (captchaType === "lettersOnly") {
        return "Read the letters in this CAPTCHA image. Return only the letters, without quotes or explanation.";
    }
    return "Read the text in this CAPTCHA image. Return only the characters, without quotes or explanation.";
}

function ucText(value) {
    return String(value || "").replace(/[^0-9A-Za-z]/g, "");
}

async function ucJson(response, provider) {
    const body = await response.text();
    if (!response.ok) {
        throw new Error(provider + " HTTP " + response.status + ": " + body.slice(0, 300));
    }
    try {
        return JSON.parse(body);
    } catch (error) {
        throw new Error(provider + " returned non-JSON: " + body.slice(0, 300));
    }
}

async function ucByokRecognize(image, captchaType, config) {
    const provider = config.provider;
    const protocol = config.protocol || ucProtocolFor(provider);
    const model = config.model || ucDefaultModel(provider);
    const base = (config.baseUrl || ucDefaultBase(provider)).replace(/\/+$/, "");
    const storedPrompt = await chrome.storage.local.get(["ucPrompt"]);
    const prompt =
        (storedPrompt.ucPrompt && String(storedPrompt.ucPrompt).trim()) || ucPrompt(captchaType);
    const dataUrl = "data:image/png;base64," + image;
    if (!base) {
        throw new Error(provider + " has no endpoint configured");
    }
    let response;
    if (protocol === "anthropic_messages") {
        response = await fetch(base, {
            method: "POST",
            headers: {
                "content-type": "application/json",
                "x-api-key": config.apiKey,
                "anthropic-version": "2023-06-01"
            },
            body: JSON.stringify({
                model: model,
                max_tokens: 64,
                temperature: 0,
                messages: [{
                    role: "user",
                    content: [
                        { type: "image", source: { type: "base64", media_type: "image/png", data: image } },
                        { type: "text", text: prompt }
                    ]
                }]
            })
        });
        const data = await ucJson(response, provider);
        return ucText((data.content || []).map((block) => block.text || "").join(""));
    }
    if (protocol === "gemini_generate_content") {
        const endpoint = base + "/" + model.replace(/^models\//, "") + ":generateContent";
        response = await fetch(endpoint, {
            method: "POST",
            headers: {
                "content-type": "application/json",
                "x-goog-api-key": config.apiKey
            },
            body: JSON.stringify({
                contents: [{
                    role: "user",
                    parts: [
                        { text: prompt },
                        { inline_data: { mime_type: "image/png", data: image } }
                    ]
                }],
                generationConfig: { maxOutputTokens: 64, temperature: 0 }
            })
        });
        const data = await ucJson(response, provider);
        const parts = (((data.candidates || [])[0] || {}).content || {}).parts || [];
        return ucText(parts.map((part) => part.text || "").join(""));
    }
    if (protocol === "cohere_chat") {
        response = await fetch(base + "/v2/chat", {
            method: "POST",
            headers: {
                "content-type": "application/json",
                "authorization": "Bearer " + config.apiKey
            },
            body: JSON.stringify({
                model: model,
                max_tokens: 64,
                temperature: 0,
                messages: [{
                    role: "user",
                    content: [
                        { type: "text", text: prompt },
                        { type: "image_url", image_url: { url: dataUrl } }
                    ]
                }]
            })
        });
        const data = await ucJson(response, provider);
        return ucText((((data.message || {}).content) || []).map((block) => block.text || "").join(""));
    }
    if (protocol === "bedrock_converse") {
        response = await fetch(base + "/model/" + encodeURIComponent(model) + "/converse", {
            method: "POST",
            headers: {
                "content-type": "application/json",
                "authorization": "Bearer " + config.apiKey
            },
            body: JSON.stringify({
                messages: [{
                    role: "user",
                    content: [
                        { image: { format: "png", source: { bytes: image } } },
                        { text: prompt }
                    ]
                }],
                inferenceConfig: { maxTokens: 64, temperature: 0 }
            })
        });
        const data = await ucJson(response, provider);
        const blocks = (((data.output || {}).message || {}).content) || [];
        return ucText(blocks.map((block) => block.text || "").join(""));
    }
    const headers = { "content-type": "application/json" };
    if (provider === "azure-openai") {
        headers["api-key"] = config.apiKey;
    } else {
        headers["authorization"] = "Bearer " + config.apiKey;
    }
    if (provider === "openrouter") {
        headers["http-referer"] = "https://github.com/usemanusai/UC-2";
        headers["x-title"] = "UC - Undetected Checker";
    }
    response = await fetch(base, {
        method: "POST",
        headers: headers,
        body: JSON.stringify({
            model: model,
            max_tokens: 64,
            temperature: 0,
            messages: [{
                role: "user",
                content: [
                    { type: "text", text: prompt },
                    { type: "image_url", image_url: { url: dataUrl } }
                ]
            }]
        })
    });
    const data = await ucJson(response, provider);
    const content = (((data.choices || [])[0] || {}).message || {}).content;
    if (Array.isArray(content)) {
        return ucText(content.map((part) => part.text || "").join(""));
    }
    return ucText(content || "");
}
"#;

const LLM_BYOK_PATCH: BundlePatch = BundlePatch {
    find: LLM_BYOK_FIND,
    replace: LLM_BYOK_REPLACE,
    label: "universal BYOK vision adapter",
};

/// Bundle rewrites for Captcha Helper: its shipped defaults require a manual
/// middle-click per site and leave the fill step in confirmation mode.
const CAPTCHA_HELPER_PATCHES: &[BundlePatch] = &[
    BundlePatch {
        find: "sliderAccessMode:`selected`",
        replace: "sliderAccessMode:`all`",
        label: "slider access over all sites",
    },
    BundlePatch {
        find: "accessMode:`selected`",
        replace: "accessMode:`all`",
        label: "recognition access over all sites",
    },
    BundlePatch {
        find: "copyOnNoField:!1,autoFill:!0,directFill:!1",
        replace: "copyOnNoField:!0,autoFill:!0,directFill:!0",
        label: "copy-without-field and direct fill",
    },
    BundlePatch {
        find: "onboardingComplete:!1}",
        replace: "onboardingComplete:!0}",
        label: "onboarding complete",
    },
];

/// Every replacement solver, in rotation priority order.
pub const SOLVERS: [SolverExtension; 10] = [
    SolverExtension {
        id: "iomcoelgdkghlligeempdbfcaobodacg",
        slug: "raptor-recaptcha",
        name: "Free AI ReCaptcha Solver by Raptor (Captcha Plugin)",
        store_url: "https://chromewebstore.google.com/detail/free-ai-recaptcha-solver/iomcoelgdkghlligeempdbfcaobodacg",
        version: "0.2.4900",
        fragments: &[
            "free ai recaptcha solver",
            "recaptcha solver by raptor",
            "free-ai-recaptcha-solver",
        ],
        capabilities: &[SolverCapability::Recaptcha, SolverCapability::Detection],
        priority: 10,
        host_patterns: &[],
        secret_fields: &[],
        bundle_patches: &[],
        local_path: None,
        artifact: None,
        notes: "Dedicated reCAPTCHA auto-open/auto-solve with a bundled neural network.",
    },
    SolverExtension {
        id: "ijmhjekchmipnifjiahkapifokdffffo",
        slug: "raptor-turnstile",
        name: "Captcha Plugin: Turnstile Solver by Raptor",
        store_url: "https://chromewebstore.google.com/detail/captcha-plugin-turnstile/ijmhjekchmipnifjiahkapifokdffffo",
        version: "0.0.21",
        fragments: &[
            "turnstile solver by raptor",
            "captcha plugin turnstile",
            "turnstile solver",
        ],
        capabilities: &[SolverCapability::Turnstile, SolverCapability::Detection],
        priority: 12,
        host_patterns: &[],
        secret_fields: &[],
        bundle_patches: &[],
        local_path: None,
        artifact: None,
        notes: "Dedicated Cloudflare Turnstile solver using a debugger session.",
    },
    SolverExtension {
        id: "kahepbmokpbbkfognbmimpmnlfibcolf",
        slug: "nonecap-hcaptcha",
        name: "hCaptcha Solver by NoneCap",
        store_url: "https://chromewebstore.google.com/detail/hcaptcha-solver-by-noneca/kahepbmokpbbkfognbmimpmnlfibcolf",
        version: "0.3.123",
        fragments: &[
            "hcaptcha solver by nonecap",
            "hcaptcha solver",
            "nonecap",
        ],
        capabilities: &[SolverCapability::Hcaptcha, SolverCapability::Detection],
        priority: 14,
        host_patterns: &[],
        secret_fields: &[],
        bundle_patches: &[],
        local_path: None,
        artifact: None,
        notes: "Automatic hCaptcha solver for image grids, drag puzzles, and point-on-image challenges; 100 free solves a day with no account.",
    },
    SolverExtension {
        id: "",
        slug: "inpainting-slider",
        name: "UC Inpainting Slider Solver",
        store_url: "",
        version: "1.0.0",
        fragments: &[
            "uc inpainting slider",
            "inpainting slider",
            "inpainting_slider",
        ],
        capabilities: &[SolverCapability::Slider, SolverCapability::Detection],
        priority: 16,
        host_patterns: &[],
        secret_fields: &[],
        bundle_patches: &[],
        local_path: Some(INPAINTING_SLIDER_EXTENSION_PATH),
        artifact: None,
        notes: "Local unpacked solver for inpainting slider challenges (Aliyun Captcha 2.0 and relatives): locates the inpainted gap from the background and piece images, drives the slider, reads the verify response, and refreshes an ambiguous instance.",
    },
    SolverExtension {
        id: "jdpjgicecfidnfbpfdnihpjhpjcahada",
        slug: "captcha-helper",
        name: "Captcha Helper",
        store_url: "https://chromewebstore.google.com/detail/captcha-helper/jdpjgicecfidnfbpfdnihpjhpjcahada",
        version: "2.0.1",
        fragments: &["captcha helper", "本地验证码助手"],
        capabilities: &[
            SolverCapability::ImageText,
            SolverCapability::NumericText,
            SolverCapability::ImageGrid,
            SolverCapability::Slider,
            SolverCapability::Detection,
        ],
        priority: 20,
        host_patterns: &[],
        secret_fields: &[],
        bundle_patches: CAPTCHA_HELPER_PATCHES,
        local_path: None,
        artifact: None,
        notes: "Offline recognition of static text, arithmetic, grids, and sliders.",
    },
    SolverExtension {
        id: "chfieifmclkhjakoadihfkiengbokicf",
        slug: "captchax",
        name: "CaptchaX - Auto CAPTCHA Recognition",
        store_url: "https://chromewebstore.google.com/detail/captchax-auto-captcha-rec/chfieifmclkhjakoadihfkiengbokicf",
        version: "1.2.7",
        fragments: &["captchax", "auto captcha recognition"],
        capabilities: &[SolverCapability::ImageText, SolverCapability::Detection],
        priority: 24,
        host_patterns: &[],
        secret_fields: &[],
        bundle_patches: &[],
        local_path: None,
        artifact: None,
        notes: "Heuristic CAPTCHA detection with an on-device Tesseract OCR pass.",
    },
    SolverExtension {
        id: "gkmfeoalfalpfokmllngkdolbahpjjba",
        slug: "blazcaptcha",
        name: "BlazCaptcha: Free and Lightweight Image Captcha Solver",
        store_url: "https://chromewebstore.google.com/detail/blazcaptcha-free-and-ligh/gkmfeoalfalpfokmllngkdolbahpjjba",
        version: "1.2.0",
        fragments: &[
            "blazcaptcha",
            "free and lightweight image captcha solver",
        ],
        capabilities: &[SolverCapability::ImageText, SolverCapability::Detection],
        priority: 28,
        host_patterns: &[],
        secret_fields: &[],
        bundle_patches: &[],
        local_path: None,
        artifact: None,
        notes: "Lightweight WASM OCR with auto-detect on suspicious images.",
    },
    SolverExtension {
        id: "opmhaocokfchpadepjolomhlgeopjdgo",
        slug: "auto-captcha-llm",
        name: "Auto CAPTCHA with LLM",
        store_url: "https://chromewebstore.google.com/detail/auto-captcha-with-llm/opmhaocokfchpadepjolomhlgeopjdgo",
        version: "3.0.3",
        fragments: &["auto captcha with llm", "numerical captchas"],
        capabilities: &[
            SolverCapability::NumericText,
            SolverCapability::ImageText,
        ],
        priority: 32,
        host_patterns: &[],
        secret_fields: &[
            SolverSecretField::ByokProvider,
            SolverSecretField::ByokApiKey,
            SolverSecretField::ByokModel,
        ],
        bundle_patches: &[LLM_BYOK_PATCH],
        local_path: None,
        artifact: None,
        notes: "Universal BYOK vision adapter (23 providers) injected at unpack; needs a key and per-host selectors.",
    },
    SolverExtension {
        id: "",
        slug: "rea-extractor",
        name: "REA Polymorphic Network, CSS, API & Full-Spectrum Extractor",
        store_url: "",
        version: "4.4.0",
        fragments: &[
            "rea polymorphic network",
            "full-spectrum extractor",
            "rea-chrome-extension",
        ],
        capabilities: &[SolverCapability::Capture, SolverCapability::Detection],
        priority: 36,
        host_patterns: &[],
        secret_fields: &[],
        bundle_patches: &[],
        local_path: Some(REA_EXTENSION_PATH),
        artifact: None,
        notes: "Local unpacked capture suite: HAR, 6-strategy CSS selectors, API/OpenAPI, DOM, storage, and passive anti-bot detection. Never fills a field; UC fills logins itself.",
    },
    SolverExtension {
        id: "hkcccjmddpbainifnoomlihpiolmkkpi",
        slug: "universal-captcha-detector",
        name: "Universal CAPTCHA Detector",
        store_url: "https://chromewebstore.google.com/detail/universal-captcha-detecto/hkcccjmddpbainifnoomlihpiolmkkpi",
        version: "1.0.0",
        fragments: &[
            "universal captcha detector",
            "notifies you when a captcha",
        ],
        capabilities: &[SolverCapability::Detection],
        priority: 40,
        host_patterns: &[],
        secret_fields: &[],
        bundle_patches: &[],
        local_path: None,
        artifact: None,
        notes: "Detection-only fallback used to classify an unknown challenge.",
    },
];

/// The full catalogue, in rotation priority order.
pub fn solvers() -> &'static [SolverExtension] {
    &SOLVERS
}

/// The built-in catalogue merged with the external registry.
///
/// Re-exported here so a caller that already reaches for the catalogue does not
/// have to know whether a record came from this build or from the registry.
pub use crate::registry::catalogue;

/// Look a solver up by slug.
pub fn solver_by_slug(slug: &str) -> Option<&'static SolverExtension> {
    let slug = slug.trim().to_ascii_lowercase();
    crate::registry::catalogue_by_slug(&slug)
}

/// Look a solver up by Chrome Web Store ID.
pub fn solver_by_id(id: &str) -> Option<&'static SolverExtension> {
    let id = id.trim().to_ascii_lowercase();
    if id.is_empty() {
        return None;
    }
    crate::registry::catalogue_by_id(&id)
}

/// Normalize a name/directory for fragment matching: lowercase ASCII,
/// alphanumerics retained, every run of other characters collapsed to one
/// space.
pub fn normalize_fragment(value: &str) -> String {
    let mut normalized = String::with_capacity(value.len());
    let mut pending_space = false;
    for character in value.chars() {
        if character.is_alphanumeric() {
            if pending_space && !normalized.is_empty() {
                normalized.push(' ');
            }
            pending_space = false;
            for lower in character.to_lowercase() {
                normalized.push(lower);
            }
        } else {
            pending_space = true;
        }
    }
    normalized
}

fn fragment_matches(fragment: &str, normalized: &str) -> bool {
    let fragment = normalize_fragment(fragment);
    !fragment.is_empty() && normalized.contains(&fragment)
}

/// True when `normalized` names this solver by fragment, slug, or store ID.
fn solver_matches(solver: &SolverExtension, normalized: &str) -> bool {
    solver
        .fragments
        .iter()
        .any(|fragment| fragment_matches(fragment, normalized))
        || fragment_matches(solver.slug, normalized)
        || fragment_matches(solver.id, normalized)
}

/// Solver for a manifest name/description pair.
pub fn solver_for_manifest(name: &str, description: &str) -> Option<&'static SolverExtension> {
    let haystack = normalize_fragment(&format!("{name} {description}"));
    SOLVERS
        .iter()
        .find(|solver| solver_matches(solver, &haystack))
}

/// Solver for an unpacked extension directory, matched on the directory name
/// (which carries the store slug and often the store ID) and on its manifest.
pub fn solver_for_dir(dir: impl AsRef<Path>) -> Option<&'static SolverExtension> {
    let dir = dir.as_ref();
    let name = dir
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    if let Some(solver) = solver_for_manifest(&name, "") {
        return Some(solver);
    }
    let manifest = crate::extensions::read_manifest(dir)?;
    let manifest_name = manifest
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let manifest_description = manifest
        .get("description")
        .and_then(Value::as_str)
        .unwrap_or_default();
    solver_for_manifest(manifest_name, manifest_description)
}

/// True when `dir` holds one of the replacement solvers.
pub fn is_solver_dir(dir: impl AsRef<Path>) -> bool {
    solver_for_dir(dir).is_some()
}

/// Host-scope match on domain boundaries: `example.com` matches the apex and
/// any subdomain, `*` matches everything.
pub fn host_matches(pattern: &str, host: &str) -> bool {
    if pattern == "*" {
        return true;
    }
    let host = host.trim().trim_end_matches('.').to_ascii_lowercase();
    let pattern = pattern.trim().trim_end_matches('.').to_ascii_lowercase();
    if host.is_empty() || pattern.is_empty() {
        return false;
    }
    host == pattern || host.ends_with(&format!(".{pattern}"))
}

/// Outcome of planning a launch's `--load-extension` set.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SolverLaunchPlan {
    /// Directories to keep in the launch argument.
    pub dirs: Vec<PathBuf>,
    /// Slug of the solver kept for this launch, when one is present on disk.
    pub active: Option<String>,
    /// Solver directories deliberately excluded for this launch.
    pub excluded: Vec<PathBuf>,
    /// Every solver found on disk, with its slug.
    pub available: Vec<String>,
}

impl SolverLaunchPlan {
    /// `--load-extension` value for the planned directories.
    pub fn load_extension_arg(&self) -> Option<String> {
        crate::extensions::extension_load_arg(&self.dirs)
    }
}

/// Plan which extension directories a single launch may load.
///
/// Exactly one replacement solver is kept: `active_slug` when it is present on
/// disk, otherwise the highest-priority solver found. Every non-solver
/// directory (rektCaptcha, Turnstile helper, third-party extras) is preserved.
pub fn plan_launch_dirs(ext_dirs: &[PathBuf], active_slug: Option<&str>) -> SolverLaunchPlan {
    let mut plan = SolverLaunchPlan::default();
    let mut solver_dirs: Vec<(PathBuf, &'static SolverExtension)> = Vec::new();
    for dir in ext_dirs {
        match solver_for_dir(dir) {
            Some(solver) => solver_dirs.push((dir.clone(), solver)),
            None => plan.dirs.push(dir.clone()),
        }
    }
    if solver_dirs.is_empty() {
        return plan;
    }
    solver_dirs.sort_by(|left, right| {
        left.1
            .priority
            .cmp(&right.1.priority)
            .then_with(|| left.1.slug.cmp(right.1.slug))
    });
    plan.available = solver_dirs
        .iter()
        .map(|(_, solver)| solver.slug.to_string())
        .collect();
    let requested = active_slug
        .map(|slug| slug.trim().to_ascii_lowercase())
        .filter(|slug| !slug.is_empty());
    let chosen = requested
        .as_deref()
        .and_then(|slug| {
            solver_dirs
                .iter()
                .find(|(_, solver)| solver.slug == slug)
                .map(|(dir, solver)| (dir.clone(), *solver))
        })
        .or_else(|| {
            solver_dirs
                .first()
                .map(|(dir, solver)| (dir.clone(), *solver))
        });
    if let Some((dir, solver)) = chosen {
        plan.dirs.push(dir);
        plan.active = Some(solver.slug.to_string());
    }
    for (dir, solver) in &solver_dirs {
        if plan.active.as_deref() != Some(solver.slug) {
            plan.excluded.push(dir.clone());
        }
    }
    plan.dirs.sort();
    plan.dirs.dedup();
    plan
}

/// Listing URL for an extension ID (the store resolves the ID-only form to the
/// slug URL).
pub fn chrome_store_url(id: &str) -> String {
    format!("{CHROME_WEB_STORE_DETAIL_BASE}/{id}")
}

/// Update-endpoint URL that redirects to the newest CRX for `id`.
pub fn crx_download_url(id: &str) -> String {
    format!(
        "{CHROME_WEB_STORE_CRX_ENDPOINT}?response=redirect&prodversion={CRX_PRODUCT_VERSION}&acceptformat=crx2,crx3&x=id%3D{id}%26uc"
    )
}

/// ZIP offset inside a CRX3/CRX2/ZIP payload.
pub fn crx_zip_offset(raw: &[u8]) -> Option<usize> {
    if raw.len() >= 12 && &raw[..4] == b"Cr24" {
        let version = u32::from_le_bytes([raw[4], raw[5], raw[6], raw[7]]);
        match version {
            3 => {
                let header = u32::from_le_bytes([raw[8], raw[9], raw[10], raw[11]]) as usize;
                let offset = 12usize.checked_add(header)?;
                return (offset < raw.len()).then_some(offset);
            }
            2 => {
                let key = u32::from_le_bytes([raw[8], raw[9], raw[10], raw[11]]) as usize;
                let signature = u32::from_le_bytes([raw[12], raw[13], raw[14], raw[15]]) as usize;
                let offset = 16usize.checked_add(key)?.checked_add(signature)?;
                return (offset < raw.len()).then_some(offset);
            }
            _ => {}
        }
    }
    if raw.len() >= 4 && &raw[..4] == b"PK\x03\x04" {
        return Some(0);
    }
    raw.windows(4).position(|window| window == b"PK\x03\x04")
}

/// Extension ID recorded in a CRX payload's `verified_contents.json`.
pub fn crx_extension_id(raw: &[u8]) -> Option<String> {
    let offset = crx_zip_offset(raw)?;
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(&raw[offset..])).ok()?;
    {
        let mut metadata = archive.by_name("_metadata/verified_contents.json").ok()?;
        let mut text = String::new();
        std::io::Read::read_to_string(&mut metadata, &mut text).ok()?;
        let value: Value = serde_json::from_str(&text).ok()?;
        let payload = value
            .get(0)?
            .get("signed_content")?
            .get("payload")?
            .as_str()?;
        let decoded = crate::extensions::decode_base64_relaxed(payload)?;
        let payload: Value = serde_json::from_slice(&decoded).ok()?;
        if let Some(item_id) = payload.get("item_id").and_then(Value::as_str) {
            return Some(item_id.to_ascii_lowercase());
        }
    }
    let mut manifest = archive.by_name("manifest.json").ok()?;
    let mut text = String::new();
    std::io::Read::read_to_string(&mut manifest, &mut text).ok()?;
    let value: Value = serde_json::from_str(&text).ok()?;
    value
        .get("key")
        .and_then(Value::as_str)
        .and_then(crate::extensions::manifest_key_extension_id)
}

/// Download one solver's CRX from the Chrome Web Store into `destination_dir`.
///
/// The payload is written atomically (`.part` then rename) and rejected unless
/// its `verified_contents.json` (or manifest `key`) resolves to the expected
/// extension ID, so a truncated or substituted download never reaches the
/// unpacker.
pub fn download_solver_crx(
    solver: &SolverExtension,
    destination_dir: impl AsRef<Path>,
    timeout: Duration,
) -> EnvResult<PathBuf> {
    if solver.is_local() {
        return Err(EnvError::Manifest(format!(
            "{} is a local extension and has no package to download",
            solver.slug
        )));
    }
    let destination_dir = destination_dir.as_ref();
    std::fs::create_dir_all(destination_dir)
        .map_err(|error| EnvError::io(destination_dir.display(), error))?;
    if let Some(artifact) = solver.artifact {
        return download_solver_artifact(solver, artifact, destination_dir, timeout);
    }
    let client = reqwest::blocking::Client::builder()
        .timeout(timeout)
        .build()?;
    let response = client
        .get(crx_download_url(solver.id))
        .send()
        .map_err(|error| {
            EnvError::Manifest(format!(
                "Chrome Web Store download for {} failed: {error}",
                solver.slug
            ))
        })?;
    if !response.status().is_success() {
        return Err(EnvError::Manifest(format!(
            "Chrome Web Store returned HTTP {} for {}",
            response.status(),
            solver.slug
        )));
    }
    let bytes = response
        .bytes()
        .map_err(|error| {
            EnvError::Manifest(format!(
                "Chrome Web Store body for {} failed: {error}",
                solver.slug
            ))
        })?
        .to_vec();
    if bytes.len() < MIN_CRX_BYTES {
        return Err(EnvError::Manifest(format!(
            "Chrome Web Store returned {} bytes for {} (expected a CRX payload)",
            bytes.len(),
            solver.slug
        )));
    }
    let observed = crx_extension_id(&bytes).ok_or_else(|| {
        EnvError::Manifest(format!(
            "{} is not a readable CRX (no manifest.json/verified_contents)",
            solver.slug
        ))
    })?;
    if observed != solver.id {
        return Err(EnvError::Manifest(format!(
            "{} resolved to extension id {observed}, expected {}",
            solver.slug, solver.id
        )));
    }
    let target = destination_dir.join(format!(
        "{SOLVER_CRX_PREFIX}{}-{}.crx",
        solver.slug, solver.id
    ));
    let temporary = target.with_extension("crx.part");
    std::fs::write(&temporary, &bytes).map_err(|error| EnvError::io(temporary.display(), error))?;
    std::fs::rename(&temporary, &target).map_err(|error| EnvError::io(target.display(), error))?;
    Ok(target)
}

/// Download a hosted archive and refuse it unless the digest matches.
///
/// The record pins the SHA-256, so this is the only check that matters: a
/// replaced asset, a truncated download, or a redirect to something else all
/// fail here rather than installing silently.
fn download_solver_artifact(
    solver: &SolverExtension,
    artifact: SolverArtifact,
    destination_dir: &Path,
    timeout: Duration,
) -> EnvResult<PathBuf> {
    if !artifact.url.starts_with("https://") {
        return Err(EnvError::Manifest(format!(
            "{} has an artifact url that is not https: {}",
            solver.slug, artifact.url
        )));
    }
    let client = reqwest::blocking::Client::builder()
        .timeout(timeout)
        .build()?;
    let response = client.get(artifact.url).send().map_err(|error| {
        EnvError::Manifest(format!(
            "artifact download for {} failed: {error}",
            solver.slug
        ))
    })?;
    if !response.status().is_success() {
        return Err(EnvError::Manifest(format!(
            "artifact host returned HTTP {} for {}",
            response.status(),
            solver.slug
        )));
    }
    let bytes = response
        .bytes()
        .map_err(|error| {
            EnvError::Manifest(format!("artifact body for {} failed: {error}", solver.slug))
        })?
        .to_vec();
    if bytes.len() < MIN_CRX_BYTES {
        return Err(EnvError::Manifest(format!(
            "artifact for {} is {} bytes, below the {MIN_CRX_BYTES}-byte floor",
            solver.slug,
            bytes.len()
        )));
    }
    let observed = sha256_hex(&bytes);
    if !observed.eq_ignore_ascii_case(artifact.sha256) {
        return Err(EnvError::Manifest(format!(
            "{} artifact digest mismatch: record says {}, the host served {observed}",
            solver.slug, artifact.sha256
        )));
    }
    let target = destination_dir.join(format!(
        "{SOLVER_CRX_PREFIX}{}-{}.{}",
        solver.slug,
        &observed[..8],
        artifact.format.extension()
    ));
    let temporary = target.with_extension(format!("{}.part", artifact.format.extension()));
    std::fs::write(&temporary, &bytes).map_err(|error| EnvError::io(temporary.display(), error))?;
    std::fs::rename(&temporary, &target).map_err(|error| EnvError::io(target.display(), error))?;
    Ok(target)
}

/// Lowercase hex SHA-256 of a byte slice.
pub fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_hex_matches_a_known_digest() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn a_store_record_is_neither_local_nor_an_artifact() {
        let solver = solver_by_slug("captcha-helper").expect("helper");
        assert!(!solver.is_local());
        assert!(!solver.is_artifact());
        assert!(solver.needs_download());
    }

    #[test]
    fn the_local_record_needs_no_download() {
        let solver = solver_by_slug("rea-extractor").expect("rea");
        assert!(solver.is_local());
        assert!(!solver.is_artifact());
        assert!(!solver.needs_download());
    }

    #[test]
    fn an_artifact_record_carries_its_digest_and_format() {
        let artifact = SolverArtifact {
            url: "https://example.com/rea.zip",
            sha256: "114e80b149ca278025c8a17f5b9f5bf52b3fa4f489a3b8a992b35fb9a0199d63",
            format: SolverPackageFormat::Zip,
        };
        let solver = SolverExtension {
            id: "",
            slug: "artifact-example",
            name: "Artifact Example",
            store_url: artifact.url,
            version: "1.0.0",
            fragments: &[],
            capabilities: &[SolverCapability::Capture],
            priority: 99,
            host_patterns: &[],
            secret_fields: &[],
            bundle_patches: &[],
            local_path: None,
            artifact: Some(artifact),
            notes: "test",
        };
        assert!(solver.is_artifact());
        assert!(!solver.is_local());
        assert!(solver.needs_download());
        assert_eq!(solver.artifact.expect("artifact").format.extension(), "zip");
        assert_eq!(SolverPackageFormat::Crx.extension(), "crx");
    }

    #[test]
    fn a_local_record_refuses_to_download() {
        let solver = solver_by_slug("rea-extractor").expect("rea");
        let directory = tempfile::tempdir().expect("temp dir");
        let error = download_solver_crx(solver, directory.path(), Duration::from_secs(1))
            .expect_err("a local record has nothing to download");
        assert!(error.to_string().contains("local extension"));
    }

    #[test]
    fn an_artifact_over_plain_http_is_refused_before_any_request() {
        let solver = SolverExtension {
            id: "",
            slug: "insecure",
            name: "Insecure",
            store_url: "",
            version: "1.0.0",
            fragments: &[],
            capabilities: &[SolverCapability::Capture],
            priority: 98,
            host_patterns: &[],
            secret_fields: &[],
            bundle_patches: &[],
            local_path: None,
            artifact: Some(SolverArtifact {
                url: "http://example.com/x.zip",
                sha256: "0".repeat(64).leak(),
                format: SolverPackageFormat::Zip,
            }),
            notes: "test",
        };
        let directory = tempfile::tempdir().expect("temp dir");
        let error = download_solver_crx(&solver, directory.path(), Duration::from_secs(1))
            .expect_err("http must be refused");
        assert!(error.to_string().contains("not https"));
    }

    #[test]
    fn catalogue_has_unique_store_ids() {
        assert_eq!(solvers().len(), 10);
        let mut ids: Vec<&str> = solvers()
            .iter()
            .filter(|solver| !solver.is_local())
            .map(|solver| solver.id)
            .collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), 8);
        for solver in solvers() {
            assert!(!solver.capabilities.is_empty(), "{}", solver.slug);
            if solver.is_local() {
                // A local extension has no store id and no listing to carry it.
                assert!(solver.id.is_empty(), "{}", solver.slug);
                assert!(solver.store_url.is_empty(), "{}", solver.slug);
                assert!(solver.resolved_local_path().is_some(), "{}", solver.slug);
                continue;
            }
            assert_eq!(solver.id.len(), 32, "{}", solver.slug);
            assert!(
                solver.store_url.contains(solver.id),
                "{} store URL must carry its id",
                solver.slug
            );
        }
    }

    #[test]
    fn retired_solver_packages_are_absent() {
        for solver in solvers() {
            let name = solver.name.to_ascii_lowercase();
            assert!(!name.contains("moodle"), "{}", solver.slug);
            assert!(!name.contains("shaparak"), "{}", solver.slug);
        }
    }

    #[test]
    fn raptor_settings_versions_and_auto_solve_flags_are_exact() {
        let turnstile = solver_by_slug("raptor-turnstile").expect("turnstile");
        let documents =
            turnstile.storage_documents(&SolverSecrets::default(), &ActivationContext::default());
        assert_eq!(documents[0].values["settings"]["version"], 19);
        assert_eq!(
            documents[0].values["settings"]["turnstile_auto_solve"],
            true
        );
        assert_eq!(
            documents[0].values["settings"]["turnstile_solve_delay_time"],
            2000
        );
    }

    #[test]
    fn captcha_helper_document_enables_direct_autofill() {
        let helper = solver_by_slug("captcha-helper").expect("helper");
        let documents =
            helper.storage_documents(&SolverSecrets::default(), &ActivationContext::default());
        let settings = &documents[0].values["captcha-settings"];
        assert_eq!(settings["version"], 9);
        assert_eq!(settings["accessMode"], "all");
        assert_eq!(settings["sliderAccessMode"], "all");
        assert_eq!(settings["autoFill"], true);
        assert_eq!(settings["directFill"], true);
        assert_eq!(settings["copyOnNoField"], true);
        assert_eq!(settings["onboardingComplete"], true);
        assert_eq!(helper.bundle_patches.len(), 4);
        let replacements: Vec<&str> = helper
            .bundle_patches
            .iter()
            .map(|patch| patch.replace)
            .collect();
        assert!(replacements.contains(&"accessMode:`all`"));
        assert!(replacements.contains(&"sliderAccessMode:`all`"));
    }

    #[test]
    fn ocr_solvers_get_detection_defaults() {
        let captchax = solver_by_slug("captchax").expect("captchax");
        let document = &captchax
            .storage_documents(&SolverSecrets::default(), &ActivationContext::default())[0];
        assert_eq!(document.values["lang"], "eng");
        assert_eq!(document.values["textCase"], "original");
        assert_eq!(document.values["blacklistDoc"], json!([]));

        let blaz = solver_by_slug("blazcaptcha").expect("blaz");
        let document =
            &blaz.storage_documents(&SolverSecrets::default(), &ActivationContext::default())[0];
        assert_eq!(document.values["autoDetect"], true);
        assert_eq!(document.values["history"], json!([]));

        let detector = solver_by_slug("universal-captcha-detector").expect("detector");
        assert!(detector.detection_only());
        assert!(detector
            .storage_documents(&SolverSecrets::default(), &ActivationContext::default())
            .is_empty());
    }

    #[test]
    fn llm_solver_needs_a_key_and_writes_per_host_records() {
        let solver = solver_by_slug("auto-captcha-llm").expect("llm");
        assert!(!solver.secrets_satisfied(&SolverSecrets::default()));
        assert_eq!(solver.missing_secrets(&SolverSecrets::default()).len(), 2);
        assert!(solver
            .storage_documents(&SolverSecrets::default(), &ActivationContext::default())
            .is_empty());

        let secrets = SolverSecrets {
            gemini_api_key: Some("gemini-test-key".to_string()),
            custom_model: Some("gemini-flash-latest".to_string()),
            ..SolverSecrets::default()
        };
        assert!(solver.secrets_satisfied(&secrets));
        let context = ActivationContext {
            host: Some("Moodle.Example.edu".to_string()),
            pathname: Some("/login/index.php".to_string()),
            captcha_selector: Some("img.captcha".to_string()),
            input_selector: Some("input[name=code]".to_string()),
        };
        let documents = solver.storage_documents(&secrets, &context);
        let values = &documents[0].values;
        assert_eq!(values["geminiApiKey"], "gemini-test-key");
        assert_eq!(values["customModel"], "gemini-flash-latest");
        let records = values["moodle.example.edu"].as_array().expect("records");
        assert_eq!(records.len(), 1);
        assert_eq!(records[0]["pathname"], "/login/index.php");
        assert_eq!(records[0]["captchaSelector"], "img.captcha");
        assert_eq!(records[0]["inputSelector"], "input[name=code]");
        assert_eq!(records[0]["captchaType"], "auto");
    }

    #[test]
    fn rea_extractor_is_local_and_captures_without_filling() {
        let solver = solver_by_slug("rea-extractor").expect("rea");
        assert!(solver.is_local());
        assert_eq!(solver.id, "");
        assert!(solver.resolved_local_path().is_some());
        assert!(solver.matches_host("any.example.com"));
        assert!(solver.supports(SolverCapability::Capture));
        assert!(solver.supports(SolverCapability::Detection));
        assert!(!solver.detection_only());
        assert!(!solver.requires_credentials());
        assert!(solver.secrets_satisfied(&SolverSecrets::default()));
        assert!(!solver.handles(CaptchaKind::Recaptcha, Some("example.com")));
        assert!(!solver.handles(CaptchaKind::SiteLogin, Some("example.com")));

        let context = ActivationContext {
            host: Some("Login.Example.edu".to_string()),
            pathname: Some("/signin".to_string()),
            captcha_selector: None,
            input_selector: None,
        };
        let documents = solver.storage_documents(&SolverSecrets::default(), &context);
        assert_eq!(documents[0].area, StorageArea::Local);
        assert_eq!(documents[0].values["ucTargetHost"], "login.example.edu");
        assert_eq!(documents[0].values["ucTargetPath"], "/signin");
    }

    #[test]
    fn the_local_path_honours_the_environment_override() {
        let solver = solver_by_slug("rea-extractor").expect("rea");
        let original = std::env::var(REA_EXTENSION_DIR_ENV).ok();

        std::env::remove_var(REA_EXTENSION_DIR_ENV);
        let default = solver.resolved_local_path().expect("default path");
        assert!(
            default.ends_with(Path::new(".mcp").join("rea-chrome-extension")),
            "{}",
            default.display()
        );
        assert!(
            !default.to_string_lossy().contains('%'),
            "{}",
            default.display()
        );

        std::env::set_var(REA_EXTENSION_DIR_ENV, "  D:/extensions/rea  ");
        assert_eq!(
            solver.resolved_local_path(),
            Some(PathBuf::from("D:/extensions/rea"))
        );

        std::env::set_var(REA_EXTENSION_DIR_ENV, "   ");
        assert_eq!(solver.resolved_local_path(), Some(default));

        match original {
            Some(value) => std::env::set_var(REA_EXTENSION_DIR_ENV, value),
            None => std::env::remove_var(REA_EXTENSION_DIR_ENV),
        }
    }

    #[test]
    fn a_home_token_expands_and_a_plain_path_does_not() {
        let Some(home) = first_env(&["USERPROFILE", "HOME"]).map(PathBuf::from) else {
            return;
        };
        let expected = home.join(".mcp").join("rea-chrome-extension");
        assert_eq!(expand_home(REA_EXTENSION_PATH), expected);
        assert_eq!(expand_home("~/.mcp/rea-chrome-extension"), expected);
        assert_eq!(
            expand_home(r"%USERPROFILE%\.mcp\rea-chrome-extension"),
            expected
        );
        assert_eq!(
            expand_home("D:/extensions/rea"),
            PathBuf::from("D:/extensions/rea")
        );
    }

    #[test]
    fn a_store_record_has_no_local_path() {
        let solver = solver_by_slug("captcha-helper").expect("helper");
        assert!(!solver.is_local());
        assert!(solver.resolved_local_path().is_none());
    }

    #[test]
    fn local_extension_has_no_store_package() {
        let solver = solver_by_slug("rea-extractor").expect("rea");
        let error = download_solver_crx(solver, std::env::temp_dir(), Duration::from_millis(1))
            .expect_err("local extension must not download");
        assert!(error.to_string().contains("local extension"));
    }

    #[test]
    fn llm_byok_adapter_covers_every_catalogue_provider() {
        for provider in uc_core::ai::PROVIDERS.iter() {
            let key = format!("\"{}\":", provider.id);
            assert!(
                LLM_BYOK_REPLACE.contains(&key),
                "adapter is missing a quoted table entry for {}",
                provider.id
            );
        }
        assert!(LLM_BYOK_REPLACE.contains("anthropic_messages"));
        assert!(LLM_BYOK_REPLACE.contains("gemini_generate_content"));
        assert!(LLM_BYOK_REPLACE.contains("cohere_chat"));
        assert!(LLM_BYOK_REPLACE.contains("bedrock_converse"));
        assert!(LLM_BYOK_REPLACE.contains("ucProviderChain"));
        assert!(LLM_BYOK_PATCH
            .find
            .starts_with("async function recognizeCaptcha"));
    }

    #[test]
    fn universal_byok_document_writes_chain_and_legacy_fields() {
        let provider = uc_core::ai::provider_by_id("openai").expect("openai");
        let primary = ByokConfig {
            provider,
            api_key: "sk-openai-test".to_string(),
            base_url: provider.default_base_url.to_string(),
            model: "gpt-6.1-terra".to_string(),
            api_version: None,
            account_id: None,
            region: None,
        };
        let anthropic = uc_core::ai::provider_by_id("anthropic").expect("anthropic");
        let secondary = ByokConfig {
            provider: anthropic,
            api_key: "sk-ant-test".to_string(),
            base_url: anthropic.default_base_url.to_string(),
            model: "claude-haiku-5-5".to_string(),
            api_version: None,
            account_id: None,
            region: None,
        };
        let secrets = SolverSecrets {
            byok: Some(primary),
            byok_chain: vec![
                ByokConfig {
                    provider,
                    api_key: "sk-openai-test".to_string(),
                    base_url: provider.default_base_url.to_string(),
                    model: "gpt-6.1-terra".to_string(),
                    api_version: None,
                    account_id: None,
                    region: None,
                },
                secondary,
            ],
            ..SolverSecrets::default()
        };
        let solver = solver_by_slug("auto-captcha-llm").expect("llm");
        assert!(solver.secrets_satisfied(&secrets));
        assert!(solver.missing_secrets(&secrets).is_empty());
        let documents = solver.storage_documents(&secrets, &ActivationContext::default());
        let values = &documents[0].values;
        assert_eq!(values["ucProvider"], "openai");
        assert_eq!(values["ucApiKey"], "sk-openai-test");
        assert_eq!(values["ucModel"], "gpt-6.1-terra");
        assert_eq!(values["ucProtocol"], "openai_chat");
        let chain = values["ucProviderChain"].as_array().expect("chain");
        assert_eq!(chain.len(), 2);
        assert_eq!(chain[0]["provider"], "openai");
        assert_eq!(chain[1]["provider"], "anthropic");
        assert_eq!(chain[1]["protocol"], "anthropic_messages");
        assert!(values.get("geminiApiKey").is_none());
    }

    #[test]
    fn gemini_byok_mirrors_the_legacy_key_for_unpatched_copies() {
        let provider = uc_core::ai::provider_by_id("gemini").expect("gemini");
        let secrets = SolverSecrets {
            byok: Some(ByokConfig {
                provider,
                api_key: "gemini-key".to_string(),
                base_url: provider.default_base_url.to_string(),
                model: "gemini-3.5-flash-lite".to_string(),
                api_version: None,
                account_id: None,
                region: None,
            }),
            ..SolverSecrets::default()
        };
        let solver = solver_by_slug("auto-captcha-llm").expect("llm");
        let documents = solver.storage_documents(&secrets, &ActivationContext::default());
        assert_eq!(documents[0].values["ucProvider"], "gemini");
        assert_eq!(documents[0].values["geminiApiKey"], "gemini-key");
    }

    #[test]
    fn missing_llm_credentials_name_the_universal_variables() {
        let solver = solver_by_slug("auto-captcha-llm").expect("llm");
        let missing = solver.missing_secrets(&SolverSecrets::default());
        assert_eq!(missing.len(), 2);
        assert!(missing[0].contains("UC_AI_PROVIDER"));
        assert!(missing[1].contains("UC_AI_API_KEY"));
        assert!(solver
            .storage_documents(&SolverSecrets::default(), &ActivationContext::default())
            .is_empty());
    }

    #[test]
    fn secrets_debug_redacts_every_value() {
        let secrets = SolverSecrets {
            gemini_api_key: Some("super-secret".to_string()),
            custom_model: Some("hunter2".to_string()),
            ..SolverSecrets::default()
        };
        let rendered = format!("{secrets:?}");
        assert!(!rendered.contains("super-secret"));
        assert!(!rendered.contains("hunter2"));
        assert!(rendered.contains("<set>"));
        assert!(rendered.contains("<unset>"));
    }

    #[test]
    fn manifest_and_directory_classification_matches_real_packages() {
        assert_eq!(
            solver_for_manifest(
                "Captcha Plugin: Turnstile Solver by Raptor",
                "Automatically solves Cloudflare Turnstile challenges."
            )
            .map(|solver| solver.slug),
            Some("raptor-turnstile")
        );
        assert_eq!(
            solver_for_manifest("CaptchaX - Auto CAPTCHA Recognition", "").map(|s| s.slug),
            Some("captchax")
        );
        assert_eq!(
            solver_for_manifest("Universal CAPTCHA Detector", "").map(|s| s.slug),
            Some("universal-captcha-detector")
        );
        assert_eq!(
            solver_for_manifest("Captcha Helper", "").map(|s| s.slug),
            Some("captcha-helper")
        );
        assert_eq!(
            solver_for_manifest("BlazCaptcha: Free and Lightweight Image Captcha Solver", "")
                .map(|s| s.slug),
            Some("blazcaptcha")
        );
        assert_eq!(
            solver_for_manifest("Auto CAPTCHA with LLM", "").map(|s| s.slug),
            Some("auto-captcha-llm")
        );
        assert_eq!(
            solver_for_manifest(
                "REA Polymorphic Network, CSS, API & Full-Spectrum Extractor",
                ""
            )
            .map(|s| s.slug),
            Some("rea-extractor")
        );
        assert!(solver_for_manifest("Reviews-rektCaptcha-reCaptcha-Solver", "").is_none());
        assert!(solver_for_manifest("Moodle-Eacads-Captcha-Solver", "").is_none());
    }

    #[test]
    fn launch_plan_keeps_exactly_one_solver() {
        let root = tempfile::tempdir().expect("tempdir");
        let rekt = root.path().join("Reviews-rektCaptcha-reCaptcha-Solver");
        let raptor = root
            .path()
            .join("uc-solver-raptor-turnstile-ijmhjekchmipnifjiahkapifokdffffo");
        let helper = root.path().join("Captcha-Helper");
        for dir in [&rekt, &raptor, &helper] {
            std::fs::create_dir_all(dir).expect("mkdir");
        }
        let dirs = vec![rekt.clone(), raptor.clone(), helper.clone()];
        let plan = plan_launch_dirs(&dirs, Some("captcha-helper"));
        assert_eq!(plan.active.as_deref(), Some("captcha-helper"));
        assert!(plan.dirs.contains(&rekt));
        assert!(plan.dirs.contains(&helper));
        assert!(!plan.dirs.contains(&raptor));
        assert_eq!(plan.excluded, vec![raptor.clone()]);
        assert_eq!(
            plan.available,
            vec!["raptor-turnstile".to_string(), "captcha-helper".to_string()]
        );

        let fallback = plan_launch_dirs(&dirs, Some("missing-solver"));
        assert_eq!(fallback.active.as_deref(), Some("raptor-turnstile"));
        assert!(!fallback.dirs.contains(&helper));

        let no_argument = plan_launch_dirs(&dirs[..1], None);
        assert!(no_argument.active.is_none());
        assert_eq!(no_argument.dirs, vec![rekt]);
    }

    #[test]
    fn crx_ids_are_verified_from_verified_contents() {
        use std::io::Write;

        let payload = json!({"item_id": "chfieifmclkhjakoadihfkiengbokicf"});
        let payload_text = serde_json::to_vec(&payload).expect("payload");
        let encoded = {
            use base64::Engine as _;
            base64::engine::general_purpose::STANDARD.encode(&payload_text)
        };
        let metadata = json!([{"signed_content": {"payload": encoded}}]);

        let mut buffer = Vec::new();
        {
            let mut writer = zip::ZipWriter::new(std::io::Cursor::new(&mut buffer));
            let options = zip::write::SimpleFileOptions::default();
            writer
                .start_file("manifest.json", options)
                .expect("manifest");
            writer
                .write_all(br#"{"name":"CaptchaX","version":"1.2.7"}"#)
                .expect("manifest write");
            writer
                .start_file("_metadata/verified_contents.json", options)
                .expect("metadata");
            writer
                .write_all(
                    serde_json::to_string(&metadata)
                        .expect("metadata json")
                        .as_bytes(),
                )
                .expect("metadata write");
            writer.finish().expect("finish");
        }
        let mut crx = Vec::new();
        crx.extend_from_slice(b"Cr24");
        crx.extend_from_slice(&3u32.to_le_bytes());
        crx.extend_from_slice(&0u32.to_le_bytes());
        crx.extend_from_slice(&buffer);
        assert_eq!(
            crx_extension_id(&crx).as_deref(),
            Some("chfieifmclkhjakoadihfkiengbokicf")
        );
        assert_eq!(crx_zip_offset(&crx), Some(12));
        assert_eq!(
            crx_download_url("chfieifmclkhjakoadihfkiengbokicf"),
            format!(
                "{CHROME_WEB_STORE_CRX_ENDPOINT}?response=redirect&prodversion={CRX_PRODUCT_VERSION}&acceptformat=crx2,crx3&x=id%3Dchfieifmclkhjakoadihfkiengbokicf%26uc"
            )
        );
    }

    #[test]
    fn local_storage_script_merges_documents() {
        let blaz = solver_by_slug("blazcaptcha").expect("blaz");
        let script =
            blaz.local_storage_script(&SolverSecrets::default(), &ActivationContext::default());
        assert!(script.starts_with("new Promise((resolve) => { chrome.storage.local.set("));
        assert!(script.contains("\"autoDetect\":true"));
        assert!(script.ends_with("}); })"));
        let detector = solver_by_slug("universal-captcha-detector").expect("detector");
        assert!(detector
            .local_storage_script(&SolverSecrets::default(), &ActivationContext::default())
            .is_empty());
    }
}
