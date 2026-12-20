//! ChromeDriver acquisition and version pinning.
//!
//! Port of the version-matching half of `engine/utils/driver_updater.py`,
//! extended to perform the download the Python code delegated to
//! `undetected_chromedriver`'s patcher. Driver builds come from the
//! Chrome-for-Testing index
//! (`known-good-versions-with-downloads.json`): the newest published build whose
//! major version matches the installed Chrome is downloaded, unpacked,
//! version-checked, and atomically installed in the driver cache.

use std::io::{Cursor, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use serde_json::Value;

use crate::chrome::{
    chrome_major_version, chromedriver_major_version, driver_cache_dir, find_chrome_binary,
    find_existing_chromedriver,
};
use crate::error::{EnvError, EnvResult};

/// Chrome-for-Testing index of publishable versions with download URLs.
pub const KNOWN_GOOD_VERSIONS_URL: &str =
    "https://googlechromelabs.github.io/chrome-for-testing/known-good-versions-with-downloads.json";

/// One driver build selected from the index.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DriverDownload {
    /// Full Chrome version the driver targets (`159.0.7390.54`).
    pub version: String,
    /// Platform-specific download URL.
    pub url: String,
}

/// Downloads and installs a chromedriver matching the local Chrome.
pub struct ChromeDriverUpdater {
    chrome_binary: Option<PathBuf>,
    cache_dir: PathBuf,
    client: reqwest::Client,
    manifest_url: String,
}

impl ChromeDriverUpdater {
    /// Build an updater for the given Chrome binary (auto-detected when `None`).
    pub fn new(chrome_binary: Option<PathBuf>) -> EnvResult<Self> {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(120))
            .user_agent(concat!("uc/", env!("CARGO_PKG_VERSION")))
            .build()?;
        Ok(ChromeDriverUpdater {
            chrome_binary,
            cache_dir: driver_cache_dir(),
            client,
            manifest_url: KNOWN_GOOD_VERSIONS_URL.to_string(),
        })
    }

    /// Override the install directory.
    pub fn with_cache_dir(mut self, cache_dir: impl Into<PathBuf>) -> Self {
        self.cache_dir = cache_dir.into();
        self
    }

    /// Override the manifest URL (mirrors, tests).
    pub fn with_manifest_url(mut self, url: impl Into<String>) -> Self {
        self.manifest_url = url.into();
        self
    }

    /// Directory the driver is installed into.
    pub fn cache_dir(&self) -> &Path {
        &self.cache_dir
    }

    /// Return a chromedriver path compatible with the installed Chrome.
    ///
    /// * A cached driver whose major version matches is returned untouched
    ///   unless `force` is set.
    /// * Otherwise the newest matching build is downloaded and installed.
    /// * `Ok(None)` means Chrome's version could not be determined, matching the
    ///   Python `None` return.
    pub async fn ensure_driver(&self, force: bool) -> EnvResult<Option<PathBuf>> {
        let binary = match &self.chrome_binary {
            Some(binary) => Some(binary.clone()),
            None => find_chrome_binary(),
        };
        let Some(binary) = binary else {
            return Err(EnvError::Manifest(
                "Chrome binary not found; cannot pin a driver version".to_string(),
            ));
        };

        let Some(chrome_version) = chrome_major_version(&binary) else {
            tracing::warn!("[DriverUpdater] Cannot detect Chrome version; skipping driver update.");
            return Ok(None);
        };
        tracing::info!("[DriverUpdater] Detected Chrome major version: {chrome_version}");

        if !force {
            if let Some(existing) = find_existing_chromedriver() {
                if existing.starts_with(&self.cache_dir) {
                    let cached = chromedriver_major_version(&existing);
                    if cached.as_deref() == Some(chrome_version.as_str()) {
                        tracing::info!(
                            "[DriverUpdater] Cached chromedriver v{chrome_version} matches Chrome — no update needed."
                        );
                        return Ok(Some(existing));
                    }
                    tracing::info!(
                        "[DriverUpdater] Cached chromedriver {cached:?} != Chrome v{chrome_version} — updating..."
                    );
                }
            }
        }

        let manifest = self.fetch_manifest().await?;
        let platform = chrome_for_testing_platform();
        let download = select_download(&manifest, &chrome_version, platform).ok_or_else(|| {
            EnvError::Manifest(format!(
                "no chromedriver build for Chrome {chrome_version} on platform '{platform}'"
            ))
        })?;
        tracing::info!(
            "[DriverUpdater] Downloading chromedriver {} for {platform}",
            download.version
        );

        let archive = self.download(&download.url).await?;
        let installed = self.install_archive(&archive)?;

        match chromedriver_major_version(&installed) {
            Some(installed_version) if installed_version == chrome_version => {
                tracing::info!(
                    "[DriverUpdater] Installed chromedriver {} at {}",
                    download.version,
                    installed.display()
                );
                Ok(Some(installed))
            }
            other => Err(EnvError::Manifest(format!(
                "installed driver reports version {other:?}, expected Chrome major {chrome_version}"
            ))),
        }
    }

    /// Fetch and parse the Chrome-for-Testing index.
    pub async fn fetch_manifest(&self) -> EnvResult<Value> {
        let response = self.client.get(&self.manifest_url).send().await?;
        if !response.status().is_success() {
            return Err(EnvError::Manifest(format!(
                "driver index returned HTTP {}",
                response.status()
            )));
        }
        let manifest: Value = response.json().await?;
        if manifest.get("versions").and_then(Value::as_array).is_none() {
            return Err(EnvError::Manifest(
                "driver index is missing the 'versions' array".to_string(),
            ));
        }
        Ok(manifest)
    }

    async fn download(&self, url: &str) -> EnvResult<Vec<u8>> {
        let response = self.client.get(url).send().await?;
        if !response.status().is_success() {
            return Err(EnvError::Manifest(format!(
                "driver download returned HTTP {} for {url}",
                response.status()
            )));
        }
        Ok(response.bytes().await?.to_vec())
    }

    /// Unpack the archive, install the driver, and return its final path.
    fn install_archive(&self, archive: &[u8]) -> EnvResult<PathBuf> {
        let binary = extract_driver_binary(archive)?;
        std::fs::create_dir_all(&self.cache_dir)
            .map_err(|source| EnvError::io(self.cache_dir.display(), source))?;

        let target = self.cache_dir.join(driver_executable_name());
        let mut tmp_name = target.as_os_str().to_os_string();
        tmp_name.push(".tmp");
        let tmp_path = PathBuf::from(tmp_name);

        {
            let mut file = std::fs::File::create(&tmp_path)
                .map_err(|source| EnvError::io(tmp_path.display(), source))?;
            file.write_all(&binary)
                .map_err(|source| EnvError::io(tmp_path.display(), source))?;
            file.sync_all()
                .map_err(|source| EnvError::io(tmp_path.display(), source))?;
        }

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&tmp_path, std::fs::Permissions::from_mode(0o755))
                .map_err(|source| EnvError::io(tmp_path.display(), source))?;
        }

        std::fs::rename(&tmp_path, &target).map_err(|source| {
            let _ = std::fs::remove_file(&tmp_path);
            EnvError::io(target.display(), source)
        })?;
        Ok(target)
    }
}

/// Deadline for the one-shot driver resolution at startup.
pub const PREWARM_TIMEOUT: Duration = Duration::from_secs(30);

/// Process-wide resolved driver, shared by every caller.
static PREWARMED_DRIVER: OnceLock<Mutex<Option<PathBuf>>> = OnceLock::new();

fn prewarmed() -> &'static Mutex<Option<PathBuf>> {
    PREWARMED_DRIVER.get_or_init(|| Mutex::new(None))
}

/// The driver resolved by [`prewarm_chromedriver`], when it is still on disk.
pub fn cached_chromedriver() -> Option<PathBuf> {
    let guard = prewarmed().lock().ok()?;
    guard.as_ref().filter(|path| path.is_file()).cloned()
}

/// Resolve and cache a chromedriver path once, before a run's account loop.
///
/// Port of `prewarm_chromedriver`: so the first account of a run never pays the
/// full network resolution window. The reference races
/// `chromedriver_autoinstaller.install()` against a 30 s deadline in a daemon
/// thread and then searches `PATH`; this races [`ChromeDriverUpdater::ensure_driver`]
/// against the same deadline and falls back to the cache/`PATH` search.
///
/// The CDP kernel does not need a driver, so nothing in the launch path calls
/// this; it exists for callers that attach a Selenium-compatible driver.
pub async fn prewarm_chromedriver() -> Option<PathBuf> {
    if let Some(cached) = cached_chromedriver() {
        tracing::info!(
            "[Prewarm] Chromedriver already cached: {}",
            cached.display()
        );
        return Some(cached);
    }

    tracing::info!("[Prewarm] Resolving chromedriver path before account loop (30s timeout)...");
    let resolved = match ChromeDriverUpdater::new(None) {
        Ok(updater) => {
            match tokio::time::timeout(PREWARM_TIMEOUT, updater.ensure_driver(false)).await {
                Ok(Ok(path)) => path,
                Ok(Err(error)) => {
                    tracing::warn!("[Prewarm] Driver resolution error: {error}. Searching PATH.");
                    None
                }
                Err(_) => {
                    tracing::warn!(
                    "[Prewarm] Driver resolution timed out. Will retry at first browser launch."
                );
                    return None;
                }
            }
        }
        Err(error) => {
            tracing::warn!("[Prewarm] Driver updater unavailable: {error}. Searching PATH.");
            None
        }
    };

    if let Some(path) = resolved.filter(|path| path.is_file()) {
        if let Ok(mut guard) = prewarmed().lock() {
            *guard = Some(path.clone());
        }
        tracing::info!(
            "[Prewarm] Chromedriver resolved and cached: {}",
            path.display()
        );
        return Some(path);
    }

    if let Some(found) = find_existing_chromedriver() {
        if let Ok(mut guard) = prewarmed().lock() {
            *guard = Some(found.clone());
        }
        tracing::info!("[Prewarm] Chromedriver found in PATH: {}", found.display());
        return Some(found);
    }

    tracing::warn!("[Prewarm] Could not resolve chromedriver by any method.");
    None
}

/// Seed the cache with an already-resolved driver (tests, callers that resolved
/// it themselves).
pub fn cache_chromedriver(path: Option<PathBuf>) {
    if let Ok(mut guard) = prewarmed().lock() {
        *guard = path;
    }
}

/// Every directory `undetected_chromedriver` has ever cached a driver in.
///
/// Port of the candidate list in `purge_stale_chromedriver`: the Windows
/// `APPDATA` and `LOCALAPPDATA` caches plus the two POSIX locations, so a tree
/// created on either platform is cleared.
pub fn driver_cache_candidates() -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    if let Some(root) = std::env::var_os("APPDATA") {
        candidates.push(PathBuf::from(root).join("undetected_chromedriver"));
    }
    if let Some(root) = std::env::var_os("LOCALAPPDATA") {
        candidates.push(PathBuf::from(root).join("undetected_chromedriver"));
    }
    if let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")) {
        let home = PathBuf::from(home);
        candidates.push(
            home.join(".local")
                .join("share")
                .join("undetected_chromedriver"),
        );
        candidates.push(home.join("undetected_chromedriver"));
    }
    candidates
}

/// Delete every cached driver and recreate each directory.
///
/// A fresh install is forced so the next launch downloads a driver matching the
/// installed Chrome rather than reusing a stale one.
pub fn purge_driver_caches() -> Vec<PathBuf> {
    let mut purged = Vec::new();
    for cache in driver_cache_candidates() {
        if !cache.is_dir() {
            continue;
        }
        if let Err(error) = std::fs::remove_dir_all(&cache) {
            tracing::error!("[DriverCache] Failed to purge {}: {error}", cache.display());
            continue;
        }
        if let Err(error) = std::fs::create_dir_all(&cache) {
            tracing::warn!(
                "[DriverCache] Recreating {} failed: {error}",
                cache.display()
            );
        }
        tracing::info!(
            "[DriverCache] Full purge of cache directory: {}",
            cache.display()
        );
        purged.push(cache);
    }
    purged
}

/// Platform key used by the Chrome-for-Testing index.
pub fn chrome_for_testing_platform() -> &'static str {
    if cfg!(windows) {
        "win64"
    } else if cfg!(target_os = "macos") {
        if cfg!(target_arch = "aarch64") {
            "mac-arm64"
        } else {
            "mac-x64"
        }
    } else {
        "linux64"
    }
}

/// Executable name for the current platform.
pub fn driver_executable_name() -> &'static str {
    if cfg!(windows) {
        "chromedriver.exe"
    } else {
        "chromedriver"
    }
}

/// Choose the newest driver build for `major` on `platform`.
pub fn select_download(manifest: &Value, major: &str, platform: &str) -> Option<DriverDownload> {
    let versions = manifest.get("versions")?.as_array()?;
    let prefix = format!("{major}.");

    let mut best: Option<(Vec<u64>, DriverDownload)> = None;
    for entry in versions {
        let Some(version) = entry.get("version").and_then(Value::as_str) else {
            continue;
        };
        if !version.starts_with(&prefix) {
            continue;
        }
        let Some(downloads) = entry
            .get("downloads")
            .and_then(|downloads| downloads.get("chromedriver"))
            .and_then(Value::as_array)
        else {
            continue;
        };
        let Some(url) = downloads
            .iter()
            .find(|item| item.get("platform").and_then(Value::as_str) == Some(platform))
            .and_then(|item| item.get("url"))
            .and_then(Value::as_str)
        else {
            continue;
        };

        let ordering = numeric_version(version);
        let candidate = DriverDownload {
            version: version.to_string(),
            url: url.to_string(),
        };
        match &best {
            Some((best_ordering, _)) if best_ordering >= &ordering => {}
            _ => best = Some((ordering, candidate)),
        }
    }

    best.map(|(_, download)| download)
}

/// Parse a dotted version into numeric components for comparison.
fn numeric_version(version: &str) -> Vec<u64> {
    version
        .split('.')
        .map(|component| component.parse::<u64>().unwrap_or(0))
        .collect()
}

/// Extract the chromedriver executable from a Chrome-for-Testing zip archive.
pub fn extract_driver_binary(archive: &[u8]) -> EnvResult<Vec<u8>> {
    let mut zip = zip::ZipArchive::new(Cursor::new(archive))?;
    let expected = driver_executable_name();

    for index in 0..zip.len() {
        let mut entry = zip.by_index(index)?;
        if !entry.is_file() {
            continue;
        }
        let name = entry.name().to_string();
        let file_name = name.rsplit('/').next().unwrap_or(&name);
        if file_name != expected {
            continue;
        }
        let mut binary = Vec::with_capacity(entry.size() as usize);
        entry
            .read_to_end(&mut binary)
            .map_err(|source| EnvError::io(&name, source))?;
        return Ok(binary);
    }

    Err(EnvError::Manifest(format!(
        "archive does not contain '{expected}'"
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest() -> Value {
        serde_json::json!({
            "versions": [
                {"version": "158.0.7000.10", "downloads": {"chromedriver": [
                    {"platform": "win64", "url": "https://example.test/158-win64.zip"}
                ]}},
                {"version": "159.0.7390.20", "downloads": {"chromedriver": [
                    {"platform": "win64", "url": "https://example.test/159-old-win64.zip"},
                    {"platform": "linux64", "url": "https://example.test/159-old-linux64.zip"}
                ]}},
                {"version": "159.0.7390.54", "downloads": {"chromedriver": [
                    {"platform": "win64", "url": "https://example.test/159-new-win64.zip"}
                ]}},
                {"version": "159.0.7390.60", "downloads": {"chromedriver": [
                    {"platform": "linux64", "url": "https://example.test/159-newer-linux64.zip"}
                ]}}
            ]
        })
    }

    #[test]
    fn selects_newest_build_for_major_and_platform() {
        let selected = select_download(&manifest(), "159", "win64").expect("selection");
        assert_eq!(selected.version, "159.0.7390.54");
        assert_eq!(selected.url, "https://example.test/159-new-win64.zip");

        let linux = select_download(&manifest(), "159", "linux64").expect("linux selection");
        assert_eq!(linux.version, "159.0.7390.60");
    }

    #[test]
    fn reports_missing_platform_or_major() {
        assert!(select_download(&manifest(), "159", "mac-arm64").is_none());
        assert!(select_download(&manifest(), "999", "win64").is_none());
        assert!(select_download(&serde_json::json!({}), "159", "win64").is_none());
    }

    #[test]
    fn platform_key_is_known_value() {
        assert!(
            ["win64", "linux64", "mac-x64", "mac-arm64"].contains(&chrome_for_testing_platform())
        );
        assert!(!driver_executable_name().is_empty());
    }

    fn zip_with(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut buffer = Cursor::new(Vec::new());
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
    fn extracts_driver_from_nested_directory() {
        let directory = if cfg!(windows) {
            "chromedriver-win64"
        } else {
            "chromedriver-linux64"
        };
        let executable = format!("{directory}/{}", driver_executable_name());
        let license = format!("{directory}/LICENSE.chromedriver");
        let archive = zip_with(&[
            (license.as_str(), b"license".as_slice()),
            (executable.as_str(), b"driver-bytes"),
        ]);
        let binary = extract_driver_binary(&archive).expect("extract");
        assert_eq!(binary, b"driver-bytes");
    }

    #[test]
    fn rejects_archives_without_the_driver() {
        let archive = zip_with(&[("chromedriver-win64/README", b"nothing")]);
        let error = extract_driver_binary(&archive).expect_err("missing driver");
        assert!(matches!(error, EnvError::Manifest(_)));
    }

    #[tokio::test]
    async fn install_archive_writes_into_cache_dir() {
        let dir = tempfile::tempdir().expect("tempdir");
        let updater = ChromeDriverUpdater::new(None)
            .expect("updater")
            .with_cache_dir(dir.path().join("cache"));
        let archive = zip_with(&[("chromedriver-linux64/chromedriver", b"binary".as_slice())]);
        if driver_executable_name() != "chromedriver" {
            let archive =
                zip_with(&[("chromedriver-win64/chromedriver.exe", b"binary".as_slice())]);
            let installed = updater.install_archive(&archive).expect("install");
            assert!(installed.is_file());
            assert_eq!(std::fs::read(&installed).expect("read"), b"binary");
        } else {
            let installed = updater.install_archive(&archive).expect("install");
            assert!(installed.is_file());
            assert_eq!(std::fs::read(&installed).expect("read"), b"binary");
        }
        assert!(!dir
            .path()
            .join("cache")
            .join(format!("{}.tmp", driver_executable_name()))
            .exists());
    }

    #[test]
    fn prewarm_cache_tracks_existing_files_only() {
        let dir = tempfile::tempdir().expect("tempdir");
        let driver = dir.path().join("chromedriver.exe");
        std::fs::write(&driver, b"stub").expect("write");

        cache_chromedriver(Some(driver.clone()));
        assert_eq!(cached_chromedriver(), Some(driver.clone()));

        std::fs::remove_file(&driver).expect("remove");
        assert_eq!(
            cached_chromedriver(),
            None,
            "a deleted driver must not stay cached"
        );

        cache_chromedriver(Some(dir.path().join("absent.exe")));
        assert_eq!(cached_chromedriver(), None);

        cache_chromedriver(None);
        assert_eq!(cached_chromedriver(), None);
    }
}
