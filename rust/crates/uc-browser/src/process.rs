//! Chrome process launch, DevTools readiness, target management, and cleanup.
//!
//! Port of `_launch_physical_chrome`, the Selenium-based tab pruning helper, and
//! the profile-scoped Chrome killer. DevTools target operations use the HTTP
//! endpoints (`/json/version`, `/json/list`, `/json/close/<id>`) that Chrome
//! exposes on the debugging port, so no WebDriver is required.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::error::{BrowserError, BrowserResult};
use crate::launch::{build_arguments, LaunchOptions};
use crate::profile::prepare_profile;

/// One DevTools target as reported by `/json/list`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TargetInfo {
    /// Target id used by `/json/close/<id>` and CDP attach.
    pub id: String,
    /// Chrome target type (`page`, `background_page`, `service_worker`, ...).
    pub target_type: String,
    /// Document title.
    pub title: String,
    /// Current URL.
    pub url: String,
    /// WebSocket debugger URL for this target, when exposed.
    pub web_socket_debugger_url: Option<String>,
}

/// A running Chrome instance bound to one profile and debugging port.
pub struct Browser {
    child: Child,
    port: u16,
    user_data_dir: PathBuf,
    profile_directory: String,
    client: reqwest::Client,
}

impl Browser {
    /// Debugging port the instance is listening on.
    pub fn port(&self) -> u16 {
        self.port
    }

    /// Process id of the Chrome root process.
    pub fn pid(&self) -> u32 {
        self.child.id()
    }

    /// Profile directory the instance was launched with.
    pub fn user_data_dir(&self) -> &Path {
        &self.user_data_dir
    }

    /// Profile name inside the user-data directory.
    pub fn profile_directory(&self) -> &str {
        &self.profile_directory
    }

    /// DevTools base URL (`http://127.0.0.1:<port>`).
    pub fn devtools_base(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    /// `GET /json/version` — browser build and protocol information.
    pub async fn version(&self) -> BrowserResult<Value> {
        let url = format!("{}/json/version", self.devtools_base());
        let response = self.client.get(url).send().await?;
        if !response.status().is_success() {
            return Err(BrowserError::DevTools(format!(
                "/json/version returned HTTP {}",
                response.status()
            )));
        }
        Ok(response.json().await?)
    }

    /// `GET /json/list` — every open target.
    pub async fn targets(&self) -> BrowserResult<Vec<TargetInfo>> {
        let url = format!("{}/json/list", self.devtools_base());
        let response = self.client.get(url).send().await?;
        if !response.status().is_success() {
            return Err(BrowserError::DevTools(format!(
                "/json/list returned HTTP {}",
                response.status()
            )));
        }
        let payload: Vec<Value> = response.json().await?;
        Ok(payload
            .into_iter()
            .filter_map(|target| {
                Some(TargetInfo {
                    id: target.get("id")?.as_str()?.to_string(),
                    target_type: target
                        .get("type")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string(),
                    title: target
                        .get("title")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string(),
                    url: target
                        .get("url")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string(),
                    web_socket_debugger_url: target
                        .get("webSocketDebuggerUrl")
                        .and_then(Value::as_str)
                        .map(str::to_string),
                })
            })
            .collect())
    }

    /// `GET /json/close/<id>` — close one target.
    pub async fn close_target(&self, target_id: &str) -> BrowserResult<()> {
        let url = format!("{}/json/close/{target_id}", self.devtools_base());
        let response = self.client.get(url).send().await?;
        if !response.status().is_success() {
            return Err(BrowserError::DevTools(format!(
                "/json/close/{target_id} returned HTTP {}",
                response.status()
            )));
        }
        Ok(())
    }

    /// Close every page target except one, returning the kept target id.
    ///
    /// `keep` wins when it still exists; otherwise a page whose URL starts with
    /// `start_url` (query string and trailing slash stripped) is preferred, and
    /// the first page is the fallback — matching the Python helper's selection
    /// order.
    pub async fn prune_tabs(
        &self,
        keep: Option<&str>,
        start_url: Option<&str>,
    ) -> BrowserResult<Option<String>> {
        tokio::time::sleep(Duration::from_millis(500)).await;
        let pages: Vec<TargetInfo> = self
            .targets()
            .await?
            .into_iter()
            .filter(|target| target.target_type == "page")
            .collect();
        if pages.is_empty() {
            tracing::warn!("[BrowserFactory] No page targets available for pruning.");
            return Ok(keep.map(str::to_string));
        }

        let stable = keep
            .filter(|id| pages.iter().any(|page| page.id == *id))
            .map(str::to_string)
            .or_else(|| {
                let prefix = start_url.map(normalize_start_url)?;
                pages
                    .iter()
                    .find(|page| page.url.starts_with(&prefix))
                    .map(|page| page.id.clone())
            })
            .or_else(|| pages.first().map(|page| page.id.clone()));

        let Some(stable) = stable else {
            return Ok(None);
        };

        let mut pruned = 0usize;
        for page in &pages {
            if page.id == stable {
                continue;
            }
            match self.close_target(&page.id).await {
                Ok(()) => {
                    pruned += 1;
                    tracing::info!("[BrowserFactory] Pruned auxiliary tab: {}", page.url);
                }
                Err(error) => {
                    tracing::warn!("[BrowserFactory] Error closing extra tab: {error}");
                }
            }
        }
        tracing::info!("[BrowserFactory] Pruned {pruned} auxiliary tabs; stable target: {stable}");
        Ok(Some(stable))
    }

    /// Terminate the Chrome root process.
    pub fn kill(&mut self) -> bool {
        match self.child.kill() {
            Ok(()) => {
                let _ = self.child.wait();
                true
            }
            Err(error) => {
                tracing::warn!("[BrowserFactory] Failed to kill Chrome: {error}");
                false
            }
        }
    }

    /// Wait up to `timeout` for Chrome to exit.
    pub fn wait_for_exit(&mut self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        loop {
            match self.child.try_wait() {
                Ok(Some(_)) => return true,
                Ok(None) if Instant::now() >= deadline => return false,
                Ok(None) => std::thread::sleep(Duration::from_millis(50)),
                Err(error) => {
                    tracing::warn!("[BrowserFactory] Failed to poll Chrome: {error}");
                    return false;
                }
            }
        }
    }
}

impl Drop for Browser {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Retry ladder for a self-healing launch.
///
/// Port of `create_chrome`'s attempt loop. The reference's version arguments and
/// driver-cache purges exist to fix chromedriver/Chrome mismatches; the CDP
/// kernel launches the browser directly, so the ladder keeps what still applies:
/// a bounded number of attempts, a hygiene pass on the profile between them
/// (zombie kill plus lock removal), and the pause Chrome needs to release its
/// singleton lock.
#[derive(Debug, Clone)]
pub struct RetryPolicy {
    /// Attempts before the launch is reported as failed.
    pub max_retries: usize,
    /// Pause between attempts.
    pub backoff: Duration,
    /// Terminate every automation Chrome and ChromeDriver before the first
    /// attempt. Off by default: concurrent per-account runs must not kill each
    /// other.
    pub kill_existing: bool,
    /// Prune the launch down to the start URL's tab after a successful attempt.
    pub prune_tabs: bool,
}

impl Default for RetryPolicy {
    fn default() -> Self {
        RetryPolicy {
            max_retries: 5,
            backoff: Duration::from_secs(3),
            kill_existing: false,
            prune_tabs: true,
        }
    }
}

/// Launch Chrome with the reference's retry ladder.
///
/// Each failed attempt is followed by a profile hygiene pass so the next one
/// starts from an unlocked directory, and the last error is returned once every
/// attempt is spent.
pub async fn launch_with_retries(
    options: &LaunchOptions,
    policy: &RetryPolicy,
) -> BrowserResult<Browser> {
    let attempts = policy.max_retries.max(1);
    if policy.kill_existing {
        tracing::info!(
            "[BrowserFactory] kill_existing is set — terminating all automation Chrome processes."
        );
        let killed = crate::reinstaller::kill_automation_processes();
        tracing::info!("[BrowserFactory] Terminated {killed} automation process(es).");
    }

    let mut last_error = None;
    for attempt in 1..=attempts {
        tracing::info!("[BrowserFactory] Init attempt {attempt}/{attempts}...");
        match launch(options).await {
            Ok(browser) => {
                tracing::info!(
                    "[BrowserFactory] Browser launched successfully on attempt {attempt}."
                );
                if policy.prune_tabs {
                    let start_url = options.start_url.clone();
                    match browser.prune_tabs(None, start_url.as_deref()).await {
                        Ok(kept) => tracing::debug!(
                            "[BrowserFactory] Final safety prune kept {}",
                            kept.as_deref().unwrap_or("<none>")
                        ),
                        Err(error) => {
                            tracing::warn!("[BrowserFactory] Final safety prune failed: {error}")
                        }
                    }
                }
                return Ok(browser);
            }
            Err(error) => {
                tracing::error!("[BrowserFactory] Attempt {attempt} failed: {error}");
                last_error = Some(error);
            }
        }

        if attempt < attempts {
            tracing::info!(
                "[BrowserFactory] Cleaning up zombie processes for profile before next attempt..."
            );
            let killed = kill_chrome_processes_for_profile(&options.user_data_dir);
            if killed > 0 {
                tracing::info!(
                    "[BrowserFactory] Killed {killed} process(es) bound to the profile."
                );
            }
            if let Err(error) = prepare_profile(&options.user_data_dir, &options.profile_directory)
            {
                tracing::warn!("[BrowserFactory] Profile unlock between attempts failed: {error}");
            }
            tokio::time::sleep(policy.backoff).await;
        }
    }

    tracing::error!(
        "[BrowserFactory] CRITICAL: Failed to launch browser after {attempts} attempts."
    );
    Err(last_error.unwrap_or_else(|| {
        BrowserError::Launch("browser launch failed with no recorded error".to_string())
    }))
}

/// Launch Chrome and wait for the DevTools endpoint.
///
/// Runs the profile guard and hygiene pass first, so a crashed previous session
/// cannot block the new one.
pub async fn launch(options: &LaunchOptions) -> BrowserResult<Browser> {
    let mut options = options.clone();
    options.apply_profile_guard();

    let profile_dir = options.user_data_dir.join(&options.profile_directory);
    std::fs::create_dir_all(&profile_dir)
        .map_err(|source| BrowserError::io(profile_dir.display(), source))?;
    let outcome = prepare_profile(&options.user_data_dir, &options.profile_directory)?;
    tracing::debug!(
        "[BrowserFactory] Profile prepared at {} (locks={}, sessions={})",
        outcome.profile_path.display(),
        outcome.locks_removed,
        outcome.sessions_purged
    );

    let port = options.resolve_port();
    let arguments = build_arguments(&options, port);
    tracing::info!(
        "[BrowserFactory] Launching {} on port {port}",
        options.chrome_binary.display()
    );
    tracing::debug!("[BrowserFactory] Chrome arguments: {arguments:?}");

    let mut command = Command::new(&options.chrome_binary);
    command
        .args(&arguments)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        command.creation_flags(CREATE_NEW_PROCESS_GROUP | DETACHED_PROCESS);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }

    let child = command.spawn().map_err(|source| {
        BrowserError::Launch(format!(
            "could not start {}: {source}",
            options.chrome_binary.display()
        ))
    })?;

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(2))
        .build()?;
    let mut browser = Browser {
        child,
        port,
        user_data_dir: options.user_data_dir.clone(),
        profile_directory: options.profile_directory.clone(),
        client,
    };

    if let Err(error) = wait_for_devtools(&browser, options.timeout).await {
        browser.kill();
        return Err(error);
    }
    tracing::info!("[BrowserFactory] Chrome debugging port {port} is alive.");
    tokio::time::sleep(Duration::from_secs(1)).await;
    Ok(browser)
}

async fn wait_for_devtools(browser: &Browser, timeout: Duration) -> BrowserResult<()> {
    let deadline = Instant::now() + timeout;
    let url = format!("{}/json/version", browser.devtools_base());
    let mut last_error: Option<String> = None;

    while Instant::now() < deadline {
        match browser.client.get(&url).send().await {
            Ok(response) if response.status().is_success() => return Ok(()),
            Ok(response) => last_error = Some(format!("HTTP {}", response.status())),
            Err(error) => last_error = Some(error.to_string()),
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
    }

    Err(BrowserError::Timeout {
        port: browser.port,
        seconds: timeout.as_secs(),
    })
    .inspect_err(|_error| {
        if let Some(detail) = &last_error {
            tracing::warn!("[BrowserFactory] DevTools readiness last error: {detail}");
        }
    })
}

fn normalize_start_url(start_url: &str) -> String {
    start_url
        .split('?')
        .next()
        .unwrap_or(start_url)
        .trim_end_matches('/')
        .to_string()
}

/// Kill Chrome processes whose command line references `user_data_dir`.
///
/// Returns the number of processes signalled on platforms where the count is
/// available. The Python helper shells out to `wmic`; this uses
/// `Get-CimInstance`/`pgrep`, which are present on current Windows and POSIX
/// hosts respectively.
pub fn kill_chrome_processes_for_profile(user_data_dir: impl AsRef<Path>) -> usize {
    let path = user_data_dir.as_ref();
    let directory = path.display().to_string();
    if directory.is_empty() {
        return 0;
    }

    #[cfg(windows)]
    {
        let escaped = powershell_like_literal(&directory);
        let mut condition = format!("$_.CommandLine -like '*{escaped}*'");
        // Chrome may launch with the 8.3 form of a long profile path, which a
        // literal `-like` against the long form never matches.
        if let Some(short) = uc_core::cleanup::short_path_name(path) {
            if short != directory {
                let escaped_short = powershell_like_literal(&short);
                condition.push_str(&format!(" -or $_.CommandLine -like '*{escaped_short}*'"));
            }
        }
        let script = format!(
            "Get-CimInstance Win32_Process -Filter \"Name='chrome.exe'\" | Where-Object {{ {condition} }} | ForEach-Object {{ Stop-Process -Id $_.ProcessId -Force; Write-Output $_.ProcessId }}"
        );
        match command_output(
            "powershell",
            &["-NoProfile", "-Command", &script],
            Duration::from_secs(20),
        ) {
            Some(output) => output
                .lines()
                .filter(|line| !line.trim().is_empty())
                .count(),
            None => 0,
        }
    }

    #[cfg(not(windows))]
    {
        let pattern = posix_regex_literal(&directory);
        let Some(pids) = command_output("pgrep", &["-f", &pattern], Duration::from_secs(10)) else {
            return 0;
        };
        let count = pids.lines().filter(|line| !line.trim().is_empty()).count();
        if count > 0 {
            let _ = command_output("pkill", &["-f", &pattern], Duration::from_secs(10));
        }
        count
    }
}

/// Escape PowerShell wildcard metacharacters for a `-like` literal.
#[cfg(windows)]
fn powershell_like_literal(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for character in value.chars() {
        if matches!(character, '`' | '*' | '?' | '[' | ']') {
            escaped.push('`');
        }
        // PowerShell single-quoted literals double embedded apostrophes;
        // user-profile paths such as `O'Brien` depend on it.
        if character == '\'' {
            escaped.push('\'');
        }
        escaped.push(character);
    }
    escaped
}

/// Escape POSIX extended-regex metacharacters so `pgrep -f`/`pkill -f` match the
/// profile path literally instead of treating dots and brackets as operators.
#[cfg(not(windows))]
fn posix_regex_literal(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for character in value.chars() {
        if matches!(
            character,
            '\\' | '.' | '[' | ']' | '(' | ')' | '{' | '}' | '*' | '+' | '?' | '^' | '$' | '|'
        ) {
            escaped.push('\\');
        }
        escaped.push(character);
    }
    escaped
}

fn command_output(program: &str, arguments: &[&str], timeout: Duration) -> Option<String> {
    let mut child = Command::new(program)
        .args(arguments)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => {
                let output = child.wait_with_output().ok()?;
                return Some(String::from_utf8_lossy(&output.stdout).into_owned());
            }
            Ok(None) if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(50)),
            Err(_) => return None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn powershell_literal_escapes_quotes_and_wildcards() {
        let escaped = powershell_like_literal(r"C:\Users\O'Brien\a*b");
        assert_eq!(escaped, r"C:\Users\O''Brien\a`*b");
    }

    #[test]
    fn normalizes_start_url_prefixes() {
        assert_eq!(
            normalize_start_url("https://example.com/login/?next=1"),
            "https://example.com/login"
        );
        assert_eq!(
            normalize_start_url("https://example.com/login/"),
            "https://example.com/login"
        );
    }

    #[test]
    fn killing_processes_for_missing_profile_is_a_noop() {
        let dir = tempfile::tempdir().expect("tempdir");
        let count = kill_chrome_processes_for_profile(dir.path().join("never-used-profile"));
        assert_eq!(count, 0);
    }

    #[tokio::test]
    async fn launches_headless_chrome_and_prunes_tabs() {
        let _browser_guard = crate::test_support::chrome_test_lock().await;
        let Some(binary) = uc_env::find_chrome_binary() else {
            eprintln!("Chrome not installed; skipping launch smoke test.");
            return;
        };
        let dir = tempfile::tempdir().expect("tempdir");
        let options = LaunchOptions::new(binary, dir.path().join("profile"))
            .with_headless(true)
            .with_start_url("data:text/html,<title>uc-smoke</title><h1>ok</h1>")
            .with_timeout(Duration::from_secs(60));

        let mut browser = launch(&options).await.expect("launch");
        let version = browser.version().await.expect("version");
        let banner = version
            .get("Browser")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        assert!(banner.contains("Chrome"), "browser banner: {banner}");

        let targets = browser.targets().await.expect("targets");
        assert!(!targets.is_empty());

        let kept = browser
            .prune_tabs(None, Some("data:text/html"))
            .await
            .expect("prune");
        assert!(kept.is_some());
        let remaining: Vec<TargetInfo> = browser
            .targets()
            .await
            .expect("targets after prune")
            .into_iter()
            .filter(|target| target.target_type == "page")
            .collect();
        assert_eq!(remaining.len(), 1, "expected one page after pruning");

        assert!(browser.kill());
        assert!(browser.wait_for_exit(Duration::from_secs(10)));
    }
    fn failing_options(dir: &Path) -> LaunchOptions {
        LaunchOptions::new(dir.join("missing-chrome-binary"), dir.join("profile"))
            .with_timeout(Duration::from_millis(250))
    }

    #[tokio::test]
    async fn retry_ladder_exhausts_attempts_and_reports_the_last_error() {
        let dir = tempfile::tempdir().expect("tempdir");
        let options = failing_options(dir.path());
        let policy = RetryPolicy {
            max_retries: 2,
            backoff: Duration::from_millis(1),
            kill_existing: false,
            prune_tabs: false,
        };
        let error = match launch_with_retries(&options, &policy).await {
            Ok(mut browser) => {
                browser.kill();
                panic!("a missing binary must fail every attempt");
            }
            Err(error) => error,
        };
        assert!(
            matches!(error, BrowserError::Launch(_)),
            "unexpected error variant: {error}"
        );
        assert!(
            error.to_string().contains("missing-chrome-binary"),
            "error should name the binary: {error}"
        );
        assert!(!options.user_data_dir.exists() || options.user_data_dir.is_dir());
    }

    #[tokio::test]
    async fn retry_policy_defaults_match_the_reference() {
        let policy = RetryPolicy::default();
        assert_eq!(policy.max_retries, 5);
        assert_eq!(policy.backoff, Duration::from_secs(3));
        assert!(!policy.kill_existing);
        assert!(policy.prune_tabs);
    }
}
