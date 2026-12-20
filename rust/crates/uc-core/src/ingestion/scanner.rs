//! Parallel source scanners for credential and cookie ingestion.
//!
//! Port of `_scan_archive_source`, `_scan_folder_root`, `_scan_flat_cred_file`,
//! and `scan_sources_parallel`. Sources can be ZIP archives, single credential
//! files, or folders walked to `max_depth`. Results are deduplicated globally on
//! `(email, password)`, and a cookie path present in one source wins over a
//! missing one from another.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use crate::ingestion::cookies::CookieFileDetector;
use crate::ingestion::credentials::CredentialFileDetector;

/// Credential file names recognised inside archives.
const ARCHIVE_CRED_NAMES: [&str; 4] = [
    "passwords.txt",
    "password.txt",
    "creds.txt",
    "credentials.txt",
];

/// Arity cap on concurrent source workers.
const MAX_WORKERS: usize = 32;

/// A hit as the workers collect it: login, password, cookie path, and whether
/// the source was an archive.
type PendingHit = (String, String, Option<PathBuf>, bool);

/// One credential discovered by a scan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScanHit {
    /// Login.
    pub email: String,
    /// Password.
    pub password: String,
    /// Cookie jar paired with the credential, when the source carried one.
    pub cookie_path: Option<PathBuf>,
    /// Whether the hit came from an archive, which triggers field encryption.
    pub is_archive: bool,
}

/// Counters a scan reports as it progresses.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScanDelta {
    /// Newly discovered credentials.
    pub found: usize,
    /// Sources or files skipped.
    pub skipped: usize,
    /// Sources or files that failed.
    pub errors: usize,
    /// Directory the scan is currently working in.
    pub current_path: Option<PathBuf>,
}

impl ScanDelta {
    /// Found-delta report.
    pub fn found(count: usize) -> Self {
        Self {
            found: count,
            ..Self::default()
        }
    }

    /// Skip-delta report.
    pub fn skipped(count: usize) -> Self {
        Self {
            skipped: count,
            ..Self::default()
        }
    }

    /// Error-delta report.
    pub fn errors(count: usize) -> Self {
        Self {
            errors: count,
            ..Self::default()
        }
    }

    /// Current-directory report.
    pub fn at(path: impl Into<PathBuf>) -> Self {
        Self {
            current_path: Some(path.into()),
            ..Self::default()
        }
    }
}

/// Progress sinks handed to a scan.
pub struct ScanCallbacks<'a> {
    /// Human-readable progress and warning lines.
    pub log: &'a (dyn Fn(&str) + Sync),
    /// Counter updates.
    pub stat: &'a (dyn Fn(ScanDelta) + Sync),
}

/// Options for [`scan_sources_parallel`].
pub struct ScanOptions<'a> {
    /// Requested worker count; clamped to the source count and 32.
    pub workers: usize,
    /// Directory depth limit; `None` walks every level.
    pub max_depth: Option<usize>,
    /// Preferred credential encoding, or `auto`.
    pub encoding: String,
    /// Cooperative cancellation flag.
    pub cancel: &'a AtomicBool,
    /// Progress sinks.
    pub callbacks: &'a ScanCallbacks<'a>,
}

impl<'a> ScanOptions<'a> {
    /// Defaults matching the reference: 4 workers, no depth limit, `auto`.
    pub fn new(cancel: &'a AtomicBool, callbacks: &'a ScanCallbacks<'a>) -> Self {
        Self {
            workers: 4,
            max_depth: None,
            encoding: "auto".to_string(),
            cancel,
            callbacks,
        }
    }
}

/// Scan one or more sources concurrently.
///
/// Each source is dispatched by extension first, so a `.zip` is read as an
/// archive even though it is also a file. A source may carry the display
/// prefixes `[ZIP] ` or `[RAR] `, which are stripped before use. Untouched
/// sources are reported and counted as errors, as in the reference.
pub fn scan_sources_parallel(sources: &[String], options: &ScanOptions<'_>) -> Vec<ScanHit> {
    if sources.is_empty() {
        (options.callbacks.log)("[DONE] 0 unique pairs aggregated across 0 source(s).");
        return Vec::new();
    }

    let workers = options.workers.clamp(1, MAX_WORKERS).min(sources.len());
    let cursor = Arc::new(Mutex::new(0usize));
    let collected: Arc<Mutex<Vec<PendingHit>>> = Arc::new(Mutex::new(Vec::new()));
    let index: Arc<Mutex<HashMap<(String, String), usize>>> = Arc::new(Mutex::new(HashMap::new()));
    let cancel = options.cancel;

    std::thread::scope(|scope| {
        for _ in 0..workers {
            let cursor = Arc::clone(&cursor);
            let collected = Arc::clone(&collected);
            let index = Arc::clone(&index);
            let callbacks = options.callbacks;
            let encoding = options.encoding.clone();
            let max_depth = options.max_depth;
            scope.spawn(move || loop {
                if cancel.load(Ordering::SeqCst) {
                    return;
                }
                let position = {
                    let mut guard = cursor.lock().expect("scan cursor");
                    let position = *guard;
                    *guard += 1;
                    position
                };
                let Some(source) = sources.get(position) else {
                    return;
                };
                let hits = process_source(source, &encoding, max_depth, cancel, callbacks);
                let mut collected = collected.lock().expect("scan results");
                let mut index = index.lock().expect("scan index");
                for hit in hits {
                    let key = (hit.email.clone(), hit.password.clone());
                    match index.get(&key) {
                        Some(existing) => {
                            let slot = &mut collected[*existing];
                            if hit.cookie_path.is_some() && slot.2.is_none() {
                                slot.2 = hit.cookie_path;
                            }
                            slot.3 |= hit.is_archive;
                        }
                        None => {
                            index.insert(key, collected.len());
                            collected.push((
                                hit.email,
                                hit.password,
                                hit.cookie_path,
                                hit.is_archive,
                            ));
                        }
                    }
                }
            });
        }
    });

    let collected = Arc::try_unwrap(collected)
        .map(|guard| guard.into_inner().expect("scan results"))
        .unwrap_or_else(|shared| shared.lock().expect("scan results").clone());
    let hits: Vec<ScanHit> = collected
        .into_iter()
        .map(|(email, password, cookie_path, is_archive)| ScanHit {
            email,
            password,
            cookie_path,
            is_archive,
        })
        .collect();
    (options.callbacks.log)(&format!(
        "[DONE] {} unique pairs aggregated across {} source(s).",
        hits.len(),
        sources.len()
    ));
    hits
}

/// Legacy single-folder shim (`scan_logs_folder`).
pub fn scan_logs_folder(root: &str) -> Vec<ScanHit> {
    let cancel = AtomicBool::new(false);
    let log = |_: &str| {};
    let stat = |_: ScanDelta| {};
    let callbacks = ScanCallbacks {
        log: &log,
        stat: &stat,
    };
    let mut options = ScanOptions::new(&cancel, &callbacks);
    options.workers = 1;
    scan_sources_parallel(&[root.to_string()], &options)
}

fn process_source(
    source: &str,
    encoding: &str,
    max_depth: Option<usize>,
    cancel: &AtomicBool,
    callbacks: &ScanCallbacks<'_>,
) -> Vec<ScanHit> {
    if cancel.load(Ordering::SeqCst) {
        return Vec::new();
    }
    let real = source
        .strip_prefix("[ZIP] ")
        .or_else(|| source.strip_prefix("[RAR] "))
        .unwrap_or(source);
    (callbacks.log)(&format!("[SOURCE] Starting: {real}"));

    let path = Path::new(real);
    let extension = path
        .extension()
        .map(|ext| ext.to_string_lossy().to_lowercase())
        .unwrap_or_default();

    if (extension == "zip" || extension == "rar") && path.is_file() {
        return scan_archive_source(path, encoding, cancel, callbacks);
    }
    if path.is_file() {
        return scan_flat_cred_file(path, encoding, cancel, callbacks);
    }
    if path.is_dir() {
        return scan_folder_root(path, max_depth, encoding, cancel, callbacks);
    }
    (callbacks.log)(&format!("[WARN] Source not found: {real}"));
    (callbacks.stat)(ScanDelta::errors(1));
    Vec::new()
}

/// Parse a single credential file; the hit has no cookie path.
pub fn scan_flat_cred_file(
    path: &Path,
    encoding: &str,
    cancel: &AtomicBool,
    callbacks: &ScanCallbacks<'_>,
) -> Vec<ScanHit> {
    let pairs = match CredentialFileDetector::try_parse(path, encoding) {
        Ok(pairs) => pairs,
        Err(error) => {
            (callbacks.log)(&format!(
                "[ERROR] Failed to parse {}: {error}",
                path.display()
            ));
            (callbacks.stat)(ScanDelta::errors(1));
            return Vec::new();
        }
    };
    let mut results = Vec::new();
    for pair in pairs {
        if cancel.load(Ordering::SeqCst) {
            break;
        }
        if !pair.login.is_empty() && !pair.password.is_empty() {
            results.push(ScanHit {
                email: pair.login,
                password: pair.password,
                cookie_path: None,
                is_archive: false,
            });
        }
    }
    (callbacks.stat)(ScanDelta::found(results.len()));
    (callbacks.log)(&format!(
        "[FILE] {} credential(s) parsed from: {}",
        results.len(),
        path.display()
    ));
    results
}

/// Walk one root folder, pairing each credential file with a cookie jar found
/// in the same directory.
pub fn scan_folder_root(
    root: &Path,
    max_depth: Option<usize>,
    encoding: &str,
    cancel: &AtomicBool,
    callbacks: &ScanCallbacks<'_>,
) -> Vec<ScanHit> {
    let mut pairs: Vec<((String, String), Option<PathBuf>)> = Vec::new();
    let mut positions: HashMap<(String, String), usize> = HashMap::new();
    let mut directory_count = 0usize;
    let mut directories = vec![root.to_path_buf()];

    while let Some(directory) = directories.pop() {
        if cancel.load(Ordering::SeqCst) {
            break;
        }
        if let Some(limit) = max_depth {
            let depth = directory
                .strip_prefix(root)
                .map(|relative| relative.components().count())
                .unwrap_or(0);
            if depth >= limit {
                continue;
            }
        }
        directory_count += 1;
        if directory_count.is_multiple_of(50) {
            (callbacks.stat)(ScanDelta::at(directory.clone()));
        }

        let mut names: Vec<String> = Vec::new();
        let mut children: Vec<PathBuf> = Vec::new();
        let Ok(entries) = std::fs::read_dir(&directory) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            match entry.file_type() {
                Ok(kind) if kind.is_dir() => children.push(path),
                Ok(_) => {
                    if let Some(name) = path.file_name() {
                        names.push(name.to_string_lossy().into_owned());
                    }
                }
                Err(_) => {}
            }
        }
        children.sort();
        names.sort();

        let filenames_lower: std::collections::BTreeMap<String, String> = names
            .into_iter()
            .map(|name| (name.to_lowercase(), name))
            .collect();
        let credential_path = CredentialFileDetector::detect(&directory, &filenames_lower);
        let mut cookie_path = CookieFileDetector::detect(&directory, &filenames_lower);

        let Some(credential_path) = credential_path else {
            (callbacks.stat)(ScanDelta::skipped(1));
            directories.extend(children);
            continue;
        };

        if let Some(candidate) = cookie_path.clone() {
            let cookies = CookieFileDetector::parse(&candidate);
            if !CookieFileDetector::validate(&cookies) {
                cookie_path = None;
                (callbacks.stat)(ScanDelta::skipped(1));
            }
        }

        let credential_pairs = match CredentialFileDetector::try_parse(&credential_path, encoding) {
            Ok(pairs) => pairs,
            Err(error) => {
                (callbacks.log)(&format!(
                    "[WARN] Credential parse error at {}: {error}",
                    credential_path.display()
                ));
                (callbacks.stat)(ScanDelta::errors(1));
                directories.extend(children);
                continue;
            }
        };

        let mut new_in_directory = 0usize;
        for pair in credential_pairs {
            if pair.login.is_empty() || pair.password.is_empty() {
                continue;
            }
            let key = (pair.login, pair.password);
            match positions.get(&key) {
                Some(existing) => {
                    if cookie_path.is_some() && pairs[*existing].1.is_none() {
                        pairs[*existing].1 = cookie_path.clone();
                        new_in_directory += 1;
                    }
                }
                None => {
                    positions.insert(key.clone(), pairs.len());
                    pairs.push((key, cookie_path.clone()));
                    new_in_directory += 1;
                }
            }
        }
        if new_in_directory > 0 {
            (callbacks.stat)(ScanDelta::found(new_in_directory));
        }
        directories.extend(children);
    }

    pairs
        .into_iter()
        .map(|((email, password), cookie_path)| ScanHit {
            email,
            password,
            cookie_path,
            is_archive: false,
        })
        .collect()
}

/// Read a ZIP archive in memory and parse every credential member.
///
/// RAR archives have no in-process reader, so they are reported and skipped the
/// same way the reference skips them when `rarfile` is absent.
pub fn scan_archive_source(
    archive_path: &Path,
    encoding: &str,
    cancel: &AtomicBool,
    callbacks: &ScanCallbacks<'_>,
) -> Vec<ScanHit> {
    let extension = archive_path
        .extension()
        .map(|ext| ext.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    if extension == "rar" {
        (callbacks.log)(&format!(
            "[WARN] RAR reader not available — skipping {}",
            archive_path.display()
        ));
        (callbacks.stat)(ScanDelta::skipped(1));
        return Vec::new();
    }
    if extension != "zip" {
        (callbacks.log)(&format!(
            "[WARN] Unsupported archive format: {}",
            archive_path.display()
        ));
        (callbacks.stat)(ScanDelta::skipped(1));
        return Vec::new();
    }

    let bytes = match std::fs::read(archive_path) {
        Ok(bytes) => bytes,
        Err(error) => {
            (callbacks.log)(&format!(
                "[ERROR] Archive scan failed for {}: {error}",
                archive_path.display()
            ));
            (callbacks.stat)(ScanDelta::errors(1));
            return Vec::new();
        }
    };
    let mut archive = match zip::ZipArchive::new(std::io::Cursor::new(bytes)) {
        Ok(archive) => archive,
        Err(error) => {
            (callbacks.log)(&format!(
                "[ERROR] Bad ZIP file {}: {error}",
                archive_path.display()
            ));
            (callbacks.stat)(ScanDelta::errors(1));
            return Vec::new();
        }
    };

    let mut members: HashMap<String, Vec<u8>> = HashMap::new();
    for position in 0..archive.len() {
        if cancel.load(Ordering::SeqCst) {
            break;
        }
        let mut member = match archive.by_index(position) {
            Ok(member) => member,
            Err(error) => {
                (callbacks.log)(&format!(
                    "[ERROR] Archive scan failed for {}: {error}",
                    archive_path.display()
                ));
                (callbacks.stat)(ScanDelta::errors(1));
                continue;
            }
        };
        if member.is_dir() {
            continue;
        }
        let name = member.name().to_string();
        let mut buffer = Vec::new();
        if std::io::Read::read_to_end(&mut member, &mut buffer).is_err() {
            (callbacks.stat)(ScanDelta::errors(1));
            continue;
        }
        members.insert(name, buffer);
    }

    let mut credential_entries: Vec<String> = Vec::new();
    for name in members.keys() {
        let base = name.rsplit('/').next().unwrap_or(name).to_lowercase();
        if ARCHIVE_CRED_NAMES.contains(&base.as_str()) {
            credential_entries.push(name.clone());
        }
    }
    credential_entries.sort();

    let mut results = Vec::new();
    for name in credential_entries {
        if cancel.load(Ordering::SeqCst) {
            break;
        }
        let Some(raw) = members.get(&name) else {
            continue;
        };
        let text = decode_replace(raw, encoding);
        let pairs = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            CredentialFileDetector::parse_text(&text)
        })) {
            Ok(pairs) => pairs,
            Err(_) => {
                (callbacks.log)(&format!(
                    "[WARN] Credential parse error in archive member {name}"
                ));
                (callbacks.stat)(ScanDelta::errors(1));
                continue;
            }
        };
        for pair in pairs {
            if pair.login.is_empty() || pair.password.is_empty() {
                continue;
            }
            results.push(ScanHit {
                email: pair.login,
                password: pair.password,
                cookie_path: None,
                is_archive: true,
            });
        }
    }

    let found = results.len();
    (callbacks.stat)(ScanDelta::found(found));
    (callbacks.log)(&format!(
        "[ARCHIVE] {found} credential(s) parsed from memory stream: {}",
        archive_path.display()
    ));
    results
}

fn decode_replace(bytes: &[u8], encoding: &str) -> String {
    let chosen = if encoding == "auto" {
        "utf-8"
    } else {
        encoding
    };
    match chosen.to_lowercase().as_str() {
        "utf-8" | "utf8" => String::from_utf8_lossy(bytes).into_owned(),
        "utf-16" | "utf16" => match CredentialFileDetector::read_text_from_bytes(bytes, "utf-16") {
            Some(text) => text,
            None => String::from_utf8_lossy(bytes).into_owned(),
        },
        "latin-1" | "latin1" | "iso-8859-1" => bytes.iter().map(|byte| char::from(*byte)).collect(),
        other => CredentialFileDetector::read_text_from_bytes(bytes, other)
            .unwrap_or_else(|| String::from_utf8_lossy(bytes).into_owned()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::sync::atomic::AtomicUsize;

    type LogCallback = Box<dyn Fn(&str) + Sync + Send>;
    type StatCallback = Box<dyn Fn(ScanDelta) + Sync + Send>;

    fn silent_callbacks() -> ScanCallbacks<'static> {
        static LOG: std::sync::OnceLock<LogCallback> = std::sync::OnceLock::new();
        static STAT: std::sync::OnceLock<StatCallback> = std::sync::OnceLock::new();
        let log = LOG.get_or_init(|| Box::new(|_: &str| {}));
        let stat = STAT.get_or_init(|| Box::new(|_: ScanDelta| {}));
        ScanCallbacks {
            log: log.as_ref(),
            stat: stat.as_ref(),
        }
    }

    fn zip_archive(path: &Path, members: &[(&str, &str)]) {
        let file = std::fs::File::create(path).expect("create archive");
        let mut writer = zip::ZipWriter::new(file);
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        for (name, contents) in members {
            writer.start_file(*name, options).expect("start member");
            writer.write_all(contents.as_bytes()).expect("write member");
        }
        writer.finish().expect("finish archive");
    }

    #[test]
    fn scans_folder_and_pairs_cookies_in_the_same_directory() {
        let dir = tempfile::tempdir().expect("tempdir");
        let nested = dir.path().join("profile");
        std::fs::create_dir_all(&nested).expect("mkdir");
        std::fs::write(nested.join("Passwords.txt"), "a@test.dev:secret1\n").expect("write");
        std::fs::write(
            nested.join("cookies.json"),
            r#"[{"domain":"a.test","name":"sid","value":"v"}]"#,
        )
        .expect("write");

        let cancel = AtomicBool::new(false);
        let callbacks = silent_callbacks();
        let options = ScanOptions::new(&cancel, &callbacks);
        let hits = scan_sources_parallel(&[dir.path().to_string_lossy().into_owned()], &options);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].email, "a@test.dev");
        assert!(hits[0]
            .cookie_path
            .as_ref()
            .expect("cookie path")
            .ends_with("cookies.json"));
    }

    #[test]
    fn max_depth_limits_the_walk() {
        let dir = tempfile::tempdir().expect("tempdir");
        let deep = dir.path().join("a").join("b");
        std::fs::create_dir_all(&deep).expect("mkdir");
        std::fs::write(deep.join("passwords.txt"), "deep@test.dev:secret\n").expect("write");
        std::fs::write(dir.path().join("passwords.txt"), "root@test.dev:secret\n").expect("write");

        let cancel = AtomicBool::new(false);
        let callbacks = silent_callbacks();
        let mut options = ScanOptions::new(&cancel, &callbacks);
        options.max_depth = Some(1);
        let hits = scan_sources_parallel(&[dir.path().to_string_lossy().into_owned()], &options);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].email, "root@test.dev");
    }

    #[test]
    fn scans_zip_archives_in_memory() {
        let dir = tempfile::tempdir().expect("tempdir");
        let archive = dir.path().join("logs.zip");
        zip_archive(
            &archive,
            &[
                ("dump/Passwords.txt", "zip@test.dev:secret\n"),
                ("dump/notes.txt", "ignored"),
            ],
        );
        let cancel = AtomicBool::new(false);
        let callbacks = silent_callbacks();
        let options = ScanOptions::new(&cancel, &callbacks);
        let hits = scan_sources_parallel(&[format!("[ZIP] {}", archive.display())], &options);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].email, "zip@test.dev");
        assert_eq!(hits[0].cookie_path, None);
    }

    #[test]
    fn archive_hits_keep_the_archive_flag_through_the_merge() {
        let dir = tempfile::tempdir().expect("tempdir");
        let archive = dir.path().join("logs.zip");
        zip_archive(
            &archive,
            &[(
                "Passwords.txt",
                "zip@test.dev:secret
",
            )],
        );
        let cancel = AtomicBool::new(false);
        let callbacks = silent_callbacks();
        let options = ScanOptions::new(&cancel, &callbacks);
        let hits = scan_sources_parallel(&[archive.to_string_lossy().into_owned()], &options);
        assert_eq!(hits.len(), 1);
        assert!(hits[0].is_archive);
    }

    #[test]
    fn rar_archives_are_reported_and_skipped() {
        let dir = tempfile::tempdir().expect("tempdir");
        let archive = dir.path().join("logs.rar");
        std::fs::write(&archive, b"not really rar").expect("write");
        let skipped = AtomicUsize::new(0);
        let log = |_: &str| {};
        let stat = |delta: ScanDelta| {
            skipped.fetch_add(delta.skipped, Ordering::SeqCst);
        };
        let callbacks = ScanCallbacks {
            log: &log,
            stat: &stat,
        };
        let cancel = AtomicBool::new(false);
        let options = ScanOptions::new(&cancel, &callbacks);
        let hits = scan_sources_parallel(&[archive.to_string_lossy().into_owned()], &options);
        assert!(hits.is_empty());
        assert_eq!(skipped.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn deduplicates_across_sources_and_prefers_a_cookie_path() {
        let dir = tempfile::tempdir().expect("tempdir");
        let plain = dir.path().join("plain.txt");
        std::fs::write(&plain, "dup@test.dev:secret\n").expect("write");
        let folder = dir.path().join("folder");
        std::fs::create_dir_all(&folder).expect("mkdir");
        std::fs::write(folder.join("passwords.txt"), "dup@test.dev:secret\n").expect("write");
        std::fs::write(
            folder.join("cookies.json"),
            r#"[{"domain":"dup.test","name":"sid","value":"v"}]"#,
        )
        .expect("write");

        let cancel = AtomicBool::new(false);
        let callbacks = silent_callbacks();
        let options = ScanOptions::new(&cancel, &callbacks);
        let hits = scan_sources_parallel(
            &[
                plain.to_string_lossy().into_owned(),
                folder.to_string_lossy().into_owned(),
            ],
            &options,
        );
        assert_eq!(hits.len(), 1);
        assert!(hits[0].cookie_path.is_some());
    }

    #[test]
    fn missing_sources_count_as_errors_and_cancellation_stops_work() {
        let logged = std::sync::Mutex::new(Vec::new());
        let errors = AtomicUsize::new(0);
        let log = |message: &str| logged.lock().expect("log").push(message.to_string());
        let stat = |delta: ScanDelta| {
            errors.fetch_add(delta.errors, Ordering::SeqCst);
        };
        let callbacks = ScanCallbacks {
            log: &log,
            stat: &stat,
        };
        let cancel = AtomicBool::new(false);
        let options = ScanOptions::new(&cancel, &callbacks);
        let hits = scan_sources_parallel(&["definitely-missing-path".to_string()], &options);
        assert!(hits.is_empty());
        assert_eq!(errors.load(Ordering::SeqCst), 1);
        assert!(logged
            .lock()
            .expect("log")
            .iter()
            .any(|line| line.starts_with("[WARN] Source not found")));

        let cancel = AtomicBool::new(true);
        let callbacks = silent_callbacks();
        let options = ScanOptions::new(&cancel, &callbacks);
        assert!(scan_sources_parallel(&["whatever".to_string()], &options).is_empty());
    }
}
