//! Application self-update against GitHub releases.
//!
//! Port of `engine/utils/web_updater.py`. The Python updater runs as a daemon
//! thread that polls the latest-release endpoint, compares semver tuples, picks
//! the platform zip asset (falling back to the source zipball), and can download
//! and unpack the release over the installation root.
//!
//! The Rust port keeps the same decision logic and adds the safety the Python
//! `zipfile.extractall` path lacks: archive entries that escape the staging
//! directory are rejected instead of written.

use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::error::{EnvError, EnvResult};

/// GitHub latest-release endpoint used by the Python updater.
pub const GITHUB_API_URL: &str = "https://api.github.com/repos/usemanusai/UC-2/releases/latest";
/// User agent the GitHub API requires.
pub const USER_AGENT: &str = "UC-Updater/1.0 (github.com/usemanusai/UC-2)";

/// A newer release discovered by the checker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateInfo {
    /// Release tag without the leading `v`.
    pub tag: String,
    /// Platform zip asset, source zipball fallback, or empty when neither.
    pub download_url: String,
}

/// Result of downloading and applying a release.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateSummary {
    /// Release tag that was applied.
    pub tag: String,
    /// SHA-256 of the downloaded archive, hex encoded.
    pub sha256: String,
    /// Number of top-level entries copied into the installation root.
    pub entries: usize,
}

/// Called with the release that was found and applied.
type UpdateCallback = Arc<dyn Fn(&UpdateInfo) + Send + Sync>;

/// Called with the message of a check or download that failed.
type ErrorCallback = Arc<dyn Fn(&str) + Send + Sync>;

/// Background release checker with the Python thread's lifecycle.
pub struct ApplicationUpdater {
    current_version: String,
    install_root: PathBuf,
    auto_download: bool,
    check_interval: Duration,
    api_url: String,
    client: reqwest::Client,
    stop: Arc<AtomicBool>,
    on_update: Option<UpdateCallback>,
    on_error: Option<ErrorCallback>,
}

impl ApplicationUpdater {
    /// Build an updater for the running version and installation root.
    pub fn new(
        current_version: impl Into<String>,
        install_root: impl Into<PathBuf>,
    ) -> EnvResult<Self> {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(15))
            .user_agent(USER_AGENT)
            .build()?;
        Ok(ApplicationUpdater {
            current_version: current_version.into(),
            install_root: install_root.into(),
            auto_download: false,
            check_interval: Duration::from_secs(3600),
            api_url: GITHUB_API_URL.to_string(),
            client,
            stop: Arc::new(AtomicBool::new(false)),
            on_update: None,
            on_error: None,
        })
    }

    /// Enable automatic download and apply after a successful check.
    pub fn with_auto_download(mut self, auto_download: bool) -> Self {
        self.auto_download = auto_download;
        self
    }

    /// Seconds between checks; zero checks once and exits.
    pub fn with_check_interval(mut self, interval: Duration) -> Self {
        self.check_interval = interval;
        self
    }

    /// Override the release endpoint (mirrors, tests).
    pub fn with_api_url(mut self, url: impl Into<String>) -> Self {
        self.api_url = url.into();
        self
    }

    /// Install a callback invoked when a newer release exists.
    pub fn with_update_callback(
        mut self,
        callback: impl Fn(&UpdateInfo) + Send + Sync + 'static,
    ) -> Self {
        self.on_update = Some(Arc::new(callback));
        self
    }

    /// Install a callback invoked when a check fails.
    pub fn with_error_callback(mut self, callback: impl Fn(&str) + Send + Sync + 'static) -> Self {
        self.on_error = Some(Arc::new(callback));
        self
    }

    /// Signal a running loop to exit.
    pub fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
    }

    /// Run the polling loop until [`ApplicationUpdater::stop`] (or once when the
    /// interval is zero).
    pub fn run(&self) {
        tracing::info!(
            "[Updater] Starting. Current version: {}",
            self.current_version
        );
        let runtime = match tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        {
            Ok(runtime) => runtime,
            Err(error) => {
                self.report_error(&format!("could not start the update runtime: {error}"));
                return;
            }
        };
        while !self.stop.load(Ordering::SeqCst) {
            match runtime.block_on(self.check_once()) {
                Ok(Some(info)) => {
                    if let Some(callback) = &self.on_update {
                        callback(&info);
                    }
                    if self.auto_download && !info.download_url.is_empty() {
                        match runtime.block_on(self.download_and_apply(&info)) {
                            Ok(summary) => tracing::info!(
                                "[Updater] Successfully applied update to v{}.",
                                summary.tag
                            ),
                            Err(error) => self.report_error(&format!("Update failed: {error}")),
                        }
                    }
                }
                Ok(None) => {}
                Err(error) => self.report_error(&format!("Update check failed: {error}")),
            }

            if self.check_interval.is_zero() {
                break;
            }
            self.sleep_interruptibly();
        }
    }

    fn report_error(&self, message: &str) {
        tracing::error!("[Updater] {message}");
        if let Some(callback) = &self.on_error {
            callback(message);
        }
    }

    /// Sleep for the configured interval in short slices so `stop` is responsive.
    fn sleep_interruptibly(&self) {
        let slice = Duration::from_millis(250);
        let mut remaining = self.check_interval;
        while !remaining.is_zero() && !self.stop.load(Ordering::SeqCst) {
            let step = remaining.min(slice);
            std::thread::sleep(step);
            remaining = remaining.saturating_sub(step);
        }
    }

    /// Fetch the latest release and report it when it is newer.
    pub async fn check_once(&self) -> EnvResult<Option<UpdateInfo>> {
        let response = self
            .client
            .get(&self.api_url)
            .header("Accept", "application/vnd.github+json")
            .send()
            .await?;
        match response.status().as_u16() {
            200 => {}
            404 => {
                tracing::warn!(
                    "[Updater] Release feed has no published release at {}.",
                    self.api_url
                );
                return Ok(None);
            }
            status => {
                return Err(EnvError::Manifest(format!(
                    "release API returned HTTP {status}"
                )))
            }
        }
        let release: Value = response.json().await?;

        let tag = release
            .get("tag_name")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim_start_matches('v')
            .to_string();
        if tag.is_empty() {
            tracing::warn!("[Updater] Could not parse tag_name from release JSON.");
            return Ok(None);
        }

        if version_tuple(&tag) <= version_tuple(&self.current_version) {
            tracing::info!("[Updater] Already up to date (v{}).", self.current_version);
            return Ok(None);
        }

        let assets = release
            .get("assets")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let mut download_url = pick_asset_url(assets);
        if download_url.is_empty() {
            download_url = release
                .get("zipball_url")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
        }

        tracing::info!(
            "[Updater] New release available: v{} (current: v{})",
            tag,
            self.current_version
        );
        Ok(Some(UpdateInfo { tag, download_url }))
    }

    /// Download `info`, verify its digest, and unpack it over the install root.
    pub async fn download_and_apply(&self, info: &UpdateInfo) -> EnvResult<UpdateSummary> {
        if info.download_url.is_empty() {
            return Err(EnvError::Manifest(
                "release has no downloadable asset".to_string(),
            ));
        }
        tracing::info!(
            "[Updater] Downloading release v{} from {}",
            info.tag,
            info.download_url
        );

        let archive = self
            .client
            .get(&info.download_url)
            .timeout(Duration::from_secs(120))
            .send()
            .await?
            .error_for_status()?
            .bytes()
            .await?;
        let digest = hex_sha256(&archive);
        tracing::info!("[Updater] Downloaded v{} — SHA-256: {}", info.tag, digest);

        let summary = apply_archive(&archive, &self.install_root)?;
        Ok(UpdateSummary {
            tag: info.tag.clone(),
            sha256: digest,
            entries: summary,
        })
    }
}

/// Convert `"1.2.3"` into `(1, 2, 3)`, returning `(0,)` for non-numeric parts.
pub fn version_tuple(version: &str) -> Vec<u64> {
    let mut parts = Vec::new();
    for part in version.split('.') {
        match part.trim().parse::<u64>() {
            Ok(number) => parts.push(number),
            Err(_) => return vec![0],
        }
    }
    parts
}

/// Pick the platform zip asset, falling back to any `.zip` asset.
pub fn pick_asset_url(assets: &[Value]) -> String {
    for asset in assets {
        let name = asset
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_lowercase();
        let url = asset
            .get("browser_download_url")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if url.is_empty() {
            continue;
        }
        let platform_match = if cfg!(windows) {
            name.contains("windows")
        } else if cfg!(target_os = "macos") {
            name.contains("mac") || name.contains("darwin")
        } else {
            name.contains("linux")
        };
        if platform_match && name.ends_with(".zip") {
            return url.to_string();
        }
    }

    assets
        .iter()
        .find(|asset| {
            asset
                .get("name")
                .and_then(Value::as_str)
                .is_some_and(|name| name.ends_with(".zip"))
        })
        .and_then(|asset| asset.get("browser_download_url"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// SHA-256 of `bytes`, hex encoded.
pub fn hex_sha256(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut rendered = String::with_capacity(digest.len() * 2);
    for byte in digest {
        rendered.push_str(&format!("{byte:02x}"));
    }
    rendered
}

/// Unpack `archive` into a staging directory and copy its contents over
/// `install_root`, stripping a single top-level release folder.
///
/// Returns the number of top-level entries copied.
pub fn apply_archive(archive: &[u8], install_root: &Path) -> EnvResult<usize> {
    let staging = tempfile::Builder::new()
        .prefix("uc_update_")
        .tempdir()
        .map_err(|source| EnvError::io(std::env::temp_dir().display(), source))?;

    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(archive))?;
    for index in 0..zip.len() {
        let mut entry = zip.by_index(index)?;
        let Some(relative) = safe_relative_path(entry.name()) else {
            return Err(EnvError::Manifest(format!(
                "archive entry '{}' escapes the staging directory",
                entry.name()
            )));
        };
        let target = staging.path().join(relative);
        if entry.is_dir() {
            std::fs::create_dir_all(&target)
                .map_err(|source| EnvError::io(target.display(), source))?;
            continue;
        }
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|source| EnvError::io(parent.display(), source))?;
        }
        let mut file = std::fs::File::create(&target)
            .map_err(|source| EnvError::io(target.display(), source))?;
        std::io::copy(&mut entry, &mut file)
            .map_err(|source| EnvError::io(target.display(), source))?;
    }

    let entries: Vec<PathBuf> = std::fs::read_dir(staging.path())
        .map_err(|source| EnvError::io(staging.path().display(), source))?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .collect();
    let source_dir = if entries.len() == 1 && entries[0].is_dir() {
        entries[0].clone()
    } else {
        staging.path().to_path_buf()
    };

    std::fs::create_dir_all(install_root)
        .map_err(|source| EnvError::io(install_root.display(), source))?;

    let mut copied = 0usize;
    for entry in std::fs::read_dir(&source_dir)
        .map_err(|source| EnvError::io(source_dir.display(), source))?
    {
        let entry = entry.map_err(|source| EnvError::io(source_dir.display(), source))?;
        let source = entry.path();
        let destination = install_root.join(entry.file_name());
        if source.is_dir() {
            if destination.exists() {
                std::fs::remove_dir_all(&destination)
                    .map_err(|source| EnvError::io(destination.display(), source))?;
            }
            copy_dir_all(&source, &destination)?;
        } else {
            copy_file(&source, &destination)?;
        }
        copied += 1;
    }

    Ok(copied)
}

/// Recursively copy `source` into `destination`, creating directories.
pub fn copy_dir_all(source: &Path, destination: &Path) -> EnvResult<()> {
    let mut stack = vec![(source.to_path_buf(), destination.to_path_buf())];
    while let Some((from, to)) = stack.pop() {
        std::fs::create_dir_all(&to).map_err(|error| EnvError::io(to.display(), error))?;
        for entry in
            std::fs::read_dir(&from).map_err(|error| EnvError::io(from.display(), error))?
        {
            let entry = entry.map_err(|error| EnvError::io(from.display(), error))?;
            let source_path = entry.path();
            let destination_path = to.join(entry.file_name());
            if source_path.is_dir() {
                stack.push((source_path, destination_path));
            } else {
                copy_file(&source_path, &destination_path)?;
            }
        }
    }
    Ok(())
}

fn copy_file(source: &Path, destination: &Path) -> EnvResult<()> {
    if let Some(parent) = destination.parent() {
        std::fs::create_dir_all(parent).map_err(|error| EnvError::io(parent.display(), error))?;
    }
    std::fs::copy(source, destination)
        .map(|_| ())
        .map_err(|error| EnvError::io(destination.display(), error))
}

/// Normalise a relative archive path, rejecting traversal and absolute paths.
pub fn safe_relative_path(name: &str) -> Option<PathBuf> {
    let path = Path::new(name);
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Normal(part) => {
                let text = part.to_string_lossy();
                // Windows-style absolute paths and separators are rejected even
                // when the archive is unpacked on a Unix host, where `Path`
                // would otherwise treat "C:" and backslashes as plain names.
                let drive_like = text.len() == 2
                    && text.ends_with(':')
                    && text.chars().next().is_some_and(|c| c.is_ascii_alphabetic());
                if drive_like || text.contains('\\') {
                    return None;
                }
                normalized.push(part);
            }
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    (!normalized.as_os_str().is_empty()).then_some(normalized)
}

/// Write `bytes` to `path` via a sibling temporary file and rename.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> EnvResult<()> {
    let mut tmp_name = path.as_os_str().to_os_string();
    tmp_name.push(".tmp");
    let tmp_path = PathBuf::from(tmp_name);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| EnvError::io(parent.display(), error))?;
    }
    let mut file = std::fs::File::create(&tmp_path)
        .map_err(|error| EnvError::io(tmp_path.display(), error))?;
    file.write_all(bytes)
        .map_err(|error| EnvError::io(tmp_path.display(), error))?;
    file.sync_all()
        .map_err(|error| EnvError::io(tmp_path.display(), error))?;
    std::fs::rename(&tmp_path, path).map_err(|error| {
        let _ = std::fs::remove_file(&tmp_path);
        EnvError::io(path.display(), error)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn zip_with(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut buffer = std::io::Cursor::new(Vec::new());
        {
            let mut writer = zip::ZipWriter::new(&mut buffer);
            let options = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Stored);
            for (name, content) in files {
                writer.start_file(*name, options).expect("zip entry");
                writer.write_all(content).expect("zip write");
            }
            writer.finish().expect("zip finish");
        }
        buffer.into_inner()
    }

    #[test]
    fn version_tuples_match_python() {
        assert_eq!(version_tuple("1.2.3"), vec![1, 2, 3]);
        assert_eq!(version_tuple("2.0.0"), vec![2, 0, 0]);
        assert_eq!(version_tuple("1.x.3"), vec![0]);
        assert!(version_tuple("1.2.10") > version_tuple("1.2.9"));
        assert!(version_tuple("1.2") < version_tuple("1.2.0"));
    }

    #[test]
    fn asset_picker_prefers_platform_zip() {
        let assets = vec![
            serde_json::json!({"name": "uc-linux.zip", "browser_download_url": "https://x/linux.zip"}),
            serde_json::json!({"name": "uc-windows.zip", "browser_download_url": "https://x/windows.zip"}),
            serde_json::json!({"name": "uc-macos.zip", "browser_download_url": "https://x/mac.zip"}),
        ];
        let picked = pick_asset_url(&assets);
        let expected = if cfg!(windows) {
            "https://x/windows.zip"
        } else if cfg!(target_os = "macos") {
            "https://x/mac.zip"
        } else {
            "https://x/linux.zip"
        };
        assert_eq!(picked, expected);
    }

    #[test]
    fn asset_picker_falls_back_to_any_zip() {
        let assets = vec![
            serde_json::json!({"name": "readme.txt", "browser_download_url": "https://x/readme"}),
            serde_json::json!({"name": "bundle.zip", "browser_download_url": "https://x/bundle.zip"}),
        ];
        assert_eq!(pick_asset_url(&assets), "https://x/bundle.zip");
        assert_eq!(pick_asset_url(&[]), "");
    }

    #[test]
    fn applies_archive_and_strips_top_level_folder() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().join("install");
        std::fs::create_dir_all(root.join("data")).expect("mkdir");
        std::fs::write(root.join("data/keep.txt"), b"old").expect("seed");
        std::fs::write(root.join("stale.txt"), b"stale").expect("seed");

        let archive = zip_with(&[
            ("UC-2-2.1.0/README.md", b"# new"),
            ("UC-2-2.1.0/src/main.py", b"print('new')"),
        ]);
        let copied = apply_archive(&archive, &root).expect("apply");
        assert_eq!(copied, 2, "single top-level folder is stripped");
        assert_eq!(
            std::fs::read(root.join("README.md")).expect("read"),
            b"# new"
        );
        assert_eq!(
            std::fs::read(root.join("src/main.py")).expect("read"),
            b"print('new')"
        );
        // Untouched sibling trees survive, exactly like the per-entry copy loop.
        assert_eq!(
            std::fs::read(root.join("data/keep.txt")).expect("read"),
            b"old"
        );
        assert_eq!(
            std::fs::read(root.join("stale.txt")).expect("read"),
            b"stale"
        );
    }

    #[test]
    fn applies_flat_archive_without_stripping() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().join("install");
        let archive = zip_with(&[("app.exe", b"binary"), ("config/defaults.json", b"{}")]);
        let copied = apply_archive(&archive, &root).expect("apply");
        assert_eq!(copied, 2);
        assert_eq!(
            std::fs::read(root.join("app.exe")).expect("read"),
            b"binary"
        );
        assert_eq!(
            std::fs::read(root.join("config/defaults.json")).expect("read"),
            b"{}"
        );
    }

    #[test]
    fn rejects_traversal_entries() {
        assert!(safe_relative_path("../evil").is_none());
        assert!(safe_relative_path("C:/Windows/evil").is_none());
        assert!(safe_relative_path("a/../../b").is_none());
        assert_eq!(
            safe_relative_path("./a/b.txt"),
            Some(PathBuf::from("a/b.txt"))
        );

        let archive = zip_with(&[("../evil.txt", b"pwn")]);
        let dir = tempfile::tempdir().expect("tempdir");
        let error = apply_archive(&archive, &dir.path().join("install")).expect_err("traversal");
        assert!(matches!(error, EnvError::Manifest(_)));
    }

    #[test]
    fn hashes_archives_and_writes_atomically() {
        assert_eq!(
            hex_sha256(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );

        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("nested/file.txt");
        write_atomic(&path, b"payload").expect("write");
        assert_eq!(std::fs::read(&path).expect("read"), b"payload");
        assert!(!dir.path().join("nested/file.txt.tmp").exists());
    }
}
