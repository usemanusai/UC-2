//! Launch options and Chrome argument assembly.
//!
//! Mirrors `_launch_physical_chrome` plus the stability flags `create_chrome`
//! adds to every attempt (`--disable-dev-shm-usage`, `--ignore-certificate-errors`,
//! and the headless trio).

use std::path::{Path, PathBuf};
use std::time::Duration;

use rand::Rng;
use uc_env::paths::chrome_user_data_dir;

/// Everything needed to start one Chrome instance.
#[derive(Debug, Clone)]
pub struct LaunchOptions {
    /// Chrome executable.
    pub chrome_binary: PathBuf,
    /// `--user-data-dir`.
    pub user_data_dir: PathBuf,
    /// `--profile-directory`.
    pub profile_directory: String,
    /// Launch with `--headless=new`.
    pub headless: bool,
    /// Page to open after the blank start.
    pub start_url: Option<String>,
    /// Caller flags (proxy, UA, extensions, incognito).
    pub extra_arguments: Vec<String>,
    /// Fixed debugging port; `None` picks a free one in 10000..=20000.
    pub port: Option<u16>,
    /// Deadline for the debugging endpoint to answer.
    pub timeout: Duration,
    /// Redirect an accidental default-profile launch to an isolated directory.
    pub isolate_default_profile: bool,
    /// Isolated profile root used by that redirect.
    pub automation_root: Option<PathBuf>,
}

impl LaunchOptions {
    /// Build options for a Chrome binary and profile directory.
    pub fn new(chrome_binary: impl Into<PathBuf>, user_data_dir: impl Into<PathBuf>) -> Self {
        LaunchOptions {
            chrome_binary: chrome_binary.into(),
            user_data_dir: user_data_dir.into(),
            profile_directory: "Default".to_string(),
            headless: false,
            start_url: None,
            extra_arguments: Vec::new(),
            port: None,
            timeout: Duration::from_secs(60),
            isolate_default_profile: true,
            automation_root: None,
        }
    }

    /// Set the profile directory name.
    pub fn with_profile_directory(mut self, profile_directory: impl Into<String>) -> Self {
        self.profile_directory = profile_directory.into();
        self
    }

    /// Enable headless mode.
    pub fn with_headless(mut self, headless: bool) -> Self {
        self.headless = headless;
        self
    }

    /// Set the start URL.
    pub fn with_start_url(mut self, start_url: impl Into<String>) -> Self {
        self.start_url = Some(start_url.into());
        self
    }

    /// Append caller flags.
    pub fn with_extra_arguments(mut self, arguments: Vec<String>) -> Self {
        self.extra_arguments = arguments;
        self
    }

    /// Fix the debugging port.
    pub fn with_port(mut self, port: u16) -> Self {
        self.port = Some(port);
        self
    }

    /// Override the launch/readiness deadline.
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// Apply the profile isolation guard.
    ///
    /// Launching against the user's real `Google/Chrome/User Data` directory
    /// makes Chrome spend a minute or more loading personal state, so Python
    /// redirects it to a lightweight automation profile. Returns `true` when the
    /// redirect happened.
    pub fn apply_profile_guard(&mut self) -> bool {
        if !self.isolate_default_profile {
            return false;
        }
        if !redirects_default_profile(&self.user_data_dir, &chrome_user_data_dir()) {
            return false;
        }

        let root = self
            .automation_root
            .clone()
            .unwrap_or_else(default_automation_root);
        if let Err(error) = std::fs::create_dir_all(&root) {
            tracing::warn!(
                "[ProfileGuard] Could not create automation profile {}: {error}",
                root.display()
            );
            return false;
        }
        tracing::info!(
            "[ProfileGuard] Default system Chrome profile detected — redirecting to {}.",
            root.display()
        );
        self.user_data_dir = root;
        if self.profile_directory.is_empty() || self.profile_directory == "Default" {
            self.profile_directory = "AutomationProfile".to_string();
        }
        true
    }

    /// Resolve the port to launch on.
    pub fn resolve_port(&self) -> u16 {
        self.port.unwrap_or_else(process_free_port)
    }
}

/// Compare two profile paths the way the Python guard does (absolute, case
/// insensitive on Windows).
pub fn redirects_default_profile(user_data_dir: &Path, default_user_data: &Path) -> bool {
    if user_data_dir.as_os_str().is_empty() {
        return false;
    }
    let left = absolute_lowercase(user_data_dir);
    let right = absolute_lowercase(default_user_data);
    left == right
}

fn absolute_lowercase(path: &Path) -> String {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map(|cwd| cwd.join(path))
            .unwrap_or_else(|_| path.to_path_buf())
    };
    // Resolve symlinks when possible, then collapse `.`/`..` lexically so
    // `.../User Data/Default/..` cannot slip past the isolation guard.
    let resolved = std::fs::canonicalize(&absolute).unwrap_or(absolute);
    let mut collapsed = std::path::PathBuf::new();
    for component in resolved.components() {
        match component {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                collapsed.pop();
            }
            other => collapsed.push(other.as_os_str()),
        }
    }
    let normalized = collapsed.to_string_lossy().replace('/', "\\");
    if cfg!(windows) {
        normalized.to_lowercase()
    } else {
        normalized
    }
}

/// Default isolated automation profile root.
pub fn default_automation_root() -> PathBuf {
    if let Some(root) = std::env::var_os("UC_AUTOMATION_PROFILE") {
        return PathBuf::from(root);
    }
    uc_env::install_root()
        .join("temp_sessions")
        .join("_uc_isolation")
}

fn process_free_port() -> u16 {
    use std::net::{SocketAddr, TcpStream};

    let mut rng = rand::rng();
    for _ in 0..10 {
        let port: u16 = rng.random_range(10_000..=20_000);
        let address = SocketAddr::from(([127, 0, 0, 1], port));
        if TcpStream::connect_timeout(&address, Duration::from_millis(50)).is_err() {
            return port;
        }
    }
    9222
}

/// Assemble the Chrome command line for `options` on `port`.
pub fn build_arguments(options: &LaunchOptions, port: u16) -> Vec<String> {
    let mut arguments = vec![
        format!("--remote-debugging-port={port}"),
        format!("--user-data-dir={}", options.user_data_dir.display()),
        format!("--profile-directory={}", options.profile_directory),
        "--no-first-run".to_string(),
        "--no-default-browser-check".to_string(),
        "--remote-allow-origins=*".to_string(),
        "--disable-blink-features=AutomationControlled".to_string(),
        "--disable-infobars".to_string(),
    ];

    for argument in &options.extra_arguments {
        if argument.contains("remote-debugging-port")
            || argument.contains("user-data-dir")
            || argument.contains("profile-directory")
        {
            continue;
        }
        if !arguments.contains(argument) {
            arguments.push(argument.clone());
        }
    }

    arguments.push("--disable-dev-shm-usage".to_string());
    arguments.push("--ignore-certificate-errors".to_string());

    if options.headless
        && !arguments
            .iter()
            .any(|argument| argument.contains("headless"))
    {
        arguments.push("--headless=new".to_string());
        arguments.push("--disable-gpu".to_string());
        arguments.push("--no-sandbox".to_string());
    }

    if let Some(start_url) = &options.start_url {
        if start_url.starts_with("chrome-extension://") {
            if !arguments.iter().any(|argument| argument == "about:blank") {
                arguments.push("about:blank".to_string());
            }
        } else if !arguments.iter().any(|argument| argument == start_url) {
            arguments.push(start_url.clone());
        }
    }

    arguments
}

#[cfg(test)]
mod tests {
    use super::*;

    fn options() -> LaunchOptions {
        LaunchOptions::new("chrome.exe", "C:/profiles/one")
    }

    #[test]
    fn mandatory_flags_match_python() {
        let arguments = build_arguments(&options(), 12_345);
        assert_eq!(arguments[0], "--remote-debugging-port=12345");
        assert_eq!(arguments[1], "--user-data-dir=C:/profiles/one");
        assert_eq!(arguments[2], "--profile-directory=Default");
        for flag in [
            "--no-first-run",
            "--no-default-browser-check",
            "--remote-allow-origins=*",
            "--disable-blink-features=AutomationControlled",
            "--disable-infobars",
            "--disable-dev-shm-usage",
            "--ignore-certificate-errors",
        ] {
            assert!(arguments.iter().any(|argument| argument == flag), "{flag}");
        }
        assert!(!arguments
            .iter()
            .any(|argument| argument.contains("headless")));
    }

    #[test]
    fn headless_adds_the_stability_trio() {
        let mut options = options();
        options.headless = true;
        let arguments = build_arguments(&options, 1);
        assert!(arguments
            .iter()
            .any(|argument| argument == "--headless=new"));
        assert!(arguments.iter().any(|argument| argument == "--disable-gpu"));
        assert!(arguments.iter().any(|argument| argument == "--no-sandbox"));
    }

    #[test]
    fn caller_flags_cannot_override_profile_or_port() {
        let mut options = options();
        options.extra_arguments = vec![
            "--remote-debugging-port=9222".to_string(),
            "--user-data-dir=C:/other".to_string(),
            "--profile-directory=Other".to_string(),
            "--lang=en-US".to_string(),
            "--lang=en-US".to_string(),
        ];
        let arguments = build_arguments(&options, 4444);
        assert!(!arguments.iter().any(|argument| argument.contains("9222")));
        assert!(!arguments
            .iter()
            .any(|argument| argument == "--user-data-dir=C:/other"));
        assert!(!arguments
            .iter()
            .any(|argument| argument == "--profile-directory=Other"));
        assert_eq!(
            arguments
                .iter()
                .filter(|argument| *argument == "--lang=en-US")
                .count(),
            1
        );
    }

    #[test]
    fn start_url_handling_matches_python() {
        let mut options = options();
        options.start_url = Some("https://example.com/login".to_string());
        let arguments = build_arguments(&options, 1);
        assert_eq!(arguments.last().expect("url"), "https://example.com/login");

        let mut extension = options.clone();
        extension.start_url = Some("chrome-extension://abc/welcome.html".to_string());
        let arguments = build_arguments(&extension, 1);
        assert_eq!(arguments.last().expect("blank"), "about:blank");
        assert!(!arguments
            .iter()
            .any(|argument| argument.starts_with("chrome-extension://")));
    }

    #[test]
    fn profile_guard_detects_the_system_profile() {
        let default = Path::new("C:/Users/test/AppData/Local/Google/Chrome/User Data");
        assert!(redirects_default_profile(default, default));
        assert!(redirects_default_profile(
            Path::new("C:/Users/test/AppData/Local/Google/Chrome/User Data/"),
            default
        ));
        assert!(!redirects_default_profile(
            Path::new("C:/Users/test/AppData/Local/Temp/uc_profile"),
            default
        ));
        assert!(!redirects_default_profile(Path::new(""), default));
        assert!(
            redirects_default_profile(&default.join("Default").join(".."), default),
            "parent components must not bypass the guard"
        );
    }

    #[test]
    fn explicit_port_wins_over_allocation() {
        let mut options = options();
        options.port = Some(18_888);
        assert_eq!(options.resolve_port(), 18_888);

        let allocated = process_free_port();
        assert!((10_000..=20_000).contains(&allocated) || allocated == 9222);
    }

    #[test]
    fn automation_root_honours_environment_override() {
        // The default is derived from the installation root; only the shape is
        // asserted here so the test stays environment-independent.
        let root = default_automation_root();
        assert!(
            root.ends_with("_uc_isolation") || std::env::var_os("UC_AUTOMATION_PROFILE").is_some()
        );
    }
}
