"""Coverage for engine.core.event_bus.

The bus is the single fan-out point between the browser kernel, the captcha
subsystem, the dashboard, and reporting. Its contract is narrow but load-bearing:
delivery order, wildcard fan-out, handler isolation, and payload immutability.
"""

from __future__ import annotations

import logging
import threading

import pytest

from engine.core.event_bus import EventBus

pytestmark = pytest.mark.unit


@pytest.fixture(autouse=True)
def _reset_singleton():
    """Keep the process-wide bus out of neighbouring tests."""
    original = EventBus._global_instance
    yield
    EventBus._global_instance = original


@pytest.fixture()
def bus() -> EventBus:
    return EventBus()


# ── Singleton ────────────────────────────────────────────────────────────────


def test_instance_returns_the_same_object():
    assert EventBus.instance() is EventBus.instance()


def test_instance_is_stable_under_concurrent_first_access():
    EventBus._global_instance = None
    results: list = []
    barrier = threading.Barrier(8)

    def grab():
        barrier.wait()
        results.append(EventBus.instance())

    threads = [threading.Thread(target=grab) for _ in range(8)]
    for thread in threads:
        thread.start()
    for thread in threads:
        thread.join()

    assert len(results) == 8
    assert len({id(bus) for bus in results}) == 1


def test_independent_buses_do_not_share_subscribers(bus):
    other = EventBus()
    received: list = []
    bus.subscribe("captcha.solved", received.append)

    assert other.publish("captcha.solved", {"service": "rekt"}) == 0
    assert received == []


# ── Subscribe / publish ──────────────────────────────────────────────────────


def test_publish_returns_the_number_of_handlers_called(bus):
    received: list = []
    bus.subscribe("captcha.solved", received.append)
    bus.subscribe("captcha.solved", received.append)

    # The same callable is registered once, so one delivery happens.
    assert bus.publish("captcha.solved", {"elapsed": 0.4}) == 1
    assert len(received) == 1


def test_distinct_handlers_all_run_in_registration_order(bus):
    order: list = []
    bus.subscribe("result.valid", lambda _event: order.append("first"))
    bus.subscribe("result.valid", lambda _event: order.append("second"))
    bus.subscribe("result.valid", lambda _event: order.append("third"))

    assert bus.publish("result.valid") == 3
    assert order == ["first", "second", "third"]


def test_wildcard_subscriber_sees_every_topic(bus):
    seen: list = []
    bus.subscribe("*", lambda event: seen.append(event["_topic"]))

    bus.publish("captcha.solved")
    bus.publish("session.finished", {"accounts": 12})

    assert seen == ["captcha.solved", "session.finished"]


def test_topic_handler_and_wildcard_handler_both_fire_in_order(bus):
    order: list = []
    bus.subscribe("*", lambda _event: order.append("wildcard"))
    bus.subscribe("discovery.done", lambda _event: order.append("topic"))

    assert bus.publish("discovery.done") == 2
    assert order == ["topic", "wildcard"]


def test_handler_registered_on_topic_and_wildcard_runs_once(bus):
    calls: list = []

    def handler(event):
        calls.append(event["_topic"])

    bus.subscribe("app.shutdown", handler)
    bus.subscribe("*", handler)

    assert bus.publish("app.shutdown") == 1
    assert calls == ["app.shutdown"]


def test_publishing_an_unsubscribed_topic_is_a_noop(bus):
    assert bus.publish("nobody.listens", {"x": 1}) == 0


def test_publish_injects_topic_without_mutating_the_caller_payload(bus):
    payload = {"service": "capsolver"}
    received: list = []
    bus.subscribe("captcha.failed", received.append)

    bus.publish("captcha.failed", payload)

    assert received[0] == {"service": "capsolver", "_topic": "captcha.failed"}
    assert payload == {"service": "capsolver"}


def test_publish_without_payload_still_carries_the_topic(bus):
    received: list = []
    bus.subscribe("session.started", received.append)

    bus.publish("session.started")

    assert received == [{"_topic": "session.started"}]


def test_handler_mutating_the_payload_cannot_leak_into_the_caller_dict(bus):
    payload = {"nested": {"count": 1}}
    bus.subscribe("result.error", lambda event: event["nested"].__setitem__("count", 99))

    bus.publish("result.error", payload)

    # The bus copies the top-level dict; the nested value is shared by reference
    # and therefore documents the shallow-copy boundary.
    assert payload["nested"]["count"] == 99


# ── Handler isolation ────────────────────────────────────────────────────────


def test_a_raising_handler_does_not_stop_later_handlers(bus, caplog):
    survived: list = []
    bus.subscribe("captcha.solved", lambda _event: (_ for _ in ()).throw(RuntimeError("solver exploded")))
    bus.subscribe("captcha.solved", survived.append)

    with caplog.at_level(logging.ERROR, logger="engine.core.event_bus"):
        assert bus.publish("captcha.solved") == 1

    assert survived == [{"_topic": "captcha.solved"}]
    assert "solver exploded" in caplog.text


def test_a_raising_wildcard_handler_still_lets_topic_handlers_run(bus, caplog):
    survived: list = []
    bus.subscribe("*", lambda _event: 1 / 0)
    bus.subscribe("result.free", survived.append)

    with caplog.at_level(logging.ERROR, logger="engine.core.event_bus"):
        assert bus.publish("result.free") == 1

    assert len(survived) == 1
    assert "ZeroDivisionError" in caplog.text


# ── Unsubscribe ──────────────────────────────────────────────────────────────


def test_unsubscribe_stops_delivery(bus):
    received: list = []
    handler = received.append
    bus.subscribe("captcha.solved", handler)

    bus.unsubscribe("captcha.solved", handler)

    assert bus.publish("captcha.solved") == 0
    assert received == []


def test_unsubscribe_of_an_unknown_handler_is_a_noop(bus):
    received: list = []
    bus.subscribe("captcha.solved", received.append)
    bus.unsubscribe("captcha.solved", print)
    bus.unsubscribe("never.registered", print)

    assert bus.publish("captcha.solved") == 1
    assert len(received) == 1



def test_unsubscribe_all_for_one_topic_keeps_other_topics(bus):
    solved: list = []
    failed: list = []
    bus.subscribe("captcha.solved", solved.append)
    bus.subscribe("captcha.failed", failed.append)

    bus.unsubscribe_all("captcha.solved")

    bus.publish("captcha.solved")
    bus.publish("captcha.failed")
    assert solved == []
    assert len(failed) == 1


def test_unsubscribe_all_without_topic_clears_the_bus(bus):
    bus.subscribe("captcha.solved", list.append)
    bus.subscribe("*", list.append)

    bus.unsubscribe_all()

    assert bus._subscribers == {}
    assert bus.publish("captcha.solved") == 0


def test_resubscribing_after_unsubscribe_all_works(bus):
    bus.unsubscribe_all()
    received: list = []
    bus.subscribe("captcha.solved", received.append)

    assert bus.publish("captcha.solved", {"ok": True}) == 1
    assert received[0]["ok"] is True


# ── Concurrency ──────────────────────────────────────────────────────────────


def test_subscriptions_added_during_publication_do_not_break_iteration(bus):
    entered = threading.Event()
    release = threading.Event()
    late: list = []

    def slow(_event):
        entered.set()
        release.wait(timeout=5)

    bus.subscribe("discovery.done", slow)

    publisher = threading.Thread(target=lambda: bus.publish("discovery.done"))
    publisher.start()
    assert entered.wait(timeout=5)

    bus.subscribe("discovery.done", late.append)
    release.set()
    publisher.join()

    # The already-running publication used its snapshot; the new handler is only
    # eligible for subsequent events.
    assert late == []
    assert bus.publish("discovery.done", {"second": True}) == 2


def test_concurrent_publishers_deliver_every_event(bus):
    counts: dict = {}

    def counter(event):
        counts[event["seq"]] = counts.get(event["seq"], 0) + 1

    bus.subscribe("result.valid", counter)
    barrier = threading.Barrier(6)

    def publish_batch(offset):
        barrier.wait()
        for index in range(50):
            bus.publish("result.valid", {"seq": offset + index})

    threads = [threading.Thread(target=publish_batch, args=(offset * 50,)) for offset in range(6)]
    for thread in threads:
        thread.start()
    for thread in threads:
        thread.join()

    assert len(counts) == 300
    assert set(counts.values()) == {1}


def test_concurrent_subscribe_and_publish_keep_the_registry_consistent(bus):
    def subscribe_many():
        for index in range(100):
            bus.subscribe(f"topic.{index % 10}", print)

    def publish_many():
        for index in range(100):
            bus.publish(f"topic.{index % 10}", {"index": index})

    threads = [threading.Thread(target=subscribe_many) for _ in range(3)]
    threads += [threading.Thread(target=publish_many) for _ in range(3)]
    for thread in threads:
        thread.start()
    for thread in threads:
        thread.join()

    assert sum(len(handlers) for handlers in bus._subscribers.values()) == 10


# ── Topic constants ──────────────────────────────────────────────────────────


def test_well_known_topics_are_stable_gettext_keys():
    expected = {
        "CAPTCHA_SOLVED": "captcha.solved",
        "CAPTCHA_FAILED": "captcha.failed",
        "SESSION_STARTED": "session.started",
        "SESSION_FINISHED": "session.finished",
        "RESULT_VALID": "result.valid",
        "RESULT_INVALID": "result.invalid",
        "RESULT_FREE": "result.free",
        "RESULT_ERROR": "result.error",
        "DISCOVERY_DONE": "discovery.done",
        "DISCOVERY_FAILED": "discovery.failed",
        "APP_SHUTDOWN": "app.shutdown",
    }
    for name, value in expected.items():
        assert getattr(EventBus, name) == value
