//! Canonical CAPTCHA solver statistics store.
//!
//! Port of `engine/registry/captcha_stats.py`. Python exposes a thread-safe
//! singleton whose counters live in memory and are mirrored to
//! `configs/captcha_stats.json` after every mutation, using a `.tmp` file plus
//! an atomic replace. This module keeps the same schema and mutation semantics:
//!
//! ```json
//! {
//!   "total_requests": 0,
//!   "successful_solves": 0,
//!   "failed_solves": 0,
//!   "service_stats": {
//!     "capsolver": {"requests": 0, "successes": 0, "failures": 0, "total_time": 0.0}
//!   }
//! }
//! ```
//!
//! The GUI dashboard is replaced by [`render_summary`].

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock};

use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::{ReportingError, ReportingResult};

/// Per-service counters.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ServiceStats {
    /// Attempts routed to this service.
    pub requests: u64,
    /// Attempts that produced a usable token.
    pub successes: u64,
    /// Attempts that errored or timed out.
    pub failures: u64,
    /// Accumulated solve wall time in seconds.
    pub total_time: f64,
}

impl ServiceStats {
    fn from_value(value: &Value) -> Self {
        let Some(object) = value.as_object() else {
            return ServiceStats::default();
        };
        ServiceStats {
            requests: unsigned(object.get("requests")),
            successes: unsigned(object.get("successes")),
            failures: unsigned(object.get("failures")),
            total_time: float(object.get("total_time")),
        }
    }
}

/// Aggregate statistics document.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CaptchaStats {
    /// Every recorded attempt, across services.
    pub total_requests: u64,
    /// Attempts that solved the challenge.
    pub successful_solves: u64,
    /// Attempts that did not.
    pub failed_solves: u64,
    /// Counters keyed by service name, in first-seen order.
    pub service_stats: IndexMap<String, ServiceStats>,
}

impl CaptchaStats {
    fn ensure_service(&mut self, service: &str) {
        if !self.service_stats.contains_key(service) {
            self.service_stats
                .insert(service.to_string(), ServiceStats::default());
        }
    }

    fn service_mut(&mut self, service: &str) -> &mut ServiceStats {
        self.ensure_service(service);
        self.service_stats
            .get_mut(service)
            .expect("service entry inserted above")
    }

    /// Parse a (possibly partial or stale) statistics document.
    ///
    /// Unknown keys are ignored, missing keys keep their defaults, and service
    /// entries accept missing counters — the same tolerance as the Python
    /// `dict.update` load path.
    pub fn from_value(value: &Value) -> Self {
        let mut stats = CaptchaStats::default();
        let Some(object) = value.as_object() else {
            return stats;
        };
        stats.total_requests = unsigned(object.get("total_requests"));
        stats.successful_solves = unsigned(object.get("successful_solves"));
        stats.failed_solves = unsigned(object.get("failed_solves"));
        if let Some(Value::Object(services)) = object.get("service_stats") {
            for (name, entry) in services {
                stats
                    .service_stats
                    .insert(name.clone(), ServiceStats::from_value(entry));
            }
        }
        stats
    }
}

/// Thread-safe owner of the statistics document and its backing file.
///
/// Use [`global_stats`] for the process-wide instance; [`CaptchaStatsManager::new`]
/// exists for isolated stores (tests, alternate report locations).
pub struct CaptchaStatsManager {
    filepath: PathBuf,
    stats: Mutex<CaptchaStats>,
}

static GLOBAL: OnceLock<CaptchaStatsManager> = OnceLock::new();

/// The process-wide statistics manager, loaded from the default location.
pub fn global_stats() -> &'static CaptchaStatsManager {
    GLOBAL.get_or_init(|| CaptchaStatsManager::new(default_path()))
}

/// Default on-disk location for the statistics document.
///
/// Honours `UC_CAPTCHA_STATS_PATH`, then the platform data directory
/// (`%APPDATA%\uc` on Windows, `$XDG_DATA_HOME/uc` elsewhere).
pub fn default_path() -> PathBuf {
    if let Some(path) = std::env::var_os("UC_CAPTCHA_STATS_PATH") {
        return PathBuf::from(path);
    }
    let base = if cfg!(windows) {
        std::env::var_os("APPDATA")
            .or_else(|| std::env::var_os("LOCALAPPDATA"))
            .map(PathBuf::from)
    } else {
        std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/share"))
            })
    };
    base.unwrap_or_else(|| PathBuf::from("."))
        .join("uc")
        .join("captcha_stats.json")
}

impl CaptchaStatsManager {
    /// Create a manager for `filepath`, loading any document already there.
    pub fn new(filepath: impl Into<PathBuf>) -> Self {
        let manager = CaptchaStatsManager {
            filepath: filepath.into(),
            stats: Mutex::new(CaptchaStats::default()),
        };
        manager.load();
        manager
    }

    /// Path of the backing JSON document.
    pub fn filepath(&self) -> &Path {
        &self.filepath
    }

    fn lock(&self) -> MutexGuard<'_, CaptchaStats> {
        self.stats
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }

    /// Load the persisted document, tolerating missing or corrupt files.
    pub fn load(&self) {
        let mut guard = self.lock();
        let raw = match std::fs::read_to_string(&self.filepath) {
            Ok(raw) => raw,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return,
            Err(error) => {
                tracing::error!("[CaptchaStats] Failed to load stats: {error}");
                return;
            }
        };
        match serde_json::from_str::<Value>(&raw) {
            Ok(value) if value.is_object() => {
                *guard = CaptchaStats::from_value(&value);
            }
            Ok(_) => {}
            Err(error) => tracing::error!("[CaptchaStats] Failed to load stats: {error}"),
        }
    }

    /// Record one routed request.
    pub fn record_request(&self, service: &str) {
        let mut guard = self.lock();
        guard.total_requests += 1;
        guard.service_mut(service).requests += 1;
        self.save_locked(&guard);
    }

    /// Record a successful solve, adding its wall time to the service totals.
    pub fn record_success(&self, service: &str, duration: f64) {
        let mut guard = self.lock();
        guard.successful_solves += 1;
        let entry = guard.service_mut(service);
        entry.successes += 1;
        entry.total_time += duration;
        self.save_locked(&guard);
    }

    /// Record a failed solve, adding its wall time to the service totals.
    pub fn record_failure(&self, service: &str, duration: f64) {
        let mut guard = self.lock();
        guard.failed_solves += 1;
        let entry = guard.service_mut(service);
        entry.failures += 1;
        entry.total_time += duration;
        self.save_locked(&guard);
    }

    /// Record a request plus its outcome in one call.
    pub fn record_attempt(&self, service: &str, success: bool, duration: f64) {
        self.record_request(service);
        if success {
            self.record_success(service, duration);
        } else {
            self.record_failure(service, duration);
        }
    }

    /// Deep copy of the current document.
    pub fn get_stats(&self) -> CaptchaStats {
        self.lock().clone()
    }

    /// Reset every counter and overwrite the persisted file.
    pub fn reset(&self) {
        let mut guard = self.lock();
        *guard = CaptchaStats::default();
        self.save_locked(&guard);
        tracing::info!("[CaptchaStats] Stats reset.");
    }

    /// Atomically persist the document (`<file>.tmp` + replace).
    pub fn save(&self) -> ReportingResult<()> {
        let guard = self.lock();
        self.try_save(&guard)
    }

    fn save_locked(&self, stats: &CaptchaStats) {
        if let Err(error) = self.try_save(stats) {
            tracing::error!("[CaptchaStats] Failed to save stats: {error}");
        }
    }

    fn try_save(&self, stats: &CaptchaStats) -> ReportingResult<()> {
        if let Some(parent) = self.filepath.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)
                    .map_err(|source| ReportingError::io(parent.display(), source))?;
            }
        }
        let tmp_path = tmp_sibling(&self.filepath);
        let document = serde_json::to_string(stats)?;
        let rendered = indent_four(&document);

        let write_result = (|| -> std::io::Result<()> {
            let mut file = std::fs::File::create(&tmp_path)?;
            file.write_all(rendered.as_bytes())?;
            file.sync_all()?;
            Ok(())
        })();
        if let Err(source) = write_result {
            let _ = std::fs::remove_file(&tmp_path);
            return Err(ReportingError::io(tmp_path.display(), source));
        }
        if let Err(source) = std::fs::rename(&tmp_path, &self.filepath) {
            let _ = std::fs::remove_file(&tmp_path);
            return Err(ReportingError::io(self.filepath.display(), source));
        }
        Ok(())
    }
}

fn tmp_sibling(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(".tmp");
    PathBuf::from(name)
}

/// Render the JSON document with Python's `indent=4` layout.
fn indent_four(document: &str) -> String {
    let pretty = serde_json::to_string_pretty(
        &serde_json::from_str::<Value>(document).expect("document was just serialized"),
    )
    .expect("document was just serialized");
    let mut rendered = String::with_capacity(pretty.len() * 2);
    for line in pretty.split('\n') {
        let indent = line.len() - line.trim_start_matches(' ').len();
        for _ in 0..indent {
            rendered.push(' ');
        }
        rendered.push_str(line);
        rendered.push('\n');
    }
    rendered.pop();
    rendered
}

fn unsigned(value: Option<&Value>) -> u64 {
    match value {
        Some(Value::Number(number)) => number
            .as_u64()
            .or_else(|| number.as_f64().map(|float| float.max(0.0) as u64))
            .unwrap_or(0),
        _ => 0,
    }
}

fn float(value: Option<&Value>) -> f64 {
    match value {
        Some(Value::Number(number)) => number.as_f64().unwrap_or(0.0),
        _ => 0.0,
    }
}

/// Human-readable dashboard replacement for `gui_captcha_stats.py`.
pub fn render_summary(stats: &CaptchaStats) -> String {
    let attempts = stats.successful_solves + stats.failed_solves;
    let success_rate = if attempts == 0 {
        0.0
    } else {
        stats.successful_solves as f64 * 100.0 / attempts as f64
    };

    let mut rendered = String::new();
    rendered.push_str("Overall Statistics\n");
    rendered.push_str(&format!("  total requests    : {}\n", stats.total_requests));
    rendered.push_str(&format!(
        "  successful solves : {}\n",
        stats.successful_solves
    ));
    rendered.push_str(&format!("  failed solves     : {}\n", stats.failed_solves));
    rendered.push_str(&format!("  success rate      : {success_rate:.1}%\n"));

    rendered.push_str("\nService Breakdown\n");
    if stats.service_stats.is_empty() {
        rendered.push_str("  (no services recorded)\n");
        return rendered;
    }

    let name_width = stats
        .service_stats
        .keys()
        .map(String::len)
        .max()
        .unwrap_or(0)
        .max("service".len());
    rendered.push_str(&format!(
        "  {:<name_width$}  {:>9}  {:>9}  {:>8}  {:>10}\n",
        "service", "requests", "successes", "failures", "total time",
    ));
    for (service, entry) in &stats.service_stats {
        rendered.push_str(&format!(
            "  {:<name_width$}  {:>9}  {:>9}  {:>8}  {:>9.2}s\n",
            service, entry.requests, entry.successes, entry.failures, entry.total_time,
        ));
    }
    rendered
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_and_persists_counters() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("configs/captcha_stats.json");
        let manager = CaptchaStatsManager::new(&path);

        manager.record_request("capsolver");
        manager.record_success("capsolver", 2.5);
        manager.record_attempt("twocaptcha", false, 1.25);
        manager.record_attempt("capsolver", true, 0.5);

        let stats = manager.get_stats();
        assert_eq!(stats.total_requests, 3);
        assert_eq!(stats.successful_solves, 2);
        assert_eq!(stats.failed_solves, 1);
        let capsolver = &stats.service_stats["capsolver"];
        assert_eq!(capsolver.requests, 2);
        assert_eq!(capsolver.successes, 2);
        assert_eq!(capsolver.total_time, 3.0);
        let twocaptcha = &stats.service_stats["twocaptcha"];
        assert_eq!(twocaptcha.requests, 1);
        assert_eq!(twocaptcha.failures, 1);

        assert!(path.exists());
        assert!(!tmp_sibling(&path).exists());

        let reloaded = CaptchaStatsManager::new(&path).get_stats();
        assert_eq!(reloaded, stats);

        let raw = std::fs::read_to_string(&path).expect("document");
        assert!(
            raw.contains("\n    \"total_requests\": 3,"),
            "indent=4 layout: {raw}"
        );
        assert!(raw.contains("\n    \"service_stats\": {"));
    }

    #[test]
    fn get_stats_returns_deep_copy() {
        let dir = tempfile::tempdir().expect("tempdir");
        let manager = CaptchaStatsManager::new(dir.path().join("stats.json"));
        manager.record_request("anticaptcha");

        let mut snapshot = manager.get_stats();
        snapshot.total_requests = 99;
        snapshot
            .service_stats
            .get_mut("anticaptcha")
            .expect("service")
            .requests = 99;

        let fresh = manager.get_stats();
        assert_eq!(fresh.total_requests, 1);
        assert_eq!(fresh.service_stats["anticaptcha"].requests, 1);
    }

    #[test]
    fn loads_partial_documents_with_defaults() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("captcha_stats.json");
        std::fs::write(
            &path,
            r#"{"total_requests": 5, "service_stats": {"two": {"requests": 2}}}"#,
        )
        .expect("seed");

        let stats = CaptchaStatsManager::new(&path).get_stats();
        assert_eq!(stats.total_requests, 5);
        assert_eq!(stats.successful_solves, 0);
        assert_eq!(stats.failed_solves, 0);
        assert_eq!(stats.service_stats["two"].requests, 2);
        assert_eq!(stats.service_stats["two"].total_time, 0.0);
    }

    #[test]
    fn ignores_corrupt_documents() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("captcha_stats.json");
        std::fs::write(&path, "{ not json").expect("seed");
        let stats = CaptchaStatsManager::new(&path).get_stats();
        assert_eq!(stats, CaptchaStats::default());
    }

    #[test]
    fn reset_clears_memory_and_disk() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("captcha_stats.json");
        let manager = CaptchaStatsManager::new(&path);
        manager.record_attempt("capsolver", true, 1.0);
        manager.reset();

        assert_eq!(manager.get_stats(), CaptchaStats::default());
        assert_eq!(
            CaptchaStatsManager::new(&path).get_stats(),
            CaptchaStats::default()
        );
    }

    #[test]
    fn renders_dashboard_text() {
        let dir = tempfile::tempdir().expect("tempdir");
        let manager = CaptchaStatsManager::new(dir.path().join("stats.json"));
        manager.record_attempt("capsolver", true, 2.0);
        manager.record_attempt("capsolver", false, 1.0);

        let rendered = render_summary(&manager.get_stats());
        assert!(rendered.contains("total requests    : 2"));
        assert!(rendered.contains("success rate      : 50.0%"));
        assert!(rendered.contains("capsolver"));
        assert!(rendered.contains("3.00s"));
    }

    #[test]
    fn empty_summary_states_no_services() {
        let rendered = render_summary(&CaptchaStats::default());
        assert!(rendered.contains("(no services recorded)"));
        assert!(rendered.contains("success rate      : 0.0%"));
    }
}
