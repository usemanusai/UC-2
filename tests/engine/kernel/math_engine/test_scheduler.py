"""Coverage for engine.kernel.math_engine.scheduler.

Three pieces are exercised for real: the EDF heap ordering and worker thread,
the LogNormal expected-utility estimate, and the per-domain circuit breaker that
keeps a failing endpoint out of the rotation.
"""

from __future__ import annotations

import heapq
import threading
import time

import numpy as np
import pytest

from engine.kernel.math_engine.scheduler import (
    DomainCircuitBreaker,
    EDFTask,
    EDFScheduler,
    StochasticUtilityScheduler,
    UtilityTask,
)

pytestmark = pytest.mark.unit


# ── EDF ordering ────────────────────────────────────────────────────────────


def test_tasks_order_by_deadline():
    early = EDFTask(deadline=10.0, name="early", fn=lambda: None)
    late = EDFTask(deadline=20.0, name="late", fn=lambda: None)

    assert early < late
    assert not late < early


def test_equal_deadlines_order_by_priority():
    low = EDFTask(deadline=10.0, name="low", fn=lambda: None, priority=5)
    high = EDFTask(deadline=10.0, name="high", fn=lambda: None, priority=1)

    assert high < low


def test_equal_deadline_and_priority_orders_by_creation_time():
    first = EDFTask(deadline=10.0, name="first", fn=lambda: None)
    second = EDFTask(deadline=10.0, name="second", fn=lambda: None)
    first.created_at = 1.0
    second.created_at = 2.0

    assert first < second


def test_task_keeps_its_callable_and_arguments():
    received = []
    task = EDFTask(deadline=1.0, name="t", fn=received.append, priority=0)

    task.fn("payload")

    assert received == ["payload"]


# ── EDF scheduler ───────────────────────────────────────────────────────────


def test_schedule_stores_the_task_in_deadline_order():
    scheduler = EDFScheduler()
    scheduler.schedule(30.0, "third", lambda: None)
    scheduler.schedule(10.0, "first", lambda: None)
    scheduler.schedule(20.0, "second", lambda: None)

    # A binary heap only guarantees that the root is the earliest deadline, so
    # the ordering contract is asserted by draining it.
    assert scheduler._heap[0].name == "first"
    drained = [heapq.heappop(scheduler._heap).name for _ in range(len(scheduler._heap))]
    assert drained == ["first", "second", "third"]


def test_worker_runs_a_due_task():
    done = threading.Event()
    scheduler = EDFScheduler()
    scheduler.schedule(0.0, "immediate", done.set)
    scheduler.start()
    try:
        assert done.wait(timeout=5)
    finally:
        scheduler.stop()


def test_worker_runs_tasks_in_deadline_order():
    order: list = []
    finished = threading.Event()

    def record(name):
        order.append(name)
        if len(order) == 3:
            finished.set()

    scheduler = EDFScheduler()
    scheduler.schedule(0.30, "c", record, "c")
    scheduler.schedule(0.05, "a", record, "a")
    scheduler.schedule(0.15, "b", record, "b")
    scheduler.start()
    try:
        assert finished.wait(timeout=6)
    finally:
        scheduler.stop()

    assert order == ["a", "b", "c"]


def test_a_failing_task_does_not_stop_the_worker():
    survivor = threading.Event()
    scheduler = EDFScheduler()
    scheduler.schedule(0.0, "explodes", lambda: (_ for _ in ()).throw(RuntimeError("boom")))
    scheduler.schedule(0.05, "survivor", survivor.set)
    scheduler.start()
    try:
        assert survivor.wait(timeout=5)
    finally:
        scheduler.stop()


def test_start_is_idempotent_and_stop_is_safe_before_start():
    scheduler = EDFScheduler()
    scheduler.stop()  # no thread yet

    scheduler.start()
    thread = scheduler._thread
    scheduler.start()

    assert scheduler._thread is thread
    scheduler.stop()
    assert thread is not None and not thread.is_alive()


def test_stop_before_a_task_is_due_does_not_run_it():
    ran = threading.Event()
    scheduler = EDFScheduler()
    scheduler.schedule(30.0, "far-future", ran.set)
    scheduler.start()
    scheduler.stop()

    assert not ran.is_set()


# ── Expected utility ────────────────────────────────────────────────────────


def test_utility_decays_with_lateness():
    now = 1000.0
    prompt = UtilityTask("p", "example.com", value=1.0, deadline=now + 1.0, fn=lambda: None)
    overdue = UtilityTask("o", "example.com", value=1.0, deadline=now - 500.0, fn=lambda: None)

    np.random.seed(7)
    prompt_utility = prompt.calculate_expected_utility(now)
    np.random.seed(7)
    overdue_utility = overdue.calculate_expected_utility(now)

    assert prompt_utility > overdue_utility
    assert 0.0 <= overdue_utility <= 1.0


def test_utility_scales_with_value():
    now = 1000.0
    low = UtilityTask("l", "d", value=1.0, deadline=now + 10.0, fn=lambda: None)
    high = UtilityTask("h", "d", value=10.0, deadline=now + 10.0, fn=lambda: None)

    np.random.seed(3)
    low_utility = low.calculate_expected_utility(now)
    np.random.seed(3)
    high_utility = high.calculate_expected_utility(now)

    assert high_utility == pytest.approx(low_utility * 10)


def test_zero_deadline_is_treated_as_no_lateness_penalty():
    task = UtilityTask("z", "d", value=2.0, deadline=0.0, fn=lambda: None)

    utility = task.calculate_expected_utility(now=1234.0)

    assert utility == pytest.approx(2.0)


# ── Circuit breaker ─────────────────────────────────────────────────────────


def test_breaker_opens_after_the_failure_threshold():
    breaker = DomainCircuitBreaker(failure_threshold=3)

    breaker.record_failure()
    breaker.record_failure()
    assert breaker.can_execute() is True

    breaker.record_failure()
    assert breaker.state == "OPEN"
    assert breaker.can_execute() is False


def test_success_closes_the_breaker_and_resets_the_counter():
    breaker = DomainCircuitBreaker(failure_threshold=2)
    breaker.record_failure()
    breaker.record_success()

    assert breaker.failures == 0
    assert breaker.state == "CLOSED"
    assert breaker.can_execute() is True


def test_breaker_moves_to_half_open_when_the_quarantine_expires():
    breaker = DomainCircuitBreaker(failure_threshold=1, quarantine_duration=0.05)
    breaker.record_failure()

    assert breaker.can_execute() is False
    time.sleep(0.08)

    assert breaker.can_execute() is True
    assert breaker.state == "HALF-OPEN"
    # Half-open admits traffic so a subsequent success can close it again.
    assert breaker.can_execute() is True


def test_half_open_success_returns_to_closed():
    breaker = DomainCircuitBreaker(failure_threshold=1, quarantine_duration=0.0)
    breaker.record_failure()
    assert breaker.can_execute() is True

    breaker.record_success()

    assert breaker.state == "CLOSED"


# ── Stochastic scheduler ────────────────────────────────────────────────────


def test_circuit_breakers_are_created_per_domain():
    scheduler = StochasticUtilityScheduler()

    first = scheduler.get_circuit_breaker("a.example")
    again = scheduler.get_circuit_breaker("a.example")
    other = scheduler.get_circuit_breaker("b.example")

    assert first is again
    assert first is not other


def test_stochastic_scheduler_runs_the_highest_utility_task_first():
    order: list = []
    finished = threading.Event()

    def record(name):
        order.append(name)
        if len(order) == 2:
            finished.set()

    scheduler = StochasticUtilityScheduler()
    scheduler.schedule("trivial", "b.example", 0.1, 60.0, record, "trivial")
    scheduler.schedule("urgent", "a.example", 10.0, 60.0, record, "urgent")
    scheduler.start()
    try:
        assert finished.wait(timeout=6)
    finally:
        scheduler.stop()

    assert order == ["urgent", "trivial"]


def test_failed_task_marks_its_domain_breaker():
    scheduler = StochasticUtilityScheduler()
    scheduler.get_circuit_breaker("bad.example").failure_threshold = 1
    done = threading.Event()

    def explode():
        done.set()
        raise RuntimeError("endpoint down")

    scheduler.schedule("fails", "bad.example", 5.0, 0.0, explode)
    scheduler.start()
    try:
        assert done.wait(timeout=5)
    finally:
        scheduler.stop()

    # The worker records the failure on the domain's breaker.
    deadline = time.time() + 3
    while time.time() < deadline and scheduler.get_circuit_breaker("bad.example").failures == 0:
        time.sleep(0.02)
    assert scheduler.get_circuit_breaker("bad.example").failures >= 1


def test_run_transitions_update_the_domain_latency_model():
    scheduler = StochasticUtilityScheduler()
    ran = threading.Event()
    reference = scheduler

    reference.schedule("quick", "d.example", 1.0, 0.0, ran.set)
    reference.start()
    try:
        assert ran.wait(timeout=5)
        deadline = time.time() + 3
        while time.time() < deadline and "d.example" not in reference._domain_mu:
            time.sleep(0.02)
    finally:
        reference.stop()

    assert "d.example" in reference._domain_mu
    assert reference._domain_sigma["d.example"] == pytest.approx(0.25)


def test_breaker_excludes_an_open_domain_from_selection():
    scheduler = StochasticUtilityScheduler()
    breaker = scheduler.get_circuit_breaker("blocked.example")
    breaker.failure_threshold = 1
    breaker.record_failure()

    healthy_ran = threading.Event()
    blocked_ran = threading.Event()
    scheduler.schedule("blocked", "blocked.example", 100.0, 0.0, blocked_ran.set)
    scheduler.schedule("healthy", "ok.example", 0.001, 0.0, healthy_ran.set)
    scheduler.start()
    try:
        assert healthy_ran.wait(timeout=5)
    finally:
        scheduler.stop()

    assert scheduler._tasks
    assert scheduler._tasks[0].name == "blocked"
    assert not blocked_ran.is_set()


def test_stochastic_start_and_stop_are_safe_to_repeat():
    scheduler = StochasticUtilityScheduler()
    scheduler.stop()
    scheduler.start()
    thread = scheduler._thread
    scheduler.start()
    scheduler.stop()

    assert thread is not None and not thread.is_alive()
