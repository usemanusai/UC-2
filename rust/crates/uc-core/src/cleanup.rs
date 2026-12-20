//! Automated session integrity & cleanup daemon.
//!
//! Port of `engine/core/cleanup_daemon.py`. Two responsibilities:
//!
//! 1. Remove `temp_sessions/session_*` directories older than the configured
//!    maximum age, terminating any Chrome instance still attached to them.
//! 2. Kill zombie or orphaned Chrome processes that belong to UC's own
//!    temporary profiles (identified by `temp_sessions` appearing in the
//!    command line) and whose parent is PID 1 or whose state is zombie.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use sysinfo::{get_current_pid, Pid, ProcessesToUpdate, System};
use tokio::sync::Notify;
use tracing::{error, info, warn};

/// Session directory prefix produced by the isolation manager.
pub const SESSION_PREFIX: &str = "session_";

/// Cleanup configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CleanupConfig {
    /// Seconds between sweeps.
    pub check_interval: Duration,
    /// Sessions older than this are removed.
    pub max_session_age: Duration,
    /// Absolute path of the sessions root.
    pub temp_sessions_dir: PathBuf,
}

impl CleanupConfig {
    /// Build from the GUI defaults (300 s / 3600 s / `temp_sessions`).
    pub fn new(
        temp_sessions_dir: impl Into<PathBuf>,
        check_interval_secs: u64,
        max_session_age_secs: u64,
    ) -> Self {
        Self {
            check_interval: Duration::from_secs(check_interval_secs.max(1)),
            max_session_age: Duration::from_secs(max_session_age_secs.max(1)),
            temp_sessions_dir: temp_sessions_dir.into(),
        }
    }

    /// Resolve relative session roots against `base`.
    pub fn resolved(&self, base: &Path) -> Self {
        let mut clone = self.clone();
        if clone.temp_sessions_dir.is_relative() {
            clone.temp_sessions_dir = base.join(&clone.temp_sessions_dir);
        }
        clone
    }
}

/// Handle for a running daemon.
pub struct CleanupHandle {
    stop: std::sync::Arc<Notify>,
    cancelled: std::sync::Arc<std::sync::atomic::AtomicBool>,
    task: tokio::task::JoinHandle<()>,
}

impl CleanupHandle {
    /// Signal shutdown and await the worker.
    ///
    /// Cancellation is remembered in a flag, so a stop issued before the task is
    /// polled is not lost; a worker that ignores the signal is aborted.
    pub async fn stop(self) {
        self.cancelled
            .store(true, std::sync::atomic::Ordering::SeqCst);
        self.stop.notify_waiters();
        let mut task = self.task;
        if tokio::time::timeout(Duration::from_secs(5), &mut task)
            .await
            .is_err()
        {
            // `sweep` is synchronous, so abort cannot preempt it. Keep the
            // shutdown bounded: abort, reap briefly, then detach.
            task.abort();
            let _ = tokio::time::timeout(Duration::from_millis(500), &mut task).await;
        }
    }
}

/// Result of one sweep, useful for telemetry and tests.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct CleanupReport {
    /// Session directories removed.
    pub sessions_removed: usize,
    /// Chrome processes terminated.
    pub processes_killed: usize,
    /// Entries that could not be inspected or removed.
    pub errors: Vec<String>,
}

/// The cleanup daemon.
#[derive(Debug, Clone)]
pub struct CleanupDaemon {
    config: CleanupConfig,
}

impl CleanupDaemon {
    /// Create a daemon for the given configuration.
    pub fn new(config: CleanupConfig) -> Self {
        Self { config }
    }

    /// Current configuration.
    pub fn config(&self) -> &CleanupConfig {
        &self.config
    }

    /// Run the sweep loop until stopped.
    pub fn spawn(self) -> CleanupHandle {
        let stop = std::sync::Arc::new(Notify::new());
        let stop_signal = stop.clone();
        let cancelled = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let cancelled_signal = cancelled.clone();
        let interval = self.config.check_interval;
        let task = tokio::spawn(async move {
            info!(
                "CleanupDaemon started. Checking every {}s.",
                interval.as_secs()
            );
            while !cancelled_signal.load(std::sync::atomic::Ordering::SeqCst) {
                let report = self.sweep();
                if report.sessions_removed > 0 || report.processes_killed > 0 {
                    info!(
                        "[CleanupDaemon] removed {} stale sessions, killed {} zombie Chrome processes",
                        report.sessions_removed,
                        report.processes_killed
                    );
                }
                tokio::select! {
                    _ = stop_signal.notified() => break,
                    _ = tokio::time::sleep(interval) => {}
                }
            }
            info!("CleanupDaemon stopped.");
        });
        CleanupHandle {
            stop,
            cancelled,
            task,
        }
    }

    /// Execute one full sweep synchronously (exposed for tests and the CLI).
    pub fn sweep(&self) -> CleanupReport {
        let mut report = CleanupReport::default();
        self.cleanup_stale_sessions(&mut report);
        self.cleanup_zombie_chromes(&mut report);
        report
    }

    fn cleanup_stale_sessions(&self, report: &mut CleanupReport) {
        let root = &self.config.temp_sessions_dir;
        let entries = match std::fs::read_dir(root) {
            Ok(entries) => entries,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return,
            Err(err) => {
                report
                    .errors
                    .push(format!("cannot read {}: {err}", root.display()));
                return;
            }
        };

        let now = SystemTime::now();
        for entry in entries {
            let entry = match entry {
                Ok(entry) => entry,
                Err(err) => {
                    report.errors.push(format!("dir entry error: {err}"));
                    continue;
                }
            };
            let name = entry.file_name();
            let name_text = name.to_string_lossy();
            if !name_text.starts_with(SESSION_PREFIX) {
                continue;
            }
            let path = entry.path();
            let metadata = match std::fs::metadata(&path) {
                Ok(metadata) => metadata,
                Err(err) => {
                    report
                        .errors
                        .push(format!("cannot stat {}: {err}", path.display()));
                    continue;
                }
            };
            if !metadata.is_dir() {
                continue;
            }
            let age = now
                .duration_since(metadata.modified().unwrap_or(now))
                .unwrap_or_default();
            if age <= self.config.max_session_age {
                continue;
            }

            let killed = kill_chrome_processes_for_profile(&path);
            report.processes_killed += killed;

            if remove_dir_all_robust(&path) {
                report.sessions_removed += 1;
                info!("[CleanupDaemon] removed stale session: {}", path.display());
            } else {
                report
                    .errors
                    .push(format!("failed to remove {}", path.display()));
            }
        }
    }

    fn cleanup_zombie_chromes(&self, report: &mut CleanupReport) {
        let mut system = System::new();
        system.refresh_processes(ProcessesToUpdate::All, true);
        let current = get_current_pid().ok();
        for (pid_ref, process) in system.processes() {
            let pid = *pid_ref;
            let name = process.name().to_string_lossy().to_lowercase();
            if !(name.contains("chrome") || name.contains("chromium")) {
                continue;
            }
            let command_line = process
                .cmd()
                .iter()
                .map(|arg| arg.to_string_lossy().into_owned())
                .collect::<Vec<_>>();
            let belongs_to_uc = command_line.iter().any(|arg| arg.contains("temp_sessions"));
            if !belongs_to_uc {
                continue;
            }
            if Some(pid) == current || pid == Pid::from_u32(1) {
                continue;
            }
            let orphaned = process.parent().is_none();
            let zombie = process
                .status()
                .to_string()
                .to_lowercase()
                .contains("zombie");
            if zombie || orphaned {
                if process.kill() {
                    report.processes_killed += 1;
                    info!("[CleanupDaemon] killed zombie/orphaned Chrome (PID {pid})");
                } else {
                    warn!("[CleanupDaemon] could not kill PID {pid}");
                }
            }
        }
    }
}

/// Terminate every Chrome process whose command line references `profile_dir`.
///
/// This is the Rust counterpart of `_kill_chrome_processes_for_profile` from
/// `engine/kernel/browser_factory.py`; the browser factory reuses it.
pub fn kill_chrome_processes_for_profile(profile_dir: &Path) -> usize {
    let needle = profile_dir
        .to_string_lossy()
        .replace('/', std::path::MAIN_SEPARATOR_STR)
        .to_lowercase();
    let short = short_path_name(profile_dir).map(|p| p.to_lowercase());
    let mut system = System::new();
    system.refresh_processes(ProcessesToUpdate::All, true);
    let mut killed = 0usize;
    for process in system.processes().values() {
        let name = process.name().to_string_lossy().to_lowercase();
        if !(name.contains("chrome") || name.contains("chromium")) {
            continue;
        }
        let command_line = process
            .cmd()
            .iter()
            .map(|arg| arg.to_string_lossy().to_lowercase())
            .collect::<Vec<_>>();
        let matches = command_line.iter().any(|arg| arg.contains(&needle))
            || short
                .as_ref()
                .is_some_and(|short| command_line.iter().any(|arg| arg.contains(short)));
        if matches && process.kill() {
            killed += 1;
        }
    }
    killed
}

/// Windows 8.3 short-path expansion (`GetShortPathNameW`).
///
/// Chrome on Windows canonicalises `--user-data-dir` through short paths in
/// some builds, so process command lines may not contain the long form.
pub fn short_path_name(path: &Path) -> Option<String> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Storage::FileSystem::GetShortPathNameW;

        let wide: Vec<u16> = path
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let mut buffer = vec![0u16; 512];
        // SAFETY: `wide` is NUL-terminated and `buffer` is writable for its
        // full length. The call writes at most `buffer.len()` wide chars.
        let written =
            unsafe { GetShortPathNameW(wide.as_ptr(), buffer.as_mut_ptr(), buffer.len() as u32) };
        if written == 0 || written >= buffer.len() as u32 {
            return None;
        }
        let text = String::from_utf16_lossy(&buffer[..written as usize]);
        Some(text)
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        None
    }
}

/// Remove a directory tree, retrying once after a short delay.
///
/// Chrome occasionally keeps a file handle open for a few dozen milliseconds
/// after termination; the Python daemon used `shutil.rmtree(ignore_errors=True)`
/// and silently left trees behind. Two attempts with a sleep is both stricter
/// and still tolerant of that race.
fn remove_dir_all_robust(path: &Path) -> bool {
    match std::fs::remove_dir_all(path) {
        Ok(()) => true,
        Err(first) => {
            std::thread::sleep(Duration::from_millis(150));
            match std::fs::remove_dir_all(path) {
                Ok(()) => true,
                Err(second) => {
                    error!(
                        "[CleanupDaemon] removing {} failed: {} then {}",
                        path.display(),
                        first,
                        second
                    );
                    false
                }
            }
        }
    }
}
