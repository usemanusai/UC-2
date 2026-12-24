"""Coverage for the dispatcher's adjudication tier.

The tier sits between the free local engine and the unconstrained vision read,
and its contract is narrow: act only on the candidates the judge panel produced,
hand them to the model, and answer with the model's choice — never with a string
the panel did not propose. These tests pin that order, the telemetry label it
records under, and the fact that a declined adjudication still leaves the later
tiers reachable.
"""

from __future__ import annotations

import pytest

from ai_captcha import captcha_dispatcher
from ai_captcha.captcha_dispatcher import (
    SERVICE_CLAUDE_PROXY,
    SERVICE_LOCAL_OCR,
    SERVICE_LOCAL_OCR_ADJUDICATED,
    CaptchaDispatcher,
)
from ai_captcha.ocr_engine import OcrCandidate, OcrReading, PanelOutcome
from engine.registry import captcha_stats as stats_module

pytestmark = pytest.mark.filesystem


@pytest.fixture(autouse=True)
def _isolate_stats(tmp_path):
    original = stats_module.CaptchaStatsManager._instance
    stats_module.CaptchaStatsManager._instance = None
    yield
    if stats_module.CaptchaStatsManager._instance is not None:
        stats_module.CaptchaStatsManager._instance._filepath = str(tmp_path / "discarded.json")
    stats_module.CaptchaStatsManager._instance = original


@pytest.fixture()
def stats(tmp_path):
    return stats_module.CaptchaStatsManager(str(tmp_path / "captcha_stats.json"))


class _RecordingClient:
    """A vendor stand-in that records the calls it receives."""

    def __init__(self, answer):
        self.answer = answer
        self.calls = []

    def solve(self, task_type, **kwargs):
        self.calls.append((task_type, kwargs))
        return self.answer


def _candidate(text, weight=1.0, votes=1, score=0.7):
    return OcrCandidate(text=text, weight=weight, votes=votes, best_score=score, best_variant="bin")


@pytest.fixture()
def tiers(monkeypatch):
    """Stand in for the local tier, the panel, adjudication, and the vision read."""
    from ai_captcha import claude_proxy_bridge, ocr_engine

    log = {"panel": [], "adjudicate": [], "vision": []}
    state = {"local": None, "outcome": None, "chosen": None, "vision": None}

    monkeypatch.setattr(ocr_engine, "read_captcha", lambda image, previous=(): state["local"])

    def fake_analyse(image, previous=()):
        log["panel"].append((image, list(previous)))
        return state["outcome"] or PanelOutcome(reading=None)

    monkeypatch.setattr(ocr_engine, "analyse_captcha", fake_analyse)

    def fake_adjudicate(image, candidates, **kwargs):
        log["adjudicate"].append((list(candidates), kwargs))
        return state["chosen"]

    monkeypatch.setattr(claude_proxy_bridge, "adjudicate_candidates", fake_adjudicate)
    monkeypatch.setattr(
        claude_proxy_bridge,
        "solve_image_via_proxy",
        lambda image, **kwargs: log["vision"].append(kwargs) or state["vision"],
    )
    return state, log


# ── Ordering ────────────────────────────────────────────────────────────────


def test_a_local_answer_stops_before_the_panel(tiers, stats):
    state, log = tiers
    state["local"] = "K7XQ2"
    dispatcher = CaptchaDispatcher("capsolver", "key", adjudicate=True, require_model=False)
    dispatcher.api = _RecordingClient("vendor-token")

    assert dispatcher.solve_image(b"png") == "K7XQ2"

    assert log["panel"] == []
    assert log["adjudicate"] == []
    assert log["vision"] == []


def test_the_panels_candidates_are_handed_to_the_model(monkeypatch, tiers, stats):
    state, log = tiers
    state["outcome"] = PanelOutcome(
        reading=None, candidates=(_candidate("K7XQ2"), _candidate("6B5CJ")), share=0.4
    )
    state["chosen"] = "6B5CJ"
    dispatcher = CaptchaDispatcher(
        "capsolver",
        "key",
        adjudicate=True,
        require_model=False,
        proxy_model="vision-x",
        proxy_token="tok",
    )
    dispatcher.api = _RecordingClient("vendor-token")

    assert dispatcher.solve_image(b"png", previous_attempts=["a9Bd4"]) == "6B5CJ"

    candidates, kwargs = log["adjudicate"][0]
    assert candidates == ["K7XQ2", "6B5CJ"]
    assert kwargs["previous"] == ["a9Bd4"]
    assert kwargs["model"] == "vision-x"
    assert kwargs["auth_token"] == "tok"
    assert log["vision"] == []
    assert dispatcher.api.calls == []


def test_an_adjudicated_answer_is_recorded_under_its_own_label(tiers, stats):
    state, _log = tiers
    state["outcome"] = PanelOutcome(reading=None, candidates=(_candidate("K7XQ2"),), share=0.3)
    state["chosen"] = "K7XQ2"
    dispatcher = CaptchaDispatcher("capsolver", "key", adjudicate=True, require_model=False)

    assert dispatcher.solve_image(b"png") == "K7XQ2"

    recorded = stats.get_stats()["service_stats"]
    assert recorded[SERVICE_LOCAL_OCR]["failures"] == 1
    assert recorded[SERVICE_LOCAL_OCR_ADJUDICATED]["successes"] == 1
    assert SERVICE_CLAUDE_PROXY not in recorded


def test_a_declined_adjudication_still_reaches_the_vision_read(tiers, stats):
    state, log = tiers
    state["outcome"] = PanelOutcome(reading=None, candidates=(_candidate("K7XQ2"),), share=0.3)
    state["chosen"] = None
    state["vision"] = "b8Yh5"
    dispatcher = CaptchaDispatcher("capsolver", "key", adjudicate=True, require_model=False)

    assert dispatcher.solve_image(b"png") == "b8Yh5"

    assert len(log["adjudicate"]) == 1
    recorded = stats.get_stats()["service_stats"]
    assert recorded[SERVICE_LOCAL_OCR_ADJUDICATED]["failures"] == 1
    assert recorded[SERVICE_CLAUDE_PROXY]["successes"] == 1


def test_no_candidates_skips_adjudication_entirely(tiers, stats):
    state, log = tiers
    state["outcome"] = PanelOutcome(reading=None)
    state["vision"] = "b8Yh5"
    dispatcher = CaptchaDispatcher("capsolver", "key", adjudicate=True, require_model=False)

    assert dispatcher.solve_image(b"png") == "b8Yh5"

    assert log["adjudicate"] == []


def test_a_reading_the_panel_voted_is_used_without_the_model(tiers, stats):
    state, log = tiers
    state["outcome"] = PanelOutcome(
        reading=OcrReading(
            text="W4nQ7", score=0.93, variant="bin", mode="line", elapsed_ms=40.0, votes=3, share=0.8
        ),
        share=0.8,
    )
    dispatcher = CaptchaDispatcher("capsolver", "key", adjudicate=True, require_model=False)

    assert dispatcher.solve_image(b"png") == "W4nQ7"

    assert log["adjudicate"] == []
    assert log["vision"] == []


def test_a_broken_panel_falls_through_to_the_model(monkeypatch, tiers, stats):
    from ai_captcha import ocr_engine

    def explode(*_args, **_kwargs):
        raise RuntimeError("panel crashed")

    monkeypatch.setattr(ocr_engine, "analyse_captcha", explode)
    state, _log = tiers
    state["vision"] = "b8Yh5"
    dispatcher = CaptchaDispatcher("capsolver", "key", adjudicate=True, require_model=False)

    assert dispatcher.solve_image(b"png") == "b8Yh5"


def test_a_broken_adjudicator_falls_through_to_the_model(monkeypatch, tiers, stats):
    from ai_captcha import claude_proxy_bridge

    def explode(*_args, **_kwargs):
        raise RuntimeError("proxy crashed")

    monkeypatch.setattr(claude_proxy_bridge, "adjudicate_candidates", explode)
    state, _log = tiers
    state["outcome"] = PanelOutcome(reading=None, candidates=(_candidate("K7XQ2"),), share=0.3)
    state["vision"] = "b8Yh5"
    dispatcher = CaptchaDispatcher("capsolver", "key", adjudicate=True, require_model=False)

    assert dispatcher.solve_image(b"png") == "b8Yh5"


def test_force_proxy_skips_adjudication_as_well_as_the_local_tier(tiers, stats):
    from ai_captcha.captcha_dispatcher import get_dispatcher

    state, log = tiers
    state["outcome"] = PanelOutcome(reading=None, candidates=(_candidate("K7XQ2"),), share=0.3)
    state["vision"] = "K7XQ2"
    dispatcher = get_dispatcher(service="capsolver", api_key="key", force_proxy=True)

    assert dispatcher.solve_image(b"png") == "K7XQ2"

    assert log["panel"] == []
    assert log["adjudicate"] == []


def test_the_tier_label_is_stable():
    assert SERVICE_LOCAL_OCR == "local-ocr"
    assert SERVICE_LOCAL_OCR_ADJUDICATED == "local-ocr-adjudicated"
    assert captcha_dispatcher.SERVICE_LOCAL_OCR_ADJUDICATED == "local-ocr-adjudicated"
