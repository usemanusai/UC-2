//! Coverage for `uc_math::scheduler`.
//!
//! The worker runs on the Tokio runtime, so every case drives the real
//! scheduler: deadline ordering, the deadline-over-priority precedence, panic
//! isolation, late arrivals, and shutdown. `EdfTask` fields are private and
//! `schedule` takes a relative deadline, so ordering is observed through
//! execution order rather than by constructing tasks with equal deadlines.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use uc_math::scheduler::EdfScheduler;

/// Wait until `condition` holds or `budget` elapses.
async fn wait_until(budget: Duration, mut condition: impl FnMut() -> bool) -> bool {
    let deadline = tokio::time::Instant::now() + budget;
    while tokio::time::Instant::now() < deadline {
        if condition() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    condition()
}

// ── Scheduling bookkeeping ─────────────────────────────────────────────────

#[tokio::test]
async fn schedule_returns_the_absolute_deadline() {
    let scheduler = EdfScheduler::new();
    let before = std::time::Instant::now();

    let deadline = scheduler.schedule(Duration::from_millis(50), "noop", 0, || {});

    assert!(deadline >= before + Duration::from_millis(50));
    assert!(deadline <= std::time::Instant::now() + Duration::from_millis(50));
    assert_eq!(scheduler.pending(), 1);
}

#[tokio::test]
async fn pending_tracks_the_queue_size() {
    let scheduler = EdfScheduler::new();
    assert_eq!(scheduler.pending(), 0);

    scheduler.schedule(Duration::from_secs(30), "a", 0, || {});
    scheduler.schedule(Duration::from_secs(30), "b", 0, || {});
    assert_eq!(scheduler.pending(), 2);
}

#[tokio::test]
async fn a_default_scheduler_is_idle() {
    let scheduler = EdfScheduler::default();

    assert_eq!(scheduler.pending(), 0);
}

// ── Execution ──────────────────────────────────────────────────────────────

#[tokio::test]
async fn the_worker_runs_a_due_task() {
    let hits = Arc::new(AtomicUsize::new(0));
    let scheduler = Arc::new(EdfScheduler::new());
    let counter = Arc::clone(&hits);

    let handle = Arc::clone(&scheduler).spawn();
    scheduler.schedule(Duration::from_millis(0), "immediate", 0, move || {
        counter.fetch_add(1, Ordering::SeqCst);
    });

    let ran = wait_until(Duration::from_secs(5), || hits.load(Ordering::SeqCst) == 1).await;
    handle.stop().await;

    assert!(ran, "the scheduled task never ran");
}

#[tokio::test]
async fn tasks_run_in_deadline_order() {
    let order = Arc::new(Mutex::new(Vec::new()));
    let scheduler = Arc::new(EdfScheduler::new());

    for (delay_ms, label) in [(120u64, "third"), (20, "first"), (70, "second")] {
        let log = Arc::clone(&order);
        scheduler.schedule(Duration::from_millis(delay_ms), label, 0, move || {
            log.lock().expect("order log").push(label);
        });
    }

    let handle = Arc::clone(&scheduler).spawn();
    let finished = wait_until(Duration::from_secs(5), || {
        order.lock().map(|log| log.len() == 3).unwrap_or(false)
    })
    .await;
    handle.stop().await;

    assert!(finished);
    assert_eq!(
        *order.lock().expect("order log"),
        vec!["first", "second", "third"]
    );
}

#[tokio::test]
async fn an_earlier_deadline_outranks_a_better_priority() {
    // `schedule` takes a *relative* deadline, so two tasks can never share an
    // absolute instant through the public API; priority only ever breaks a tie
    // that a caller cannot construct. What is observable — and what callers rely
    // on — is that earliest-deadline-first dominates the tie-breaker, so a task
    // with a worse priority but an earlier deadline still runs first.
    let order = Arc::new(Mutex::new(Vec::new()));
    let scheduler = Arc::new(EdfScheduler::new());

    let urgent_log = Arc::clone(&order);
    scheduler.schedule(Duration::from_millis(20), "urgent", 5, move || {
        urgent_log.lock().expect("order log").push("urgent");
    });
    let relaxed_log = Arc::clone(&order);
    scheduler.schedule(Duration::from_millis(140), "relaxed", 0, move || {
        relaxed_log.lock().expect("order log").push("relaxed");
    });

    let handle = Arc::clone(&scheduler).spawn();
    let finished = wait_until(Duration::from_secs(5), || {
        order.lock().map(|log| log.len() == 2).unwrap_or(false)
    })
    .await;
    handle.stop().await;

    assert!(finished);
    assert_eq!(*order.lock().expect("order log"), vec!["urgent", "relaxed"]);
}

#[tokio::test]
async fn a_panicking_task_does_not_stop_the_worker() {
    let survivor = Arc::new(AtomicUsize::new(0));
    let scheduler = Arc::new(EdfScheduler::new());

    scheduler.schedule(Duration::from_millis(0), "explodes", 0, || {
        panic!("task panicked on purpose");
    });
    let counter = Arc::clone(&survivor);
    scheduler.schedule(Duration::from_millis(40), "survivor", 0, move || {
        counter.fetch_add(1, Ordering::SeqCst);
    });

    let handle = Arc::clone(&scheduler).spawn();
    let ran = wait_until(Duration::from_secs(5), || {
        survivor.load(Ordering::SeqCst) == 1
    })
    .await;
    handle.stop().await;

    assert!(ran, "the worker died with the panicking task");
}

#[tokio::test]
async fn the_worker_picks_up_a_task_scheduled_after_it_started() {
    let hits = Arc::new(AtomicUsize::new(0));
    let scheduler = Arc::new(EdfScheduler::new());
    let handle = Arc::clone(&scheduler).spawn();

    tokio::time::sleep(Duration::from_millis(30)).await;
    let counter = Arc::clone(&hits);
    scheduler.schedule(Duration::from_millis(0), "late arrival", 0, move || {
        counter.fetch_add(1, Ordering::SeqCst);
    });

    let ran = wait_until(Duration::from_secs(5), || hits.load(Ordering::SeqCst) == 1).await;
    handle.stop().await;

    assert!(ran);
}

#[tokio::test]
async fn stopping_before_a_deadline_skips_the_task() {
    let hits = Arc::new(AtomicUsize::new(0));
    let scheduler = Arc::new(EdfScheduler::new());
    let counter = Arc::clone(&hits);

    scheduler.schedule(Duration::from_secs(30), "far-future", 0, move || {
        counter.fetch_add(1, Ordering::SeqCst);
    });
    let handle = Arc::clone(&scheduler).spawn();
    handle.stop().await;

    assert_eq!(hits.load(Ordering::SeqCst), 0);
    // The task stays queued: stopping is not cancellation.
    assert_eq!(scheduler.pending(), 1);
}

#[tokio::test]
async fn scheduling_is_thread_safe() {
    let scheduler = Arc::new(EdfScheduler::new());
    let handles: Vec<_> = (0..8)
        .map(|index| {
            let scheduler = Arc::clone(&scheduler);
            tokio::spawn(async move {
                scheduler.schedule(Duration::from_secs(30), format!("task-{index}"), 0, || {});
            })
        })
        .collect();
    for handle in handles {
        handle.await.expect("join");
    }

    assert_eq!(scheduler.pending(), 8);
}
