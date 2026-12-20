//! Unpacked Chrome extension discovery, ID derivation, and profile seeding.
//!
//! Port of `session_isolation.py` (`seed_profile_for_extensions`,
//! `_collect_all_ext_dirs`, `get_extension_load_arg`) and the pre-launch half of
//! `extension_configurator.py` (`pin_extensions_in_preferences`,
//! `collect_ext_ids_from_dirs`).
//!
//! Chrome derives the ID of an unpacked extension from the directory it is
//! loaded from: SHA-256 over the absolute path (UTF-16LE on Windows, UTF-8
//! elsewhere), rendered as `a`–`p` for each hex nibble. Web Store downloads
//! carry the real ID in `_metadata/verified_contents.json` instead, and CRX
//! manifests can pin one with a `key` field; both take precedence so seeded
//! `Preferences` agree with the IDs Chrome will report after launch.

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

use crate::error::{EnvError, EnvResult};

/// Directories scanned for unpacked extensions, in precedence order.
pub const EXTENSION_ROOTS: [&str; 2] = ["_ext_unpacked", "chrome_extensions"];

/// How the host filesystem encodes a path before Chrome hashes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostPlatform {
    /// Windows hashes the path as UTF-16LE.
    Windows,
    /// Everything else hashes the path as UTF-8.
    Other,
}

impl HostPlatform {
    /// The platform this binary was built for.
    pub fn current() -> Self {
        if cfg!(windows) {
            HostPlatform::Windows
        } else {
            HostPlatform::Other
        }
    }
}

/// Result of seeding one session's `Preferences`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeedReport {
    /// Profile directory that received the file (`<data_dir>/<profile>`).
    pub profile_dir: PathBuf,
    /// Path of the written `Preferences` document.
    pub prefs_path: PathBuf,
    /// Extension IDs discovered for the seed, in discovery order.
    pub extension_ids: Vec<String>,
    /// Number of IDs pinned to the toolbar.
    pub pinned: usize,
    /// Whether the `Preferences` document was written successfully.
    pub prefs_written: bool,
}

/// Absolute, lexically normalized form of `path`.
///
/// Mirrors `os.path.abspath`: relative paths are joined onto the working
/// directory and `.`/`..` components are folded without touching the
/// filesystem, so the result matches the string Chrome hashes.
pub fn lexical_absolute(path: impl AsRef<Path>) -> PathBuf {
    let path = path.as_ref();
    let joined = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join(path)
    };
    let mut normalized = PathBuf::new();
    for component in joined.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                normalized.pop();
            }
            other => normalized.push(other.as_os_str()),
        }
    }
    normalized
}

/// Chrome's ID for an unpacked extension loaded from `abs_path`.
///
/// `uppercase` reproduces the `session_isolation` variant, which upper-cases
/// Windows paths before hashing; the `extension_configurator` variant hashes
/// the path verbatim.
pub fn extension_id_from_path(abs_path: &Path, uppercase: bool, platform: HostPlatform) -> String {
    let mut text = abs_path.to_string_lossy().into_owned();
    if uppercase {
        text = text.to_uppercase();
    }
    let bytes: Vec<u8> = match platform {
        HostPlatform::Windows => text
            .encode_utf16()
            .flat_map(|unit| unit.to_le_bytes())
            .collect(),
        HostPlatform::Other => text.into_bytes(),
    };
    let digest = Sha256::digest(&bytes);
    extension_id_from_bytes(&digest[..16])
}

/// Render the first 16 digest bytes as Chrome's `a`–`p` extension ID.
pub fn extension_id_from_bytes(bytes: &[u8]) -> String {
    let mut id = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        id.push(nibble_char(byte >> 4));
        id.push(nibble_char(byte & 0x0f));
    }
    id
}

fn nibble_char(nibble: u8) -> char {
    char::from(b'a' + (nibble & 0x0f))
}

/// ID carried by a CRX manifest `key` (standard base64 DER public key).
pub fn manifest_key_extension_id(key: &str) -> Option<String> {
    let raw = decode_base64_relaxed(key)?;
    let digest = Sha256::digest(&raw);
    Some(extension_id_from_bytes(&digest[..16]))
}

/// ID recorded in `<ext>/_metadata/verified_contents.json`, when present.
pub fn verified_contents_extension_id(ext_dir: impl AsRef<Path>) -> Option<String> {
    let path = ext_dir
        .as_ref()
        .join("_metadata")
        .join("verified_contents.json");
    let raw = std::fs::read_to_string(&path).ok()?;
    let value: Value = serde_json::from_str(&raw).ok()?;
    let payload_b64 = value
        .get(0)?
        .get("signed_content")?
        .get("payload")?
        .as_str()?;
    let decoded = decode_base64_relaxed(payload_b64)?;
    let payload: Value = serde_json::from_slice(&decoded).ok()?;
    payload
        .get("item_id")?
        .as_str()
        .map(str::to_string)
        .filter(|id| !id.is_empty())
}

/// Parse `<ext>/manifest.json`; `None` when missing or malformed.
pub fn read_manifest(ext_dir: impl AsRef<Path>) -> Option<Value> {
    let path = ext_dir.as_ref().join("manifest.json");
    let raw = std::fs::read_to_string(&path).ok()?;
    match serde_json::from_str::<Value>(&raw) {
        Ok(value) => Some(value),
        Err(error) => {
            tracing::warn!(
                "[Extensions] Could not read manifest at {}: {error}",
                path.display()
            );
            None
        }
    }
}

/// Unpacked extension directories under `project_root`, deduplicated.
///
/// Only directories holding a `manifest.json` qualify. `_ext_unpacked` entries
/// come first, then `chrome_extensions`, each list sorted for a stable
/// `--load-extension` argument.
pub fn discover_extension_dirs(project_root: impl AsRef<Path>) -> Vec<PathBuf> {
    let project_root = project_root.as_ref();
    let mut dirs: Vec<PathBuf> = Vec::new();
    for root in EXTENSION_ROOTS {
        let ext_root = project_root.join(root);
        if !ext_root.is_dir() {
            continue;
        }
        let entries = match std::fs::read_dir(&ext_root) {
            Ok(entries) => entries,
            Err(error) => {
                tracing::warn!(
                    "[Extensions] Could not scan {}: {error}",
                    ext_root.display()
                );
                continue;
            }
        };
        let mut found: Vec<PathBuf> = entries
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.is_dir() && path.join("manifest.json").is_file())
            .filter(|path| !dirs.contains(path))
            .collect();
        found.sort();
        dirs.extend(found);
    }
    dirs
}

/// `--load-extension` argument for `ext_dirs`, or `None` when there are none.
pub fn extension_load_arg(ext_dirs: &[PathBuf]) -> Option<String> {
    if ext_dirs.is_empty() {
        return None;
    }
    let joined = ext_dirs
        .iter()
        .map(|dir| dir.to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join(",");
    Some(format!("--load-extension={joined}"))
}

/// Map of `{extension_id: canonical_name}` for unpacked extension directories.
///
/// Precedence matches `collect_ext_ids_from_dirs`: manifest `key`, then
/// `verified_contents.json`, then the path hash.
pub fn collect_extension_ids(ext_dirs: &[PathBuf]) -> BTreeMap<String, String> {
    let platform = HostPlatform::current();
    let mut result = BTreeMap::new();
    for dir in ext_dirs {
        let Some(manifest) = read_manifest(dir) else {
            continue;
        };
        let name = manifest
            .get("name")
            .and_then(Value::as_str)
            .map(str::to_string)
            .or_else(|| {
                dir.file_name()
                    .map(|name| name.to_string_lossy().into_owned())
            })
            .unwrap_or_default();
        let id = manifest
            .get("key")
            .and_then(Value::as_str)
            .and_then(manifest_key_extension_id)
            .or_else(|| verified_contents_extension_id(dir))
            .unwrap_or_else(|| extension_id_from_path(&lexical_absolute(dir), false, platform));
        result.insert(id, name);
    }
    result
}

/// Write the `extensions.toolbar` list into `prefs_path`, merging existing pins.
///
/// Returns the number of pinned IDs after deduplication. An unreadable or
/// malformed `Preferences` file is replaced with a minimal scaffold, matching
/// the Python tolerance for half-written profiles.
pub fn pin_extensions_in_preferences(
    prefs_path: impl AsRef<Path>,
    ext_ids: &[String],
) -> EnvResult<usize> {
    if ext_ids.is_empty() {
        return Ok(0);
    }
    let prefs_path = prefs_path.as_ref();
    let mut prefs: Value = match std::fs::read_to_string(prefs_path) {
        Ok(raw) => serde_json::from_str(&raw).unwrap_or_else(|error| {
            tracing::warn!(
                "[Extensions] Could not read Preferences for pinning at {}: {error}",
                prefs_path.display()
            );
            json!({})
        }),
        Err(_) => json!({}),
    };
    if !prefs.is_object() {
        prefs = json!({});
    }

    let mut merged: Vec<String> = Vec::new();
    if let Some(existing) = prefs
        .get("extensions")
        .and_then(|extensions| extensions.get("toolbar"))
        .and_then(Value::as_array)
    {
        for entry in existing {
            if let Some(id) = entry.as_str() {
                if !merged.iter().any(|pinned| pinned == id) {
                    merged.push(id.to_string());
                }
            }
        }
    }
    for id in ext_ids {
        if !merged.iter().any(|pinned| pinned == id) {
            merged.push(id.clone());
        }
    }

    nested_object(&mut prefs, &["extensions"]).insert("toolbar".to_string(), json!(merged));
    write_preferences(prefs_path, &prefs)?;
    tracing::info!(
        "[Extensions] Pinned {} extension(s) to toolbar in {}",
        merged.len(),
        prefs_path.display()
    );
    Ok(merged.len())
}

/// Seed `<data_dir>/<profile_directory>/Preferences` before Chrome starts.
///
/// Skips the welcome flow, marks the profile as cleanly exited, enables
/// developer mode, and pins the IDs of every extension in `ext_dirs`. Chrome
/// populates `extensions.settings` itself for unpacked extensions loaded via
/// `--load-extension`; writing that map here makes Preferences Protection reset
/// the whole document on Windows, so it is deliberately left untouched.
pub fn seed_profile_for_extensions(
    data_dir: impl AsRef<Path>,
    profile_directory: &str,
    ext_dirs: &[PathBuf],
) -> EnvResult<SeedReport> {
    seed_profile_with_platform(
        data_dir,
        profile_directory,
        ext_dirs,
        HostPlatform::current(),
    )
}

/// [`seed_profile_for_extensions`] with an explicit platform for ID derivation.
pub fn seed_profile_with_platform(
    data_dir: impl AsRef<Path>,
    profile_directory: &str,
    ext_dirs: &[PathBuf],
    platform: HostPlatform,
) -> EnvResult<SeedReport> {
    let profile_name = if profile_directory.trim().is_empty() {
        "Default"
    } else {
        profile_directory
    };
    let profile_dir = data_dir.as_ref().join(profile_name);
    std::fs::create_dir_all(&profile_dir)
        .map_err(|source| EnvError::io(profile_dir.display(), source))?;
    let prefs_path = profile_dir.join("Preferences");

    let mut extension_ids: Vec<String> = Vec::new();
    for dir in ext_dirs {
        if !dir.join("manifest.json").is_file() {
            continue;
        }
        if read_manifest(dir).is_none() {
            continue;
        }
        let id = verified_contents_extension_id(dir).unwrap_or_else(|| {
            extension_id_from_path(
                &lexical_absolute(dir),
                platform == HostPlatform::Windows,
                platform,
            )
        });
        if !id.is_empty() && !extension_ids.contains(&id) {
            extension_ids.push(id);
        }
    }

    let mut prefs: Value = match std::fs::read_to_string(&prefs_path) {
        Ok(raw) => serde_json::from_str(&raw).unwrap_or_else(|error| {
            tracing::warn!(
                "[Extensions] Reseeding unreadable Preferences at {}: {error}",
                prefs_path.display()
            );
            json!({})
        }),
        Err(_) => json!({}),
    };
    if !prefs.is_object() {
        prefs = json!({});
    }

    let browser = nested_object(&mut prefs, &["browser"]);
    browser.insert("has_seen_welcome_page".to_string(), json!(true));
    browser.insert("show_home_button".to_string(), json!(false));

    let profile = nested_object(&mut prefs, &["profile"]);
    profile.insert("exit_type".to_string(), json!("Normal"));
    profile.insert("exited_cleanly".to_string(), json!(true));

    let extensions = nested_object(&mut prefs, &["extensions"]);
    extensions
        .entry("alerts".to_string())
        .or_insert_with(|| json!({}));
    extensions
        .entry("last_chrome_version".to_string())
        .or_insert_with(|| json!(""));
    extensions
        .entry("settings".to_string())
        .or_insert_with(|| json!({}));
    nested_object(&mut prefs, &["extensions", "alerts"])
        .insert("initialized".to_string(), json!(true));
    nested_object(&mut prefs, &["extensions", "ui"])
        .insert("developer_mode".to_string(), json!(true));

    nested_object(&mut prefs, &["privacy_sandbox", "m1"])
        .insert("consent_decision_made".to_string(), json!(true));

    let prefs_written = match write_preferences(&prefs_path, &prefs) {
        Ok(()) => true,
        Err(error) => {
            tracing::warn!(
                "[Extensions] Could not seed Preferences at {}: {error}",
                prefs_path.display()
            );
            false
        }
    };

    let pinned = if extension_ids.is_empty() {
        0
    } else {
        match pin_extensions_in_preferences(&prefs_path, &extension_ids) {
            Ok(pinned) => pinned,
            Err(error) => {
                tracing::warn!("[Extensions] Toolbar pinning skipped: {error}");
                0
            }
        }
    };

    tracing::info!(
        "[Extensions] Seeded Preferences in {} with {} extension(s).",
        profile_dir.display(),
        extension_ids.len()
    );

    Ok(SeedReport {
        profile_dir,
        prefs_path,
        extension_ids,
        pinned,
        prefs_written,
    })
}

fn write_preferences(prefs_path: &Path, prefs: &Value) -> EnvResult<()> {
    let document = serde_json::to_string_pretty(prefs)?;
    let tmp_path = prefs_path.with_extension("tmp");
    std::fs::write(&tmp_path, document)
        .map_err(|source| EnvError::io(tmp_path.display(), source))?;
    std::fs::rename(&tmp_path, prefs_path)
        .map_err(|source| EnvError::io(prefs_path.display(), source))
}

fn nested_object<'a>(value: &'a mut Value, path: &[&str]) -> &'a mut Map<String, Value> {
    match path.split_first() {
        None => {
            if !value.is_object() {
                *value = json!({});
            }
            value.as_object_mut().expect("object inserted above")
        }
        Some((key, rest)) => {
            if !value.is_object() {
                *value = json!({});
            }
            let map = value.as_object_mut().expect("object inserted above");
            let child = map.entry((*key).to_string()).or_insert_with(|| json!({}));
            if !child.is_object() {
                *child = json!({});
            }
            nested_object(child, rest)
        }
    }
}

pub(crate) fn decode_base64_relaxed(input: &str) -> Option<Vec<u8>> {
    let mut cleaned: String = input
        .chars()
        .filter(|character| {
            character.is_ascii_alphanumeric() || matches!(character, '+' | '/' | '-' | '_' | '=')
        })
        .map(|character| match character {
            '-' => '+',
            '_' => '/',
            other => other,
        })
        .collect();
    while !cleaned.len().is_multiple_of(4) {
        cleaned.push('=');
    }
    STANDARD.decode(cleaned.as_bytes()).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_manifest(dir: &Path, manifest: &Value) {
        std::fs::create_dir_all(dir).expect("mkdir");
        std::fs::write(
            dir.join("manifest.json"),
            serde_json::to_string_pretty(manifest).expect("json"),
        )
        .expect("manifest");
    }

    fn write_verified_contents(dir: &Path, item_id: &str) {
        let payload = serde_json::to_string(&json!({
            "item_id": item_id,
            "item_version": "1.0"
        }))
        .expect("payload");
        let encoded = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(payload);
        let document = json!([{
            "signed_content": {
                "payload": encoded,
                "signatures": []
            }
        }]);
        let metadata = dir.join("_metadata");
        std::fs::create_dir_all(&metadata).expect("metadata");
        std::fs::write(
            metadata.join("verified_contents.json"),
            serde_json::to_string(&document).expect("json"),
        )
        .expect("verified contents");
    }

    #[test]
    fn path_id_matches_chrome_nibble_encoding() {
        let path = Path::new("/tmp/ext");
        let id = extension_id_from_path(path, false, HostPlatform::Other);
        assert_eq!(id.len(), 32);
        assert!(id.chars().all(|character| ('a'..='p').contains(&character)));

        let digest = Sha256::digest(path.to_string_lossy().as_bytes());
        let expected: String = digest[..16]
            .iter()
            .map(|byte| {
                format!(
                    "{}{}",
                    char::from(b'a' + (byte >> 4)),
                    char::from(b'a' + (byte & 0x0f))
                )
            })
            .collect();
        assert_eq!(id, expected);
    }

    #[test]
    fn windows_paths_hash_utf16_and_optional_uppercase() {
        let path = Path::new("C:/Users/Dev/Ext");
        let lower = extension_id_from_path(path, false, HostPlatform::Windows);
        let upper = extension_id_from_path(path, true, HostPlatform::Windows);
        assert_ne!(lower, upper);

        let bytes: Vec<u8> = path
            .to_string_lossy()
            .encode_utf16()
            .flat_map(|unit| unit.to_le_bytes())
            .collect();
        let digest = Sha256::digest(&bytes);
        assert_eq!(lower, extension_id_from_bytes(&digest[..16]));
    }

    #[test]
    fn manifest_key_derives_a_stable_id() {
        let key = base64::engine::general_purpose::STANDARD.encode(b"fake-public-key-der-bytes");
        let id = manifest_key_extension_id(&key).expect("id");
        assert_eq!(id.len(), 32);
        assert_eq!(id, manifest_key_extension_id(&key).expect("id"));
    }

    #[test]
    fn verified_contents_payload_wins_over_path_hash() {
        let dir = tempfile::tempdir().expect("tempdir");
        let ext = dir.path().join("_ext_unpacked").join("solver");
        write_manifest(&ext, &json!({"name": "Solver", "version": "2.1"}));
        write_verified_contents(&ext, "abcdefghijklmnopabcdefghijklmnop");

        assert_eq!(
            verified_contents_extension_id(&ext).as_deref(),
            Some("abcdefghijklmnopabcdefghijklmnop")
        );
        assert_eq!(verified_contents_extension_id(dir.path()).as_deref(), None);
    }

    #[test]
    fn discover_extension_dirs_scans_both_roots_without_duplicates() {
        let dir = tempfile::tempdir().expect("tempdir");
        let unpacked = dir.path().join("_ext_unpacked");
        write_manifest(&unpacked.join("alpha"), &json!({"name": "Alpha"}));
        std::fs::create_dir_all(unpacked.join("empty")).expect("empty");
        let store = dir.path().join("chrome_extensions");
        write_manifest(&store.join("beta"), &json!({"name": "Beta"}));

        let found = discover_extension_dirs(dir.path());
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].file_name().unwrap(), "alpha");
        assert_eq!(found[1].file_name().unwrap(), "beta");
        assert_eq!(
            discover_extension_dirs(dir.path().join("absent")),
            Vec::<PathBuf>::new()
        );
    }

    #[test]
    fn load_arg_is_none_without_extensions() {
        assert_eq!(extension_load_arg(&[]), None);
        let dirs = vec![PathBuf::from("C:/a"), PathBuf::from("C:/b")];
        assert_eq!(
            extension_load_arg(&dirs).as_deref(),
            Some("--load-extension=C:/a,C:/b")
        );
    }

    #[test]
    fn seed_writes_defaults_and_pins_discovered_ids() {
        let dir = tempfile::tempdir().expect("tempdir");
        let project = dir.path().join("project");
        let ext = project.join("_ext_unpacked").join("solver");
        write_manifest(&ext, &json!({"name": "Solver", "version": "2.1"}));
        write_verified_contents(&ext, "abcdefghijklmnopabcdefghijklmnop");

        let data_dir = dir.path().join("session_abc");
        let report =
            seed_profile_for_extensions(&data_dir, "Profile 1", std::slice::from_ref(&ext))
                .expect("seed");
        assert!(report.prefs_written);
        assert_eq!(report.pinned, 1);
        assert_eq!(
            report.extension_ids,
            vec!["abcdefghijklmnopabcdefghijklmnop".to_string()]
        );
        assert!(report.profile_dir.ends_with("Profile 1"));

        let prefs: Value =
            serde_json::from_str(&std::fs::read_to_string(report.prefs_path).expect("prefs"))
                .expect("json");
        assert_eq!(prefs["browser"]["has_seen_welcome_page"], true);
        assert_eq!(prefs["browser"]["show_home_button"], false);
        assert_eq!(prefs["profile"]["exit_type"], "Normal");
        assert_eq!(prefs["profile"]["exited_cleanly"], true);
        assert_eq!(prefs["extensions"]["alerts"]["initialized"], true);
        assert_eq!(prefs["extensions"]["last_chrome_version"], "");
        assert_eq!(prefs["extensions"]["ui"]["developer_mode"], true);
        assert_eq!(
            prefs["privacy_sandbox"]["m1"]["consent_decision_made"],
            true
        );
        assert_eq!(
            prefs["extensions"]["toolbar"],
            json!(["abcdefghijklmnopabcdefghijklmnop"])
        );
        assert!(
            prefs["extensions"]["settings"]
                .as_object()
                .expect("settings")
                .is_empty(),
            "settings must stay empty for unpacked extensions"
        );
    }

    #[test]
    fn seed_defaults_empty_profile_directory_and_merges_existing_prefs() {
        let dir = tempfile::tempdir().expect("tempdir");
        let data_dir = dir.path().join("session");
        let default_dir = data_dir.join("Default");
        std::fs::create_dir_all(&default_dir).expect("default");
        std::fs::write(
            default_dir.join("Preferences"),
            serde_json::to_string(&json!({
                "keep": {"nested": 7},
                "extensions": {"toolbar": ["aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"]}
            }))
            .expect("json"),
        )
        .expect("prefs");

        let report = seed_profile_for_extensions(&data_dir, "", &[]).expect("seed");
        assert!(report.profile_dir.ends_with("Default"));
        assert!(report.extension_ids.is_empty());
        assert_eq!(report.pinned, 0);

        let prefs: Value =
            serde_json::from_str(&std::fs::read_to_string(report.prefs_path).expect("prefs"))
                .expect("json");
        assert_eq!(prefs["keep"]["nested"], 7);
        assert_eq!(
            prefs["extensions"]["toolbar"],
            json!(["aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"])
        );
        assert_eq!(prefs["extensions"]["ui"]["developer_mode"], true);
    }

    #[test]
    fn seed_skips_directories_without_a_manifest() {
        let dir = tempfile::tempdir().expect("tempdir");
        let empty = dir.path().join("empty");
        std::fs::create_dir_all(&empty).expect("empty");
        let report = seed_profile_for_extensions(dir.path().join("session"), "Profile 1", &[empty])
            .expect("seed");
        assert!(report.extension_ids.is_empty());
        assert_eq!(report.pinned, 0);
        assert!(report.prefs_path.is_file());
    }

    #[test]
    fn pinning_dedupes_and_keeps_existing_order() {
        let dir = tempfile::tempdir().expect("tempdir");
        let prefs_path = dir.path().join("Preferences");
        std::fs::write(
            &prefs_path,
            serde_json::to_string(&json!({
                "extensions": {"toolbar": ["one", "two"]}
            }))
            .expect("json"),
        )
        .expect("prefs");

        let pinned = pin_extensions_in_preferences(
            &prefs_path,
            &["two".to_string(), "three".to_string(), "three".to_string()],
        )
        .expect("pin");
        assert_eq!(pinned, 3);

        let prefs: Value =
            serde_json::from_str(&std::fs::read_to_string(&prefs_path).expect("prefs"))
                .expect("json");
        assert_eq!(
            prefs["extensions"]["toolbar"],
            json!(["one", "two", "three"])
        );
    }

    #[test]
    fn pinning_without_ids_is_a_noop() {
        let dir = tempfile::tempdir().expect("tempdir");
        let prefs_path = dir.path().join("Preferences");
        assert_eq!(
            pin_extensions_in_preferences(&prefs_path, &[]).expect("pin"),
            0
        );
        assert!(!prefs_path.exists());
    }

    #[test]
    fn collect_extension_ids_prefers_manifest_key_then_verified_contents() {
        let dir = tempfile::tempdir().expect("tempdir");
        let keyed = dir.path().join("keyed");
        let key = base64::engine::general_purpose::STANDARD.encode(b"key-bytes");
        let key_id = manifest_key_extension_id(&key).expect("id");
        write_manifest(&keyed, &json!({"name": "Keyed", "key": key}));
        write_verified_contents(&keyed, "zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz");

        let store = dir.path().join("store");
        write_manifest(&store, &json!({"name": "Store"}));
        write_verified_contents(&store, "abcdefghijklmnopabcdefghijklmnop");

        let plain = dir.path().join("plain");
        write_manifest(&plain, &json!({"version": "1.0"}));

        let ids = collect_extension_ids(&[keyed, store.clone(), plain.clone()]);
        assert_eq!(ids.get(&key_id).map(String::as_str), Some("Keyed"));
        assert_eq!(
            ids.get("abcdefghijklmnopabcdefghijklmnop")
                .map(String::as_str),
            Some("Store")
        );

        let plain_id =
            extension_id_from_path(&lexical_absolute(&plain), false, HostPlatform::current());
        assert_eq!(ids.get(&plain_id).map(String::as_str), Some("plain"));
    }

    #[test]
    fn seed_path_ids_only_uppercase_on_windows() {
        let dir = tempfile::tempdir().expect("tempdir");
        let project = dir.path().join("project");
        let ext = project.join("_ext_unpacked").join("plain");
        write_manifest(&ext, &json!({"name": "Plain", "version": "1.0"}));

        let unix = seed_profile_with_platform(
            dir.path().join("unix"),
            "Profile 1",
            std::slice::from_ref(&ext),
            HostPlatform::Other,
        )
        .expect("seed");
        assert_eq!(
            unix.extension_ids,
            vec![extension_id_from_path(
                &lexical_absolute(&ext),
                false,
                HostPlatform::Other
            )]
        );

        let windows = seed_profile_with_platform(
            dir.path().join("windows"),
            "Profile 1",
            std::slice::from_ref(&ext),
            HostPlatform::Windows,
        )
        .expect("seed");
        assert_eq!(
            windows.extension_ids,
            vec![extension_id_from_path(
                &lexical_absolute(&ext),
                true,
                HostPlatform::Windows
            )]
        );
    }

    #[test]
    fn lexical_absolute_folds_relative_components() {
        let absolute = lexical_absolute(Path::new("a/./b/../c"));
        assert!(absolute.is_absolute());
        assert!(absolute.ends_with(Path::new("a/c")));
    }
}
