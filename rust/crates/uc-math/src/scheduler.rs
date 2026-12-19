//! Earliest-deadline-first and stochastic expected-utility scheduling.
//!
//! Port of `engine/kernel/math_engine/scheduler.py`. The Python implementation
//! used `heapq` plus a condition variable; here a binary heap is guarded by a
//! mutex and the worker awaits a [`tokio::sync::Notify`], preserving the
//! "execute before deadline, ties by priority then creation order" contract.

use std::cmp::Ordering;
use std::collections::BinaryHeap;
use std::sync::atomic::{AtomicBool, Ordering as AtomicOrdering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rand::rngs::StdRng;
use statrs::distribution::ContinuousCDF;
use rand::{Rng, SeedableRng};
use tokio::sync::Notify;
use tracing::{debug, error, info, warn};

use crate::MathError;

type TaskFn = Box<dyn FnOnce() + Send + 'static>;

/// One task scheduled under the EDF paradigm.
pub struct EdfTask {
    deadline: Instant,
    priority: i32,
    created_at: Instant,
    id: u64,
    name: String,
    operation: TaskFn,
}

impl EdfTask {
    /// Task label supplied at scheduling time.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Absolute deadline.
    pub fn deadline(&self) -> Instant {
        self.deadline
    }

    /// Tie-breaker priority (lower runs first).
    pub fn priority(&self) -> i32 {
        self.priority
    }
}

impl PartialEq for EdfTask {
    fn eq(&self, other: &Self) -> bool {
        self.deadline == other.deadline
            && self.priority == other.priority
            && self.created_at == other.created_at
            && self.id == other.id
    }
}

impl Eq for EdfTask {}

impl PartialOrd for EdfTask {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for EdfTask {
    fn cmp(&self, other: &Self) -> Ordering {
        // `BinaryHeap` is a max-heap, so the earliest deadline must compare
        // greater. Ties fall back to priority then creation order.
        other
            .deadline
            .cmp(&self.deadline)
            .then_with(|| other.priority.cmp(&self.priority))
            .then_with(|| other.created_at.cmp(&self.created_at))
            .then_with(|| other.id.cmp(&self.id))
    }
}

/// Handle for a running scheduler worker.
pub struct SchedulerHandle {
    stop: Arc<Notify>,
    running: Arc<AtomicBool>,
    task: tokio::task::JoinHandle<()>,
}

impl SchedulerHandle {
    /// Stop the worker and await its exit (2 s grace, like the Python join).
    pub async fn stop(self) {
        self.running.store(false, AtomicOrdering::Release);
        self.stop.notify_waiters();
        let _ = tokio::time::timeout(Duration::from_secs(2), self.task).await;
    }
}

/// Thread-safe earliest-deadline-first scheduler.
pub struct EdfScheduler {
    heap: Arc<Mutex<BinaryHeap<EdfTask>>>,
    notify: Arc<Notify>,
    running: Arc<AtomicBool>,
    counter: Arc<Mutex<u64>>,
}

impl Default for EdfScheduler {
    fn default() -> Self {
        Self::new()
    }
}

impl EdfScheduler {
    /// Create an idle scheduler.
    pub fn new() -> Self {
        Self {
            heap: Arc::new(Mutex::new(BinaryHeap::new())),
            notify: Arc::new(Notify::new()),
            running: Arc::new(AtomicBool::new(false)),
            counter: Arc::new(Mutex::new(0)),
        }
    }

    /// Schedule `operation` to start after `relative_deadline`.
    pub fn schedule(
        &self,
        relative_deadline: Duration,
        name: impl Into<String>,
        priority: i32,
        operation: impl FnOnce() + Send + 'static,
    ) -> Instant {
        let deadline = Instant::now() + relative_deadline;
        let id = {
            let mut counter = self.counter.lock().expect("scheduler counter poisoned");
            *counter += 1;
            *counter
        };
        let task = EdfTask {
            deadline,
            priority,
            created_at: Instant::now(),
            id,
            name: name.into(),
            operation: Box::new(operation),
        };
        self
            .heap
            .lock()
            .expect("scheduler heap poisoned")
            .push(task);
        debug!(
            "[EDFScheduler] scheduled task with deadline in {:.3}s",
            relative_deadline.as_secs_f64()
        );
        self.notify.notify_one();
        deadline
    }

    /// Number of waiting tasks.
    pub fn pending(&self) -> usize {
        self.heap.lock().map(|heap| heap.len()).unwrap_or(0)
    }

    /// Start the background worker.
    pub fn spawn(self: Arc<Self>) -> SchedulerHandle {
        self.running.store(true, AtomicOrdering::Release);
        let heap = Arc::clone(&self.heap);
        let notify = Arc::clone(&self.notify);
        let running = Arc::clone(&self.running);
        let stop = Arc::new(Notify::new());

        let stop_inner = Arc::clone(&stop);
        let task = tokio::spawn(async move {
            info!("[EDFScheduler] background worker started");
            while running.load(AtomicOrdering::Acquire) {
                let next = {
                    let heap = heap.lock().expect("scheduler heap poisoned");
                    heap.peek().map(|task| task.deadline)
                };
                match next {
                    None => {
                        tokio::select! {
                            _ = stop_inner.notified() => break,
                            _ = notify.notified() => {}
                        }
                    }
                    Some(deadline) => {
                        let now = Instant::now();
                        if now >= deadline {
                            let task = heap
                                .lock()
                                .expect("scheduler heap poisoned")
                                .pop();
                            if let Some(task) = task {
                                debug!(
                                    "[EDFScheduler] executing '{}' (deadline delta {:.2}s)",
                                    task.name,
                                    (task.deadline - Instant::now()).as_secs_f64()
                                );
                                let name = task.name.clone();
                                let outcome = std::panic::catch_unwind(
                                    std::panic::AssertUnwindSafe(task.operation),
                                );
                                if outcome.is_err() {
                                    tracing::error!(
                                        "[EDFScheduler] task '{name}' panicked; continuing"
                                    );
                                }
                            }
                        } else {
                            let wait = deadline - now;
                            tokio::select! {
                                _ = stop_inner.notified() => break,
                                _ = notify.notified() => {}
                                _ = tokio::time::sleep(wait) => {}
                            }
                        }
                    }
                }
            }
            info!("[EDFScheduler] background worker stopped");
        });

        SchedulerHandle {
            stop,
            running: Arc::clone(&self.running),
            task,
        }
    }
}

// ── Stochastic expected-utility scheduler ────────────────────────────────

/// Task evaluated under the soft expected-utility framework.
#[derive(Debug, Clone, PartialEq)]
pub struct UtilityTask {
    pub name: String,
    pub domain: String,
    pub value: f64,
    pub deadline: Instant,
    pub created_at: Instant,
    pub id: u64,
}

impl UtilityTask {
    /// Approximate `E[U_i(now + T_i)]` for `T_i ~ LogNormal(mu, sigma²)`.
    ///
    /// Uses fifty Monte Carlo draws exactly like the Python implementation and
    /// returns `value · E[exp(−lateness)]`.
    pub fn calculate_expected_utility(
        &self,
        now: Instant,
        mu: f64,
        sigma: f64,
        rng: &mut impl Rng,
        samples: usize,
    ) -> f64 {
        let deadline_seconds = (self.deadline.saturating_duration_since(now)).as_secs_f64();
        let normal = statrs::distribution::Normal::new(0.0, 1.0)
            .map_err(|_| ())
            .ok();
        let mut utility_sum = 0.0;
        let count = samples.max(1);
        for _ in 0..count {
            // LogNormal(mu, sigma) via exp(mu + sigma * Z).
            let z = normal
                .map(|distribution| distribution.inverse_cdf(rng.random::<f64>()))
                .unwrap_or_else(|| rng.random::<f64>() * 2.0 - 1.0);
            let latency = (mu + sigma * z).exp();
            let arrival = (now + Duration::from_secs_f64(latency.max(0.0)))
                .saturating_duration_since(self.deadline)
                .as_secs_f64();
            let lateness = if self.deadline > now && arrival > 0.0 {
                arrival / deadline_seconds.max(1e-9)
            } else {
                0.0
            };
            utility_sum += (-lateness).exp();
        }
        self.value * (utility_sum / count as f64)
    }
}

/// Circuit-breaker state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BreakerState {
    /// Requests flow freely.
    Closed,
    /// Requests are rejected until the quarantine expires.
    Open,
    /// One probe request is allowed to test recovery.
    HalfOpen,
}

/// Per-domain circuit breaker.
#[derive(Debug, Clone)]
pub struct DomainCircuitBreaker {
    failure_threshold: u32,
    quarantine: Duration,
    failure_count: u32,
    state: BreakerState,
    opened_at: Option<Instant>,
}

impl Default for DomainCircuitBreaker {
    fn default() -> Self {
        Self::new(3, Duration::from_secs(300))
    }
}

impl DomainCircuitBreaker {
    /// Build a breaker with explicit thresholds.
    pub fn new(failure_threshold: u32, quarantine: Duration) -> Self {
        Self {
            failure_threshold: failure_threshold.max(1),
            quarantine,
            failure_count: 0,
            state: BreakerState::Closed,
            opened_at: None,
        }
    }

    /// Current state.
    pub fn state(&self) -> BreakerState {
        self.state
    }

    /// Record a success: reset failures and close the breaker.
    pub fn record_success(&mut self) {
        self.failure_count = 0;
        self.state = BreakerState::Closed;
        self.opened_at = None;
    }

    /// Record a failure and open the breaker past the threshold.
    pub fn record_failure(&mut self) {
        self.failure_count += 1;
        if self.failure_count >= self.failure_threshold {
            self.state = BreakerState::Open;
            self.opened_at = Some(Instant::now());
            warn!(
                "[CircuitBreaker] domain transitioned to OPEN; quarantine {}s",
                self.quarantine.as_secs()
            );
        }
    }

    /// Whether a request may proceed now.
    pub fn can_execute(&mut self) -> bool {
        match self.state {
            BreakerState::Closed => true,
            BreakerState::Open => {
                if let Some(opened) = self.opened_at {
                    if Instant::now().saturating_duration_since(opened) >= self.quarantine {
                        self.state = BreakerState::HalfOpen;
                        self.opened_at = Some(Instant::now());
                        info!("[CircuitBreaker] quarantine expired; HALF-OPEN");
                        return true;
                    }
                }
                false
            }
            BreakerState::HalfOpen => true,
        }
    }
}

/// Scheduler prioritising by dynamic expected utility with per-domain breakers.
#[derive(Default)]
pub struct StochasticUtilityScheduler {
    tasks: Mutex<Vec<(UtilityTask, TaskFn)>>,
    breakers: Mutex<std::collections::HashMap<String, DomainCircuitBreaker>>,
    domain_mu: Mutex<std::collections::HashMap<String, f64>>,
    notify: Arc<Notify>,
    running: Arc<AtomicBool>,
    counter: Mutex<u64>,
    seed: Option<u64>,
}

impl StochasticUtilityScheduler {
    /// Create a scheduler; `seed` makes utility draws reproducible.
    pub fn new(seed: Option<u64>) -> Arc<Self> {
        Arc::new(Self {
            tasks: Mutex::new(Vec::new()),
            breakers: Mutex::new(std::collections::HashMap::new()),
            domain_mu: Mutex::new(std::collections::HashMap::new()),
            notify: Arc::new(Notify::new()),
            running: Arc::new(AtomicBool::new(false)),
            counter: Mutex::new(0),
            seed,
        })
    }

    /// Fetch or create the breaker for `domain`.
    pub fn circuit_breaker(&self, domain: &str) -> DomainCircuitBreaker {
        let mut breakers = self.breakers.lock().expect("breaker map poisoned");
        breakers
            .entry(domain.to_string())
            .or_insert_with(DomainCircuitBreaker::default)
            .clone()
    }

    /// Force a breaker to a fresh state (administrative reset).
    pub fn reset_breaker(&self, domain: &str) {
        let mut breakers = self.breakers.lock().expect("breaker map poisoned");
        breakers.insert(domain.to_string(), DomainCircuitBreaker::default());
    }

    /// Schedule a task with an importance value and relative deadline.
    pub fn schedule(
        &self,
        name: impl Into<String>,
        domain: impl Into<String>,
        value: f64,
        relative_deadline: Duration,
        operation: impl FnOnce() + Send + 'static,
    ) -> Result<(), MathError> {
        if !value.is_finite() || value < 0.0 {
            return Err(MathError::Scheduler(format!(
                "task value must be finite and non-negative, got {value}"
            )));
        }
        let id = {
            let mut counter = self.counter.lock().expect("scheduler counter poisoned");
            *counter += 1;
            *counter
        };
        let task = UtilityTask {
            name: name.into(),
            domain: domain.into(),
            value,
            deadline: Instant::now() + relative_deadline,
            created_at: Instant::now(),
            id,
        };
        let label = task.name.clone();
        let domain_label = task.domain.clone();
        self
            .tasks
            .lock()
            .expect("scheduler tasks poisoned")
            .push((task, Box::new(operation)));
        self.notify.notify_waiters();
        debug!(
            "[StochasticScheduler] scheduled '{}' for domain '{}' (deadline {:.2}s)",
            label,
            domain_label,
            relative_deadline.as_secs_f64()
        );
        Ok(())
    }

    /// Start the stochastic worker.
    pub fn spawn(self: &Arc<Self>) -> SchedulerHandle {
        self.running.store(true, AtomicOrdering::Release);
        let running = Arc::clone(&self.running);
        let scheduler = Arc::clone(self);
        let stop = Arc::new(Notify::new());
        let stop_inner = Arc::clone(&stop);

        let task = tokio::spawn(async move {
            info!("[StochasticScheduler] worker started");
            let mut rng: StdRng = match scheduler.seed {
                Some(seed) => StdRng::seed_from_u64(seed),
                None => StdRng::from_os_rng(),
            };
            while running.load(AtomicOrdering::Acquire) {
                let queue_empty = scheduler
                    .tasks
                    .lock()
                    .map(|tasks| tasks.is_empty())
                    .unwrap_or(true);
                if queue_empty {
                    tokio::select! {
                        _ = stop_inner.notified() => break,
                        _ = tokio::time::sleep(Duration::from_secs(1)) => {}
                        _ = scheduler.notify.notified() => {}
                    }
                    continue;
                }
                let mut chosen: Option<(UtilityTask, TaskFn)> = None;
                {
                    let mut tasks = scheduler.tasks.lock().expect("scheduler tasks poisoned");
                    let now = Instant::now();
                    let mut best_index: Option<usize> = None;
                    let mut best_utility = f64::NEG_INFINITY;
                    let mut breakers = scheduler.breakers.lock().expect("breaker map poisoned");
                    let domain_mu = scheduler.domain_mu.lock().expect("domain mu poisoned");
                    for (index, (task, _)) in tasks.iter().enumerate() {
                        let breaker = breakers
                            .entry(task.domain.clone())
                            .or_insert_with(DomainCircuitBreaker::default);
                        if breaker.can_execute() {
                            let mu = domain_mu.get(&task.domain).copied().unwrap_or(0.5);
                            let utility = task.calculate_expected_utility(now, mu, 0.25, &mut rng, 50);
                            if utility > best_utility {
                                best_utility = utility;
                                best_index = Some(index);
                            }
                        }
                    }
                    if let Some(index) = best_index {
                        chosen = Some(tasks.remove(index));
                    }
                }

                match chosen {
                    Some((task, operation)) => {
                        let started = Instant::now();
                        let breaker_key = task.domain.clone();
                        let outcome = std::panic::catch_unwind(
                            std::panic::AssertUnwindSafe(operation),
                        );
                        let duration = started.elapsed().as_secs_f64();
                        let mut breakers = scheduler.breakers.lock().expect("breaker map poisoned");
                        let breaker = breakers
                            .entry(breaker_key.clone())
                            .or_insert_with(DomainCircuitBreaker::default);
                        if outcome.is_err() {
                            tracing::error!(
                                "[StochasticScheduler] task '{breaker_key}' panicked; recording failure"
                            );
                            breaker.record_failure();
                            continue;
                        }
                        breaker.record_success();
                        let mut domain_mu = scheduler.domain_mu.lock().expect("domain mu poisoned");
                        let previous = domain_mu.get(&breaker_key).copied().unwrap_or(0.5);
                        let log_duration = duration.max(0.001).ln();
                        domain_mu.insert(breaker_key, 0.9 * previous + 0.1 * log_duration);
                    }
                    None => {
                        tokio::select! {
                            _ = stop_inner.notified() => break,
                            _ = tokio::time::sleep(Duration::from_secs(1)) => {}
                            _ = scheduler.notify.notified() => {}
                        }
                    }
                }
            }
            info!("[StochasticScheduler] worker stopped");
        });

        SchedulerHandle {
            stop,
            running: Arc::clone(&self.running),
            task,
        }
    }

    /// Number of queued tasks.
    pub fn pending(&self) -> usize {
        self.tasks.lock().map(|tasks| tasks.len()).unwrap_or(0)
    }

    /// Record a failure for a domain, allowing the breaker to open.
    pub fn record_domain_failure(&self, domain: &str) {
        let mut breakers = self.breakers.lock().expect("breaker map poisoned");
        breakers
            .entry(domain.to_string())
            .or_insert_with(DomainCircuitBreaker::default)
            .record_failure();
        error!("[StochasticScheduler] recorded failure for domain {domain}");
    }
}
