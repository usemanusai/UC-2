//! Chrome and ChromeDriver discovery, version detection, and driver pinning.
//!
//! Port of `engine/utils/driver_config.py` plus the version-matching half of
//! `engine/utils/driver_updater.py`. The Python updater delegates downloads to
//! `undetected_chromedriver`'s patcher; here the factory consumes the resolved
//! binary and major version directly, and [`find_existing_chromedriver`] reports
//! the cached driver that the browser kernel reuses.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use regex::Regex;
use serde::{Deserialize, Serialize};

static VERSION_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(\d+)\.\d+\.\d+").expect("version regex"));
static DRIVER_VERSION_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"ChromeDriver (\d+)\.\d+\.\d+").expect("driver version regex"));

/// Resolved configuration for a single ChromeDriver session.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct DriverConfig {
    /// Absolute path to the Chrome executable; `None` lets the launcher search.
    pub chrome_binary: Option<PathBuf>,
    /// Absolute path to the chromedriver binary; `None` means "download".
    pub chromedriver_path: Option<PathBuf>,
    /// Major Chrome version (e.g. `"124"`), used to pin the driver.
    pub chrome_version: Option<String>,
    /// Remote debugging port; `0` auto-assigns.
    pub debug_port: u16,
    /// Whether to launch Chrome without a visible window.
    pub headless: bool,
    /// Additional `--flag` strings passed verbatim to Chrome.
    pub extra_arguments: Vec<String>,
}

impl DriverConfig {
    /// Build a configuration by auto-detecting the local Chrome installation.
    pub fn auto_detect(headless: bool, debug_port: u16, extra_arguments: Vec<String>) -> Self {
        let binary = find_chrome_binary();
        let version = binary.as_deref().and_then(chrome_major_version);
        let config = DriverConfig {
            chrome_binary: binary,
            chromedriver_path: find_existing_chromedriver(),
            chrome_version: version,
            debug_port,
            headless,
            extra_arguments,
        };
        tracing::info!(
            "[DriverConfig] Auto-detected → binary={:?}  version={:?}  headless={}",
            config.chrome_binary,
            config.chrome_version,
            headless
        );
        config
    }

    /// Resolved driver binary for this Chrome, if one is cached locally.
    pub fn driver(&self) -> Option<PathBuf> {
        if let Some(path) = &self.chromedriver_path {
            return Some(path.clone());
        }
        find_existing_chromedriver()
    }
}

/// Locate the Chrome executable.
///
/// Search order matches Python: the fixed Program Files locations, the
/// `%LOCALAPPDATA%`/`%PROGRAMFILES%` expansions, then the Windows
/// `SOFTWARE\Google\Chrome\BLBeacon` registry key. On POSIX systems the common
/// binary names are resolved through `PATH`.
pub fn find_chrome_binary() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        for candidate in windows_candidates() {
            if candidate.is_file() {
                tracing::debug!("[DriverConfig] Found Chrome at {}", candidate.display());
                return Some(candidate);
            }
        }
        if let Some(path) = registry_chrome_path() {
            if path.is_file() {
                tracing::debug!(
                    "[DriverConfig] Found Chrome via registry at {}",
                    path.display()
                );
                return Some(path);
            }
        }
    }

    #[cfg(not(windows))]
    {
        for name in [
            "google-chrome",
            "google-chrome-stable",
            "chromium-browser",
            "chromium",
        ] {
            if let Some(output) = run_capture("which", &[name.to_string()], Duration::from_secs(5))
            {
                let path = PathBuf::from(output.trim());
                if path.is_file() {
                    tracing::debug!("[DriverConfig] Found Chrome at {}", path.display());
                    return Some(path);
                }
            }
        }
    }

    tracing::warn!("[DriverConfig] Chrome binary not found; the launcher will auto-locate.");
    None
}

/// Extract the major version from a Chrome version string (`"124.0.6367.78"` →
/// `"124"`).
pub fn parse_major_version(raw: &str) -> Option<String> {
    VERSION_RE
        .captures(raw)
        .map(|captures| captures[1].to_string())
}

/// Read the installed Chrome's major version.
///
/// Uses `(Get-Item <path>).VersionInfo.ProductVersion` on Windows and
/// `<binary> --version` elsewhere, matching the Python probe.
pub fn chrome_major_version(chrome_binary: &Path) -> Option<String> {
    let output = if cfg!(windows) {
        let script = format!(
            "(Get-Item '{}').VersionInfo.ProductVersion",
            chrome_binary.display()
        );
        run_capture(
            "powershell",
            &["-NoProfile".to_string(), "-Command".to_string(), script],
            Duration::from_secs(10),
        )
    } else {
        run_capture(
            chrome_binary.to_string_lossy().as_ref(),
            &["--version".to_string()],
            Duration::from_secs(10),
        )
    };

    let Some(raw) = output else {
        tracing::warn!("[DriverConfig] Could not determine Chrome version");
        return None;
    };
    let version = parse_major_version(&raw);
    if let Some(version) = &version {
        tracing::debug!("[DriverConfig] Detected Chrome major version: {version}");
    }
    version
}

/// Directory where `undetected_chromedriver` caches downloaded drivers.
pub fn driver_cache_dir() -> PathBuf {
    if cfg!(windows) {
        std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_default()
            .join("undetected_chromedriver")
    } else {
        std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_default()
            .join(".local")
            .join("share")
            .join("undetected_chromedriver")
    }
}

/// Find an existing chromedriver binary in the cache directory or on `PATH`.
pub fn find_existing_chromedriver() -> Option<PathBuf> {
    let executable = if cfg!(windows) {
        "chromedriver.exe"
    } else {
        "chromedriver"
    };
    let cached = driver_cache_dir().join(executable);
    if cached.is_file() {
        return Some(cached);
    }

    let (program, argument) = if cfg!(windows) {
        ("where", executable)
    } else {
        ("which", executable)
    };
    let output = run_capture(program, &[argument.to_string()], Duration::from_secs(5))?;
    let path = PathBuf::from(output.lines().next().unwrap_or_default().trim());
    path.is_file().then_some(path)
}

/// Read a chromedriver binary's major version.
pub fn chromedriver_major_version(driver: &Path) -> Option<String> {
    let output = run_capture(
        driver.to_string_lossy().as_ref(),
        &["--version".to_string()],
        Duration::from_secs(10),
    )?;
    DRIVER_VERSION_RE
        .captures(&output)
        .map(|captures| captures[1].to_string())
}

#[cfg(windows)]
fn windows_candidates() -> Vec<PathBuf> {
    let mut candidates = vec![
        PathBuf::from(r"C:\Program Files\Google\Chrome\Application\chrome.exe"),
        PathBuf::from(r"C:\Program Files (x86)\Google\Chrome\Application\chrome.exe"),
    ];
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        candidates.push(
            PathBuf::from(local)
                .join("Google")
                .join("Chrome")
                .join("Application")
                .join("chrome.exe"),
        );
    }
    if let Some(program_files) = std::env::var_os("PROGRAMFILES") {
        candidates.push(
            PathBuf::from(program_files)
                .join("Google")
                .join("Chrome")
                .join("Application")
                .join("chrome.exe"),
        );
    }
    candidates
}

#[cfg(windows)]
fn registry_chrome_path() -> Option<PathBuf> {
    let mut buffer = [0u16; 1024];
    let mut size = (buffer.len() * std::mem::size_of::<u16>()) as u32;

    unsafe {
        let mut key: Hkey = 0;
        let status = RegOpenKeyExW(
            HKEY_LOCAL_MACHINE,
            to_wide(r"SOFTWARE\Google\Chrome\BLBeacon").as_ptr(),
            0,
            KEY_READ,
            &mut key,
        );
        if status != 0 {
            return None;
        }

        let value_name = to_wide("path");
        let mut value_type = 0u32;
        let status = RegQueryValueExW(
            key,
            value_name.as_ptr(),
            std::ptr::null(),
            &mut value_type,
            buffer.as_mut_ptr().cast(),
            &mut size,
        );
        RegCloseKey(key);
        if status != 0 {
            return None;
        }

        let characters = (size as usize / std::mem::size_of::<u16>()).min(buffer.len());
        let length = buffer[..characters]
            .iter()
            .position(|&unit| unit == 0)
            .unwrap_or(characters);
        Some(PathBuf::from(String::from_utf16_lossy(&buffer[..length])))
    }
}

#[cfg(windows)]
type Hkey = isize;

#[cfg(windows)]
const HKEY_LOCAL_MACHINE: Hkey = 0x8000_0002u32 as isize;

#[cfg(windows)]
const KEY_READ: u32 = 0x2_0019;

#[cfg(windows)]
fn to_wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(windows)]
#[link(name = "advapi32")]
unsafe extern "system" {
    fn RegOpenKeyExW(
        key: Hkey,
        sub_key: *const u16,
        options: u32,
        desired: u32,
        result: *mut Hkey,
    ) -> i32;

    fn RegQueryValueExW(
        key: Hkey,
        value_name: *const u16,
        reserved: *const u32,
        value_type: *mut u32,
        data: *mut u8,
        data_size: *mut u32,
    ) -> i32;

    fn RegCloseKey(key: Hkey) -> i32;
}

/// Run a command with a hard timeout, returning trimmed stdout on success.
fn run_capture(program: &str, arguments: &[String], timeout: Duration) -> Option<String> {
    let mut child = Command::new(program)
        .args(arguments)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .ok()?;

    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let output = child.wait_with_output().ok()?;
                if !status.success() {
                    return None;
                }
                return Some(String::from_utf8_lossy(&output.stdout).trim().to_string());
            }
            Ok(None) if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                tracing::warn!("[DriverConfig] '{program}' timed out after {timeout:?}");
                return None;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(25)),
            Err(_) => return None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_chrome_major_versions() {
        assert_eq!(
            parse_major_version("124.0.6367.78"),
            Some("124".to_string())
        );
        assert_eq!(
            parse_major_version("Google Chrome 141.0.7390.55"),
            Some("141".to_string())
        );
        assert_eq!(parse_major_version("no version here"), None);
        assert_eq!(parse_major_version("124"), None);
    }

    #[test]
    fn parses_driver_major_version() {
        let captures = DRIVER_VERSION_RE
            .captures("ChromeDriver 141.0.7390.54 (abc-def)")
            .expect("driver version");
        assert_eq!(&captures[1], "141");
    }

    #[test]
    fn auto_detect_reports_consistent_state() {
        let config = DriverConfig::auto_detect(true, 9222, vec!["--lang=en-US".to_string()]);
        assert!(config.headless);
        assert_eq!(config.debug_port, 9222);
        assert_eq!(config.extra_arguments, vec!["--lang=en-US".to_string()]);
        if let Some(binary) = &config.chrome_binary {
            assert!(binary.is_file(), "{}", binary.display());
            if let Some(version) = &config.chrome_version {
                assert!(version.chars().all(|c| c.is_ascii_digit()), "{version}");
            }
        }
    }

    #[test]
    fn driver_cache_dir_is_absolute() {
        let dir = driver_cache_dir();
        assert!(dir.is_absolute());
        assert!(dir.ends_with("undetected_chromedriver"));
    }
}
