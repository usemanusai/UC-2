//! CRX unpacking and extension preparation.
//!
//! Port of `_unpack_crx_to_dir`, `_patch_rektcaptcha_defaults`,
//! `_discover_all_extension_dirs`, and `load_chrome_extensions`. Chrome no
//! longer accepts `--load-extension` arguments that point at a `.crx`, so each
//! archive is unpacked into a stable directory and handed to the launcher as a
//! plain folder. rektCaptcha's minified defaults are rewritten so Auto-Open and
//! Auto-Solve are on from the first run.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::error::EnvResult;
use crate::extensions::{discover_extension_dirs, read_manifest};

/// Directory that unpacked archives are cached under.
pub const UNPACK_ROOT: &str = "_ext_unpacked";

/// Generated-folder marker appended when a CRX is recovered from a profile.
pub const PROFILE_RECOVERY_SUFFIX: &str = "_from_profile";

/// Folder Chrome refuses to load and that every stage deletes.
pub const FORBIDDEN_METADATA_DIR: &str = "_metadata";

/// Manifest key Chrome rejects for unpacked extensions.
pub const FORBIDDEN_MANIFEST_KEY: &str = "update_url";

/// The minified rektCaptcha defaults, before patching.
pub const REKTCAPTCHA_FLAGS_OFF: &str = "recaptcha_auto_open:!1,recaptcha_auto_solve:!1";

/// The same flags with both features on.
pub const REKTCAPTCHA_FLAGS_ON: &str = "recaptcha_auto_open:!0,recaptcha_auto_solve:!0";

/// Marker that opens the injected rektCaptcha block.
pub const REKTCAPTCHA_FORCE_ON_START: &str = "/* REKTCAPTCHA AUTO-FORCE-ON START */";

/// Marker that closes the injected rektCaptcha block.
pub const REKTCAPTCHA_FORCE_ON_END: &str = "/* REKTCAPTCHA AUTO-FORCE-ON END */";

/// The async storage write prepended to rektCaptcha's `background.js`.
///
/// `await` is mandatory: the extension's own `onInstalled` handler reads and
/// rewrites these keys, so a fire-and-forget write would be overwritten.
pub const REKTCAPTCHA_FORCE_ON_CODE: &str = "/* REKTCAPTCHA AUTO-FORCE-ON START */
(async () => {
    try {
        await chrome.storage.local.set({
            recaptcha_auto_open: true,
            recaptcha_auto_solve: true,
            recaptcha_click_delay_time: 300,
            recaptcha_solve_delay_time: 1000
        });
        console.log(\"[rektCaptcha] Auto-Force-On: recaptcha_auto_open=true, recaptcha_auto_solve=true (async/await guaranteed).\");
    } catch(e) {
        console.error(\"[rektCaptcha] Auto-Force-On failed:\", e);
    }
})();
/* REKTCAPTCHA AUTO-FORCE-ON END */
";

/// Directories skipped by the project-wide scan.
pub const SCAN_SKIP_DIRS: [&str; 23] = [
    "node_modules",
    ".git",
    "__pycache__",
    ".venv",
    "venv",
    "temp_sessions",
    "output",
    ".pytest_cache",
    "tests",
    "scratch",
    "DELETED",
    "agents",
    "data",
    "all_results",
    "RESULTS",
    ".Jules",
    "web-reader",
    "web-search",
    "agent-browser",
    "discovery_squad",
    "src",
    "ai_captcha",
    "target",
];

/// Directory-name prefixes skipped by the project-wide scan.
pub const SCAN_SKIP_PREFIXES: [&str; 4] = ["results_", "2026-", "2025-", "2024-"];

/// Outcome of the rektCaptcha patch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PatchOutcome {
    /// The directory is not rektCaptcha, or patching is disabled.
    Skipped,
    /// The flags were rewritten.
    Patched,
    /// The flags were already on.
    AlreadyPatched,
    /// `background.js` exists but the expected flags were not found.
    FlagsMissing,
    /// `background.js` is absent.
    NoBackgroundScript,
}

/// Outcome of the rektCaptcha storage injection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InjectOutcome {
    /// Not rektCaptcha, disabled, or no `background.js`.
    Skipped,
    /// The async storage write was prepended.
    Injected,
    /// `background.js` could not be read or written.
    Failed,
}

/// The unpack cache directory for `project_root`.
pub fn default_unpack_root(project_root: impl AsRef<Path>) -> PathBuf {
    project_root.as_ref().join(UNPACK_ROOT)
}

/// Result of preparing every extension for a launch.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExtensionLoadReport {
    /// Directories to pass to `--load-extension`, in load order.
    pub dirs: Vec<PathBuf>,
    /// CRX files that could not be unpacked.
    pub failed: Vec<PathBuf>,
    /// CRX files that were recovered from an installed Chrome profile.
    pub recovered: Vec<PathBuf>,
}

impl ExtensionLoadReport {
    /// Deduplicated directories, preserving order.
    pub fn unique_dirs(&self) -> Vec<PathBuf> {
        let mut seen: Vec<PathBuf> = Vec::new();
        for dir in &self.dirs {
            if !seen.contains(dir) {
                seen.push(dir.clone());
            }
        }
        seen
    }

    /// The value for `--load-extension=`, or `None` when nothing was found.
    pub fn load_extension_arg(&self) -> Option<String> {
        merge_load_extension_arg(&[], &self.unique_dirs())
    }
}

/// Join extension directories into one `--load-extension` value.
///
/// Existing entries from an already-built argument list are kept first so the
/// session-isolation directory survives, and duplicates are dropped.
pub fn merge_load_extension_arg(existing: &[String], dirs: &[PathBuf]) -> Option<String> {
    let mut ordered: Vec<String> = Vec::new();
    for entry in existing {
        for part in entry.split(',') {
            let part = part.trim();
            if !part.is_empty() && !ordered.iter().any(|seen| seen == part) {
                ordered.push(part.to_string());
            }
        }
    }
    for dir in dirs {
        let rendered = dir.display().to_string();
        if !ordered.iter().any(|seen| seen == &rendered) {
            ordered.push(rendered);
        }
    }
    if ordered.is_empty() {
        None
    } else {
        Some(ordered.join(","))
    }
}

/// Unpack a `.crx` archive into `unpack_root/<stem>_<hash>`.
///
/// Three tiers, matching the reference: the CRX3 header's declared ZIP offset,
/// then every `PK\x03\x04` occurrence in the file, then offset zero for a plain
/// ZIP that was simply named `.crx`. An existing unpacked directory with a
/// manifest is reused after its manifest and `_metadata` are cleaned.
pub fn unpack_crx(
    crx_path: impl AsRef<Path>,
    unpack_root: impl AsRef<Path>,
    rektcaptcha_enabled: bool,
) -> Option<PathBuf> {
    let crx_path = crx_path.as_ref();
    let stem = crx_path
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_default();
    let hint = format!(
        "{}_{}_{}",
        crx_path.display(),
        modified_seconds(crx_path),
        std::fs::metadata(crx_path)
            .map(|meta| meta.len())
            .unwrap_or(0)
    );
    let hash = md5_hex(hint.as_bytes());
    let unpack_dir = unpack_root.as_ref().join(format!("{stem}_{}", &hash[..8]));

    if unpack_dir.join("manifest.json").is_file() {
        tracing::info!(
            "[Extensions] Reusing unpacked: {}",
            unpack_dir
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default()
        );
        clean_manifest(&unpack_dir);
        remove_metadata(&unpack_dir);
        patch_rektcaptcha_defaults(&unpack_dir, &stem, rektcaptcha_enabled);
        return Some(unpack_dir);
    }

    let _ = std::fs::remove_dir_all(&unpack_dir);
    if std::fs::create_dir_all(&unpack_dir).is_err() {
        return None;
    }
    let raw = match std::fs::read(crx_path) {
        Ok(raw) => raw,
        Err(error) => {
            tracing::error!(
                "[Extensions] Failed to unpack {}: {error}",
                crx_path.display()
            );
            let _ = std::fs::remove_dir_all(&unpack_dir);
            return None;
        }
    };

    let attempt = |offset: usize| -> bool {
        if offset >= raw.len() {
            return false;
        }
        let extracted = extract_zip(&raw[offset..], &unpack_dir).is_ok();
        if extracted && unpack_dir.join("manifest.json").is_file() {
            clean_manifest(&unpack_dir);
            remove_metadata(&unpack_dir);
            return true;
        }
        let _ = std::fs::remove_dir_all(&unpack_dir);
        let _ = std::fs::create_dir_all(&unpack_dir);
        false
    };

    let mut tried: Vec<usize> = Vec::new();
    if raw.len() >= 12 && &raw[..4] == b"Cr24" {
        let version = u32::from_le_bytes([raw[4], raw[5], raw[6], raw[7]]);
        if version == 3 {
            let proto_len = u32::from_le_bytes([raw[8], raw[9], raw[10], raw[11]]) as usize;
            let offset = 12 + proto_len;
            tried.push(offset);
            if attempt(offset) {
                tracing::info!(
                    "[Extensions] Unpacked (CRX3 header): {}",
                    crx_path
                        .file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                        .unwrap_or_default()
                );
                patch_rektcaptcha_defaults(&unpack_dir, &stem, rektcaptcha_enabled);
                return Some(unpack_dir);
            }
        }
    }

    let needle = b"PK\x03\x04";
    let mut position = 0usize;
    while position + needle.len() <= raw.len() {
        let Some(found) = find_bytes(&raw[position..], needle) else {
            break;
        };
        let index = position + found;
        if !tried.contains(&index) {
            tried.push(index);
            if attempt(index) {
                tracing::info!(
                    "[Extensions] Unpacked (PK@{index}): {}",
                    crx_path
                        .file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                        .unwrap_or_default()
                );
                patch_rektcaptcha_defaults(&unpack_dir, &stem, rektcaptcha_enabled);
                return Some(unpack_dir);
            }
        }
        position = index + 1;
    }

    if !tried.contains(&0) && attempt(0) {
        tracing::info!(
            "[Extensions] Unpacked (plain ZIP): {}",
            crx_path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default()
        );
        patch_rektcaptcha_defaults(&unpack_dir, &stem, rektcaptcha_enabled);
        return Some(unpack_dir);
    }

    tracing::error!(
        "[Extensions] CRITICAL: Cannot unpack {} ({} offset(s) tried). File may be corrupted.",
        crx_path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default(),
        tried.len()
    );
    let _ = std::fs::remove_dir_all(&unpack_dir);
    None
}

/// Rewrite rektCaptcha's default flags in `background.js`.
pub fn patch_rektcaptcha_defaults(
    unpack_dir: impl AsRef<Path>,
    stem: &str,
    enabled: bool,
) -> PatchOutcome {
    if !stem.to_lowercase().contains("rektcaptcha") || !enabled {
        return PatchOutcome::Skipped;
    }
    let background = unpack_dir.as_ref().join("background.js");
    if !background.is_file() {
        return PatchOutcome::NoBackgroundScript;
    }
    let source = match std::fs::read_to_string(&background) {
        Ok(source) => source,
        Err(error) => {
            tracing::warn!("[rektCaptcha] Warning patching background.js defaults: {error}");
            return PatchOutcome::FlagsMissing;
        }
    };
    let patched = source.replace(REKTCAPTCHA_FLAGS_OFF, REKTCAPTCHA_FLAGS_ON);
    if patched == source {
        if source.contains(REKTCAPTCHA_FLAGS_ON) {
            tracing::info!("[rektCaptcha] Auto-Open/Auto-Solve already patched to ON.");
            return PatchOutcome::AlreadyPatched;
        }
        tracing::warn!(
            "[rektCaptcha] WARNING: Could not find default flags in background.js — Auto-Open/Auto-Solve may remain OFF. Check manually."
        );
        return PatchOutcome::FlagsMissing;
    }
    match std::fs::write(&background, patched) {
        Ok(()) => {
            tracing::info!(
                "[rektCaptcha] ✓ background.js patched: Auto-Open=ON, Auto-Solve=ON (default true)."
            );
            PatchOutcome::Patched
        }
        Err(error) => {
            tracing::warn!("[rektCaptcha] Warning patching background.js defaults: {error}");
            PatchOutcome::FlagsMissing
        }
    }
}

/// Remove `update_url` from an unpacked extension's manifest.
pub fn clean_manifest(ext_dir: impl AsRef<Path>) -> bool {
    let path = ext_dir.as_ref().join("manifest.json");
    let Ok(raw) = std::fs::read_to_string(&path) else {
        return false;
    };
    let Ok(Value::Object(mut manifest)) = serde_json::from_str::<Value>(&raw) else {
        return false;
    };
    if manifest.remove(FORBIDDEN_MANIFEST_KEY).is_none() {
        return false;
    }
    let cleaned = serde_json::to_string_pretty(&Value::Object(manifest)).unwrap_or(raw);
    match std::fs::write(&path, cleaned) {
        Ok(()) => true,
        Err(error) => {
            tracing::warn!(
                "[Extensions] Warning cleaning manifest in {}: {error}",
                path.display()
            );
            false
        }
    }
}

/// Delete Chrome's forbidden `_metadata` folder.
pub fn remove_metadata(ext_dir: impl AsRef<Path>) -> bool {
    let metadata = ext_dir.as_ref().join(FORBIDDEN_METADATA_DIR);
    if !metadata.is_dir() {
        return false;
    }
    match std::fs::remove_dir_all(&metadata) {
        Ok(()) => true,
        Err(error) => {
            tracing::warn!(
                "[Extensions] Warning deleting _metadata in {}: {error}",
                metadata.display()
            );
            false
        }
    }
}

/// Every extension directory in the project tree.
///
/// Phase one scans the known roots (`_ext_unpacked`, `chrome_extensions`);
/// phase two walks the project and accepts any directory whose `manifest.json`
/// declares `manifest_version`, skipping build, session, and result trees.
pub fn discover_all_extension_dirs(project_root: impl AsRef<Path>) -> Vec<PathBuf> {
    let project_root = project_root.as_ref();
    let mut found: Vec<PathBuf> = discover_extension_dirs(project_root)
        .into_iter()
        .filter(|dir| is_chrome_manifest(&dir.join("manifest.json")))
        .collect();
    if !found.is_empty() {
        tracing::info!(
            "[Extensions] Phase 1 — Found {} extension(s) in known directories.",
            found.len()
        );
    }

    let mut additional = 0usize;
    let mut stack = vec![project_root.to_path_buf()];
    let mut visited = 0usize;
    while let Some(directory) = stack.pop() {
        visited += 1;
        if visited > 20_000 {
            break;
        }
        if directory != project_root && is_skipped_dir(&directory) {
            continue;
        }
        if directory.join("manifest.json").is_file()
            && is_chrome_manifest(&directory.join("manifest.json"))
            && !found.contains(&directory)
        {
            found.push(directory.clone());
            additional += 1;
        }
        let Ok(entries) = std::fs::read_dir(&directory) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() && !found.contains(&path) {
                stack.push(path);
            }
        }
    }
    if additional > 0 {
        tracing::info!(
            "[Extensions] Phase 2 — Recursive scan found {additional} additional extension(s)."
        );
    }
    if found.is_empty() {
        tracing::warn!("[Extensions] No Chrome extensions found anywhere in the project tree.");
    }
    found
}

fn is_skipped_dir(directory: &Path) -> bool {
    let Some(name) = directory.file_name() else {
        return true;
    };
    let name = name.to_string_lossy().to_lowercase();
    SCAN_SKIP_DIRS
        .iter()
        .any(|skip| skip.to_lowercase() == name)
        || SCAN_SKIP_PREFIXES
            .iter()
            .any(|prefix| name.starts_with(&prefix.to_lowercase()))
}

fn is_chrome_manifest(manifest_path: &Path) -> bool {
    let Ok(raw) = std::fs::read_to_string(manifest_path) else {
        return false;
    };
    match serde_json::from_str::<Value>(&raw) {
        Ok(Value::Object(manifest)) => manifest.contains_key("manifest_version"),
        _ => false,
    }
}

/// Recover an extension from an installed Chrome profile when its CRX is bad.
///
/// The extension id is the CRX file name up to the first `_`, so
/// `<profile>/Extensions/<ID>/<version>/manifest.json` is copied into the
/// unpack cache as `<ID>_from_profile`.
pub fn recover_from_profile(
    crx_name: &str,
    profiles_root: impl AsRef<Path>,
    unpack_root: impl AsRef<Path>,
) -> Option<PathBuf> {
    let candidate = crx_name.split('_').next()?.to_uppercase();
    if candidate.len() != 32 {
        return None;
    }
    let extensions_root = profiles_root.as_ref();
    if !extensions_root.is_dir() {
        return None;
    }
    let mut matches: Vec<PathBuf> = Vec::new();
    for profile in std::fs::read_dir(extensions_root).ok()?.flatten() {
        let version_root = profile.path().join("Extensions").join(&candidate);
        let Ok(versions) = std::fs::read_dir(&version_root) else {
            continue;
        };
        for version in versions.flatten() {
            let dir = version.path();
            if dir.join("manifest.json").is_file() {
                matches.push(dir);
            }
        }
    }
    if matches.is_empty() {
        return None;
    }
    matches.sort();
    let source = matches.pop()?;
    let destination = unpack_root
        .as_ref()
        .join(format!("{candidate}{PROFILE_RECOVERY_SUFFIX}"));
    if !destination.join("manifest.json").is_file() {
        let _ = std::fs::remove_dir_all(&destination);
        copy_tree(&source, &destination).ok()?;
    }
    tracing::info!(
        "[Extensions] Recovered {candidate} from Chrome profile: {}",
        source.display()
    );
    Some(destination)
}

/// Prepare every extension for a launch: clean manifests, unpack CRXs, and
/// return the directories to load.
pub fn load_chrome_extensions(
    project_root: impl AsRef<Path>,
    unpack_root: impl AsRef<Path>,
    rektcaptcha_enabled: bool,
) -> ExtensionLoadReport {
    let project_root = project_root.as_ref();
    let unpack_root = unpack_root.as_ref();
    let mut report = ExtensionLoadReport::default();
    for dir in discover_all_extension_dirs(project_root) {
        clean_manifest(&dir);
        remove_metadata(&dir);
        report.dirs.push(dir);
    }

    let extensions_dir = project_root.join("chrome_extensions");
    let mut crx_files: Vec<PathBuf> = Vec::new();
    if let Ok(entries) = std::fs::read_dir(&extensions_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path
                .extension()
                .map(|extension| extension.to_string_lossy().to_lowercase() == "crx")
                .unwrap_or(false)
                && path.is_file()
            {
                crx_files.push(path);
            }
        }
    }
    crx_files.sort();

    if report.dirs.is_empty() && crx_files.is_empty() {
        tracing::warn!(
            "[Extensions] No extensions found anywhere. Place .crx files in chrome_extensions/ or unpacked extension folders (with manifest.json) anywhere in the project."
        );
        return report;
    }
    tracing::info!(
        "[Extensions] Processing {} CRX file(s) + {} discovered dir(s).",
        crx_files.len(),
        report.dirs.len()
    );

    for crx_path in crx_files {
        match unpack_crx(&crx_path, unpack_root, rektcaptcha_enabled) {
            Some(dir) => report.dirs.push(dir),
            None => {
                let name = crx_path
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default();
                if let Some(local_app_data) = std::env::var_os("LOCALAPPDATA") {
                    let profiles = PathBuf::from(local_app_data)
                        .join("Google")
                        .join("Chrome")
                        .join("User Data");
                    if let Some(recovered) = recover_from_profile(&name, &profiles, unpack_root) {
                        tracing::info!(
                            "[Extensions] Recovered {name} from an installed Chrome profile."
                        );
                        report.recovered.push(recovered.clone());
                        report.dirs.push(recovered);
                        continue;
                    }
                }
                tracing::warn!(
                    "[Extensions] Skipping {name}: CRX is corrupted/unreadable, cannot load."
                );
                report.failed.push(crx_path);
            }
        }
    }

    // The discovered and unpacked folders both get cleaned because Chrome
    // rejects an unpacked extension whose manifest still carries `update_url`.
    let mut prepared: Vec<PathBuf> = Vec::new();
    for dir in report.dirs.drain(..) {
        if !dir.is_dir() {
            continue;
        }
        if !rektcaptcha_enabled && is_rektcaptcha_dir(&dir) {
            tracing::info!(
                "[rektCaptcha] Globally disabled — skipping extension directory: {}",
                dir.display()
            );
            continue;
        }
        clean_manifest(&dir);
        remove_metadata(&dir);
        if rektcaptcha_enabled {
            match inject_rektcaptcha_force_on(&dir) {
                InjectOutcome::Injected => tracing::info!(
                    "[Extensions] Injected async Auto-Force-On into background.js for rektCaptcha: {}",
                    dir.display()
                ),
                InjectOutcome::Failed => tracing::warn!(
                    "[Extensions] Warning injecting background.js settings into {}",
                    dir.display()
                ),
                InjectOutcome::Skipped => {}
            }
        }
        prepared.push(dir);
    }
    report.dirs = prepared;

    if report.dirs.is_empty() {
        tracing::error!(
            "[Extensions] CRITICAL: No extensions were loaded! Place extensions anywhere in the project tree."
        );
    } else {
        tracing::info!(
            "[Extensions] Extension loading complete: {} extension(s) loaded.",
            report.dirs.len()
        );
    }
    report
}

fn is_rektcaptcha_dir(dir: &Path) -> bool {
    dir.file_name()
        .map(|name| {
            name.to_string_lossy()
                .to_lowercase()
                .contains("rektcaptcha")
        })
        .unwrap_or(false)
}

/// Prepend the async Auto-Force-On storage write to rektCaptcha's
/// `background.js`, replacing any block injected by an earlier run.
pub fn inject_rektcaptcha_force_on(ext_dir: impl AsRef<Path>) -> InjectOutcome {
    let ext_dir = ext_dir.as_ref();
    if !is_rektcaptcha_dir(ext_dir) {
        return InjectOutcome::Skipped;
    }
    let background = ext_dir.join("background.js");
    if !background.is_file() {
        return InjectOutcome::Skipped;
    }
    let Ok(source) = std::fs::read_to_string(&background) else {
        return InjectOutcome::Failed;
    };
    let stripped = if let Some(start) = source.find(REKTCAPTCHA_FORCE_ON_START) {
        match source.find(REKTCAPTCHA_FORCE_ON_END) {
            Some(end) => {
                let mut remainder = String::new();
                remainder.push_str(&source[..start]);
                remainder.push_str(&source[end + REKTCAPTCHA_FORCE_ON_END.len()..]);
                remainder
            }
            None => source[start + REKTCAPTCHA_FORCE_ON_START.len()..].to_string(),
        }
    } else {
        source
    };
    let body = stripped.trim_start_matches(['\r', '\n']);
    let injected = format!("{REKTCAPTCHA_FORCE_ON_CODE}{body}");
    match std::fs::write(&background, injected) {
        Ok(()) => InjectOutcome::Injected,
        Err(_) => InjectOutcome::Failed,
    }
}

fn extract_zip(bytes: &[u8], destination: &Path) -> EnvResult<()> {
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes))?;
    archive.extract(destination)?;
    Ok(())
}

fn copy_tree(source: &Path, destination: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(destination)?;
    for entry in std::fs::read_dir(source)? {
        let entry = entry?;
        let target = destination.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_tree(&entry.path(), &target)?;
        } else {
            std::fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

fn modified_seconds(path: &Path) -> u64 {
    std::fs::metadata(path)
        .and_then(|meta| meta.modified())
        .ok()
        .and_then(|modified| modified.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|elapsed| elapsed.as_secs())
        .unwrap_or(0)
}

/// MD5 of `bytes` as lowercase hex.
pub fn md5_hex(bytes: &[u8]) -> String {
    let digest = md5_digest(bytes);
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn md5_digest(input: &[u8]) -> [u8; 16] {
    const SHIFTS: [u32; 64] = [
        7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20, 5,
        9, 14, 20, 5, 9, 14, 20, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 6, 10,
        15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
    ];
    let mut constants = [0u32; 64];
    for (index, constant) in constants.iter_mut().enumerate() {
        *constant = ((index as f64 + 1.0).sin().abs() * 4_294_967_296.0) as u32;
    }

    let mut message = input.to_vec();
    let bit_len = (input.len() as u64).wrapping_mul(8);
    message.push(0x80);
    while message.len() % 64 != 56 {
        message.push(0);
    }
    message.extend_from_slice(&bit_len.to_le_bytes());

    let mut state: [u32; 4] = [0x6745_2301, 0xefcd_ab89, 0x98ba_dcfe, 0x1032_5476];
    for chunk in message.chunks(64) {
        let mut words = [0u32; 16];
        for (index, word) in words.iter_mut().enumerate() {
            let start = index * 4;
            *word = u32::from_le_bytes([
                chunk[start],
                chunk[start + 1],
                chunk[start + 2],
                chunk[start + 3],
            ]);
        }
        let (mut a, mut b, mut c, mut d) = (state[0], state[1], state[2], state[3]);
        for index in 0..64 {
            let (function, word_index) = match index {
                0..=15 => ((b & c) | (!b & d), index),
                16..=31 => ((d & b) | (!d & c), (5 * index + 1) % 16),
                32..=47 => (b ^ c ^ d, (3 * index + 5) % 16),
                _ => (c ^ (b | !d), (7 * index) % 16),
            };
            let temp = d;
            d = c;
            c = b;
            let sum = a
                .wrapping_add(function)
                .wrapping_add(constants[index])
                .wrapping_add(words[word_index]);
            b = b.wrapping_add(sum.rotate_left(SHIFTS[index]));
            a = temp;
        }
        state[0] = state[0].wrapping_add(a);
        state[1] = state[1].wrapping_add(b);
        state[2] = state[2].wrapping_add(c);
        state[3] = state[3].wrapping_add(d);
    }

    let mut digest = [0u8; 16];
    for (index, word) in state.iter().enumerate() {
        digest[index * 4..index * 4 + 4].copy_from_slice(&word.to_le_bytes());
    }
    digest
}

/// Manifest summary for one extension directory.
pub fn manifest_summary(ext_dir: impl AsRef<Path>) -> Option<BTreeMap<String, String>> {
    let manifest = read_manifest(ext_dir)?;
    let mut summary = BTreeMap::new();
    for key in ["name", "version", "manifest_version"] {
        if let Some(value) = manifest.get(key) {
            let rendered = match value {
                Value::String(text) => text.clone(),
                other => other.to_string(),
            };
            summary.insert(key.to_string(), rendered);
        }
    }
    Some(summary)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn write_zip(path: &Path, members: &[(&str, &str)]) {
        let file = std::fs::File::create(path).expect("create zip");
        let mut writer = zip::ZipWriter::new(file);
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        for (name, contents) in members {
            writer.start_file(*name, options).expect("member");
            writer.write_all(contents.as_bytes()).expect("write member");
        }
        writer.finish().expect("finish");
    }

    fn crx_with_header(zip_bytes: &[u8], proto_len: u32) -> Vec<u8> {
        let mut raw = Vec::new();
        raw.extend_from_slice(b"Cr24");
        raw.extend_from_slice(&3u32.to_le_bytes());
        raw.extend_from_slice(&proto_len.to_le_bytes());
        raw.extend(std::iter::repeat_n(0x00, proto_len as usize));
        raw.extend_from_slice(zip_bytes);
        raw
    }

    #[test]
    fn md5_matches_known_digests() {
        assert_eq!(md5_hex(b""), "d41d8cd98f00b204e9800998ecf8427e");
        assert_eq!(md5_hex(b"abc"), "900150983cd24fb0d6963f7d28e17f72");
        assert_eq!(
            md5_hex(b"The quick brown fox jumps over the lazy dog"),
            "9e107d9d372bb6826bd81d3542a419d6"
        );
    }

    #[test]
    fn unpacks_crx3_headers_and_plain_zips() {
        let dir = tempfile::tempdir().expect("tempdir");
        let zip_path = dir.path().join("inner.zip");
        write_zip(
            &zip_path,
            &[
                (
                    "manifest.json",
                    r#"{"manifest_version":3,"name":"t","update_url":"http://x"}"#,
                ),
                ("background.js", "x"),
            ],
        );
        let zip_bytes = std::fs::read(&zip_path).expect("zip");

        let crx = dir.path().join("extension.crx");
        std::fs::write(&crx, crx_with_header(&zip_bytes, 16)).expect("crx");
        let unpack_root = dir.path().join("unpacked");
        let unpacked = unpack_crx(&crx, &unpack_root, true).expect("unpack");
        assert!(unpacked.join("manifest.json").is_file());
        let manifest = std::fs::read_to_string(unpacked.join("manifest.json")).expect("manifest");
        assert!(!manifest.contains("update_url"));

        let plain = dir.path().join("plain.crx");
        std::fs::write(&plain, &zip_bytes).expect("plain");
        let unpacked_plain = unpack_crx(&plain, &unpack_root, true).expect("plain unpack");
        assert!(unpacked_plain.join("manifest.json").is_file());
    }

    #[test]
    fn zip_entries_cannot_escape_the_unpack_directory() {
        let dir = tempfile::tempdir().expect("tempdir");
        let zip_path = dir.path().join("inner.zip");
        write_zip(
            &zip_path,
            &[
                ("manifest.json", r#"{"manifest_version":3,"name":"t"}"#),
                ("../../escaped.txt", "escaped"),
                ("..\\escaped_win.txt", "escaped"),
            ],
        );
        let zip_bytes = std::fs::read(&zip_path).expect("zip");
        let crx = dir.path().join("extension.crx");
        std::fs::write(&crx, crx_with_header(&zip_bytes, 16)).expect("crx");

        let unpack_root = dir.path().join("unpacked");
        let unpacked = unpack_crx(&crx, &unpack_root, true);

        // Whatever the archive claims, nothing lands above the unpack root.
        assert!(!dir.path().join("escaped.txt").exists());
        assert!(!dir.path().join("escaped_win.txt").exists());
        if let Some(path) = unpacked {
            assert!(
                path.starts_with(&unpack_root),
                "unpacked into {}",
                path.display()
            );
            assert!(path.join("manifest.json").is_file());
        }
    }

    #[test]
    fn finds_zip_magic_after_a_false_positive_header() {
        let dir = tempfile::tempdir().expect("tempdir");
        let zip_path = dir.path().join("inner.zip");
        write_zip(&zip_path, &[("manifest.json", r#"{"manifest_version":2}"#)]);
        let zip_bytes = std::fs::read(&zip_path).expect("zip");

        // The header misdeclares its protobuf length and embeds the ZIP
        // signature itself, so only the scan finds the real archive.
        let mut raw = Vec::new();
        raw.extend_from_slice(b"Cr24");
        raw.extend_from_slice(&3u32.to_le_bytes());
        raw.extend_from_slice(&40u32.to_le_bytes());
        raw.extend(std::iter::repeat_n(0x00, 20));
        raw[20] = b'P';
        raw[21] = b'K';
        raw[22] = 0x03;
        raw[23] = 0x04;
        raw.extend_from_slice(&zip_bytes);

        let crx = dir.path().join("tricky.crx");
        std::fs::write(&crx, raw).expect("crx");
        let unpacked = unpack_crx(&crx, dir.path().join("out"), true).expect("unpack");
        assert!(unpacked.join("manifest.json").is_file());
    }

    #[test]
    fn corrupted_archives_report_failure_and_clean_up() {
        let dir = tempfile::tempdir().expect("tempdir");
        let crx = dir.path().join("bad.crx");
        std::fs::write(&crx, b"not a crx at all").expect("write");
        let unpack_root = dir.path().join("out");
        assert!(unpack_crx(&crx, &unpack_root, true).is_none());
        let leftovers: Vec<_> = std::fs::read_dir(&unpack_root)
            .map(|entries| entries.flatten().collect())
            .unwrap_or_default();
        assert!(leftovers.is_empty());
    }

    #[test]
    fn rektcaptcha_defaults_are_flipped_only_for_that_extension() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::create_dir_all(dir.path()).expect("dir");
        std::fs::write(
            dir.path().join("background.js"),
            format!("const e={{{REKTCAPTCHA_FLAGS_OFF},other:!1}}"),
        )
        .expect("write");
        assert_eq!(
            patch_rektcaptcha_defaults(dir.path(), "rektCaptcha_1_2", true),
            PatchOutcome::Patched
        );
        let patched = std::fs::read_to_string(dir.path().join("background.js")).expect("read");
        assert!(patched.contains(REKTCAPTCHA_FLAGS_ON));
        assert!(patched.contains("other:!1"));
        assert_eq!(
            patch_rektcaptcha_defaults(dir.path(), "rektCaptcha_1_2", true),
            PatchOutcome::AlreadyPatched
        );
        assert_eq!(
            patch_rektcaptcha_defaults(dir.path(), "rektCaptcha_1_2", false),
            PatchOutcome::Skipped
        );
        assert_eq!(
            patch_rektcaptcha_defaults(dir.path(), "other", true),
            PatchOutcome::Skipped
        );

        let empty = tempfile::tempdir().expect("tempdir");
        assert_eq!(
            patch_rektcaptcha_defaults(empty.path(), "rektcaptcha", true),
            PatchOutcome::NoBackgroundScript
        );
        std::fs::write(empty.path().join("background.js"), "nothing here").expect("write");
        assert_eq!(
            patch_rektcaptcha_defaults(empty.path(), "rektcaptcha", true),
            PatchOutcome::FlagsMissing
        );
    }

    #[test]
    fn metadata_and_manifests_are_cleaned() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::create_dir_all(dir.path().join(FORBIDDEN_METADATA_DIR)).expect("metadata");
        std::fs::write(
            dir.path().join("manifest.json"),
            r#"{"name":"x","update_url":"http://a","manifest_version":3}"#,
        )
        .expect("manifest");
        assert!(remove_metadata(dir.path()));
        assert!(!remove_metadata(dir.path()));
        assert!(clean_manifest(dir.path()));
        let manifest = std::fs::read_to_string(dir.path().join("manifest.json")).expect("read");
        assert!(!manifest.contains("update_url"));
        assert!(!clean_manifest(dir.path()));
    }

    #[test]
    fn discovery_finds_nested_extensions_and_skips_build_trees() {
        let dir = tempfile::tempdir().expect("tempdir");
        let ext = dir.path().join("chrome_extensions").join("one");
        std::fs::create_dir_all(&ext).expect("ext");
        std::fs::write(ext.join("manifest.json"), r#"{"manifest_version":3}"#).expect("manifest");
        let nested = dir.path().join("vendor").join("two");
        std::fs::create_dir_all(&nested).expect("nested");
        std::fs::write(nested.join("manifest.json"), r#"{"manifest_version":2}"#)
            .expect("manifest");
        let ignored = dir.path().join("node_modules").join("three");
        std::fs::create_dir_all(&ignored).expect("ignored");
        std::fs::write(ignored.join("manifest.json"), r#"{"manifest_version":3}"#)
            .expect("manifest");
        let invalid = dir.path().join("not_an_extension");
        std::fs::create_dir_all(&invalid).expect("invalid");
        std::fs::write(invalid.join("manifest.json"), r#"{"name":"x"}"#).expect("manifest");

        let found = discover_all_extension_dirs(dir.path());
        assert!(found.contains(&ext));
        assert!(found.contains(&nested));
        assert!(!found.iter().any(|path| path.starts_with(&ignored)));
        assert!(!found.contains(&invalid));
    }

    fn write_manifest(dir: &Path) {
        std::fs::create_dir_all(dir).expect("dir");
        std::fs::write(dir.join("manifest.json"), r#"{"manifest_version":3}"#).expect("manifest");
    }

    #[test]
    fn load_report_orders_dirs_and_records_failures() {
        let dir = tempfile::tempdir().expect("tempdir");
        write_manifest(&dir.path().join("chrome_extensions").join("known"));
        let crx_dir = dir.path().join("chrome_extensions");
        std::fs::write(crx_dir.join("Broken_1_0.crx"), b"nonsense").expect("crx");
        let report = load_chrome_extensions(dir.path(), dir.path().join("_ext_unpacked"), true);
        assert_eq!(report.dirs.len(), 1);
        assert_eq!(report.failed.len(), 1);
        assert!(report.failed[0].ends_with("Broken_1_0.crx"));
        assert_eq!(report.unique_dirs(), report.dirs);
    }

    #[test]
    fn missing_extensions_produce_an_empty_report() {
        let dir = tempfile::tempdir().expect("tempdir");
        let report = load_chrome_extensions(dir.path(), dir.path().join("_ext_unpacked"), true);
        assert!(report.dirs.is_empty() && report.failed.is_empty() && report.recovered.is_empty());
    }

    #[test]
    fn profiles_supply_a_fallback_copy() {
        let dir = tempfile::tempdir().expect("tempdir");
        let ext_id = "ABCDEFGHIJKLMNOPQRSTUVWXYZABCDEF";
        let installed = dir
            .path()
            .join("Default")
            .join("Extensions")
            .join(ext_id)
            .join("1.2");
        write_manifest(&installed);
        let unpack_root = dir.path().join("_ext_unpacked");
        let recovered =
            recover_from_profile(&format!("{ext_id}_1_2.crx"), dir.path(), &unpack_root)
                .expect("recovered");
        assert!(recovered.join("manifest.json").is_file());
        assert!(recovered.ends_with(format!("{ext_id}{PROFILE_RECOVERY_SUFFIX}")));
        assert!(recover_from_profile("short.crx", dir.path(), &unpack_root).is_none());
        assert!(recover_from_profile(
            "ZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZ_x.crx",
            dir.path(),
            &unpack_root
        )
        .is_none());
    }

    #[test]
    fn force_on_block_is_prepended_once_and_never_stacked() {
        let dir = tempfile::tempdir().expect("tempdir");
        let ext = dir.path().join("rektCaptcha-1.0");
        std::fs::create_dir_all(&ext).expect("dir");
        std::fs::write(ext.join("background.js"), "\r\n\r\nconst a=1;\n").expect("write");

        assert_eq!(inject_rektcaptcha_force_on(&ext), InjectOutcome::Injected);
        let once = std::fs::read_to_string(ext.join("background.js")).expect("read");
        assert!(once.starts_with(REKTCAPTCHA_FORCE_ON_START));
        assert!(once.contains("recaptcha_auto_solve: true"));
        assert!(once.ends_with("const a=1;\n"));
        assert_eq!(once.matches(REKTCAPTCHA_FORCE_ON_START).count(), 1);

        assert_eq!(inject_rektcaptcha_force_on(&ext), InjectOutcome::Injected);
        let twice = std::fs::read_to_string(ext.join("background.js")).expect("read");
        assert_eq!(twice.matches(REKTCAPTCHA_FORCE_ON_START).count(), 1);
        assert_eq!(twice.matches("const a=1;").count(), 1);
        assert!(twice.ends_with("const a=1;\n"));

        let other = dir.path().join("unrelated");
        std::fs::create_dir_all(&other).expect("dir");
        std::fs::write(other.join("background.js"), "x").expect("write");
        assert_eq!(inject_rektcaptcha_force_on(&other), InjectOutcome::Skipped);
        assert_eq!(
            inject_rektcaptcha_force_on(ext.join("missing")),
            InjectOutcome::Skipped
        );
    }

    #[test]
    fn force_on_recovers_from_a_dangling_start_marker() {
        let dir = tempfile::tempdir().expect("tempdir");
        let ext = dir.path().join("rektCaptcha");
        std::fs::create_dir_all(&ext).expect("dir");
        std::fs::write(
            ext.join("background.js"),
            format!("{REKTCAPTCHA_FORCE_ON_START}\nconst keep=1;\n"),
        )
        .expect("write");
        assert_eq!(inject_rektcaptcha_force_on(&ext), InjectOutcome::Injected);
        let content = std::fs::read_to_string(ext.join("background.js")).expect("read");
        assert_eq!(content.matches(REKTCAPTCHA_FORCE_ON_START).count(), 1);
        assert!(content.contains("const keep=1;"));
    }

    #[test]
    fn load_extension_arguments_merge_without_duplicates() {
        let dirs = vec![PathBuf::from("/ext/a"), PathBuf::from("/ext/b")];
        assert_eq!(
            merge_load_extension_arg(&[], &dirs),
            Some(format!("{}{}{}", "/ext/a", ",", "/ext/b"))
        );
        let existing = vec!["/session/ext".to_string(), "/ext/a".to_string()];
        assert_eq!(
            merge_load_extension_arg(&existing, &dirs),
            Some("/session/ext,/ext/a,/ext/b".to_string())
        );
        assert_eq!(merge_load_extension_arg(&[], &[]), None);
        assert_eq!(merge_load_extension_arg(&[" , ".to_string()], &[]), None);
    }

    #[test]
    fn globally_disabled_rektcaptcha_is_dropped_during_preparation() {
        let dir = tempfile::tempdir().expect("tempdir");
        let rekt = dir.path().join("chrome_extensions").join("rektCaptcha");
        std::fs::create_dir_all(&rekt).expect("dir");
        std::fs::write(rekt.join("manifest.json"), r#"{"manifest_version":3}"#).expect("manifest");
        std::fs::write(rekt.join("background.js"), "const a=1;\n").expect("write");
        let other = dir.path().join("chrome_extensions").join("helper");
        std::fs::create_dir_all(&other).expect("dir");
        std::fs::write(other.join("manifest.json"), r#"{"manifest_version":3}"#).expect("manifest");

        let enabled = load_chrome_extensions(dir.path(), dir.path().join(UNPACK_ROOT), true);
        assert_eq!(enabled.dirs.len(), 2);
        let background = std::fs::read_to_string(rekt.join("background.js")).expect("read");
        assert!(background.starts_with(REKTCAPTCHA_FORCE_ON_START));

        let disabled = load_chrome_extensions(dir.path(), dir.path().join(UNPACK_ROOT), false);
        assert_eq!(disabled.dirs.len(), 1);
        assert!(disabled.dirs[0].ends_with("helper"));
        assert!(disabled.load_extension_arg().is_some());
    }

    #[test]
    fn manifest_summaries_expose_identity_fields() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(
            dir.path().join("manifest.json"),
            r#"{"name":"Ext","version":"1.2.3","manifest_version":3}"#,
        )
        .expect("manifest");
        let summary = manifest_summary(dir.path()).expect("summary");
        assert_eq!(summary["name"], "Ext");
        assert_eq!(summary["version"], "1.2.3");
        assert_eq!(summary["manifest_version"], "3");
    }
}
