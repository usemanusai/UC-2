//! Lock-free distributed state management.
//!
//! Port of `engine/kernel/math_engine/state.py`: vector clocks for causal
//! ordering, an M/G/1 queue monitor for self-throttling, and a SQLite
//! coordinator that retries `BEGIN CONCURRENT` collisions with exponential
//! backoff and jitter.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use rand::Rng;
use rusqlite::Connection;

use crate::MathError;

/// Causal relationship between two vector clocks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClockOrder {
    /// Every component of A is ≤ B and at least one is strictly smaller.
    ABeforeB,
    /// Every component of B is ≤ A and at least one is strictly smaller.
    BBeforeA,
    /// Identical clocks.
    Equal,
    /// Neither dominates the other.
    Concurrent,
}

/// Vector clock for distributed causal ordering.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VectorClock {
    node_id: String,
    clock: HashMap<String, u64>,
}

impl VectorClock {
    /// Create a clock for `node_id`, seeded at zero for that node.
    pub fn new(node_id: impl Into<String>) -> Self {
        let node_id = node_id.into();
        Self {
            node_id: node_id.clone(),
            clock: HashMap::from([(node_id, 0)]),
        }
    }

    /// Create a clock from an existing serialised state.
    pub fn from_clock(node_id: impl Into<String>, clock: HashMap<String, u64>) -> Self {
        let node_id = node_id.into();
        let mut state = clock;
        state.entry(node_id.clone()).or_insert(0);
        Self {
            node_id,
            clock: state,
        }
    }

    /// Node that owns this clock.
    pub fn node_id(&self) -> &str {
        &self.node_id
    }

    /// Current logical counter for this node.
    pub fn local(&self) -> u64 {
        self.clock.get(&self.node_id).copied().unwrap_or(0)
    }

    /// Increment the local logical counter.
    pub fn increment(&mut self) {
        let entry = self.clock.entry(self.node_id.clone()).or_insert(0);
        *entry += 1;
    }

    /// Deep copy.
    pub fn clone_clock(&self) -> Self {
        Self {
            node_id: self.node_id.clone(),
            clock: self.clock.clone(),
        }
    }

    /// Merge another clock by element-wise maximum.
    pub fn update(&mut self, other: &HashMap<String, u64>) {
        for (node, value) in other {
            let entry = self.clock.entry(node.clone()).or_insert(0);
            if *value > *entry {
                *entry = *value;
            }
        }
        self.clock.entry(self.node_id.clone()).or_insert(0);
    }

    /// Serialise to a plain map.
    pub fn serialize(&self) -> HashMap<String, u64> {
        self.clock.clone()
    }

    /// Compare two serialised clocks.
    pub fn compare(a: &HashMap<String, u64>, b: &HashMap<String, u64>) -> ClockOrder {
        let mut a_less_or_equal = true;
        let mut b_less_or_equal = true;
        for key in a.keys().chain(b.keys()) {
            let left = a.get(key).copied().unwrap_or(0);
            let right = b.get(key).copied().unwrap_or(0);
            if left > right {
                a_less_or_equal = false;
            }
            if right > left {
                b_less_or_equal = false;
            }
        }
        match (a_less_or_equal, b_less_or_equal) {
            (true, true) => ClockOrder::Equal,
            (true, false) => ClockOrder::ABeforeB,
            (false, true) => ClockOrder::BBeforeA,
            (false, false) => ClockOrder::Concurrent,
        }
    }
}

/// M/G/1 queue monitor preventing concurrency latch-up.
#[derive(Debug, Clone)]
pub struct Mg1QueueMonitor {
    target_utilization: f64,
    arrival_times: VecDeque<Instant>,
    service_times: VecDeque<f64>,
    window_size: usize,
}

impl Default for Mg1QueueMonitor {
    fn default() -> Self {
        Self::new(0.80)
    }
}

impl Mg1QueueMonitor {
    /// Build a monitor targeting `target_utilization` (ρ).
    pub fn new(target_utilization: f64) -> Self {
        Self {
            target_utilization: target_utilization.clamp(0.05, 0.99),
            arrival_times: VecDeque::with_capacity(51),
            service_times: VecDeque::with_capacity(51),
            window_size: 50,
        }
    }

    /// Log an arrival timestamp.
    pub fn record_arrival(&mut self) {
        self.arrival_times.push_back(Instant::now());
        while self.arrival_times.len() > self.window_size {
            self.arrival_times.pop_front();
        }
    }

    /// Log a service duration in seconds.
    pub fn record_service(&mut self, duration: Duration) {
        self
            .service_times
            .push_back(duration.as_secs_f64().max(1e-9));
        while self.service_times.len() > self.window_size {
            self.service_times.pop_front();
        }
    }

    /// Current utilisation estimate λ/μ, or `None` while warming up.
    pub fn utilization(&self) -> Option<f64> {
        if self.arrival_times.len() < 5 || self.service_times.len() < 5 {
            return None;
        }
        let first = *self.arrival_times.front().expect("arrival window is non-empty");
        let last = *self.arrival_times.back().expect("arrival window is non-empty");
        let span = last.saturating_duration_since(first).as_secs_f64();
        if span <= 0.0 {
            return None;
        }
        let lambda = (self.arrival_times.len() - 1) as f64 / span;
        let mean_service = self.service_times.iter().sum::<f64>() / self.service_times.len() as f64;
        if mean_service <= 0.0 {
            return None;
        }
        let mu = 1.0 / mean_service;
        Some(lambda / mu)
    }

    /// Self-throttling backoff computed from the Pollaczek-Khinchine ratio.
    pub fn calculate_throttle_delay(&self) -> Duration {
        let Some(rho) = self.utilization() else {
            return Duration::ZERO;
        };
        if rho < self.target_utilization {
            return Duration::ZERO;
        }
        let mean_service =
            self.service_times.iter().sum::<f64>() / self.service_times.len() as f64;
        let overflow = rho - self.target_utilization;
        let delay = mean_service * (overflow / (1.0 - rho).max(0.01));
        Duration::from_secs_f64(delay.min(2.0))
    }
}

/// SQLite WAL coordinator with optimistic concurrent writes.
#[derive(Debug, Clone)]
pub struct LockFreeStateDb {
    db_path: PathBuf,
    monitor: Mg1QueueMonitor,
}

impl LockFreeStateDb {
    /// Initialise WAL mode and build the coordinator.
    ///
    /// No application tables are created: each caller owns its schema.
    pub fn new(db_path: impl AsRef<Path>) -> Result<Self, MathError> {
        let path = db_path.as_ref();
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| MathError::Io(format!("{}: {e}", parent.display())))?;
            }
        }
        let conn = Connection::open(path)
            .map_err(|e| MathError::Database(format!("open {}: {e}", path.display())))?;
        conn
            .execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL;")
            .map_err(|e| MathError::Database(format!("WAL initialisation failed: {e}")))?;
        conn
            .close()
            .map_err(|(_, e)| MathError::Database(format!("close after WAL init: {e}")))?;
        Ok(Self {
            db_path: path.to_path_buf(),
            monitor: Mg1QueueMonitor::default(),
        })
    }

    /// Database backing this coordinator.
    pub fn db_path(&self) -> &Path {
        &self.db_path
    }

    /// Queue monitor snapshot.
    pub fn monitor(&self) -> &Mg1QueueMonitor {
        &self.monitor
    }

    /// Execute a write closure under `BEGIN CONCURRENT`, retrying collisions.
    ///
    /// Backoff is `5 ms · 2^attempt` plus up to 10 ms of jitter, matching the
    /// Python scheduler, and the M/G/1 monitor may add up to 2 s of throttling
    /// before the first attempt.
    pub fn run_concurrent_write<T, F>(&mut self, write: F, max_retries: usize) -> Result<T, MathError>
    where
        F: FnMut(&Connection) -> Result<T, MathError>,
    {
        self.monitor.record_arrival();
        let throttle = self.monitor.calculate_throttle_delay();
        if throttle > Duration::ZERO {
            std::thread::sleep(throttle);
        }
        let started = Instant::now();
        let mut write = write;
        let attempts = max_retries.max(1);
        let mut rng = rand::rng();

        for attempt in 0..attempts {
            let conn = Connection::open_with_flags(
                &self.db_path,
                rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE
                    | rusqlite::OpenFlags::SQLITE_OPEN_CREATE
                    | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
            )
            .map_err(|e| MathError::Database(e.to_string()))?;
            conn.busy_timeout(Duration::from_secs(5))
                .map_err(|e| MathError::Database(e.to_string()))?;

            let concurrent = conn.execute_batch("BEGIN CONCURRENT;");
            if concurrent.is_err() {
                conn
                    .execute_batch("BEGIN;")
                    .map_err(|e| MathError::Database(e.to_string()))?;
            }

            match write(&conn) {
                Ok(value) => {
                    conn
                        .execute_batch("COMMIT;")
                        .map_err(|e| MathError::Database(e.to_string()))?;
                    let _ = conn.close();
                    self
                        .monitor
                        .record_service(Instant::now().saturating_duration_since(started));
                    return Ok(value);
                }
                Err(err) => {
                    let transient = match &err {
                        MathError::Database(message) => {
                            let lower = message.to_lowercase();
                            lower.contains("locked") || lower.contains("busy")
                        }
                        _ => false,
                    };
                    let _ = conn.execute_batch("ROLLBACK;");
                    let _ = conn.close();
                    if !transient {
                        return Err(err);
                    }
                    let base = 0.005 * 2f64.powi(attempt as i32);
                    let jitter = rng.random::<f64>() * 0.01;
                    std::thread::sleep(Duration::from_secs_f64(base + jitter));
                }
            }
        }
        Err(MathError::Database(
            "BEGIN CONCURRENT transaction failed: max retries exceeded".to_string(),
        ))
    }
}
