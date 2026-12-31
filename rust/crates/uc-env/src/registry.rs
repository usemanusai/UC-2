//! The external solver registry.
//!
//! The built-in catalogue in [`crate::solvers`] is compiled in, which is right
//! for the six store extensions and the two local records (the capture suite
//! and the inpainting slider) but wrong for anything that changes without a
//! release. This module reads the catalogue
//! published by `usemanusai/uc-solver-registry` and merges it over the built-in
//! records, so an extension can be added, updated, or removed by a pull request
//! in that repository instead of a rebuild here.
//!
//! Three source kinds are understood, and only one of them is a store:
//!
//! * `store` — a Chrome Web Store ID, downloaded from the store update endpoint.
//! * `artifact` — a direct HTTPS URL with a pinned SHA-256, so a private
//!   extension can ship from a GitHub release, an object store, or any other
//!   host without a store listing.
//! * `local` — an unpacked directory on this machine.
//!
//! Records are installed once per process and leaked, because the catalogue is
//! process-lifetime data and [`crate::solvers::SolverExtension`] is built from
//! `&'static` slices. Leaking a handful of records at startup is the honest way
//! to keep that type without threading an arena through every caller.
//!
//! Nothing here trusts the index blindly: the schema version, the record count,
//! every capability name, and the coherence rules the registry's own CI enforces
//! are re-checked here, so a hand-edited or truncated file is rejected rather
//! than half-installed.

use std::path::Path;
use std::sync::OnceLock;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::solvers::{
    BundlePatch, SolverArtifact, SolverCapability, SolverExtension, SolverPackageFormat,
    SolverSecretField, SOLVERS,
};

/// Environment variable naming the registry to load: an HTTPS URL or a path.
pub const REGISTRY_ENV: &str = "UC_SOLVER_REGISTRY";

/// Set to `1` to skip the network entirely and use the built-in catalogue.
pub const REGISTRY_OFFLINE_ENV: &str = "UC_SOLVER_REGISTRY_OFFLINE";

/// The published catalogue, used when [`REGISTRY_ENV`] is unset.
pub const DEFAULT_REGISTRY_URL: &str =
    "https://raw.githubusercontent.com/usemanusai/uc-solver-registry/main/registry/index.json";

/// The only index schema this build understands.
pub const REGISTRY_SCHEMA_VERSION: u32 = 1;

/// Deadline for fetching the index.
pub const REGISTRY_FETCH_TIMEOUT_SECS: u64 = 20;

/// What a record is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RegistryKind {
    /// Fills or clears a challenge.
    Solver,
    /// Reports page state and never fills.
    Capture,
}

/// Where the extension comes from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum RegistrySource {
    /// A Chrome Web Store listing.
    Store {
        /// The 32-character store ID.
        id: String,
        /// Listing URL; derived from the ID when absent.
        #[serde(default)]
        url: Option<String>,
    },
    /// An unpacked directory on this machine.
    Local {
        /// Directory, with `%USERPROFILE%` or `~` expanded at resolve time.
        path: String,
    },
    /// A hosted package with a pinned digest.
    Artifact {
        /// Direct HTTPS download.
        url: String,
        /// Lowercase hex SHA-256 of the package.
        sha256: String,
        /// `crx` or `zip`.
        format: ArtifactFormat,
        /// Expected size, when the record states one.
        #[serde(default)]
        size_bytes: Option<u64>,
    },
}

/// Package format for an [`RegistrySource::Artifact`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArtifactFormat {
    /// A signed Chrome package.
    Crx,
    /// An unpacked extension archive.
    Zip,
}

/// One literal rewrite applied to a packaged bundle at unpack time.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegistryPatch {
    /// Literal to find.
    pub find: String,
    /// Replacement.
    pub replace: String,
    /// Why the rewrite exists.
    pub label: String,
}

/// One extension record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegistryExtension {
    /// Stable identifier, unique across the registry.
    pub slug: String,
    /// Human name.
    pub name: String,
    /// Version this record describes.
    pub version: String,
    /// What the record is for.
    pub kind: RegistryKind,
    /// Where the extension comes from.
    pub source: RegistrySource,
    /// What the extension can do.
    #[serde(default)]
    pub capabilities: Vec<String>,
    /// Rotation preference; lower is attempted first.
    pub priority: u16,
    /// Host suffixes the extension works on; empty means every host.
    #[serde(default)]
    pub host_patterns: Vec<String>,
    /// Operator-provided values the extension cannot run without.
    #[serde(default)]
    pub secret_fields: Vec<String>,
    /// Rewrites applied to the bundled JavaScript at unpack time.
    #[serde(default)]
    pub bundle_patches: Vec<RegistryPatch>,
    /// Why the extension sits at this position.
    pub notes: String,
    /// Who owns the record.
    #[serde(default)]
    pub maintainer: Option<String>,
    /// Oldest UC-2 release that understands the record.
    #[serde(default)]
    pub min_uc_version: Option<String>,
}

/// The composed catalogue.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegistryIndex {
    /// Index schema version.
    pub schema_version: u32,
    /// When the index was built.
    pub generated_at: String,
    /// Number of records; must match `extensions`.
    pub count: usize,
    /// The records.
    pub extensions: Vec<RegistryExtension>,
}

/// Why a registry could not be loaded or installed.
#[derive(Debug, thiserror::Error)]
pub enum RegistryError {
    /// The index could not be read.
    #[error("registry {source_name} could not be read: {message}")]
    Read {
        /// Where it came from.
        source_name: String,
        /// What went wrong.
        message: String,
    },
    /// The index does not parse.
    #[error("registry does not parse: {0}")]
    Parse(String),
    /// The index is a version this build does not understand.
    #[error("registry schema version {found} is not supported (this build reads {expected})")]
    SchemaVersion {
        /// Version in the file.
        found: u32,
        /// Version this build reads.
        expected: u32,
    },
    /// A record is not coherent.
    #[error("registry record '{slug}' is invalid: {message}")]
    Record {
        /// The offending record.
        slug: String,
        /// What is wrong.
        message: String,
    },
    /// The index is internally inconsistent.
    #[error("registry is inconsistent: {0}")]
    Inconsistent(String),
}

static INSTALLED: OnceLock<Vec<&'static SolverExtension>> = OnceLock::new();

/// The records installed from the registry, empty until [`install`] runs.
pub fn installed() -> &'static [&'static SolverExtension] {
    INSTALLED.get().map(Vec::as_slice).unwrap_or(&[])
}

/// True once a registry has been installed.
pub fn is_installed() -> bool {
    INSTALLED.get().is_some()
}

/// The built-in catalogue merged with whatever the registry installed.
///
/// A registry record replaces a built-in one with the same slug, so the registry
/// can correct a version or a priority without a release. The result is ordered
/// by priority, then slug, so rotation is deterministic.
pub fn catalogue() -> Vec<&'static SolverExtension> {
    let mut merged: Vec<&'static SolverExtension> = Vec::new();
    for solver in installed() {
        merged.push(*solver);
    }
    for solver in SOLVERS.iter() {
        if merged.iter().any(|existing| existing.slug == solver.slug) {
            continue;
        }
        merged.push(solver);
    }
    merged.sort_by(|left, right| {
        left.priority
            .cmp(&right.priority)
            .then_with(|| left.slug.cmp(right.slug))
    });
    merged
}

/// Look a record up by slug across the registry and the built-in catalogue.
pub fn catalogue_by_slug(slug: &str) -> Option<&'static SolverExtension> {
    installed()
        .iter()
        .find(|solver| solver.slug == slug)
        .copied()
        .or_else(|| SOLVERS.iter().find(|solver| solver.slug == slug))
}

/// Look a record up by store ID across the registry and the built-in catalogue.
pub fn catalogue_by_id(id: &str) -> Option<&'static SolverExtension> {
    if id.is_empty() {
        return None;
    }
    installed()
        .iter()
        .find(|solver| solver.id == id)
        .copied()
        .or_else(|| SOLVERS.iter().find(|solver| solver.id == id))
}

/// Parse and check an index.
pub fn parse_index(raw: &str) -> Result<RegistryIndex, RegistryError> {
    let index: RegistryIndex =
        serde_json::from_str(raw).map_err(|error| RegistryError::Parse(error.to_string()))?;
    validate_index(&index)?;
    Ok(index)
}

/// Check an index against the rules the registry's own CI enforces.
pub fn validate_index(index: &RegistryIndex) -> Result<(), RegistryError> {
    if index.schema_version != REGISTRY_SCHEMA_VERSION {
        return Err(RegistryError::SchemaVersion {
            found: index.schema_version,
            expected: REGISTRY_SCHEMA_VERSION,
        });
    }
    if index.count != index.extensions.len() {
        return Err(RegistryError::Inconsistent(format!(
            "count says {} but the file holds {} records",
            index.count,
            index.extensions.len()
        )));
    }

    let mut slugs: Vec<&str> = Vec::new();
    let mut priorities: Vec<(u16, &str)> = Vec::new();
    for record in &index.extensions {
        if record.slug.trim().is_empty() {
            return Err(RegistryError::Record {
                slug: record.slug.clone(),
                message: "slug is empty".to_string(),
            });
        }
        if slugs.contains(&record.slug.as_str()) {
            return Err(RegistryError::Inconsistent(format!(
                "slug '{}' appears twice",
                record.slug
            )));
        }
        slugs.push(&record.slug);

        if let Some((_, other)) = priorities
            .iter()
            .find(|(priority, _)| *priority == record.priority)
        {
            return Err(RegistryError::Record {
                slug: record.slug.clone(),
                message: format!(
                    "priority {} is already used by '{other}'; rotation order must be unambiguous",
                    record.priority
                ),
            });
        }
        priorities.push((record.priority, &record.slug));

        if record.capabilities.is_empty() {
            return Err(RegistryError::Record {
                slug: record.slug.clone(),
                message: "claims no capability".to_string(),
            });
        }
        for capability in &record.capabilities {
            let parsed = SolverCapability::parse(capability);
            if parsed.is_none() {
                return Err(RegistryError::Record {
                    slug: record.slug.clone(),
                    message: format!("unknown capability '{capability}'"),
                });
            }
            let parsed = parsed.expect("checked above");
            let solver_only = !matches!(
                parsed,
                SolverCapability::Capture | SolverCapability::Detection
            );
            if record.kind == RegistryKind::Capture && solver_only {
                return Err(RegistryError::Record {
                    slug: record.slug.clone(),
                    message: format!(
                        "a capture record cannot claim '{capability}'; it reports page state and never solves a challenge"
                    ),
                });
            }
            if record.kind == RegistryKind::Solver && parsed == SolverCapability::Capture {
                return Err(RegistryError::Record {
                    slug: record.slug.clone(),
                    message: "a solver record cannot claim capture".to_string(),
                });
            }
        }
        for field in &record.secret_fields {
            if SolverSecretField::parse(field).is_none() {
                return Err(RegistryError::Record {
                    slug: record.slug.clone(),
                    message: format!("unknown secret field '{field}'"),
                });
            }
        }
        if !record.bundle_patches.is_empty()
            && matches!(record.source, RegistrySource::Local { .. })
        {
            return Err(RegistryError::Record {
                slug: record.slug.clone(),
                message: "bundle patches only apply to a packaged source".to_string(),
            });
        }
        for host in &record.host_patterns {
            if host.contains(':') || host.contains('/') {
                return Err(RegistryError::Record {
                    slug: record.slug.clone(),
                    message: format!("host pattern '{host}' must be a bare host suffix"),
                });
            }
        }
        if let RegistrySource::Store { id, .. } = &record.source {
            if id.len() != 32 || !id.chars().all(|ch| ('a'..='p').contains(&ch)) {
                return Err(RegistryError::Record {
                    slug: record.slug.clone(),
                    message: format!("store id '{id}' is not 32 characters from a to p"),
                });
            }
        }
        if let RegistrySource::Artifact { url, sha256, .. } = &record.source {
            if !url.starts_with("https://") {
                return Err(RegistryError::Record {
                    slug: record.slug.clone(),
                    message: format!("artifact url '{url}' is not https"),
                });
            }
            if sha256.len() != 64 || !sha256.chars().all(|ch| ch.is_ascii_hexdigit()) {
                return Err(RegistryError::Record {
                    slug: record.slug.clone(),
                    message: "artifact sha256 is not 64 hex characters".to_string(),
                });
            }
        }
    }

    Ok(())
}

/// Read an index from a path or an HTTPS URL.
pub fn load(source: &str) -> Result<RegistryIndex, RegistryError> {
    let raw = if source.starts_with("https://") || source.starts_with("http://") {
        fetch(source)?
    } else {
        std::fs::read_to_string(Path::new(source)).map_err(|error| RegistryError::Read {
            source_name: source.to_string(),
            message: error.to_string(),
        })?
    };
    parse_index(&raw)
}

fn fetch(url: &str) -> Result<String, RegistryError> {
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(REGISTRY_FETCH_TIMEOUT_SECS))
        .build()
        .map_err(|error| RegistryError::Read {
            source_name: url.to_string(),
            message: error.to_string(),
        })?;
    let response = client
        .get(url)
        .header("accept", "application/json")
        .send()
        .map_err(|error| RegistryError::Read {
            source_name: url.to_string(),
            message: error.to_string(),
        })?;
    if !response.status().is_success() {
        return Err(RegistryError::Read {
            source_name: url.to_string(),
            message: format!("HTTP {}", response.status()),
        });
    }
    response.text().map_err(|error| RegistryError::Read {
        source_name: url.to_string(),
        message: error.to_string(),
    })
}

/// Read an index from a path or an HTTPS URL, without blocking the runtime.
///
/// The blocking [`load`] is right for the CLI, which owns its thread. A caller
/// inside a tokio runtime must use this one: `reqwest::blocking` builds its own
/// runtime, and doing that from inside another one deadlocks.
pub async fn load_async(source: &str) -> Result<RegistryIndex, RegistryError> {
    let raw = if source.starts_with("https://") || source.starts_with("http://") {
        fetch_async(source).await?
    } else {
        tokio::fs::read_to_string(Path::new(source))
            .await
            .map_err(|error| RegistryError::Read {
                source_name: source.to_string(),
                message: error.to_string(),
            })?
    };
    parse_index(&raw)
}

async fn fetch_async(url: &str) -> Result<String, RegistryError> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(REGISTRY_FETCH_TIMEOUT_SECS))
        .build()
        .map_err(|error| RegistryError::Read {
            source_name: url.to_string(),
            message: error.to_string(),
        })?;
    let response = client
        .get(url)
        .header("accept", "application/json")
        .send()
        .await
        .map_err(|error| RegistryError::Read {
            source_name: url.to_string(),
            message: error.to_string(),
        })?;
    if !response.status().is_success() {
        return Err(RegistryError::Read {
            source_name: url.to_string(),
            message: format!("HTTP {}", response.status()),
        });
    }
    response.text().await.map_err(|error| RegistryError::Read {
        source_name: url.to_string(),
        message: error.to_string(),
    })
}

/// [`install_configured`] for a caller inside a tokio runtime.
pub async fn install_configured_async() -> Result<usize, RegistryError> {
    match configured_source() {
        Some(source) => {
            let index = load_async(&source).await?;
            install(&index)
        }
        None => Ok(0),
    }
}

/// Where to load the registry from, or `None` when it is switched off.
pub fn configured_source() -> Option<String> {
    if let Ok(value) = std::env::var(REGISTRY_OFFLINE_ENV) {
        let trimmed = value.trim();
        if !trimmed.is_empty() && trimmed != "0" && !trimmed.eq_ignore_ascii_case("false") {
            return None;
        }
    }
    match std::env::var(REGISTRY_ENV) {
        Ok(value) if !value.trim().is_empty() => Some(value.trim().to_string()),
        _ => Some(DEFAULT_REGISTRY_URL.to_string()),
    }
}

/// Load the configured registry and install it.
///
/// Returns the number of records installed. A registry that cannot be reached
/// or does not validate is reported and the built-in catalogue is left in
/// place — a network failure must not stop a run.
pub fn install_configured() -> Result<usize, RegistryError> {
    match configured_source() {
        Some(source) => {
            let index = load(&source)?;
            install(&index)
        }
        None => Ok(0),
    }
}

/// Install an index, replacing whatever was installed before.
///
/// The first call wins: a second call returns the count already installed, so a
/// caller cannot end up with two catalogues.
pub fn install(index: &RegistryIndex) -> Result<usize, RegistryError> {
    validate_index(index)?;
    if let Some(existing) = INSTALLED.get() {
        return Ok(existing.len());
    }
    let records: Vec<&'static SolverExtension> = index
        .extensions
        .iter()
        .map(to_static)
        .collect::<Result<_, _>>()?;
    let count = records.len();
    let _ = INSTALLED.set(records);
    Ok(count)
}

/// Convert one record into the catalogue type, leaking its strings.
fn to_static(record: &RegistryExtension) -> Result<&'static SolverExtension, RegistryError> {
    let capabilities: Vec<SolverCapability> = record
        .capabilities
        .iter()
        .map(|name| {
            SolverCapability::parse(name).ok_or_else(|| RegistryError::Record {
                slug: record.slug.clone(),
                message: format!("unknown capability '{name}'"),
            })
        })
        .collect::<Result<_, _>>()?;
    let secret_fields: Vec<SolverSecretField> = record
        .secret_fields
        .iter()
        .map(|name| {
            SolverSecretField::parse(name).ok_or_else(|| RegistryError::Record {
                slug: record.slug.clone(),
                message: format!("unknown secret field '{name}'"),
            })
        })
        .collect::<Result<_, _>>()?;

    let (id, store_url, local_path, artifact) = match &record.source {
        RegistrySource::Store { id, url } => {
            let listing = url
                .clone()
                .unwrap_or_else(|| format!("https://chromewebstore.google.com/detail/{id}"));
            (leak(&id.clone()), leak(&listing), None, None)
        }
        RegistrySource::Local { path } => (leak(""), leak(""), Some(leak(path)), None),
        RegistrySource::Artifact {
            url,
            sha256,
            format,
            ..
        } => (
            leak(""),
            leak(url),
            None,
            Some(SolverArtifact {
                url: leak(url),
                sha256: leak(sha256),
                format: match format {
                    ArtifactFormat::Crx => SolverPackageFormat::Crx,
                    ArtifactFormat::Zip => SolverPackageFormat::Zip,
                },
            }),
        ),
    };

    let patches: Vec<BundlePatch> = record
        .bundle_patches
        .iter()
        .map(|patch| BundlePatch {
            find: leak(&patch.find),
            replace: leak(&patch.replace),
            label: leak(&patch.label),
        })
        .collect();

    let solver = SolverExtension {
        id,
        slug: leak(&record.slug),
        name: leak(&record.name),
        store_url,
        version: leak(&record.version),
        fragments: &[],
        capabilities: capabilities.leak(),
        priority: record.priority,
        host_patterns: record
            .host_patterns
            .iter()
            .map(|host| leak(host))
            .collect::<Vec<_>>()
            .leak(),
        secret_fields: secret_fields.leak(),
        bundle_patches: patches.leak(),
        local_path,
        artifact,
        notes: leak(&record.notes),
    };
    Ok(Box::leak(Box::new(solver)))
}

fn leak(value: &str) -> &'static str {
    Box::leak(value.to_string().into_boxed_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(slug: &str, priority: u16) -> RegistryExtension {
        RegistryExtension {
            slug: slug.to_string(),
            name: format!("{slug} name"),
            version: "1.0.0".to_string(),
            kind: RegistryKind::Solver,
            source: RegistrySource::Store {
                id: "a".repeat(32),
                url: None,
            },
            capabilities: vec!["image_text".to_string()],
            priority,
            host_patterns: Vec::new(),
            secret_fields: Vec::new(),
            bundle_patches: Vec::new(),
            notes: "test".to_string(),
            maintainer: None,
            min_uc_version: None,
        }
    }

    fn index(records: Vec<RegistryExtension>) -> RegistryIndex {
        RegistryIndex {
            schema_version: REGISTRY_SCHEMA_VERSION,
            generated_at: "2026-01-01T00:00:00.000Z".to_string(),
            count: records.len(),
            extensions: records,
        }
    }

    #[test]
    fn a_coherent_index_validates() {
        assert!(validate_index(&index(vec![record("one", 10), record("two", 20)])).is_ok());
    }

    #[test]
    fn a_wrong_schema_version_is_refused() {
        let mut value = index(vec![record("one", 10)]);
        value.schema_version = 99;
        let error = validate_index(&value).unwrap_err();
        assert!(error.to_string().contains("schema version 99"));
    }

    #[test]
    fn a_count_that_disagrees_with_the_records_is_refused() {
        let mut value = index(vec![record("one", 10)]);
        value.count = 5;
        let error = validate_index(&value).unwrap_err();
        assert!(error.to_string().contains("count says 5"));
    }

    #[test]
    fn a_duplicate_slug_is_refused() {
        let error = validate_index(&index(vec![record("one", 10), record("one", 20)])).unwrap_err();
        assert!(error.to_string().contains("appears twice"));
    }

    #[test]
    fn a_duplicate_priority_is_refused() {
        let error = validate_index(&index(vec![record("one", 10), record("two", 10)])).unwrap_err();
        assert!(error
            .to_string()
            .contains("rotation order must be unambiguous"));
    }

    #[test]
    fn a_capture_record_cannot_claim_a_captcha_family() {
        let mut value = record("capture", 10);
        value.kind = RegistryKind::Capture;
        value.capabilities = vec!["capture".to_string(), "turnstile".to_string()];
        let error = validate_index(&index(vec![value])).unwrap_err();
        assert!(error.to_string().contains("cannot claim 'turnstile'"));
    }

    #[test]
    fn a_solver_cannot_claim_capture() {
        let mut value = record("solver", 10);
        value.capabilities = vec!["capture".to_string()];
        let error = validate_index(&index(vec![value])).unwrap_err();
        assert!(error.to_string().contains("cannot claim capture"));
    }

    #[test]
    fn an_unknown_capability_is_refused() {
        let mut value = record("solver", 10);
        value.capabilities = vec!["telepathy".to_string()];
        let error = validate_index(&index(vec![value])).unwrap_err();
        assert!(error.to_string().contains("unknown capability 'telepathy'"));
    }

    #[test]
    fn patches_on_a_local_source_are_refused() {
        let mut value = record("local", 10);
        value.source = RegistrySource::Local {
            path: "~/ext".to_string(),
        };
        value.bundle_patches = vec![RegistryPatch {
            find: "a".to_string(),
            replace: "b".to_string(),
            label: "c".to_string(),
        }];
        let error = validate_index(&index(vec![value])).unwrap_err();
        assert!(error
            .to_string()
            .contains("only apply to a packaged source"));
    }

    #[test]
    fn a_store_id_outside_the_alphabet_is_refused() {
        let mut value = record("store", 10);
        value.source = RegistrySource::Store {
            id: "z".repeat(32),
            url: None,
        };
        let error = validate_index(&index(vec![value])).unwrap_err();
        assert!(error.to_string().contains("32 characters from a to p"));
    }

    #[test]
    fn an_artifact_over_plain_http_is_refused() {
        let mut value = record("artifact", 10);
        value.source = RegistrySource::Artifact {
            url: "http://example.com/x.crx".to_string(),
            sha256: "a".repeat(64),
            format: ArtifactFormat::Crx,
            size_bytes: None,
        };
        let error = validate_index(&index(vec![value])).unwrap_err();
        assert!(error.to_string().contains("not https"));
    }

    #[test]
    fn an_artifact_without_a_digest_is_refused() {
        let mut value = record("artifact", 10);
        value.source = RegistrySource::Artifact {
            url: "https://example.com/x.crx".to_string(),
            sha256: "short".to_string(),
            format: ArtifactFormat::Crx,
            size_bytes: None,
        };
        let error = validate_index(&index(vec![value])).unwrap_err();
        assert!(error.to_string().contains("64 hex characters"));
    }

    #[test]
    fn a_host_pattern_that_is_a_url_is_refused() {
        let mut value = record("host", 10);
        value.host_patterns = vec!["https://example.com/login".to_string()];
        let error = validate_index(&index(vec![value])).unwrap_err();
        assert!(error.to_string().contains("bare host suffix"));
    }

    #[test]
    fn an_index_round_trips_through_json() {
        let value = index(vec![record("one", 10)]);
        let raw = serde_json::to_string(&value).expect("serialise");
        let parsed = parse_index(&raw).expect("parse");
        assert_eq!(parsed, value);
    }

    #[test]
    fn a_truncated_index_does_not_parse() {
        assert!(matches!(
            parse_index("{\"schema_version\":1"),
            Err(RegistryError::Parse(_))
        ));
    }

    #[test]
    fn the_catalogue_is_ordered_and_complete() {
        let merged = catalogue();
        assert_eq!(merged.len(), SOLVERS.len() + installed().len());
        let priorities: Vec<u16> = merged.iter().map(|solver| solver.priority).collect();
        let mut sorted = priorities.clone();
        sorted.sort_unstable();
        assert_eq!(priorities, sorted);
    }

    #[test]
    fn the_built_in_records_are_still_reachable() {
        assert!(catalogue_by_slug("rea-extractor").is_some());
        assert!(catalogue_by_id("ijmhjekchmipnifjiahkapifokdffffo").is_some());
        assert!(catalogue_by_id("").is_none());
        assert!(catalogue_by_slug("nope").is_none());
    }

    #[test]
    fn offline_switches_the_registry_off() {
        let original_offline = std::env::var(REGISTRY_OFFLINE_ENV).ok();
        let original_source = std::env::var(REGISTRY_ENV).ok();

        std::env::set_var(REGISTRY_OFFLINE_ENV, "1");
        assert!(configured_source().is_none());

        std::env::set_var(REGISTRY_OFFLINE_ENV, "0");
        std::env::remove_var(REGISTRY_ENV);
        assert_eq!(configured_source().as_deref(), Some(DEFAULT_REGISTRY_URL));

        std::env::set_var(REGISTRY_ENV, "  ./local-index.json  ");
        assert_eq!(configured_source().as_deref(), Some("./local-index.json"));

        match original_offline {
            Some(value) => std::env::set_var(REGISTRY_OFFLINE_ENV, value),
            None => std::env::remove_var(REGISTRY_OFFLINE_ENV),
        }
        match original_source {
            Some(value) => std::env::set_var(REGISTRY_ENV, value),
            None => std::env::remove_var(REGISTRY_ENV),
        }
    }

    #[tokio::test]
    async fn the_async_loader_reads_a_file() {
        let directory = tempfile::tempdir().expect("temp dir");
        let path = directory.path().join("index.json");
        let value = index(vec![record("one", 10)]);
        std::fs::write(&path, serde_json::to_string(&value).expect("serialise")).expect("write");
        let loaded = load_async(path.to_str().expect("utf-8 path"))
            .await
            .expect("load");
        assert_eq!(loaded, value);
    }

    #[tokio::test]
    async fn the_async_loader_reports_a_missing_file() {
        let error = load_async("./definitely-not-here-either.json")
            .await
            .unwrap_err();
        assert!(error
            .to_string()
            .contains("definitely-not-here-either.json"));
    }

    #[test]
    fn a_missing_file_is_reported_with_its_path() {
        let error = load("./definitely-not-here.json").unwrap_err();
        assert!(error.to_string().contains("definitely-not-here.json"));
    }
}
