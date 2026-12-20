//! Long-running supervision: cleanup, proxy refresh, and tab monitoring.
//!
//! `validator_pro_v2.py` runs these three background services for the whole
//! process lifetime — the cleanup daemon, the proxy source worker, and the tab
//! monitor — and the GUI owned their threads. Without a GUI, `uc run` assembles
//! them here so a single command supervises them and reports what they did.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use uc_core::cleanup::{CleanupConfig, CleanupDaemon};
use uc_core::proxy::{ProxyRotator, ProxySourceWorker, RotationMode};

use crate::tab_monitor::TabMonitor;

/// How often the cleanup daemon sweeps, in seconds, when nothing overrides it.
pub const DEFAULT_CLEANUP_INTERVAL_SECS: u64 = 300;

/// Age after which a session directory is swept, in seconds.
pub const DEFAULT_MAX_SESSION_AGE_SECS: u64 = 3_600;

/// How often a proxy source is re-fetched, in seconds.
pub const DEFAULT_PROXY_INTERVAL_SECS: u64 = 300;

/// How often the tab monitor polls, in milliseconds.
pub const DEFAULT_MONITOR_INTERVAL_MS: u64 = 500;

/// Cleanup service settings.
#[derive(Debug, Clone)]
pub struct CleanupService {
    /// Sessions root that is swept.
    pub sessions_dir: PathBuf,
    /// Seconds between sweeps.
    pub interval_secs: u64,
    /// Age that makes a session stale.
    pub max_session_age_secs: u64,
}

impl CleanupService {
    /// Settings for `sessions_dir` with the reference's defaults.
    pub fn new(sessions_dir: impl Into<PathBuf>) -> Self {
        CleanupService {
            sessions_dir: sessions_dir.into(),
            interval_secs: DEFAULT_CLEANUP_INTERVAL_SECS,
            max_session_age_secs: DEFAULT_MAX_SESSION_AGE_SECS,
        }
    }

    /// The library configuration this maps to.
    pub fn config(&self) -> CleanupConfig {
        CleanupConfig::new(
            self.sessions_dir.clone(),
            self.interval_secs,
            self.max_session_age_secs,
        )
    }
}

/// Proxy refresh service settings.
#[derive(Debug, Clone)]
pub struct ProxyService {
    /// Source the proxy list is fetched from.
    pub url: String,
    /// Seconds between fetches.
    pub interval_secs: u64,
    /// Rotation strategy handed to the rotator.
    pub mode: RotationMode,
}

impl ProxyService {
    /// Settings for `url` with the reference's interval.
    pub fn new(url: impl Into<String>) -> Self {
        ProxyService {
            url: url.into(),
            interval_secs: DEFAULT_PROXY_INTERVAL_SECS,
            mode: RotationMode::Rotating,
        }
    }
}

/// Tab monitor service settings.
#[derive(Debug, Clone)]
pub struct MonitorService {
    /// Log file the monitor appends to.
    pub log_path: PathBuf,
    /// Poll cadence.
    pub interval: Duration,
    /// Ports probed before the scan.
    pub candidates: Vec<u16>,
}

impl MonitorService {
    /// Settings writing to `log_path`.
    pub fn new(log_path: impl Into<PathBuf>) -> Self {
        MonitorService {
            log_path: log_path.into(),
            interval: Duration::from_millis(DEFAULT_MONITOR_INTERVAL_MS),
            candidates: crate::tab_monitor::CANDIDATE_PORTS.to_vec(),
        }
    }
}

/// Which services a run starts.
#[derive(Debug, Clone, Default)]
pub struct DaemonConfig {
    /// Cleanup daemon, when enabled.
    pub cleanup: Option<CleanupService>,
    /// Proxy source worker, when a source is configured.
    pub proxy: Option<ProxyService>,
    /// Tab monitor, when enabled.
    pub monitor: Option<MonitorService>,
}

impl DaemonConfig {
    /// An empty configuration: a run that supervises nothing.
    pub fn new() -> Self {
        DaemonConfig::default()
    }

    /// Enable cleanup.
    pub fn with_cleanup(mut self, cleanup: CleanupService) -> Self {
        self.cleanup = Some(cleanup);
        self
    }

    /// Enable the proxy worker.
    pub fn with_proxy(mut self, proxy: ProxyService) -> Self {
        self.proxy = Some(proxy);
        self
    }

    /// Enable the tab monitor.
    pub fn with_monitor(mut self, monitor: MonitorService) -> Self {
        self.monitor = Some(monitor);
        self
    }
}

/// What the supervised services did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DaemonReport {
    /// Cleanup sweeps performed.
    pub cleanup_sweeps: usize,
    /// Session directories removed.
    pub sessions_removed: usize,
    /// Chrome processes terminated while reclaiming a profile.
    pub processes_killed: usize,
    /// Proxies the source worker left loaded.
    pub proxies_loaded: usize,
    /// Tab monitor polls that reported tabs.
    pub monitor_polls: usize,
    /// Sweep failures reported by the cleanup daemon.
    pub errors: Vec<String>,
}

impl DaemonReport {
    /// The report as JSON.
    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "cleanup_sweeps": self.cleanup_sweeps,
            "sessions_removed": self.sessions_removed,
            "processes_killed": self.processes_killed,
            "proxies_loaded": self.proxies_loaded,
            "monitor_polls": self.monitor_polls,
            "errors": self.errors,
        })
    }
}

/// The assembled supervisor.
pub struct Daemon {
    config: DaemonConfig,
}

impl Daemon {
    /// Build a supervisor for `config`.
    pub fn new(config: DaemonConfig) -> Self {
        Daemon { config }
    }

    /// The configuration being supervised.
    pub fn config(&self) -> &DaemonConfig {
        &self.config
    }

    /// Run until `duration` elapses, or until Ctrl-C when it is `None`.
    ///
    /// Every service emits a line through `report`, which is how `uc run` keeps
    /// the operator informed without a dashboard.
    pub async fn run(
        self,
        duration: Option<Duration>,
        mut report: impl FnMut(&str),
    ) -> DaemonReport {
        let stop = Arc::new(AtomicBool::new(false));
        self.run_until(duration, stop, &mut report).await
    }

    /// Run until `duration` elapses or `stop` is set.
    pub async fn run_until(
        self,
        duration: Option<Duration>,
        stop: Arc<AtomicBool>,
        report: &mut dyn FnMut(&str),
    ) -> DaemonReport {
        let mut outcome = DaemonReport::default();

        let proxy_handle = self.config.proxy.as_ref().map(|service| {
            let rotator = Arc::new(ProxyRotator::new());
            let worker = ProxySourceWorker::new(
                service.url.clone(),
                service.interval_secs,
                rotator.clone(),
                service.mode,
            );
            report(&format!(
                "[Run] Proxy source {url} every {interval}s",
                url = service.url,
                interval = service.interval_secs
            ));
            (worker.spawn(), rotator)
        });

        let monitor_stop = Arc::new(AtomicBool::new(false));
        let monitor_thread = self.config.monitor.as_ref().map(|service| {
            let mut monitor = TabMonitor::new(&service.log_path)
                .with_interval(service.interval)
                .with_candidates(service.candidates.clone());
            let flag = monitor_stop.clone();
            report(&format!(
                "[Run] Tab monitor writing to {}",
                service.log_path.display()
            ));
            let handle = std::thread::spawn(move || monitor.run_until(None, &flag, |_| {}));
            (handle, monitor_stop.clone())
        });

        let cleanup = self.config.cleanup.as_ref().map(|service| {
            report(&format!(
                "[Run] Cleanup daemon sweeping {} every {interval}s (max age {age}s)",
                service.sessions_dir.display(),
                interval = service.interval_secs,
                age = service.max_session_age_secs
            ));
            CleanupDaemon::new(service.config())
        });

        let deadline = duration.map(|duration| tokio::time::Instant::now() + duration);
        let sweep_interval = self
            .config
            .cleanup
            .as_ref()
            .map(|service| Duration::from_secs(service.interval_secs.max(1)));
        let mut next_sweep = sweep_interval.map(|_| tokio::time::Instant::now());

        // A short step keeps the stop flag responsive without a signal handler.
        loop {
            if stop.load(Ordering::SeqCst) {
                break;
            }
            let now = tokio::time::Instant::now();
            if deadline.map(|deadline| now >= deadline).unwrap_or(false) {
                break;
            }
            if let (Some(scheduled), Some(interval), Some(daemon)) =
                (next_sweep, sweep_interval, cleanup.as_ref())
            {
                if now >= scheduled {
                    let sweep = daemon.sweep();
                    outcome.cleanup_sweeps += 1;
                    outcome.sessions_removed += sweep.sessions_removed;
                    outcome.processes_killed += sweep.processes_killed;
                    outcome.errors.extend(sweep.errors.iter().cloned());
                    report(&format!(
                        "[Run] Cleanup sweep: {} session(s) removed, {} process(es) terminated",
                        sweep.sessions_removed, sweep.processes_killed
                    ));
                    next_sweep = Some(now + interval);
                }
            }
            tokio::time::sleep(RUN_STEP).await;
        }

        if let Some((handle, flag)) = monitor_thread {
            flag.store(true, Ordering::SeqCst);
            outcome.monitor_polls = handle.join().unwrap_or(0);
        }

        if let Some((handle, rotator)) = proxy_handle {
            outcome.proxies_loaded = rotator.count();
            handle.stop().await;
        }

        report(&format!(
            "[Run] Stopped: {} cleanup sweep(s), {} session(s) removed, {} proxy(ies) loaded",
            outcome.cleanup_sweeps, outcome.sessions_removed, outcome.proxies_loaded
        ));
        outcome
    }
}

/// How long the supervisor sleeps between stop/deadline checks.
const RUN_STEP: Duration = Duration::from_millis(100);

#[cfg(test)]
mod tests {
    use super::*;

    fn stale_session(root: &std::path::Path, name: &str) -> PathBuf {
        let path = root.join(name);
        std::fs::create_dir_all(&path).expect("session dir");
        path
    }

    #[tokio::test]
    async fn cleanup_sweeps_run_and_are_reported() {
        let dir = tempfile::tempdir().expect("tempdir");
        let sessions = dir.path().join("temp_sessions");
        std::fs::create_dir_all(&sessions).expect("sessions root");
        let _stale = stale_session(&sessions, "session_00000000deadbeef");
        let _kept = stale_session(&sessions, "not_a_session");
        // `CleanupConfig` floors the stale age at one second, so let the session
        // age past that floor before the first sweep runs.
        std::thread::sleep(Duration::from_millis(1_100));

        let config = DaemonConfig::new().with_cleanup(CleanupService {
            sessions_dir: sessions.clone(),
            interval_secs: 1,
            max_session_age_secs: 1,
        });
        let mut lines = Vec::new();
        let report = Daemon::new(config)
            .run(Some(Duration::from_millis(600)), |line| {
                lines.push(line.to_string())
            })
            .await;
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(report.cleanup_sweeps, 1, "report was {report:?}");
        assert_eq!(report.sessions_removed, 1, "report was {report:?}");
        assert!(!sessions.join("session_00000000deadbeef").exists());
        assert!(sessions.join("not_a_session").exists());
        assert!(
            lines.iter().any(|line| line.contains("Cleanup sweep")),
            "lines were {lines:?}"
        );
        assert!(lines.iter().any(|line| line.contains("[Run] Stopped")));
    }

    #[tokio::test]
    async fn an_empty_configuration_supervises_nothing() {
        let report = Daemon::new(DaemonConfig::new())
            .run(Some(Duration::from_millis(200)), |_| {})
            .await;
        assert_eq!(
            report,
            DaemonReport {
                cleanup_sweeps: 0,
                sessions_removed: 0,
                processes_killed: 0,
                proxies_loaded: 0,
                monitor_polls: 0,
                errors: Vec::new(),
            }
        );
        assert_eq!(report.to_json()["cleanup_sweeps"], 0);
    }

    #[tokio::test]
    async fn a_stop_flag_ends_the_run_immediately() {
        let stop = Arc::new(AtomicBool::new(true));
        let started = std::time::Instant::now();
        let report = Daemon::new(DaemonConfig::new())
            .run_until(None, stop, &mut |_| {})
            .await;
        assert_eq!(report.cleanup_sweeps, 0);
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn cleanup_service_maps_onto_the_library_config() {
        let service = CleanupService::new("C:/sessions");
        assert_eq!(service.interval_secs, DEFAULT_CLEANUP_INTERVAL_SECS);
        assert_eq!(service.max_session_age_secs, DEFAULT_MAX_SESSION_AGE_SECS);
        assert_eq!(
            service.config().temp_sessions_dir,
            PathBuf::from("C:/sessions")
        );

        let proxy = ProxyService::new("https://example.test/proxies.txt");
        assert_eq!(proxy.interval_secs, DEFAULT_PROXY_INTERVAL_SECS);
        assert_eq!(proxy.mode, RotationMode::Rotating);

        let monitor = MonitorService::new("monitor.log");
        assert_eq!(
            monitor.interval,
            Duration::from_millis(DEFAULT_MONITOR_INTERVAL_MS)
        );
        assert_eq!(
            monitor.candidates.len(),
            crate::tab_monitor::CANDIDATE_PORTS.len()
        );
    }
}
