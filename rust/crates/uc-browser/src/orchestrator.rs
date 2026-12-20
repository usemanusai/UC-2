//! Account run orchestration.
//!
//! Port of `check_accounts_logic` and the `run_account_checks` front half. The
//! reference processes accounts one at a time under an earliest-deadline-first
//! scheduler that gives premium/VIP logins the highest urgency, honours
//! pause/stop events between accounts, waits for the scheduler after each task,
//! and closes the browser between accounts unless a shared session is enabled.
//!
//! The browser itself is supplied by a [`AccountRunner`] so this module stays
//! independent of how a page is launched.

use std::future::Future;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use crate::account::{Account, CheckReport};

/// Seconds added per account position when computing the EDF deadline.
pub const DEADLINE_STEP: f64 = 5.0;

/// Deadline assigned to premium/VIP accounts.
pub const PREMIUM_DEADLINE: f64 = 1.0;

/// Priority assigned to premium/VIP accounts.
pub const PREMIUM_PRIORITY: u8 = 0;

/// Priority assigned to every other account.
pub const STANDARD_PRIORITY: u8 = 10;

/// Pause and stop switches shared with the caller.
#[derive(Debug, Clone, Default)]
pub struct RunControl {
    stop: Arc<AtomicBool>,
    pause: Arc<AtomicBool>,
}

impl RunControl {
    /// A control pair that is neither paused nor stopped.
    pub fn new() -> Self {
        Self::default()
    }

    /// Request a stop.
    pub fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
    }

    /// Request a pause.
    pub fn pause(&self) {
        self.pause.store(true, Ordering::SeqCst);
    }

    /// Clear a pause.
    pub fn resume(&self) {
        self.pause.store(false, Ordering::SeqCst);
    }

    /// True when a stop has been requested.
    pub fn stopped(&self) -> bool {
        self.stop.load(Ordering::SeqCst)
    }

    /// True while the run is paused.
    pub fn paused(&self) -> bool {
        self.pause.load(Ordering::SeqCst)
    }
}

/// Pacing knobs for a run.
#[derive(Debug, Clone, PartialEq)]
pub struct OrchestrationSettings {
    /// Pause-loop poll interval; the reference sleeps one second.
    pub pause_poll: Duration,
    /// Idle delay after each account; the reference sleeps two seconds.
    pub between_accounts: Duration,
    /// Base deadline for the first standard account.
    pub base_deadline: f64,
    /// Deadline increment per account position.
    pub deadline_step: f64,
    /// Whether premium/VIP logins jump the queue.
    pub prioritize_premium: bool,
}

impl Default for OrchestrationSettings {
    fn default() -> Self {
        Self {
            pause_poll: Duration::from_secs(1),
            between_accounts: Duration::from_secs(2),
            base_deadline: DEADLINE_STEP,
            deadline_step: DEADLINE_STEP,
            prioritize_premium: true,
        }
    }
}

/// True when a login looks like a premium/VIP account.
pub fn is_premium(email: &str) -> bool {
    let lowered = email.to_lowercase();
    lowered.contains("vip") || lowered.contains("premium")
}

/// One scheduled account.
#[derive(Debug, Clone, PartialEq)]
pub struct ScheduledAccount {
    /// 1-based position in the input list.
    pub index: usize,
    /// Account to check.
    pub account: Account,
    /// Relative deadline in seconds.
    pub deadline: f64,
    /// Scheduling priority; lower runs first.
    pub priority: u8,
}

/// Build the earliest-deadline-first schedule for `accounts`.
///
/// Premium/VIP logins get priority 0 and a one-second deadline; every other
/// account gets priority 10 and `base + index * step` seconds.
pub fn plan_schedule(
    accounts: &[Account],
    settings: &OrchestrationSettings,
) -> Vec<ScheduledAccount> {
    let mut plan: Vec<ScheduledAccount> = accounts
        .iter()
        .enumerate()
        .map(|(position, account)| {
            let index = position + 1;
            let premium = settings.prioritize_premium && is_premium(&account.email);
            ScheduledAccount {
                index,
                account: account.clone(),
                deadline: if premium {
                    PREMIUM_DEADLINE
                } else {
                    settings.base_deadline + (index as f64) * settings.deadline_step
                },
                priority: if premium {
                    PREMIUM_PRIORITY
                } else {
                    STANDARD_PRIORITY
                },
            }
        })
        .collect();
    plan.sort_by(|left, right| {
        left.priority
            .cmp(&right.priority)
            .then_with(|| {
                left.deadline
                    .partial_cmp(&right.deadline)
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .then_with(|| left.index.cmp(&right.index))
    });
    plan
}

/// Runs one account and reports its verdict.
pub trait AccountRunner {
    /// Check `account`, the `index`-th of `total`.
    fn run(
        &mut self,
        account: &Account,
        index: usize,
        total: usize,
    ) -> impl Future<Output = CheckReport>;
}

/// Receives run progress.
pub trait ProgressReporter {
    /// An account is starting.
    fn started(&mut self, scheduled: &ScheduledAccount, total: usize);
    /// An account finished.
    fn finished(&mut self, scheduled: &ScheduledAccount, report: &CheckReport);
    /// An account was skipped because it was already checked.
    fn skipped(&mut self, scheduled: &ScheduledAccount);
    /// The run is paused and waiting.
    fn paused(&mut self);
    /// A stop request ended the run early.
    fn stopped(&mut self, remaining: usize);
}

/// A reporter that discards everything, for library use.
#[derive(Debug, Clone, Copy, Default)]
pub struct SilentReporter;

impl ProgressReporter for SilentReporter {
    fn started(&mut self, _scheduled: &ScheduledAccount, _total: usize) {}
    fn finished(&mut self, _scheduled: &ScheduledAccount, _report: &CheckReport) {}
    fn skipped(&mut self, _scheduled: &ScheduledAccount) {}
    fn paused(&mut self) {}
    fn stopped(&mut self, _remaining: usize) {}
}

/// What a run produced.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RunSummary {
    /// Every checked account with its report, in completion order.
    pub results: Vec<(Account, CheckReport)>,
    /// Accounts skipped because they were already checked.
    pub skipped: usize,
    /// Whether a stop request ended the run early.
    pub stopped: bool,
}

impl RunSummary {
    /// Number of accounts whose login succeeded.
    pub fn valid(&self) -> usize {
        self.results
            .iter()
            .filter(|(_, report)| report.verdict.is_valid())
            .count()
    }
}

/// Run every account in earliest-deadline-first order.
///
/// `already_checked` decides whether an account is skipped, mirroring the
/// reference's pre-run filter. Pausing waits (`pause_poll` at a time) until the
/// caller resumes or stops; stopping ends the run immediately.
pub async fn run_account_checks<R, P, F>(
    runner: &mut R,
    accounts: &[Account],
    settings: &OrchestrationSettings,
    control: &RunControl,
    reporter: &mut P,
    mut already_checked: F,
) -> RunSummary
where
    R: AccountRunner,
    P: ProgressReporter,
    F: FnMut(&Account) -> bool,
{
    let plan = plan_schedule(accounts, settings);
    let total = plan.len();
    let mut summary = RunSummary::default();

    for (position, scheduled) in plan.iter().enumerate() {
        if control.stopped() {
            reporter.stopped(total - position);
            summary.stopped = true;
            return summary;
        }
        while control.paused() {
            reporter.paused();
            tokio::time::sleep(settings.pause_poll).await;
            if control.stopped() {
                reporter.stopped(total - position);
                summary.stopped = true;
                return summary;
            }
        }
        if already_checked(&scheduled.account) {
            reporter.skipped(scheduled);
            summary.skipped += 1;
            continue;
        }

        reporter.started(scheduled, total);
        let report = runner.run(&scheduled.account, scheduled.index, total).await;
        reporter.finished(scheduled, &report);
        summary.results.push((scheduled.account.clone(), report));

        if position + 1 < plan.len() && !settings.between_accounts.is_zero() {
            tokio::time::sleep(settings.between_accounts).await;
        }
    }
    summary
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::account::Verdict;
    use std::sync::atomic::AtomicUsize;

    struct StubRunner {
        order: Arc<std::sync::Mutex<Vec<String>>>,
        control: Option<RunControl>,
        stop_after: usize,
    }

    impl AccountRunner for StubRunner {
        async fn run(&mut self, account: &Account, index: usize, _total: usize) -> CheckReport {
            self.order
                .lock()
                .expect("order")
                .push(format!("{index}:{}", account.email));
            if let Some(control) = &self.control {
                if self.order.lock().expect("order").len() >= self.stop_after {
                    control.stop();
                }
            }
            CheckReport {
                verdict: Verdict::Valid,
                final_url: "https://app.test/home".to_string(),
                diagnostics: Vec::new(),
            }
        }
    }

    #[derive(Default)]
    struct CountingReporter {
        started: usize,
        finished: usize,
        skipped: usize,
        paused: usize,
        stopped: usize,
    }

    impl ProgressReporter for CountingReporter {
        fn started(&mut self, _scheduled: &ScheduledAccount, _total: usize) {
            self.started += 1;
        }
        fn finished(&mut self, _scheduled: &ScheduledAccount, _report: &CheckReport) {
            self.finished += 1;
        }
        fn skipped(&mut self, _scheduled: &ScheduledAccount) {
            self.skipped += 1;
        }
        fn paused(&mut self) {
            self.paused += 1;
        }
        fn stopped(&mut self, _remaining: usize) {
            self.stopped += 1;
        }
    }

    fn fast_settings() -> OrchestrationSettings {
        OrchestrationSettings {
            pause_poll: Duration::from_millis(1),
            between_accounts: Duration::ZERO,
            ..OrchestrationSettings::default()
        }
    }

    #[test]
    fn premium_accounts_get_the_first_deadline_and_priority() {
        let accounts = vec![
            Account::new("a@test.dev", "x"),
            Account::new("vip@test.dev", "x"),
            Account::new("Premium@test.dev", "x"),
        ];
        let plan = plan_schedule(&accounts, &OrchestrationSettings::default());
        assert_eq!(plan[0].account.email, "vip@test.dev");
        assert_eq!(plan[0].priority, PREMIUM_PRIORITY);
        assert_eq!(plan[0].deadline, PREMIUM_DEADLINE);
        assert_eq!(plan[1].account.email, "Premium@test.dev");
        assert_eq!(plan[2].account.email, "a@test.dev");
        assert_eq!(plan[2].priority, STANDARD_PRIORITY);
        assert_eq!(plan[2].index, 1);
        assert_eq!(plan[2].deadline, 5.0 + 1.0 * 5.0);
    }

    #[tokio::test]
    async fn runs_every_account_in_schedule_order() {
        let accounts = vec![
            Account::new("a@test.dev", "x"),
            Account::new("vip@test.dev", "x"),
        ];
        let order = Arc::new(std::sync::Mutex::new(Vec::new()));
        let mut runner = StubRunner {
            order: Arc::clone(&order),
            control: None,
            stop_after: usize::MAX,
        };
        let mut reporter = CountingReporter::default();
        let summary = run_account_checks(
            &mut runner,
            &accounts,
            &fast_settings(),
            &RunControl::new(),
            &mut reporter,
            |_| false,
        )
        .await;
        assert_eq!(summary.results.len(), 2);
        assert_eq!(summary.valid(), 2);
        assert_eq!(
            *order.lock().expect("order"),
            vec!["2:vip@test.dev".to_string(), "1:a@test.dev".to_string()]
        );
        assert_eq!(reporter.started, 2);
        assert_eq!(reporter.finished, 2);
    }

    #[tokio::test]
    async fn skipped_accounts_are_not_run() {
        let accounts = vec![
            Account::new("done@test.dev", "x"),
            Account::new("new@test.dev", "x"),
        ];
        let order = Arc::new(std::sync::Mutex::new(Vec::new()));
        let mut runner = StubRunner {
            order: Arc::clone(&order),
            control: None,
            stop_after: usize::MAX,
        };
        let mut reporter = CountingReporter::default();
        let summary = run_account_checks(
            &mut runner,
            &accounts,
            &fast_settings(),
            &RunControl::new(),
            &mut reporter,
            |account| account.email == "done@test.dev",
        )
        .await;
        assert_eq!(summary.skipped, 1);
        assert_eq!(summary.results.len(), 1);
        assert_eq!(reporter.skipped, 1);
        assert_eq!(order.lock().expect("order").len(), 1);
    }

    #[tokio::test]
    async fn stop_ends_the_run_between_accounts() {
        let accounts: Vec<Account> = (0..4)
            .map(|index| Account::new(format!("u{index}@test.dev"), "x"))
            .collect();
        let control = RunControl::new();
        let order = Arc::new(std::sync::Mutex::new(Vec::new()));
        let mut runner = StubRunner {
            order: Arc::clone(&order),
            control: Some(control.clone()),
            stop_after: 2,
        };
        let mut reporter = CountingReporter::default();
        let summary = run_account_checks(
            &mut runner,
            &accounts,
            &fast_settings(),
            &control,
            &mut reporter,
            |_| false,
        )
        .await;
        assert!(summary.stopped);
        assert_eq!(summary.results.len(), 2);
        assert_eq!(reporter.stopped, 1);
    }

    #[tokio::test]
    async fn pause_holds_until_resume() {
        let accounts = vec![Account::new("a@test.dev", "x")];
        let control = RunControl::new();
        control.pause();
        let order = Arc::new(std::sync::Mutex::new(Vec::new()));
        let mut runner = StubRunner {
            order: Arc::clone(&order),
            control: None,
            stop_after: usize::MAX,
        };
        let mut reporter = CountingReporter::default();
        let resumed = control.clone();
        let counter = Arc::new(AtomicUsize::new(0));
        let paused_seen = Arc::clone(&counter);
        tokio::spawn(async move {
            while paused_seen.load(Ordering::SeqCst) < 3 {
                if resumed.paused() {
                    paused_seen.fetch_add(1, Ordering::SeqCst);
                }
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
            resumed.resume();
        });
        let summary = run_account_checks(
            &mut runner,
            &accounts,
            &fast_settings(),
            &control,
            &mut reporter,
            |_| false,
        )
        .await;
        assert_eq!(summary.results.len(), 1);
        assert!(reporter.paused >= 1);
    }

    #[tokio::test]
    async fn stopping_while_paused_ends_the_run() {
        let accounts = vec![Account::new("a@test.dev", "x")];
        let control = RunControl::new();
        control.pause();
        let stopper = control.clone();
        let mut runner = StubRunner {
            order: Arc::new(std::sync::Mutex::new(Vec::new())),
            control: None,
            stop_after: usize::MAX,
        };
        let mut reporter = CountingReporter::default();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(5)).await;
            stopper.stop();
        });
        let summary = run_account_checks(
            &mut runner,
            &accounts,
            &fast_settings(),
            &control,
            &mut reporter,
            |_| false,
        )
        .await;
        assert!(summary.stopped);
        assert!(summary.results.is_empty());
    }
}
