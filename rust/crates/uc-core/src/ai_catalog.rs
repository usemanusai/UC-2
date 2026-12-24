//! Live model catalogue: discovery, deterministic ranking, cache, and resolution.
//!
//! Every provider publishes its model list at a `/models`-style endpoint, and the
//! static defaults in [`crate::ai::PROVIDERS`] go stale within weeks. This module
//! asks each provider what it actually serves, ranks the answers deterministically,
//! persists the result to `engine/registry/ai_models.json`, and resolves a model in
//! a fixed precedence order:
//!
//! 1. an explicit model (a CLI flag, a settings document, a stored extension
//!    value) — never overridden;
//! 2. the provider's `*_MODEL` / `UC_AI_MODEL` environment override;
//! 3. the newest vision-capable model in a fresh catalogue entry;
//! 4. the provider's static default, when the catalogue is stale, missing, or the
//!    call failed.
//!
//! A gateway listing (OpenProxy and similar) carries routing metadata —
//! `live_targets`, `priority` and `health` — on each entry. When that metadata
//! is present only ids the gateway reports as live are ranked, highest priority
//! first, so a resolver picks a model that is actually served instead of an
//! obscure fine-tune from the long tail. Endpoints with no static default (the
//! CAPTCHA confirmation gateway and the local proxy) resolve through
//! [`ModelCatalog::resolve_discovered`], which returns `None` instead of a
//! retired id when nothing resolves.
//!
//! The same document is read by the Python parity layer
//! (`engine/utils/ai_models.py`), so the dashboard and the CLI resolve the same
//! model from the same data.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::ai::{looks_like_vision_model, truncate, AiError, ByokConfig, MAX_ERROR_BODY};

/// Document version written into the catalogue file.
pub const CATALOG_VERSION: u32 = 1;

/// Where the catalogue lives, relative to the install root.
pub const CATALOG_FILE: &str = "engine/registry/ai_models.json";

/// Environment override for the catalogue path.
pub const CATALOG_PATH_ENV: &str = "UC_AI_MODELS_PATH";

/// How long a provider's entry is trusted before a refresh is attempted.
pub const DEFAULT_TTL: Duration = Duration::from_secs(6 * 60 * 60);

/// Catalogue provider id for the CAPTCHA confirmation gateway.
pub const OCR_CONFIRM_PROVIDER: &str = "ocr-confirm";

/// Catalogue provider id for the local Claude proxy.
pub const CLAUDE_PROXY_PROVIDER: &str = "claude-proxy";

/// Timeout for one gateway `/models` listing.
const GATEWAY_TIMEOUT: Duration = Duration::from_secs(20);

/// Model ids that are never chat or vision models, whatever their family.
///
/// Matching is a substring test on the lower-cased id; the list covers the
/// embedding, speech, image-generation, moderation, and reranking families that
/// OpenAI-compatible catalogues mix into the same `/models` response.
const NON_CHAT_MARKERS: &[&str] = &[
    "embed",
    "embedding",
    "tts",
    "whisper",
    "transcribe",
    "speech",
    "audio",
    "realtime",
    "dall-e",
    "dalle",
    "image",
    "stable-diffusion",
    "moderation",
    "rerank",
    "guard",
    "classify",
    "similarity",
    "clip",
    "bge-",
    "e5-",
    "voyage",
    "text-search",
    "codex-mini",
];

/// One model the provider serves.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelEntry {
    /// Model id exactly as the provider returns it.
    pub id: String,
    /// Provider-reported creation timestamp, when it publishes one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created: Option<i64>,
    /// Whether the id looks like it accepts image input.
    #[serde(default)]
    pub vision: bool,
    /// Live upstream targets the gateway reports for this id, when it does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live_targets: Option<u32>,
    /// Gateway routing priority, higher first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priority: Option<i32>,
    /// Gateway health label (`healthy`, `degraded`, ...).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub health: Option<String>,
}

impl ModelEntry {
    /// Build an entry, deriving the vision flag from the id.
    pub fn new(id: impl Into<String>, created: Option<i64>) -> Self {
        Self::listed(id, created, None, None, None)
    }

    /// Build an entry from a gateway listing, keeping its routing metadata.
    pub fn listed(
        id: impl Into<String>,
        created: Option<i64>,
        live_targets: Option<u32>,
        priority: Option<i32>,
        health: Option<String>,
    ) -> Self {
        let id = id.into();
        let vision = looks_like_vision_model(&id);
        ModelEntry {
            id,
            created,
            vision,
            live_targets,
            priority,
            health,
        }
    }

    /// Whether a gateway listing reports this id as currently servable.
    pub fn is_live(&self) -> bool {
        if self.live_targets.unwrap_or(0) == 0 {
            return false;
        }
        !matches!(
            self.health
                .as_deref()
                .map(str::to_ascii_lowercase)
                .as_deref(),
            Some("degraded" | "down" | "unhealthy" | "offline")
        )
    }
}

/// One provider's catalogue entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderModels {
    /// Provider id.
    pub provider: String,
    /// Unix seconds when the entry was fetched or last confirmed.
    pub fetched_at: i64,
    /// Endpoint the entry came from, or the reason it could not be fetched.
    #[serde(default)]
    pub source: String,
    /// Ranked models, newest first.
    #[serde(default)]
    pub models: Vec<ModelEntry>,
    /// Last refresh failure, kept alongside the previous models.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl ProviderModels {
    /// Whether the entry is younger than `ttl` at `now`.
    pub fn is_fresh(&self, now: i64, ttl: Duration) -> bool {
        if self.models.is_empty() {
            return false;
        }
        now.saturating_sub(self.fetched_at) <= ttl.as_secs() as i64
    }

    /// The best model in this entry, ranked for `vision_required`.
    pub fn best(&self, vision_required: bool) -> Option<&ModelEntry> {
        let ranked = rank_models(&self.models, vision_required);
        ranked.into_iter().next()
    }
}

/// The whole catalogue document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelCatalog {
    /// Document version.
    #[serde(default = "default_version")]
    pub version: u32,
    /// One entry per provider.
    #[serde(default)]
    pub providers: Vec<ProviderModels>,
}

fn default_version() -> u32 {
    CATALOG_VERSION
}

impl Default for ModelCatalog {
    fn default() -> Self {
        ModelCatalog {
            version: CATALOG_VERSION,
            providers: Vec::new(),
        }
    }
}

/// Where a resolved model came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelSource {
    /// An explicit model supplied by the caller.
    Explicit,
    /// The provider's environment override.
    Environment,
    /// A fresh catalogue entry.
    Discovered,
    /// The provider's static default, used when discovery is unavailable.
    Default,
}

impl ModelSource {
    /// Stable token for JSON and CLI output.
    pub fn as_str(self) -> &'static str {
        match self {
            ModelSource::Explicit => "explicit",
            ModelSource::Environment => "environment",
            ModelSource::Discovered => "discovered",
            ModelSource::Default => "default",
        }
    }
}

/// A resolved model and its provenance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolution {
    /// Model id to send to the provider.
    pub model: String,
    /// Why this model was chosen.
    pub source: ModelSource,
}

impl ModelCatalog {
    /// Default location: the environment override, else the relative path.
    ///
    /// Callers that know the install root (the CLI, the desktop host) join
    /// [`CATALOG_FILE`] onto it themselves.
    pub fn default_path() -> PathBuf {
        if let Ok(path) = std::env::var(CATALOG_PATH_ENV) {
            if !path.trim().is_empty() {
                return PathBuf::from(path);
            }
        }
        PathBuf::from(CATALOG_FILE)
    }

    /// Read the catalogue, falling back to the rotated backup and then to empty.
    pub fn load(path: &Path) -> Self {
        for candidate in [path.to_path_buf(), with_suffix(path, "bak")] {
            let Ok(text) = std::fs::read_to_string(&candidate) else {
                continue;
            };
            match serde_json::from_str::<ModelCatalog>(&text) {
                Ok(catalog) => return catalog,
                Err(error) => {
                    tracing::warn!(
                        "[AICatalog] ignoring unreadable catalogue {}: {error}",
                        candidate.display()
                    );
                }
            }
        }
        ModelCatalog::default()
    }

    /// Write the catalogue atomically, rotating the previous document to `.bak`.
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let backup = with_suffix(path, "bak");
        if path.exists() {
            let _ = std::fs::copy(path, &backup);
        }
        let temporary = with_suffix(path, "tmp");
        let body = serde_json::to_string_pretty(self)
            .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
        std::fs::write(&temporary, body)?;
        std::fs::rename(&temporary, path)
    }

    /// Entry for one provider, fresh or not.
    pub fn entry(&self, provider_id: &str) -> Option<&ProviderModels> {
        self.providers
            .iter()
            .find(|entry| entry.provider == provider_id)
    }

    /// Entry for one provider when it is younger than `ttl`.
    pub fn fresh_entry(
        &self,
        provider_id: &str,
        now: i64,
        ttl: Duration,
    ) -> Option<&ProviderModels> {
        self.entry(provider_id)
            .filter(|entry| entry.is_fresh(now, ttl))
    }

    /// Drop `bytes` of stale entries, keeping the document small.
    pub fn prune(&mut self, now: i64, max_age: Duration) {
        self.providers
            .retain(|entry| now.saturating_sub(entry.fetched_at) <= max_age.as_secs() as i64);
    }

    /// Refresh every provider that is not fresh, leaving failures recorded.
    ///
    /// A provider that fails keeps its previous models and gains an `error`, so a
    /// transient outage degrades to the last known catalogue instead of nothing.
    pub async fn refresh(
        &mut self,
        http: &reqwest::Client,
        configs: &[ByokConfig],
        now: i64,
        ttl: Duration,
    ) {
        for config in configs {
            let provider_id = config.provider_id();
            if self
                .entry(provider_id)
                .map(|entry| entry.is_fresh(now, ttl))
                .unwrap_or(false)
            {
                continue;
            }
            let previous = self.entry(provider_id).cloned();
            match config.list_models(http).await {
                Ok(models) => {
                    let mut entries: Vec<ModelEntry> = models
                        .into_iter()
                        .map(|id| ModelEntry::new(id, None))
                        .collect();
                    entries.sort_by(|left, right| left.id.cmp(&right.id));
                    entries.dedup_by(|left, right| left.id == right.id);
                    entries = rank_models(&entries, false).into_iter().cloned().collect();
                    self.set(ProviderModels {
                        provider: provider_id.to_string(),
                        fetched_at: now,
                        source: config.models_url(),
                        models: entries,
                        error: None,
                    });
                }
                Err(error) => {
                    tracing::warn!(
                        "[AICatalog] {provider_id} model discovery failed: {}",
                        summarise(&error, &config.api_key)
                    );
                    let mut entry = previous.unwrap_or(ProviderModels {
                        provider: provider_id.to_string(),
                        fetched_at: now,
                        source: config.models_url(),
                        models: Vec::new(),
                        error: None,
                    });
                    entry.error = Some(summarise(&error, &config.api_key));
                    self.set(entry);
                }
            }
        }
    }

    /// Refresh one gateway entry from `{base_url}/v1/models`.
    ///
    /// The listing is parsed with its routing metadata (`live_targets`,
    /// `priority`, `health`) so ranking prefers ids that are actually served. A
    /// fresh entry whose `source` matches the endpoint is left alone; a failed
    /// refresh keeps the previous models for the same endpoint and records the
    /// error. Returns `true` when the entry was fetched.
    pub async fn refresh_gateway(
        &mut self,
        http: &reqwest::Client,
        provider_id: &str,
        base_url: &str,
        token: &str,
        now: i64,
        ttl: Duration,
    ) -> bool {
        let url = models_url_for_base(base_url);
        if let Some(entry) = self.entry(provider_id) {
            if entry.is_fresh(now, ttl) && entry.source == url {
                return false;
            }
        }
        let previous = self
            .entry(provider_id)
            .filter(|entry| entry.source == url)
            .cloned();
        let mut request = http.get(&url).timeout(GATEWAY_TIMEOUT);
        if !token.trim().is_empty() {
            request = request.header("authorization", format!("Bearer {}", token.trim()));
        }
        let result = async {
            let response = request.send().await.map_err(AiError::Http)?;
            let status = response.status();
            let body = response.text().await.map_err(AiError::Http)?;
            if !status.is_success() {
                return Err(AiError::Status {
                    provider: "gateway",
                    status: status.as_u16(),
                    body: truncate(&body, MAX_ERROR_BODY),
                });
            }
            let value: serde_json::Value = serde_json::from_str(&body)?;
            Ok::<_, AiError>(parse_listing(&value))
        }
        .await;
        match result {
            Ok(entries) => {
                let mut entries: Vec<ModelEntry> = entries
                    .into_iter()
                    .filter(|entry| is_chat_model(&entry.id))
                    .collect();
                entries.sort_by(|left, right| left.id.cmp(&right.id));
                entries.dedup_by(|left, right| left.id == right.id);
                entries = rank_models(&entries, false).into_iter().cloned().collect();
                self.set(ProviderModels {
                    provider: provider_id.to_string(),
                    fetched_at: now,
                    source: url,
                    models: entries,
                    error: None,
                });
            }
            Err(error) => {
                tracing::warn!(
                    "[AICatalog] {provider_id} gateway discovery failed: {}",
                    summarise(&error, token)
                );
                let mut entry = previous.unwrap_or(ProviderModels {
                    provider: provider_id.to_string(),
                    fetched_at: now,
                    source: url,
                    models: Vec::new(),
                    error: None,
                });
                entry.error = Some(summarise(&error, token));
                self.set(entry);
            }
        }
        true
    }

    /// Insert or replace one provider entry.
    pub fn set(&mut self, entry: ProviderModels) {
        match self
            .providers
            .iter_mut()
            .find(|current| current.provider == entry.provider)
        {
            Some(current) => *current = entry,
            None => self.providers.push(entry),
        }
        self.providers
            .sort_by(|left, right| left.provider.cmp(&right.provider));
    }

    /// Resolve the model for `config`, following the documented precedence.
    ///
    /// `explicit` is a caller-supplied model (CLI flag, stored extension value);
    /// anything other than `auto` or an empty string wins outright.
    pub fn resolve(
        &self,
        config: &ByokConfig,
        explicit: Option<&str>,
        vision_required: bool,
        now: i64,
        ttl: Duration,
    ) -> Resolution {
        if let Some(model) = explicit.map(str::trim).filter(|model| !model.is_empty()) {
            if !model.eq_ignore_ascii_case("auto") {
                return Resolution {
                    model: model.to_string(),
                    source: ModelSource::Explicit,
                };
            }
        }
        let configured = config.model.trim();
        if !configured.is_empty()
            && !configured.eq_ignore_ascii_case("auto")
            && configured != config.provider.default_model
        {
            return Resolution {
                model: configured.to_string(),
                source: ModelSource::Environment,
            };
        }
        if let Some(entry) = self.fresh_entry(config.provider_id(), now, ttl) {
            if let Some(best) = entry.best(vision_required) {
                return Resolution {
                    model: best.id.clone(),
                    source: ModelSource::Discovered,
                };
            }
        }
        Resolution {
            model: config.provider.default_model.to_string(),
            source: ModelSource::Default,
        }
    }

    /// Resolve a model for `provider_id` from a fresh catalogue entry.
    ///
    /// Precedence: an explicit pin (non-empty, not `auto`), then `configured`
    /// (non-empty, not `auto`), then the best model in a fresh entry. Returns
    /// `None` when no model resolves — callers with no static default decline
    /// instead of sending a retired id.
    pub fn resolve_discovered(
        &self,
        provider_id: &str,
        explicit: Option<&str>,
        configured: &str,
        vision_required: bool,
        now: i64,
        ttl: Duration,
    ) -> Option<Resolution> {
        if let Some(model) = explicit.map(str::trim).filter(|model| !model.is_empty()) {
            if !model.eq_ignore_ascii_case("auto") {
                return Some(Resolution {
                    model: model.to_string(),
                    source: ModelSource::Explicit,
                });
            }
        }
        let configured = configured.trim();
        if !configured.is_empty() && !configured.eq_ignore_ascii_case("auto") {
            return Some(Resolution {
                model: configured.to_string(),
                source: ModelSource::Environment,
            });
        }
        let entry = self.fresh_entry(provider_id, now, ttl)?;
        let best = entry.best(vision_required)?;
        Some(Resolution {
            model: best.id.clone(),
            source: ModelSource::Discovered,
        })
    }
}

/// Rank entries best-first for a caller that needs (or does not need) vision.
///
/// The order is total and independent of the provider's own ordering: non-chat
/// families are removed, vision-capable entries come first when `vision_required`,
/// gateway priority when the listing reports it, then newer version tuples, then
/// the longer id (a more specific variant), then the id itself. A gateway
/// listing keeps only the ids it reports as live. Two runs over the same list
/// always produce the same winner.
pub fn rank_models(models: &[ModelEntry], vision_required: bool) -> Vec<&ModelEntry> {
    let gateway_listing = models.iter().any(|entry| entry.live_targets.is_some());
    let mut candidates: Vec<&ModelEntry> = models
        .iter()
        .filter(|entry| is_chat_model(&entry.id))
        .filter(|entry| !vision_required || entry.vision)
        .filter(|entry| !gateway_listing || entry.is_live())
        .collect();
    candidates.sort_by(|left, right| {
        let left_key = RankKey::of(left);
        let right_key = RankKey::of(right);
        right_key
            .priority
            .cmp(&left_key.priority)
            .then_with(|| right_key.version.cmp(&left_key.version))
            .then_with(|| right_key.specificity.cmp(&left_key.specificity))
            .then_with(|| left.id.cmp(&right.id))
    });
    candidates
}

/// Whether a model id belongs to a chat/vision family rather than an embedding,
/// speech, image-generation, moderation, or reranking endpoint.
pub fn is_chat_model(id: &str) -> bool {
    let lowered = id.to_ascii_lowercase();
    if lowered.is_empty() {
        return false;
    }
    !NON_CHAT_MARKERS
        .iter()
        .any(|marker| lowered.contains(marker))
}

/// Catalogue path for a caller that knows its install root.
pub fn catalog_path_in(root: &Path) -> PathBuf {
    if let Ok(path) = std::env::var(CATALOG_PATH_ENV) {
        if !path.trim().is_empty() {
            return PathBuf::from(path);
        }
    }
    root.join(CATALOG_FILE)
}

/// Listing endpoint for an OpenAI-compatible base URL or full chat endpoint.
pub fn models_url_for_base(base_url: &str) -> String {
    let trimmed = base_url.trim().trim_end_matches('/');
    if let Some(prefix) = trimmed.strip_suffix("/chat/completions") {
        return format!("{prefix}/models");
    }
    if trimmed.ends_with("/v1") {
        return format!("{trimmed}/models");
    }
    format!("{trimmed}/v1/models")
}

/// Parse an OpenAI-style `/models` payload, keeping gateway metadata when present.
pub fn parse_listing(value: &serde_json::Value) -> Vec<ModelEntry> {
    let Some(items) = value.get("data").and_then(serde_json::Value::as_array) else {
        return Vec::new();
    };
    let mut entries = Vec::new();
    for item in items {
        let Some(id) = item.get("id").and_then(serde_json::Value::as_str) else {
            continue;
        };
        if id.is_empty() {
            continue;
        }
        let created = item.get("created").and_then(serde_json::Value::as_i64);
        let live_targets = item
            .get("live_targets")
            .and_then(serde_json::Value::as_u64)
            .map(|value| value as u32);
        let priority = item
            .get("priority")
            .and_then(serde_json::Value::as_i64)
            .map(|value| value as i32);
        let health = item
            .get("health")
            .and_then(serde_json::Value::as_str)
            .map(str::to_string);
        entries.push(ModelEntry::listed(
            id,
            created,
            live_targets,
            priority,
            health,
        ));
    }
    entries
}

struct RankKey {
    priority: i32,
    version: Vec<u32>,
    specificity: usize,
}

impl RankKey {
    fn of(entry: &ModelEntry) -> Self {
        RankKey {
            priority: entry.priority.unwrap_or(i32::MIN),
            version: version_tuple(&entry.id),
            specificity: entry.id.len(),
        }
    }
}

/// All numeric groups in an id, in order, as a comparable tuple.
///
/// `claude-opus-5-5` becomes `[5, 5]`, `gpt-6.3` becomes `[6, 3]`, and
/// `gemini-3.5-flash-lite-0827` becomes `[3, 5, 827]`. Trailing date groups that
/// are four or more digits are ignored so a pinned snapshot does not outrank the
/// family it belongs to.
fn version_tuple(id: &str) -> Vec<u32> {
    let mut groups: Vec<u32> = Vec::new();
    let mut current = String::new();
    for character in id.chars() {
        if character.is_ascii_digit() {
            current.push(character);
        } else if !current.is_empty() {
            if let Ok(value) = current.parse::<u32>() {
                if !is_snapshot_group(&current) {
                    groups.push(value);
                }
            }
            current.clear();
        }
    }
    if !current.is_empty() {
        if let Ok(value) = current.parse::<u32>() {
            if !is_snapshot_group(&current) {
                groups.push(value);
            }
        }
    }
    groups.truncate(4);
    groups
}

/// Whether a numeric group is a snapshot or date suffix rather than a version.
///
/// `0827`, `1106` and `20240613` pin a build; they must not make an older family
/// outrank a newer one.
fn is_snapshot_group(group: &str) -> bool {
    group.len() >= 4 || (group.len() >= 3 && group.starts_with('0'))
}

/// Unix seconds now.
pub fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs() as i64)
        .unwrap_or(0)
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(".");
    name.push(suffix);
    PathBuf::from(name)
}

fn summarise(error: &AiError, api_key: &str) -> String {
    let text = redact(&error.to_string(), api_key);
    if text.chars().count() <= 200 {
        text
    } else {
        text.chars().take(200).collect::<String>() + "…"
    }
}

/// Remove credentials from an error body before it is logged or persisted.
///
/// Providers echo a masked form of the key they rejected, and a gateway may echo
/// the whole thing; the key itself and any `sk-`-style token are replaced so a
/// catalogue file can be shared without leaking one.
fn redact(text: &str, api_key: &str) -> String {
    let mut redacted = text.replace('\n', " ");
    let key = api_key.trim();
    if key.chars().count() >= 8 {
        redacted = redacted.replace(key, "<key>");
    }
    let mut output = String::with_capacity(redacted.len());
    let mut token = String::new();
    let flush = |token: &mut String, output: &mut String| {
        let is_secret = token.len() > 10
            && (token.starts_with("sk-")
                || token.starts_with("key-")
                || token.starts_with("gsk_")
                || token.starts_with("xai-")
                || token.starts_with("AIza"));
        if is_secret {
            output.push_str("<key>");
        } else {
            output.push_str(token);
        }
        token.clear();
    };
    for character in redacted.chars() {
        if character.is_ascii_alphanumeric() || matches!(character, '-' | '_' | '*') {
            token.push(character);
        } else {
            flush(&mut token, &mut output);
            output.push(character);
        }
    }
    flush(&mut token, &mut output);
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: &str) -> ModelEntry {
        ModelEntry::new(id, None)
    }

    fn ids(models: &[&ModelEntry]) -> Vec<String> {
        models.iter().map(|model| model.id.clone()).collect()
    }

    #[test]
    fn ranking_prefers_the_newest_family() {
        let models = vec![
            entry("gpt-5.4-legacy"),
            entry("gpt-6.1-terra"),
            entry("gpt-6.3-astra"),
            entry("gpt-6.3-sol"),
        ];
        let ranked = rank_models(&models, false);
        assert_eq!(
            ranked.first().map(|model| model.id.as_str()),
            Some("gpt-6.3-astra"),
            "6.3 outranks 6.1 and 5.4; the tie between the 6.3 pair breaks on the id"
        );
        let ranked_ids = ids(&ranked);
        assert_eq!(ranked_ids[0], "gpt-6.3-astra");
        assert_eq!(ranked_ids[1], "gpt-6.3-sol");
        assert_eq!(ranked_ids[2], "gpt-6.1-terra");
    }

    #[test]
    fn ranking_requires_vision_when_asked() {
        let models = vec![
            entry("gpt-6.3-astra"),
            entry("command-a-vision"),
            entry("grok-9"),
        ];
        let vision_only = rank_models(&models, true);
        assert!(
            vision_only.iter().all(|model| model.vision),
            "non-vision models are dropped entirely"
        );
        assert!(!vision_only.is_empty());
        let any = rank_models(&models, false);
        assert_eq!(any.len(), 3);
    }

    #[test]
    fn embeddings_and_speech_are_not_chat_models() {
        for id in [
            "text-embedding-3-large",
            "whisper-1",
            "tts-1-hd",
            "dall-e-3",
            "omni-moderation-latest",
            "rerank-v3",
            "bge-m3",
            "gpt-realtime-audio",
        ] {
            assert!(!is_chat_model(id), "{id} should be excluded");
        }
        for id in [
            "gpt-6.3-astra",
            "claude-opus-5-5",
            "gemini-4-carbon",
            "grok-4.7",
        ] {
            assert!(is_chat_model(id), "{id} should be allowed");
        }
    }

    #[test]
    fn snapshot_dates_do_not_outrank_families() {
        assert_eq!(version_tuple("gemini-3.5-flash-lite-0827"), vec![3, 5]);
        assert_eq!(version_tuple("claude-opus-5-5"), vec![5, 5]);
        assert_eq!(version_tuple("gpt-6.3"), vec![6, 3]);
        assert_eq!(version_tuple("command-a-vision"), Vec::<u32>::new());
        let models = vec![
            entry("gemini-3.5-flash-lite-0827"),
            entry("gemini-3.5-flash"),
            entry("gemini-2.5-pro"),
        ];
        let ranked = rank_models(&models, false);
        assert_eq!(ranked[0].id, "gemini-3.5-flash-lite-0827");
        assert_eq!(ranked[2].id, "gemini-2.5-pro");
    }

    #[test]
    fn ranking_is_deterministic_for_the_same_input() {
        let models: Vec<ModelEntry> = ["b-2.0", "a-2.0", "c-1.0", "d-2.0"]
            .iter()
            .map(|id| entry(id))
            .collect();
        let first = ids(&rank_models(&models, false));
        let mut shuffled = models.clone();
        shuffled.reverse();
        let second = ids(&rank_models(&shuffled, false));
        assert_eq!(
            first, second,
            "provider ordering must not decide the winner"
        );
    }

    #[test]
    fn the_catalogue_round_trips_and_rotates_a_backup() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("engine/registry/ai_models.json");
        let mut catalog = ModelCatalog::default();
        catalog.set(ProviderModels {
            provider: "openai".to_string(),
            fetched_at: 1_000,
            source: "https://api.openai.com/v1/models".to_string(),
            models: vec![entry("gpt-6.3-astra")],
            error: None,
        });
        catalog.save(&path).expect("save");
        assert!(path.exists());
        let reloaded = ModelCatalog::load(&path);
        assert_eq!(
            reloaded.entry("openai").map(|entry| entry.models.len()),
            Some(1)
        );

        catalog.set(ProviderModels {
            provider: "openai".to_string(),
            fetched_at: 2_000,
            source: "https://api.openai.com/v1/models".to_string(),
            models: vec![entry("gpt-6.4-astra")],
            error: None,
        });
        catalog.save(&path).expect("second save");
        assert!(
            with_suffix(&path, "bak").exists(),
            "previous document rotated"
        );
        assert_eq!(
            ModelCatalog::load(&path)
                .entry("openai")
                .map(|entry| entry.models[0].id.clone()),
            Some("gpt-6.4-astra".to_string())
        );
    }

    #[test]
    fn a_corrupt_document_falls_back_to_the_backup() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("ai_models.json");
        let backup = with_suffix(&path, "bak");
        std::fs::write(&path, "{ not json").expect("write");
        std::fs::write(
            &backup,
            r#"{"version":1,"providers":[{"provider":"openai","fetched_at":10,"source":"s","models":[{"id":"gpt-6.3-astra","vision":true}]}]}"#,
        )
        .expect("write backup");
        let catalog = ModelCatalog::load(&path);
        assert_eq!(
            catalog.entry("openai").map(|entry| entry.models.len()),
            Some(1)
        );
    }

    #[test]
    fn stale_entries_are_not_used() {
        let mut catalog = ModelCatalog::default();
        catalog.set(ProviderModels {
            provider: "openai".to_string(),
            fetched_at: 1_000,
            source: "s".to_string(),
            models: vec![entry("gpt-6.3-astra")],
            error: None,
        });
        let ttl = Duration::from_secs(60);
        assert!(catalog.fresh_entry("openai", 1_030, ttl).is_some());
        assert!(catalog.fresh_entry("openai", 1_100, ttl).is_none());
        assert!(!catalog.entry("openai").expect("entry").is_fresh(1_100, ttl));
    }

    #[test]
    fn resolution_follows_the_documented_precedence() {
        let provider = crate::ai::provider_by_id("openai").expect("openai");
        let mut catalog = ModelCatalog::default();
        catalog.set(ProviderModels {
            provider: "openai".to_string(),
            fetched_at: 1_000,
            source: "s".to_string(),
            models: vec![entry("gpt-6.3-astra"), entry("gpt-6.1-terra")],
            error: None,
        });
        let ttl = Duration::from_secs(600);
        let config = ByokConfig {
            provider,
            api_key: "k".to_string(),
            base_url: "https://api.openai.com/v1/chat/completions".to_string(),
            model: "auto".to_string(),
            api_version: None,
            account_id: None,
            region: None,
        };

        let explicit = catalog.resolve(&config, Some("my-model"), true, 1_010, ttl);
        assert_eq!(explicit.model, "my-model");
        assert_eq!(explicit.source, ModelSource::Explicit);

        let discovered = catalog.resolve(&config, None, true, 1_010, ttl);
        assert_eq!(discovered.model, "gpt-6.3-astra");
        assert_eq!(discovered.source, ModelSource::Discovered);

        let stale = catalog.resolve(&config, None, true, 9_999, ttl);
        assert_eq!(stale.model, provider.default_model);
        assert_eq!(stale.source, ModelSource::Default);

        let env = ByokConfig {
            model: "gpt-6.3-sol".to_string(),
            ..config
        };
        let from_env = catalog.resolve(&env, None, true, 1_010, ttl);
        assert_eq!(from_env.model, "gpt-6.3-sol");
        assert_eq!(from_env.source, ModelSource::Environment);

        let auto_explicit = catalog.resolve(&env, Some("auto"), true, 1_010, ttl);
        assert_eq!(
            auto_explicit.source,
            ModelSource::Environment,
            "an explicit `auto` defers to the configured resolution"
        );
    }

    fn serve_once(body: &'static str, status: u16) -> String {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().expect("addr").port();
        std::thread::spawn(move || {
            use std::io::{Read, Write};
            if let Ok((mut stream, _peer)) = listener.accept() {
                let mut buffer = [0u8; 2048];
                let _ = stream.read(&mut buffer);
                let response = format!(
                    "HTTP/1.1 {status} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(response.as_bytes());
                let _ = stream.flush();
            }
        });
        format!("http://127.0.0.1:{port}/v1/chat/completions")
    }

    #[tokio::test]
    async fn refresh_stores_the_live_catalogue() {
        let base_url = serve_once(
            r#"{"data":[{"id":"text-embedding-3-large"},{"id":"gpt-6.1-terra"},{"id":"gpt-6.3-astra"}]}"#,
            200,
        );
        let provider = crate::ai::provider_by_id("openai").expect("openai");
        let config = ByokConfig {
            provider,
            api_key: "k".to_string(),
            base_url,
            model: "auto".to_string(),
            api_version: None,
            account_id: None,
            region: None,
        };
        let http = reqwest::Client::new();
        let mut catalog = ModelCatalog::default();
        catalog
            .refresh(
                &http,
                std::slice::from_ref(&config),
                5_000,
                Duration::from_secs(60),
            )
            .await;
        let entry = catalog.entry("openai").expect("entry");
        assert!(entry.error.is_none(), "unexpected error: {:?}", entry.error);
        assert_eq!(entry.fetched_at, 5_000);
        let ranked: Vec<&str> = entry.models.iter().map(|model| model.id.as_str()).collect();
        assert_eq!(ranked, vec!["gpt-6.3-astra", "gpt-6.1-terra"]);
        assert!(
            !ranked.contains(&"text-embedding-3-large"),
            "non-chat families are dropped at discovery time"
        );
    }

    #[tokio::test]
    async fn a_failed_refresh_keeps_the_previous_models() {
        let base_url = serve_once(r#"{"error":"unauthorized"}"#, 401);
        let provider = crate::ai::provider_by_id("openai").expect("openai");
        let config = ByokConfig {
            provider,
            api_key: "k".to_string(),
            base_url,
            model: "auto".to_string(),
            api_version: None,
            account_id: None,
            region: None,
        };
        let http = reqwest::Client::new();
        let mut catalog = ModelCatalog::default();
        catalog.set(ProviderModels {
            provider: "openai".to_string(),
            fetched_at: 1,
            source: "old".to_string(),
            models: vec![entry("gpt-6.1-terra")],
            error: None,
        });
        catalog
            .refresh(
                &http,
                std::slice::from_ref(&config),
                5_000,
                Duration::from_secs(60),
            )
            .await;
        let entry = catalog.entry("openai").expect("entry");
        assert!(entry.error.is_some(), "the failure is recorded");
        assert_eq!(
            entry.models.first().map(|model| model.id.as_str()),
            Some("gpt-6.1-terra"),
            "the last known catalogue survives a failed refresh"
        );
        assert_eq!(entry.fetched_at, 1, "a failure does not refresh the clock");
    }

    #[tokio::test]
    async fn a_provider_without_a_listing_endpoint_records_that() {
        let provider = crate::ai::provider_by_id("bedrock").expect("bedrock");
        let config = ByokConfig {
            provider,
            api_key: "k".to_string(),
            base_url: provider.default_base_url.to_string(),
            model: "auto".to_string(),
            api_version: None,
            account_id: None,
            region: Some("us-east-1".to_string()),
        };
        let http = reqwest::Client::new();
        let mut catalog = ModelCatalog::default();
        catalog
            .refresh(
                &http,
                std::slice::from_ref(&config),
                5_000,
                Duration::from_secs(60),
            )
            .await;
        let entry = catalog.entry("bedrock").expect("entry");
        assert!(entry.error.is_some());
        assert!(entry.models.is_empty());
    }

    #[test]
    fn gateway_ranking_prefers_live_vision_models_by_priority() {
        let models = vec![
            ModelEntry::listed(
                "obscure/fine-tune-9",
                None,
                Some(0),
                Some(99),
                Some("healthy".to_string()),
            ),
            ModelEntry::listed(
                "openai/gpt-oss-20b",
                None,
                Some(1),
                Some(90),
                Some("healthy".to_string()),
            ),
            ModelEntry::listed(
                "qwen/qwen3.8-27b",
                None,
                Some(1),
                Some(87),
                Some("healthy".to_string()),
            ),
            ModelEntry::listed(
                "gemini-4-carbon",
                None,
                Some(1),
                Some(30),
                Some("healthy".to_string()),
            ),
            ModelEntry::listed(
                "degraded/model",
                None,
                Some(1),
                Some(95),
                Some("degraded".to_string()),
            ),
            ModelEntry::listed("tier1/model", None, None, None, Some("healthy".to_string())),
        ];
        let ranked = rank_models(&models, true);
        assert_eq!(
            ids(&ranked),
            vec!["qwen/qwen3.8-27b", "gemini-4-carbon"],
            "only live vision models survive, highest priority first"
        );
    }

    #[test]
    fn parse_listing_keeps_gateway_metadata() {
        let payload: serde_json::Value = serde_json::from_str(
            r#"{"data":[
                {"id":"qwen/qwen3.8-27b","created":123,"live_targets":1,"priority":87,"health":"healthy"},
                {"id":"tier1/model","tier":"tier1"}
            ]}"#,
        )
        .expect("payload");
        let entries = parse_listing(&payload);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].id, "qwen/qwen3.8-27b");
        assert_eq!(entries[0].created, Some(123));
        assert_eq!(entries[0].live_targets, Some(1));
        assert_eq!(entries[0].priority, Some(87));
        assert_eq!(entries[0].health.as_deref(), Some("healthy"));
        assert!(entries[0].vision);
        assert_eq!(entries[1].live_targets, None);
        assert!(!entries[1].vision);
    }

    #[test]
    fn models_url_for_base_accepts_a_base_or_full_endpoint() {
        assert_eq!(
            models_url_for_base("http://127.0.0.1:16384"),
            "http://127.0.0.1:16384/v1/models"
        );
        assert_eq!(
            models_url_for_base("http://127.0.0.1:16384/"),
            "http://127.0.0.1:16384/v1/models"
        );
        assert_eq!(
            models_url_for_base("http://127.0.0.1:16384/v1"),
            "http://127.0.0.1:16384/v1/models"
        );
        assert_eq!(
            models_url_for_base("http://127.0.0.1:16384/v1/chat/completions"),
            "http://127.0.0.1:16384/v1/models"
        );
    }

    #[tokio::test]
    async fn refresh_gateway_stores_live_models_and_skips_fresh_entries() {
        let base_url = serve_once(
            r#"{"data":[
                {"id":"openai/gpt-oss-20b","live_targets":1,"priority":90,"health":"healthy"},
                {"id":"qwen/qwen3.8-27b","live_targets":1,"priority":87,"health":"healthy"},
                {"id":"tier1/model","tier":"tier1","health":"healthy"}
            ]}"#,
            200,
        );
        let base = base_url.trim_end_matches("/v1/chat/completions");
        let http = reqwest::Client::new();
        let mut catalog = ModelCatalog::default();
        assert!(
            catalog
                .refresh_gateway(&http, OCR_CONFIRM_PROVIDER, base, "key", 5_000, DEFAULT_TTL)
                .await
        );
        let entry = catalog.entry(OCR_CONFIRM_PROVIDER).expect("entry");
        assert!(entry.error.is_none(), "unexpected error: {:?}", entry.error);
        assert_eq!(entry.source, format!("{base}/v1/models"));
        let ranked: Vec<&str> = entry.models.iter().map(|model| model.id.as_str()).collect();
        assert_eq!(ranked, vec!["openai/gpt-oss-20b", "qwen/qwen3.8-27b"]);
        assert!(
            !catalog
                .refresh_gateway(&http, OCR_CONFIRM_PROVIDER, base, "key", 5_010, DEFAULT_TTL)
                .await,
            "a fresh entry for the same endpoint is not fetched again"
        );
    }

    #[tokio::test]
    async fn a_failed_gateway_refresh_keeps_the_previous_models() {
        let base_url = serve_once(r#"{"error":"unauthorized"}"#, 401);
        let base = base_url.trim_end_matches("/v1/chat/completions");
        let http = reqwest::Client::new();
        let mut catalog = ModelCatalog::default();
        catalog.set(ProviderModels {
            provider: OCR_CONFIRM_PROVIDER.to_string(),
            fetched_at: 1,
            source: format!("{base}/v1/models"),
            models: vec![entry("qwen/qwen3.8-27b")],
            error: None,
        });
        catalog
            .refresh_gateway(
                &http,
                OCR_CONFIRM_PROVIDER,
                base,
                "key",
                100_000,
                DEFAULT_TTL,
            )
            .await;
        let entry = catalog.entry(OCR_CONFIRM_PROVIDER).expect("entry");
        assert!(entry.error.is_some());
        assert_eq!(
            entry.models.first().map(|model| model.id.as_str()),
            Some("qwen/qwen3.8-27b")
        );
        assert_eq!(entry.fetched_at, 1);
    }

    #[test]
    fn resolve_discovered_returns_none_without_a_fresh_entry() {
        let catalog = ModelCatalog::default();
        assert!(catalog
            .resolve_discovered(OCR_CONFIRM_PROVIDER, None, "", true, 1_000, DEFAULT_TTL)
            .is_none());
    }

    #[test]
    fn resolve_discovered_prefers_explicit_and_configured_pins() {
        let mut catalog = ModelCatalog::default();
        catalog.set(ProviderModels {
            provider: OCR_CONFIRM_PROVIDER.to_string(),
            fetched_at: 1_000,
            source: "http://127.0.0.1:16384/v1/models".to_string(),
            models: vec![ModelEntry::listed(
                "qwen/qwen3.8-27b",
                None,
                Some(1),
                Some(87),
                Some("healthy".to_string()),
            )],
            error: None,
        });
        let explicit = catalog
            .resolve_discovered(
                OCR_CONFIRM_PROVIDER,
                Some("pinned/model"),
                "",
                true,
                1_010,
                DEFAULT_TTL,
            )
            .expect("explicit");
        assert_eq!(explicit.model, "pinned/model");
        assert_eq!(explicit.source, ModelSource::Explicit);

        let configured = catalog
            .resolve_discovered(
                OCR_CONFIRM_PROVIDER,
                None,
                "env/model",
                true,
                1_010,
                DEFAULT_TTL,
            )
            .expect("configured");
        assert_eq!(configured.model, "env/model");
        assert_eq!(configured.source, ModelSource::Environment);

        let discovered = catalog
            .resolve_discovered(OCR_CONFIRM_PROVIDER, None, "", true, 1_010, DEFAULT_TTL)
            .expect("discovered");
        assert_eq!(discovered.model, "qwen/qwen3.8-27b");
        assert_eq!(discovered.source, ModelSource::Discovered);

        assert!(catalog
            .resolve_discovered(OCR_CONFIRM_PROVIDER, None, "", true, 100_000, DEFAULT_TTL)
            .is_none());
    }
}
