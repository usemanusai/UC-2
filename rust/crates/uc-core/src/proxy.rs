//! Thread-safe proxy rotation and background proxy-list refresh.
//!
//! Ports `ProxyRotator` from `validator_pro_v2.py` and
//! `engine/core/proxy_worker.py`.
//!
//! The rotator validates entries against the exact Python regex (optional
//! scheme, optional `user:pass@`, IPv4 / hostname / localhost, 2–5 digit port),
//! tracks consecutive failures per proxy, and formats the returned string with
//! the caller-selected scheme.

use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use regex::Regex;
use serde_json::{Map, Value};
use tokio::sync::Notify;
use tracing::{error, info, warn};

use crate::error::UcResult;

/// Consecutive failures after which a proxy is skipped.
pub const MAX_CONSECUTIVE_FAILURES: u32 = 3;

/// Rotation strategy (`"Static Proxies"` = round-robin, else random).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RotationMode {
    /// Cycle through the list in insertion order.
    Static,
    /// Pick a random live proxy for every request.
    Rotating,
}

impl RotationMode {
    /// Parse the GUI string, defaulting to static rotation.
    pub fn parse(raw: &str) -> Self {
        let lower = raw.trim().to_lowercase();
        if lower.contains("rotating") || lower.contains("random") {
            RotationMode::Rotating
        } else {
            RotationMode::Static
        }
    }

    /// Render back to the GUI string.
    pub fn as_str(&self) -> &'static str {
        match self {
            RotationMode::Static => "Static Proxies",
            RotationMode::Rotating => "Rotating Proxies",
        }
    }
}

/// Validation regex shared by the loader.
///
/// Kept as a compiled singleton: the Python class compiles it once at import.
fn proxy_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"^(?:[a-zA-Z][a-zA-Z0-9+\-.]*://)?(?:[^:@\s]+:[^@\s]+@)?(?:\d{1,3}\.\d{1,3}\.\d{1,3}\.\d{1,3}|(?:[a-zA-Z0-9\-]+\.)+[a-zA-Z]{2,}|localhost):\d{2,5}$",
        )
        .expect("proxy validation regex is invalid")
    })
}

/// Validate one raw proxy entry.
///
/// Returns the original string (Chrome needs the untrimmed form) when it
/// matches, or `None` when the entry is blank, a comment, or malformed.
pub fn validate_proxy(raw: &str) -> Option<String> {
    let candidate = raw.trim();
    if candidate.is_empty() || candidate.starts_with('#') {
        return None;
    }
    let without_scheme = match candidate.split_once("://") {
        Some((_, rest)) => rest,
        None => candidate,
    };
    if proxy_regex().is_match(&format!("http://{without_scheme}")) {
        Some(candidate.to_string())
    } else {
        None
    }
}

/// Strip any scheme from a proxy string.
pub fn strip_scheme(proxy: &str) -> &str {
    match proxy.split_once("://") {
        Some((_, rest)) => rest,
        None => proxy,
    }
}

/// Host portion of a proxy entry: userinfo, port, brackets and paths removed.
///
/// `network_stealth.py` parses its proxies with `urllib.parse.urlparse` and
/// falls back to a regex when that yields nothing; this is the same extraction
/// without the URL parser, so it also accepts the unterminated forms operators
/// paste out of a proxy panel.
pub fn host_of(proxy: &str) -> Option<String> {
    let raw = strip_scheme(proxy.trim());
    let after_auth = match raw.rsplit_once('@') {
        Some((_, rest)) => rest,
        None => raw,
    };
    let host_port = after_auth.split('/').next().unwrap_or(after_auth);
    let host = if let Some(rest) = host_port.strip_prefix('[') {
        rest.split(']').next().unwrap_or_default()
    } else {
        match host_port.rsplit_once(':') {
            Some((host, port)) if !port.is_empty() && port.chars().all(|c| c.is_ascii_digit()) => host,
            _ => host_port,
        }
    };
    let host = host.trim();
    if host.is_empty() {
        None
    } else {
        Some(host.to_string())
    }
}

#[derive(Debug, Default)]
struct RotatorState {
    proxies: Vec<String>,
    mode: RotationMode,
    index: usize,
    failures: std::collections::HashMap<String, u32>,
}

impl Default for RotationMode {
    fn default() -> Self {
        RotationMode::Static
    }
}

/// Thread-safe proxy rotator.
#[derive(Debug, Default)]
pub struct ProxyRotator {
    state: Mutex<RotatorState>,
    loaded: Mutex<bool>,
}

impl ProxyRotator {
    /// Create an empty rotator.
    pub fn new() -> Self {
        Self::default()
    }

    /// Return the process-wide singleton rotator.
    pub fn global() -> &'static ProxyRotator {
        static GLOBAL: OnceLock<ProxyRotator> = OnceLock::new();
        GLOBAL.get_or_init(ProxyRotator::new)
    }

    fn state(&self) -> std::sync::MutexGuard<'_, RotatorState> {
        self.state.lock().expect("proxy rotator mutex poisoned")
    }

    /// Load and validate a proxy list, resetting rotation and counters.
    ///
    /// Returns the number of accepted entries.
    pub fn load(&self, proxy_list: &[String], mode: RotationMode) -> usize {
        let validated: Vec<String> = proxy_list
            .iter()
            .filter_map(|raw| validate_proxy(raw))
            .collect();
        for raw in proxy_list {
            if validate_proxy(raw).is_none() && !raw.trim().is_empty() {
                warn!("[ProxyRotator] Skipping malformed proxy entry: {raw:?}");
            }
        }
        let mut state = self.state();
        state.proxies = validated.clone();
        state.mode = mode;
        state.index = 0;
        state.failures = validated.iter().map(|p| (p.clone(), 0)).collect();
        *self.loaded.lock().expect("proxy rotator mutex poisoned") = true;
        info!(
            "[ProxyRotator] Loaded {} valid proxies (mode={}).",
            validated.len(),
            mode.as_str()
        );
        validated.len()
    }

    /// Return the next proxy formatted for Chrome's `--proxy-server` flag.
    ///
    /// `proxy_type` is `"HTTP"`, `"HTTPS"`, or `"SOCKS5"`; anything else maps to
    /// HTTP exactly like the Python implementation.
    pub fn get_next(&self, proxy_type: &str) -> Option<String> {
        let mut state = self.state();
        if state.proxies.is_empty() {
            return None;
        }

        let mut alive: Vec<String> = state
            .proxies
            .iter()
            .filter(|p| state.failures.get(p.as_str()).copied().unwrap_or(0) < MAX_CONSECUTIVE_FAILURES)
            .cloned()
            .collect();

        if alive.is_empty() {
            error!(
                "[ProxyRotator] ALL proxies exceeded the failure threshold; resetting counters and reusing the full list."
            );
            for quota in state.failures.values_mut() {
                *quota = 0;
            }
            alive = state.proxies.clone();
        }

        let chosen = match state.mode {
            RotationMode::Static => {
                let pick = alive[state.index % alive.len()].clone();
                state.index += 1;
                pick
            }
            RotationMode::Rotating => {
                let offset = rand_index(alive.len());
                alive[offset].clone()
            }
        };

        let scheme = match proxy_type.trim().to_lowercase().as_str() {
            "https" => "https",
            "socks5" => "socks5",
            _ => "http",
        };
        Some(format!("{scheme}://{}", strip_scheme(&chosen)))
    }

    /// Increment the consecutive-failure counter for a proxy.
    ///
    /// Matching accepts either the raw entry or a formatted URL, exactly like
    /// the Python `p in proxy_url or proxy_url in p` predicate.
    pub fn report_failure(&self, proxy_url: &str) {
        let mut state = self.state();
        for index in 0..state.proxies.len() {
            let proxy = state.proxies[index].clone();
            if proxy_url.is_empty() {
                continue;
            }
            if proxy.contains(proxy_url) || proxy_url.contains(&proxy) {
                let count = state.failures.entry(proxy.clone()).or_insert(0);
                *count += 1;
                warn!(
                    "[ProxyRotator] Proxy {proxy:?} failure count: {count}/{MAX_CONSECUTIVE_FAILURES}"
                );
                break;
            }
        }
    }

    /// Reset the consecutive-failure counter for a proxy.
    pub fn report_success(&self, proxy_url: &str) {
        let mut state = self.state();
        for index in 0..state.proxies.len() {
            let proxy = state.proxies[index].clone();
            if proxy_url.is_empty() {
                continue;
            }
            if proxy.contains(proxy_url) || proxy_url.contains(&proxy) {
                if let Some(count) = state.failures.get_mut(&proxy) {
                    *count = 0;
                }
                break;
            }
        }
    }

    /// True when at least one valid proxy is loaded.
    pub fn is_loaded(&self) -> bool {
        self
            .loaded
            .lock()
            .map(|flag| *flag)
            .unwrap_or(false)
    }

    /// Number of loaded proxies.
    pub fn count(&self) -> usize {
        self.state().proxies.len()
    }

    /// Active rotation strategy.
    pub fn mode(&self) -> RotationMode {
        self.state().mode
    }

    /// Snapshot of the loaded proxy list.
    pub fn proxies(&self) -> Vec<String> {
        self.state().proxies.clone()
    }
}

fn rand_index(len: usize) -> usize {
    use rand::Rng;
    let mut rng = rand::rng();
    rng.random_range(0..len.max(1))
}

/// Background worker that periodically refreshes a rotator from an HTTP URL.
///
/// The Python worker is a `threading.Thread` polling `urllib`; here it is a
/// Tokio task with a cancellation [`Notify`], so shutdown is immediate instead
/// of waiting for the poll interval.
pub struct ProxySourceWorker {
    source_url: String,
    update_interval: Duration,
    rotator: Arc<ProxyRotator>,
    proxy_mode: RotationMode,
    stop: Arc<Notify>,
    cancelled: Arc<std::sync::atomic::AtomicBool>,
}

/// Handle returned by [`ProxySourceWorker::spawn`].
pub struct ProxySourceHandle {
    stop: Arc<Notify>,
    cancelled: Arc<std::sync::atomic::AtomicBool>,
    task: tokio::task::JoinHandle<()>,
}

impl ProxySourceHandle {
    /// Signal the worker to stop and await its exit.
    ///
    /// The cancellation flag is persistent, so a stop issued before the worker
    /// is first polled (or while it is fetching) is still observed.
    pub async fn stop(self) {
        self.cancelled
            .store(true, std::sync::atomic::Ordering::SeqCst);
        self.stop.notify_waiters();
        let mut task = self.task;
        if tokio::time::timeout(Duration::from_secs(5), &mut task)
            .await
            .is_err()
        {
            task.abort();
            let _ = tokio::time::timeout(Duration::from_millis(500), &mut task).await;
        }
    }
}

impl ProxySourceWorker {
    /// Build a worker. Call [`ProxySourceWorker::spawn`] to start it.
    pub fn new(
        source_url: impl Into<String>,
        update_interval_secs: u64,
        rotator: Arc<ProxyRotator>,
        proxy_mode: RotationMode,
    ) -> Self {
        Self {
            source_url: source_url.into(),
            update_interval: Duration::from_secs(update_interval_secs.max(1)),
            rotator,
            proxy_mode,
            stop: Arc::new(Notify::new()),
            cancelled: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        }
    }

    /// Start the refresh loop.
    pub fn spawn(self) -> ProxySourceHandle {
        let stop = self.stop.clone();
        let cancelled = self.cancelled.clone();
        let cancelled_handle = cancelled.clone();
        let task = tokio::spawn(async move {
            info!(
                "ProxySourceWorker started. Fetching from {} every {}s.",
                self.source_url,
                self.update_interval.as_secs()
            );
            while !cancelled.load(std::sync::atomic::Ordering::SeqCst) {
                if let Err(err) = self.fetch_and_update().await {
                    error!("ProxySourceWorker failed to update proxies: {err}");
                }
                tokio::select! {
                    _ = self.stop.notified() => break,
                    _ = tokio::time::sleep(self.update_interval) => {}
                }
            }
            info!("ProxySourceWorker stopped.");
        });
        ProxySourceHandle {
            stop,
            cancelled: cancelled_handle,
            task,
        }
    }

    async fn fetch_and_update(&self) -> UcResult<()> {
        let response = reqwest::Client::builder()
            .user_agent("Mozilla/5.0")
            .timeout(Duration::from_secs(10))
            .build()
            .map_err(|e| crate::error::UcError::Network(e.to_string()))?
            .get(&self.source_url)
            .send()
            .await
            .map_err(|e| crate::error::UcError::Network(e.to_string()))?;
        let status = response.status();
        if !status.is_success() {
            return Err(crate::error::UcError::Service {
                service: "proxy-source".to_string(),
                status: status.as_u16(),
                message: self.source_url.clone(),
            });
        }
        let body = response
            .text()
            .await
            .map_err(|e| crate::error::UcError::Network(e.to_string()))?;
        let proxies: Vec<String> = body
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty() && !line.starts_with('#'))
            .map(str::to_string)
            .collect();
        if proxies.is_empty() {
            warn!(
                "ProxySourceWorker received an empty proxy list from {}",
                self.source_url
            );
            return Ok(());
        }
        let accepted = self.rotator.load(&proxies, self.proxy_mode);
        info!(
            "ProxySourceWorker loaded {} proxies from {}",
            accepted,
            self.source_url
        );
        Ok(())
    }
}

/// Convenience event payload describing a completed proxy refresh.
pub fn proxy_refresh_event(count: usize, source: &str) -> Map<String, Value> {
    let mut payload = Map::new();
    payload.insert("count".into(), Value::from(count));
    payload.insert("source".into(), Value::from(source));
    payload
}
