//! Autonomous, one-at-a-time rotation across the Chrome Web Store solver
//! extensions.
//!
//! The validator must never run two solver extensions against the same page:
//! their content scripts would fight over the same CAPTCHA widget, double-submit
//! verification codes, and make failures impossible to attribute. This module
//! owns the decision of *which single solver* a session should load next, and
//! the telemetry that drives that decision.
//!
//! The engine is deliberately deterministic: no randomness, no wall-clock
//! reads inside the decision path (callers pass `now_ms`), stable ordering by
//! host specificity, priority, then slug. Given the same state and clock a plan
//! is byte-for-byte reproducible, which makes runs auditable.
//!
//! State lives in one JSON file (`engine/registry/solver_rotation.json`) and is
//! written atomically with a `.bak` rotation, so an interrupted write can never
//! leave the validator without a readable policy.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use uc_env::solvers::{
    host_matches, solver_by_slug, solvers, CaptchaKind, SolverExtension, SolverSecrets,
};

/// File name of the persisted rotation state under `engine/registry`.
pub const ROTATION_STATE_FILE: &str = "solver_rotation.json";

/// Current on-disk schema version.
pub const ROTATION_STATE_VERSION: u32 = 1;

/// Failures before a solver's cooldown starts doubling. One failure already
/// hands the page to the next solver, so this is the doubling threshold.
pub const DEFAULT_MAX_CONSECUTIVE_FAILURES: u32 = 1;

/// First cooldown after a failure (two minutes).
pub const DEFAULT_COOLDOWN_MS: u64 = 120_000;

/// Cooldown ceiling (one hour).
pub const DEFAULT_MAX_COOLDOWN_MS: u64 = 3_600_000;

/// Event history retained for diagnostics.
pub const DEFAULT_MAX_HISTORY: usize = 256;

/// Rotation policy; persisted with the state so a run's behaviour is stable.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RotationPolicy {
    /// Consecutive failures after which the cooldown doubles.
    pub max_consecutive_failures: u32,
    /// Base cooldown applied after a failure, in milliseconds.
    pub cooldown_ms: u64,
    /// Upper bound on a cooldown, in milliseconds.
    pub max_cooldown_ms: u64,
    /// Maximum events retained in the history.
    pub max_history: usize,
    /// When every eligible solver is cooling down, retry the one whose cooldown
    /// expires first instead of returning no plan.
    pub retry_when_all_cooling: bool,
    /// Allow detection-only extensions to be selected. Off by default: they
    /// classify a challenge but never fill it.
    pub include_detection_only: bool,
    /// Put host-scoped solvers ahead of general-purpose ones.
    pub host_specific_first: bool,
}

impl Default for RotationPolicy {
    fn default() -> Self {
        RotationPolicy {
            max_consecutive_failures: DEFAULT_MAX_CONSECUTIVE_FAILURES,
            cooldown_ms: DEFAULT_COOLDOWN_MS,
            max_cooldown_ms: DEFAULT_MAX_COOLDOWN_MS,
            max_history: DEFAULT_MAX_HISTORY,
            retry_when_all_cooling: true,
            include_detection_only: false,
            host_specific_first: true,
        }
    }
}

impl RotationPolicy {
    /// Validate and clamp policy values that could stall a run.
    pub fn normalized(mut self) -> Self {
        if self.max_consecutive_failures == 0 {
            self.max_consecutive_failures = 1;
        }
        if self.cooldown_ms == 0 {
            self.cooldown_ms = DEFAULT_COOLDOWN_MS;
        }
        if self.max_cooldown_ms < self.cooldown_ms {
            self.max_cooldown_ms = self.cooldown_ms.saturating_mul(2);
        }
        if self.max_history == 0 {
            self.max_history = DEFAULT_MAX_HISTORY;
        }
        self.max_history = self.max_history.min(4_096);
        self
    }
}

/// Per-solver attempt statistics.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SolverAttemptStats {
    /// Times the solver was selected and attempted.
    pub attempts: u64,
    /// Attempts that solved or advanced the login form.
    pub successes: u64,
    /// Attempts that failed.
    pub failures: u64,
    /// Consecutive failures; reset by a success.
    pub consecutive_failures: u32,
    /// Wall clock of the last attempt.
    pub last_attempt_at_ms: Option<u64>,
    /// Wall clock before which the solver is skipped.
    pub cooldown_until_ms: u64,
    /// Sum of reported attempt latencies.
    pub total_latency_ms: u64,
    /// Last failure reason for diagnostics.
    pub last_failure: Option<String>,
}

impl SolverAttemptStats {
    /// Count one attempt, keeping the counter at least `finished + 1` so a
    /// success or failure recorded without a preceding selection still counts.
    fn begin(&mut self, now_ms: u64) {
        self.attempts = self.attempts.max(
            self.successes
                .saturating_add(self.failures)
                .saturating_add(1),
        );
        self.last_attempt_at_ms = Some(now_ms);
    }

    /// Mean attempt latency in milliseconds, when any latency was recorded.
    pub fn average_latency_ms(&self) -> Option<u64> {
        (self.attempts > 0).then(|| self.total_latency_ms / self.attempts)
    }

    /// Success ratio in `[0, 1]`.
    pub fn success_rate(&self) -> f64 {
        if self.attempts == 0 {
            0.0
        } else {
            self.successes as f64 / self.attempts as f64
        }
    }

    /// True while `now_ms` is inside the cooldown.
    pub fn cooling_down(&self, now_ms: u64) -> bool {
        self.cooldown_until_ms > now_ms
    }
}

/// What happened to one solver.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RotationAction {
    /// The solver was handed the page.
    Selected,
    /// The solver solved or advanced the form.
    Succeeded,
    /// The solver failed and yielded to the next candidate.
    Failed,
    /// The statistics were cleared.
    Reset,
    /// The active solver changed without an attempt (manual activation).
    Activated,
}

impl RotationAction {
    /// Stable token for logs and CLI output.
    pub fn as_str(self) -> &'static str {
        match self {
            RotationAction::Selected => "selected",
            RotationAction::Succeeded => "succeeded",
            RotationAction::Failed => "failed",
            RotationAction::Reset => "reset",
            RotationAction::Activated => "activated",
        }
    }
}

/// One history entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RotationEvent {
    /// Wall clock of the event.
    pub at_ms: u64,
    /// Solver slug; `*` for a full reset.
    pub solver: String,
    /// What happened.
    pub action: RotationAction,
    /// Optional detail (failure reason, latency).
    pub detail: Option<String>,
}

/// Persisted rotation state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RotationState {
    /// Schema version.
    #[serde(default = "default_state_version")]
    pub version: u32,
    /// Solver that most recently succeeded and stays preferred.
    #[serde(default)]
    pub active: Option<String>,
    /// Next catalogue position to try when the active solver is unavailable.
    #[serde(default)]
    pub cursor: usize,
    /// Per-solver statistics.
    #[serde(default)]
    pub stats: BTreeMap<String, SolverAttemptStats>,
    /// Newest-last event history.
    #[serde(default)]
    pub history: Vec<RotationEvent>,
    /// Selection policy.
    #[serde(default)]
    pub policy: RotationPolicy,
}

fn default_state_version() -> u32 {
    ROTATION_STATE_VERSION
}

impl Default for RotationState {
    fn default() -> Self {
        RotationState {
            version: ROTATION_STATE_VERSION,
            active: None,
            cursor: 0,
            stats: BTreeMap::new(),
            history: Vec::new(),
            policy: RotationPolicy::default(),
        }
    }
}

impl RotationState {
    /// Statistics for a slug, creating an empty record when absent.
    pub fn stats_for(&self, slug: &str) -> SolverAttemptStats {
        self.stats.get(slug).cloned().unwrap_or_default()
    }

    /// Cooldown expiry for a slug (0 when never attempted).
    pub fn cooldown_until(&self, slug: &str) -> u64 {
        self.stats
            .get(slug)
            .map(|stats| stats.cooldown_until_ms)
            .unwrap_or(0)
    }
}

/// Why a solver cannot be selected for a page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SkipReason {
    /// The extension does not implement the challenge's capability.
    Unsupported,
    /// The extension is scoped to other hosts.
    HostMismatch,
    /// Required operator secrets are missing.
    MissingCredentials(Vec<&'static str>),
    /// The extension is detection-only and the policy excludes those.
    DetectionOnly,
    /// The extension is still cooling down after a failure.
    CoolingDown {
        /// Wall clock when it becomes eligible again.
        until_ms: u64,
    },
}

impl SkipReason {
    /// Stable token for CLI output.
    pub fn as_str(&self) -> &'static str {
        match self {
            SkipReason::Unsupported => "unsupported",
            SkipReason::HostMismatch => "host_mismatch",
            SkipReason::MissingCredentials(_) => "missing_credentials",
            SkipReason::DetectionOnly => "detection_only",
            SkipReason::CoolingDown { .. } => "cooling_down",
        }
    }
}

/// A solver excluded from a plan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SolverSkip {
    /// Solver slug.
    pub slug: &'static str,
    /// Why it was excluded.
    pub reason: SkipReason,
}

/// The chosen solver.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SolverSelection {
    /// Selected catalog entry.
    pub solver: &'static SolverExtension,
    /// Position in the ranked candidate list.
    pub index: usize,
    /// True when the solver was still cooling down and nothing else was
    /// available (the policy retries the earliest expiry).
    pub forced: bool,
}

/// Result of planning the next attempt for one page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RotationPlan {
    /// Challenge family requested.
    pub kind: CaptchaKind,
    /// Host of the page, when known.
    pub host: Option<String>,
    /// Capability/host eligible candidates, in attempt order.
    pub ordered: Vec<&'static SolverExtension>,
    /// Candidates excluded, in the same order.
    pub skipped: Vec<SolverSkip>,
    /// Next solver to load, when one is available.
    pub selection: Option<SolverSelection>,
    /// Earliest wall clock at which a cooling candidate becomes eligible.
    pub retry_at_ms: Option<u64>,
}

impl RotationPlan {
    /// Slug of the selected solver, when any.
    pub fn selected_slug(&self) -> Option<&'static str> {
        self.selection
            .as_ref()
            .map(|selection| selection.solver.slug)
    }

    /// Skip reason for a slug, when it was excluded.
    pub fn skip_for(&self, slug: &str) -> Option<&SkipReason> {
        self.skipped
            .iter()
            .find(|skip| skip.slug == slug)
            .map(|skip| &skip.reason)
    }
}

/// Failure modes of the persisted state.
#[derive(Debug, thiserror::Error)]
pub enum RotationError {
    /// A filesystem operation failed.
    #[error("io error at {path}: {source}")]
    Io {
        /// Path involved.
        path: String,
        /// Underlying error.
        #[source]
        source: std::io::Error,
    },
    /// The state document could not be serialized.
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
}

impl RotationError {
    fn io(path: impl std::fmt::Display, source: std::io::Error) -> Self {
        RotationError::Io {
            path: path.to_string(),
            source,
        }
    }
}

/// Rotation engine bound to an optional persistence path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SolverRotation {
    state: RotationState,
    path: Option<PathBuf>,
}

impl Default for SolverRotation {
    fn default() -> Self {
        SolverRotation::new()
    }
}

impl SolverRotation {
    /// In-memory rotation with the default policy.
    pub fn new() -> Self {
        SolverRotation {
            state: RotationState::default(),
            path: None,
        }
    }

    /// In-memory rotation with a custom policy.
    pub fn with_policy(policy: RotationPolicy) -> Self {
        SolverRotation {
            state: RotationState {
                policy: policy.normalized(),
                ..RotationState::default()
            },
            path: None,
        }
    }

    /// Default state path for a project root.
    pub fn default_path(project_root: impl AsRef<Path>) -> PathBuf {
        project_root
            .as_ref()
            .join("engine")
            .join("registry")
            .join(ROTATION_STATE_FILE)
    }

    /// Open the state for a project root, tolerating absence and corruption.
    pub fn open(project_root: impl AsRef<Path>) -> Self {
        let path = Self::default_path(project_root);
        match Self::load(&path) {
            Ok(mut rotation) => {
                rotation.path = Some(path);
                rotation
            }
            Err(error) => {
                tracing::warn!(
                    "[SolverRotation] Starting from a fresh policy for {}: {error}",
                    path.display()
                );
                SolverRotation {
                    state: RotationState::default(),
                    path: Some(path),
                }
            }
        }
    }

    /// Read a state file.
    ///
    /// A missing file yields the default state. A malformed file is moved aside
    /// to `<name>.corrupt` so the operator keeps the evidence and the run can
    /// continue with a clean policy.
    pub fn load(path: impl AsRef<Path>) -> Result<Self, RotationError> {
        let path = path.as_ref();
        if !path.is_file() {
            return Ok(SolverRotation {
                state: RotationState::default(),
                path: Some(path.to_path_buf()),
            });
        }
        let raw =
            fs::read_to_string(path).map_err(|error| RotationError::io(path.display(), error))?;
        match serde_json::from_str::<RotationState>(&raw) {
            Ok(state) => Ok(SolverRotation {
                state: normalize_state(state),
                path: Some(path.to_path_buf()),
            }),
            Err(error) => {
                let corrupt = path.with_extension("json.corrupt");
                let _ = fs::rename(path, &corrupt);
                tracing::warn!(
                    "[SolverRotation] Moved malformed state {} to {}: {error}",
                    path.display(),
                    corrupt.display()
                );
                Ok(SolverRotation {
                    state: RotationState::default(),
                    path: Some(path.to_path_buf()),
                })
            }
        }
    }

    /// Bind a state loaded elsewhere to a path.
    pub fn with_path(mut self, path: impl AsRef<Path>) -> Self {
        self.path = Some(path.as_ref().to_path_buf());
        self
    }

    /// Persistence path, when bound.
    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// Current state.
    pub fn state(&self) -> &RotationState {
        &self.state
    }

    /// Mutable state, for policy changes from the CLI.
    pub fn state_mut(&mut self) -> &mut RotationState {
        &mut self.state
    }

    /// Replace the policy, normalizing it.
    pub fn set_policy(&mut self, policy: RotationPolicy) {
        self.state.policy = policy.normalized();
    }

    /// Persist atomically: `.tmp` write, existing file to `.bak`, then rename.
    pub fn save(&self) -> Result<(), RotationError> {
        let Some(path) = &self.path else {
            return Ok(());
        };
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .map_err(|error| RotationError::io(parent.display(), error))?;
        }
        let document = serde_json::to_vec_pretty(&self.state)?;
        let temporary = path.with_extension("json.tmp");
        {
            use std::io::Write as _;
            let mut file = fs::File::create(&temporary)
                .map_err(|error| RotationError::io(temporary.display(), error))?;
            file.write_all(&document)
                .map_err(|error| RotationError::io(temporary.display(), error))?;
            file.sync_all()
                .map_err(|error| RotationError::io(temporary.display(), error))?;
        }
        if path.is_file() {
            let backup = path.with_extension("json.bak");
            let _ = fs::remove_file(&backup);
            if let Err(error) = fs::rename(path, &backup) {
                tracing::debug!(
                    "[SolverRotation] Could not rotate {} to {}: {error}",
                    path.display(),
                    backup.display()
                );
            }
        }
        fs::rename(&temporary, path).map_err(|error| RotationError::io(path.display(), error))?;
        Ok(())
    }

    /// Slug of the solver that most recently succeeded.
    pub fn active(&self) -> Option<&'static SolverExtension> {
        self.state.active.as_deref().and_then(solver_by_slug)
    }

    /// Catalogue order, independent of any page.
    pub fn catalogue(&self) -> Vec<&'static SolverExtension> {
        let mut ordered: Vec<&'static SolverExtension> = solvers().iter().collect();
        ordered.sort_by(|left, right| {
            left.priority
                .cmp(&right.priority)
                .then_with(|| left.slug.cmp(right.slug))
        });
        ordered
    }

    /// Plan the next solver for `kind` on `host`.
    ///
    /// Candidate ordering is host-specific first (unless the policy disables
    /// it), then catalogue priority. The scan starts at the active solver when
    /// it is eligible (sticky success), otherwise at the cursor, and wraps once.
    pub fn plan(
        &self,
        kind: CaptchaKind,
        host: Option<&str>,
        secrets: &SolverSecrets,
        now_ms: u64,
    ) -> RotationPlan {
        let mut eligible: Vec<&'static SolverExtension> = Vec::new();
        let mut skipped: Vec<SolverSkip> = Vec::new();

        for solver in self.catalogue() {
            if solver.detection_only() && !self.state.policy.include_detection_only {
                skipped.push(SolverSkip {
                    slug: solver.slug,
                    reason: SkipReason::DetectionOnly,
                });
                continue;
            }
            if !solver.supports(kind.required_capability()) {
                skipped.push(SolverSkip {
                    slug: solver.slug,
                    reason: SkipReason::Unsupported,
                });
                continue;
            }
            if let Some(host) = host {
                if !solver.matches_host(host) {
                    skipped.push(SolverSkip {
                        slug: solver.slug,
                        reason: SkipReason::HostMismatch,
                    });
                    continue;
                }
            }
            if !solver.secrets_satisfied(secrets) {
                skipped.push(SolverSkip {
                    slug: solver.slug,
                    reason: SkipReason::MissingCredentials(solver.missing_secrets(secrets)),
                });
                continue;
            }
            eligible.push(solver);
        }

        if self.state.policy.host_specific_first {
            eligible.sort_by(|left, right| {
                let left_specific = host
                    .map(|host| !left.host_patterns.is_empty() && left.matches_host(host))
                    .unwrap_or(false);
                let right_specific = host
                    .map(|host| !right.host_patterns.is_empty() && right.matches_host(host))
                    .unwrap_or(false);
                right_specific
                    .cmp(&left_specific)
                    .then_with(|| left.priority.cmp(&right.priority))
                    .then_with(|| left.slug.cmp(right.slug))
            });
        }

        let start = self
            .state
            .active
            .as_deref()
            .and_then(|active| eligible.iter().position(|solver| solver.slug == active))
            .unwrap_or_else(|| {
                if eligible.is_empty() {
                    0
                } else {
                    self.state.cursor % eligible.len()
                }
            });

        let mut cooling: Vec<(usize, u64)> = Vec::new();
        let mut selection: Option<SolverSelection> = None;
        for offset in 0..eligible.len() {
            let index = (start + offset) % eligible.len();
            let solver = eligible[index];
            let stats = self.state.stats_for(solver.slug);
            if stats.cooling_down(now_ms) {
                cooling.push((index, stats.cooldown_until_ms));
                continue;
            }
            selection = Some(SolverSelection {
                solver,
                index,
                forced: false,
            });
            break;
        }

        let mut retry_at_ms: Option<u64> = None;
        if selection.is_none() {
            let earliest = cooling
                .iter()
                .min_by_key(|entry| (entry.1, entry.0))
                .copied();
            if let Some((index, until)) = earliest {
                retry_at_ms = Some(until);
                if self.state.policy.retry_when_all_cooling {
                    selection = Some(SolverSelection {
                        solver: eligible[index],
                        index,
                        forced: true,
                    });
                }
            }
        }

        for (index, until) in &cooling {
            skipped.push(SolverSkip {
                slug: eligible[*index].slug,
                reason: SkipReason::CoolingDown { until_ms: *until },
            });
        }

        RotationPlan {
            kind,
            host: host.map(str::to_string),
            ordered: eligible,
            skipped,
            selection,
            retry_at_ms,
        }
    }

    /// Record that `solver` was handed the page.
    pub fn record_selection(
        &mut self,
        solver: &'static SolverExtension,
        now_ms: u64,
    ) -> RotationEvent {
        let stats = self.state.stats.entry(solver.slug.to_string()).or_default();
        stats.begin(now_ms);
        let event = RotationEvent {
            at_ms: now_ms,
            solver: solver.slug.to_string(),
            action: RotationAction::Selected,
            detail: None,
        };
        self.push_event(event.clone());
        event
    }

    /// Record a success: the solver becomes sticky and its cooldown clears.
    pub fn record_success(
        &mut self,
        solver: &'static SolverExtension,
        latency_ms: u64,
        now_ms: u64,
        detail: Option<&str>,
    ) -> RotationEvent {
        let stats = self.state.stats.entry(solver.slug.to_string()).or_default();
        stats.successes += 1;
        stats.consecutive_failures = 0;
        stats.cooldown_until_ms = 0;
        stats.total_latency_ms = stats.total_latency_ms.saturating_add(latency_ms);
        stats.begin(now_ms);
        self.state.active = Some(solver.slug.to_string());
        self.state.cursor = self.position_after(solver.slug);
        let event = RotationEvent {
            at_ms: now_ms,
            solver: solver.slug.to_string(),
            action: RotationAction::Succeeded,
            detail: detail
                .map(str::to_string)
                .or_else(|| Some(format!("latency_ms={latency_ms}"))),
        };
        self.push_event(event.clone());
        event
    }

    /// Record a failure: bump the cooldown and advance to the next solver.
    pub fn record_failure(
        &mut self,
        solver: &'static SolverExtension,
        reason: &str,
        now_ms: u64,
    ) -> RotationEvent {
        let policy = self.state.policy.clone();
        let stats = self.state.stats.entry(solver.slug.to_string()).or_default();
        stats.failures += 1;
        stats.consecutive_failures = stats.consecutive_failures.saturating_add(1);
        stats.last_failure = Some(reason.to_string());
        stats.begin(now_ms);
        stats.cooldown_until_ms =
            now_ms.saturating_add(cooldown_for(&policy, stats.consecutive_failures));
        self.state.active = None;
        self.state.cursor = self.position_after(solver.slug);
        let event = RotationEvent {
            at_ms: now_ms,
            solver: solver.slug.to_string(),
            action: RotationAction::Failed,
            detail: Some(reason.to_string()),
        };
        self.push_event(event.clone());
        event
    }

    /// Mark a solver active without an attempt (manual `uc solvers activate`).
    pub fn record_activation(
        &mut self,
        solver: &'static SolverExtension,
        now_ms: u64,
        detail: Option<&str>,
    ) -> RotationEvent {
        self.state.active = Some(solver.slug.to_string());
        self.state.cursor = self.position_after(solver.slug);
        let event = RotationEvent {
            at_ms: now_ms,
            solver: solver.slug.to_string(),
            action: RotationAction::Activated,
            detail: detail.map(str::to_string),
        };
        self.push_event(event.clone());
        event
    }

    /// Clear statistics and history, keeping the policy.
    pub fn reset(&mut self, now_ms: u64) -> RotationEvent {
        let policy = self.state.policy.clone();
        self.state = RotationState {
            version: ROTATION_STATE_VERSION,
            active: None,
            cursor: 0,
            stats: BTreeMap::new(),
            history: Vec::new(),
            policy,
        };
        let event = RotationEvent {
            at_ms: now_ms,
            solver: "*".to_string(),
            action: RotationAction::Reset,
            detail: None,
        };
        self.push_event(event.clone());
        event
    }

    /// Rows for `uc solvers status`: catalogue order with statistics.
    pub fn status_rows(&self) -> Vec<SolverStatusRow> {
        self.catalogue()
            .into_iter()
            .map(|solver| SolverStatusRow {
                solver,
                stats: self.state.stats_for(solver.slug),
                active: self.state.active.as_deref() == Some(solver.slug),
            })
            .collect()
    }

    fn position_after(&self, slug: &str) -> usize {
        let catalogue = self.catalogue();
        match catalogue.iter().position(|solver| solver.slug == slug) {
            Some(index) if !catalogue.is_empty() => (index + 1) % catalogue.len(),
            _ => 0,
        }
    }

    fn push_event(&mut self, event: RotationEvent) {
        let limit = self.state.policy.max_history.max(1);
        self.state.history.push(event);
        if self.state.history.len() > limit {
            let excess = self.state.history.len() - limit;
            self.state.history.drain(..excess);
        }
    }
}

/// One row of the status report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SolverStatusRow {
    /// Catalogue entry.
    pub solver: &'static SolverExtension,
    /// Recorded statistics.
    pub stats: SolverAttemptStats,
    /// True when this solver is the persisted active one.
    pub active: bool,
}

/// Cooldown for `consecutive` failures: base time doubled once per failure past
/// the policy threshold, capped at the policy ceiling.
pub fn cooldown_for(policy: &RotationPolicy, consecutive: u32) -> u64 {
    let threshold = policy.max_consecutive_failures.max(1);
    let exponent = consecutive.saturating_sub(threshold).min(8);
    policy
        .cooldown_ms
        .saturating_mul(1u64 << exponent)
        .min(policy.max_cooldown_ms)
}

fn normalize_state(mut state: RotationState) -> RotationState {
    state.version = ROTATION_STATE_VERSION;
    state.policy = state.policy.normalized();
    state.stats.retain(|slug, _| solver_by_slug(slug).is_some());
    if state
        .active
        .as_deref()
        .is_some_and(|slug| solver_by_slug(slug).is_none())
    {
        state.active = None;
    }
    let catalogue = solvers().len().max(1);
    state.cursor %= catalogue;
    let limit = state.policy.max_history;
    if state.history.len() > limit {
        let excess = state.history.len() - limit;
        state.history.drain(..excess);
    }
    state
}

/// Current wall clock in milliseconds.
pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or(0)
}

/// Solver for a `kind`/`host` pair when only the catalogue matters (used by
/// host-scoped checks in the CLI).
pub fn host_specific_solver(kind: CaptchaKind, host: &str) -> Option<&'static SolverExtension> {
    solvers()
        .iter()
        .filter(|solver| !solver.host_patterns.is_empty() && solver.matches_host(host))
        .find(|solver| solver.supports(kind.required_capability()))
}

/// True when `host` falls inside any solver's explicit host scope.
pub fn host_is_scoped(host: &str) -> bool {
    solvers()
        .iter()
        .flat_map(|solver| solver.host_patterns.iter())
        .any(|pattern| host_matches(pattern, host))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solver(slug: &str) -> &'static SolverExtension {
        solver_by_slug(slug).expect("catalogue entry")
    }

    fn secrets_with_gemini() -> SolverSecrets {
        SolverSecrets {
            gemini_api_key: Some("key".to_string()),
            ..SolverSecrets::default()
        }
    }

    #[test]
    fn defaults_advance_after_one_failure() {
        let policy = RotationPolicy::default();
        assert_eq!(policy.max_consecutive_failures, 1);
        assert_eq!(cooldown_for(&policy, 1), DEFAULT_COOLDOWN_MS);
        assert_eq!(cooldown_for(&policy, 2), DEFAULT_COOLDOWN_MS * 2);
        assert_eq!(cooldown_for(&policy, 20), policy.max_cooldown_ms);
        assert!(!RotationPolicy::default().include_detection_only);
    }

    #[test]
    fn plan_prefers_the_capability_specific_solver() {
        let rotation = SolverRotation::new();
        let plan = rotation.plan(
            CaptchaKind::Turnstile,
            Some("example.com"),
            &SolverSecrets::default(),
            1_000,
        );
        assert_eq!(plan.selected_slug(), Some("raptor-turnstile"));
        assert!(plan
            .ordered
            .iter()
            .all(|solver| solver.supports(uc_env::solvers::SolverCapability::Turnstile)));
        let recaptcha = rotation.plan(
            CaptchaKind::Recaptcha,
            Some("example.com"),
            &SolverSecrets::default(),
            1_000,
        );
        assert_eq!(recaptcha.selected_slug(), None);
        let image = rotation.plan(
            CaptchaKind::ImageText,
            None,
            &SolverSecrets::default(),
            1_000,
        );
        assert_eq!(image.selected_slug(), Some("captcha-helper"));
    }

    #[test]
    fn failures_rotate_one_by_one_and_cool_down() {
        let mut rotation = SolverRotation::new();
        let now = 10_000;
        let first = rotation.plan(CaptchaKind::ImageText, None, &SolverSecrets::default(), now);
        let first_slug = first.selected_slug().expect("first");
        let first_solver = solver(first_slug);

        rotation.record_selection(first_solver, now);
        rotation.record_failure(first_solver, "no field", now + 10);

        let second = rotation.plan(
            CaptchaKind::ImageText,
            None,
            &SolverSecrets::default(),
            now + 20,
        );
        let second_slug = second.selected_slug().expect("second");
        assert_ne!(first_slug, second_slug);
        assert!(
            rotation
                .state()
                .stats_for(first_slug)
                .cooling_down(now + 20),
            "the failed solver is cooling down"
        );

        let second_solver = solver(second_slug);
        rotation.record_selection(second_solver, now + 20);
        rotation.record_failure(second_solver, "wrong text", now + 30);

        let third = rotation.plan(
            CaptchaKind::ImageText,
            None,
            &SolverSecrets::default(),
            now + 40,
        );
        let third_slug = third.selected_slug().expect("third");
        assert_ne!(third_slug, first_slug);
        assert_ne!(third_slug, second_slug);
        assert!(third.retry_at_ms.is_none());

        let state = rotation.state();
        assert_eq!(state.stats_for(first_slug).failures, 1);
        assert_eq!(state.stats_for(second_slug).failures, 1);
        assert_eq!(state.cursor, rotation.position_after(second_slug));
    }

    #[test]
    fn success_is_sticky_and_clears_the_cooldown() {
        let mut rotation = SolverRotation::new();
        let helper = solver("captcha-helper");
        rotation.record_failure(helper, "timeout", 1_000);
        assert!(rotation
            .state()
            .stats_for("captcha-helper")
            .cooling_down(1_000));
        rotation.record_success(helper, 2_500, 2_000, None);
        let stats = rotation.state().stats_for("captcha-helper");
        assert_eq!(stats.consecutive_failures, 0);
        assert_eq!(stats.cooldown_until_ms, 0);
        assert_eq!(stats.successes, 1);
        assert!(stats.average_latency_ms().is_some());
        assert_eq!(
            rotation.active().map(|solver| solver.slug),
            Some("captcha-helper")
        );

        let plan = rotation.plan(
            CaptchaKind::ImageText,
            None,
            &SolverSecrets::default(),
            2_100,
        );
        assert_eq!(plan.selected_slug(), Some("captcha-helper"));
    }

    #[test]
    fn all_cooling_falls_back_to_the_earliest_expiry() {
        let mut rotation = SolverRotation::new();
        let now = 5_000;
        let plan = rotation.plan(CaptchaKind::ImageText, None, &SolverSecrets::default(), now);
        assert!(plan.selected_slug().is_some());
        for slug in ["captcha-helper", "captchax", "blazcaptcha"] {
            rotation.record_failure(solver(slug), "failed", now);
        }
        let plan = rotation.plan(
            CaptchaKind::ImageText,
            None,
            &SolverSecrets::default(),
            now + 1,
        );
        assert!(plan.selection.is_some());
        assert!(plan.selection.as_ref().expect("selection").forced);
        assert_eq!(plan.retry_at_ms, Some(now + DEFAULT_COOLDOWN_MS));
        for slug in ["captcha-helper", "captchax", "blazcaptcha"] {
            assert!(matches!(
                plan.skip_for(slug),
                Some(SkipReason::CoolingDown { .. })
            ));
        }
    }

    #[test]
    fn credentials_and_hosts_gate_selection() {
        let rotation = SolverRotation::new();
        let plan = rotation.plan(CaptchaKind::NumericText, None, &SolverSecrets::default(), 1);
        // Captcha Helper ranks ahead of the LLM solver and needs no key; the
        // keyed solver is reported with its missing credentials.
        assert_eq!(plan.selected_slug(), Some("captcha-helper"));
        assert!(matches!(
            plan.skip_for("auto-captcha-llm"),
            Some(SkipReason::MissingCredentials(missing)) if missing.len() == 2
        ));

        let plan = rotation.plan(CaptchaKind::NumericText, None, &secrets_with_gemini(), 1);
        assert!(plan
            .ordered
            .iter()
            .any(|solver| solver.slug == "auto-captcha-llm"));
        assert!(plan.skip_for("auto-captcha-llm").is_none());

        let plan = rotation.plan(
            CaptchaKind::SiteLogin,
            Some("aims.iith.ac.in"),
            &SolverSecrets::default(),
            1,
        );
        assert!(matches!(
            plan.skip_for("autofill-aims"),
            Some(SkipReason::MissingCredentials(_))
        ));
        let aims_secrets = SolverSecrets {
            aims_username: Some("roll".to_string()),
            aims_password: Some("pass".to_string()),
            ..SolverSecrets::default()
        };
        let plan = rotation.plan(
            CaptchaKind::SiteLogin,
            Some("aims.iith.ac.in"),
            &aims_secrets,
            1,
        );
        assert_eq!(plan.selected_slug(), Some("autofill-aims"));

        let plan = rotation.plan(
            CaptchaKind::Turnstile,
            Some("aims.iith.ac.in"),
            &SolverSecrets::default(),
            1,
        );
        assert_eq!(plan.selected_slug(), Some("raptor-turnstile"));
    }

    #[test]
    fn detection_only_is_excluded_unless_enabled() {
        let mut rotation = SolverRotation::new();
        let plan = rotation.plan(CaptchaKind::ImageText, None, &SolverSecrets::default(), 1);
        assert!(matches!(
            plan.skip_for("universal-captcha-detector"),
            Some(SkipReason::DetectionOnly)
        ));
        rotation.set_policy(RotationPolicy {
            include_detection_only: true,
            ..RotationPolicy::default()
        });
        let plan = rotation.plan(CaptchaKind::ImageText, None, &SolverSecrets::default(), 1);
        // The detector implements no fillable capability, so once the policy
        // admits it the reason becomes "unsupported" rather than "detection".
        assert!(matches!(
            plan.skip_for("universal-captcha-detector"),
            Some(SkipReason::Unsupported)
        ));
    }

    #[test]
    fn state_round_trips_with_a_backup() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = SolverRotation::default_path(dir.path());
        let mut rotation = SolverRotation::load(&path).expect("load");
        rotation.record_failure(solver("captchax"), "no field", 1_234);
        rotation.save().expect("save");
        assert!(path.is_file());
        assert!(!path.with_extension("json.tmp").exists());

        let mut reloaded = SolverRotation::load(&path).expect("reload");
        assert_eq!(reloaded.state().stats_for("captchax").failures, 1);
        reloaded.record_failure(solver("captchax"), "again", 2_000);
        reloaded.save().expect("second save");
        assert!(path.with_extension("json.bak").is_file());
        let reloaded = SolverRotation::load(&path).expect("third load");
        assert_eq!(reloaded.state().stats_for("captchax").failures, 2);
        assert_eq!(reloaded.state().history.len(), 2);
    }

    #[test]
    fn corrupt_state_is_moved_aside_and_replaced() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join(ROTATION_STATE_FILE);
        std::fs::write(&path, b"{not json").expect("write");
        let rotation = SolverRotation::load(&path).expect("load");
        assert!(rotation.state().history.is_empty());
        assert!(path.with_extension("json.corrupt").is_file());
        assert!(!path.exists());
    }

    #[test]
    fn unknown_stats_and_missing_fields_are_tolerated() {
        let raw = serde_json::json!({
            "version": 1,
            "active": "retired-solver",
            "cursor": 91,
            "stats": {"retired-solver": {"attempts": 9}},
            "history": []
        });
        let state: RotationState = serde_json::from_value(raw).expect("state");
        let normalized = normalize_state(state);
        assert!(normalized.active.is_none());
        assert!(normalized.stats.is_empty());
        assert_eq!(normalized.cursor, 91 % super::solvers().len());
        assert_eq!(normalized.policy, RotationPolicy::default());
        assert_eq!(normalized.version, ROTATION_STATE_VERSION);
    }

    #[test]
    fn history_is_bounded() {
        let mut rotation = SolverRotation::new();
        rotation.state_mut().policy.max_history = 3;
        for index in 0..10u64 {
            rotation.record_selection(solver("captchax"), index);
        }
        assert_eq!(rotation.state().history.len(), 3);
        assert_eq!(rotation.state().history[2].at_ms, 9);
    }

    #[test]
    fn reset_keeps_policy_and_clears_attempts() {
        let mut rotation = SolverRotation::new();
        rotation.record_failure(solver("captchax"), "x", 1);
        let event = rotation.reset(99);
        assert_eq!(event.action, RotationAction::Reset);
        assert!(rotation.state().stats.is_empty());
        assert!(rotation.state().active.is_none());
        assert_eq!(rotation.state().policy, RotationPolicy::default());
        assert_eq!(rotation.state().history.len(), 1);
    }

    #[test]
    fn host_helpers_agree_with_the_catalogue() {
        assert!(host_is_scoped("aims.iith.ac.in"));
        assert!(!host_is_scoped("example.com"));
        assert_eq!(
            host_specific_solver(CaptchaKind::SiteLogin, "aims.iith.ac.in")
                .map(|solver| solver.slug),
            Some("autofill-aims")
        );
    }

    #[test]
    fn status_rows_cover_the_catalogue_in_priority_order() {
        let mut rotation = SolverRotation::new();
        rotation.record_success(solver("captchax"), 10, 20, None);
        let rows = rotation.status_rows();
        assert_eq!(rows.len(), 7);
        assert_eq!(rows[0].solver.slug, "raptor-turnstile");
        let captchax = rows
            .iter()
            .find(|row| row.solver.slug == "captchax")
            .expect("row");
        assert!(captchax.active);
        assert_eq!(captchax.stats.successes, 1);
    }
}
