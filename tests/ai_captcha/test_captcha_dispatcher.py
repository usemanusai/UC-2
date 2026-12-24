"""Coverage for ai_captcha.captcha_dispatcher.

The dispatcher is the seam between the solve requests the validator issues and
the vendor clients, and it owns the telemetry that lands in CaptchaStatsManager.
Tests drive it with a real stats singleton backed by a temporary file.
"""

from __future__ import annotations

import json

import pytest

from ai_captcha import captcha_dispatcher
from ai_captcha.anticaptcha_api import AntiCaptchaAPI
from ai_captcha.capsolver_api import CapsolverAPI
from ai_captcha.captcha_dispatcher import CaptchaDispatcher, get_dispatcher
from ai_captcha.twocaptcha_api import TwoCaptchaAPI
from engine.registry import captcha_stats as stats_module

pytestmark = pytest.mark.filesystem


@pytest.fixture(autouse=True)
def _isolate_stats(monkeypatch, tmp_path):
    """Point the stats singleton at a sandbox file for the duration of a test."""
    original = stats_module.CaptchaStatsManager._instance
    stats_module.CaptchaStatsManager._instance = None
    yield
    if stats_module.CaptchaStatsManager._instance is not None:
        stats_module.CaptchaStatsManager._instance._filepath = str(tmp_path / "discarded.json")
    stats_module.CaptchaStatsManager._instance = original


@pytest.fixture()
def stats(tmp_path):
    return stats_module.CaptchaStatsManager(str(tmp_path / "captcha_stats.json"))


# ── Routing ──────────────────────────────────────────────────────────────────


@pytest.mark.unit
@pytest.mark.parametrize(
    "service, expected",
    [
        ("capsolver", CapsolverAPI),
        ("2captcha", TwoCaptchaAPI),
        ("anticaptcha", AntiCaptchaAPI),
    ],
)
def test_service_selection_builds_the_matching_client(service, expected):
    dispatcher = CaptchaDispatcher(service, "key")

    assert isinstance(dispatcher.api, expected)
    assert dispatcher.api.api_key == "key"
    dispatcher.api.close()


@pytest.mark.unit
def test_unknown_service_has_no_client_and_solves_to_none(caplog):
    import logging

    with caplog.at_level(logging.WARNING, logger="ai_captcha.captcha_dispatcher"):
        dispatcher = CaptchaDispatcher("not-a-service", "key")

    assert dispatcher.api is None
    assert "Unknown service" in caplog.text
    assert dispatcher.solve("ImageToTextTask") is None


@pytest.mark.unit
@pytest.mark.parametrize(
    "name, value",
    [
        ("TYPE_6CHAR", "6char_alphanum"),
        ("TYPE_TEXT", "text_variable"),
        ("TYPE_MATH", "math_captcha"),
        ("TYPE_IMG_SELECT", "image_select"),
        ("TYPE_AUDIO", "audio_captcha"),
        ("TYPE_RECAPTCHA", "recaptcha_v2"),
        ("TYPE_HCAPTCHA", "hcaptcha"),
        ("TYPE_AUTO", "auto"),
    ],
)
def test_task_type_constants_are_stable(name, value):
    assert getattr(captcha_dispatcher, name) == value


# ── Telemetry ───────────────────────────────────────────────────────────────


def test_successful_solve_records_request_and_success(stats):
    dispatcher = CaptchaDispatcher("capsolver", "key")
    dispatcher.api = _RecordingClient("token")

    assert dispatcher.solve("ImageToTextTask", body="b64") == "token"

    recorded = stats.get_stats()
    assert recorded["total_requests"] == 1
    assert recorded["successful_solves"] == 1
    assert recorded["failed_solves"] == 0
    service = recorded["service_stats"]["capsolver"]
    assert service["requests"] == 1
    assert service["successes"] == 1
    assert service["failures"] == 0
    assert service["total_time"] >= 0


def test_failed_solve_records_request_and_failure(stats):
    dispatcher = CaptchaDispatcher("2captcha", "key")
    dispatcher.api = _RecordingClient(None)

    assert dispatcher.solve("HCaptchaTaskProxyless") is None

    recorded = stats.get_stats()
    assert recorded["total_requests"] == 1
    assert recorded["failed_solves"] == 1
    assert recorded["service_stats"]["2captcha"]["failures"] == 1


def test_client_exception_is_contained_and_recorded_as_failure(stats):
    dispatcher = CaptchaDispatcher("anticaptcha", "key")
    dispatcher.api = _RecordingClient(raises=RuntimeError("socket closed"))

    assert dispatcher.solve("ImageToTextTask") is None

    recorded = stats.get_stats()
    assert recorded["failed_solves"] == 1
    assert recorded["successful_solves"] == 0


def test_kwargs_are_forwarded_verbatim():
    dispatcher = CaptchaDispatcher("capsolver", "key")
    recorder = _RecordingClient("ok")
    dispatcher.api = recorder

    dispatcher.solve("ImageToTextTask", body="payload", websiteURL="https://example.com")

    assert recorder.calls == [("ImageToTextTask", {"body": "payload", "websiteURL": "https://example.com"})]


def test_stats_are_persisted_to_disk(stats, tmp_path):
    dispatcher = CaptchaDispatcher("capsolver", "key")
    dispatcher.api = _RecordingClient("token")
    dispatcher.solve("ImageToTextTask")

    document = json.loads((tmp_path / "captcha_stats.json").read_text(encoding="utf-8"))
    assert document["service_stats"]["capsolver"]["successes"] == 1


def test_missing_stats_layer_does_not_break_solving(monkeypatch):
    dispatcher = CaptchaDispatcher("capsolver", "key")
    dispatcher.api = _RecordingClient("token")
    monkeypatch.setattr(dispatcher, "_get_stats", lambda: None)

    assert dispatcher.solve("ImageToTextTask") == "token"


def test_stats_failure_is_swallowed(monkeypatch):
    class ExplodingStats:
        def record_request(self, service):
            raise RuntimeError("disk full")

        def record_success(self, service, duration):
            raise RuntimeError("disk full")

        def record_failure(self, service, duration):
            raise RuntimeError("disk full")

    dispatcher = CaptchaDispatcher("capsolver", "key")
    dispatcher.api = _RecordingClient("token")
    monkeypatch.setattr(dispatcher, "_get_stats", lambda: ExplodingStats())

    assert dispatcher.solve("ImageToTextTask") == "token"


# ── Factory ─────────────────────────────────────────────────────────────────


@pytest.mark.unit
def test_factory_uses_the_first_key_from_a_list():
    dispatcher = get_dispatcher(api_keys=["first-key", "second-key"])

    assert isinstance(dispatcher, CaptchaDispatcher)
    assert dispatcher.api.api_key == "first-key"
    dispatcher.api.close()


@pytest.mark.unit
def test_factory_prefers_an_explicit_key_over_the_list():
    dispatcher = get_dispatcher(api_key="explicit", api_keys=["ignored"])

    assert dispatcher.api.api_key == "explicit"
    dispatcher.api.close()


@pytest.mark.unit
def test_factory_defaults_to_capsolver_with_no_key():
    dispatcher = get_dispatcher()

    assert dispatcher.service == "capsolver"
    assert dispatcher.api.api_key == ""
    dispatcher.api.close()


@pytest.mark.unit
def test_factory_honours_the_requested_service():
    dispatcher = get_dispatcher(service="2captcha", api_key="k")

    assert isinstance(dispatcher.api, TwoCaptchaAPI)
    dispatcher.api.close()


# ── Image CAPTCHAs: local OCR, proxy, vendor ────────────────────────────────


@pytest.fixture()
def tiers(monkeypatch):
    """Replace the two local tiers with recorders and return their call logs."""
    from ai_captcha import claude_proxy_bridge, ocr_engine

    log = {"local": [], "proxy": []}
    answers = {"local": None, "proxy": None}

    def fake_local(image_bytes, previous=()):
        log["local"].append((image_bytes, list(previous)))
        return answers["local"]

    def fake_proxy(image_bytes, **kwargs):
        log["proxy"].append((image_bytes, kwargs))
        return answers["proxy"]

    monkeypatch.setattr(ocr_engine, "read_captcha", fake_local)
    monkeypatch.setattr(claude_proxy_bridge, "solve_image_via_proxy", fake_proxy)
    return answers, log


def test_local_ocr_answers_before_any_network_call(tiers, stats):
    answers, log = tiers
    answers["local"] = "K7XQ2"
    dispatcher = CaptchaDispatcher("capsolver", "key", require_model=False)
    dispatcher.api = _RecordingClient("vendor-token")

    assert dispatcher.solve_image(b"png") == "K7XQ2"

    assert log["proxy"] == []
    assert dispatcher.api.calls == []
    assert stats.get_stats()["service_stats"]["local-ocr"]["successes"] == 1


def test_the_proxy_runs_when_the_local_tier_declines(tiers, stats):
    answers, log = tiers
    answers["proxy"] = "a9Bd4"
    dispatcher = CaptchaDispatcher("capsolver", "key", require_model=False)
    dispatcher.api = _RecordingClient("vendor-token")

    assert dispatcher.solve_image(b"png") == "a9Bd4"

    assert len(log["local"]) == 1
    assert len(log["proxy"]) == 1
    assert dispatcher.api.calls == []
    recorded = stats.get_stats()["service_stats"]
    assert recorded["local-ocr"]["failures"] == 1
    assert recorded["claude-proxy"]["successes"] == 1


def test_the_vendor_runs_last_and_receives_base64(tiers, stats):
    answers, log = tiers
    dispatcher = CaptchaDispatcher("2captcha", "key", require_model=False)
    dispatcher.api = _RecordingClient("vendor-token")

    assert dispatcher.solve_image(b"\x89PNG") == "vendor-token"

    task_type, kwargs = dispatcher.api.calls[0]
    assert task_type == "ImageToTextTask"
    assert kwargs["body"] == "iVBORw=="
    assert stats.get_stats()["service_stats"]["2captcha"]["successes"] == 1


def test_every_tier_declining_returns_none(tiers, stats):
    dispatcher = CaptchaDispatcher("capsolver", "key", require_model=False)
    dispatcher.api = _RecordingClient(None)

    assert dispatcher.solve_image(b"png") is None

    recorded = stats.get_stats()["service_stats"]
    assert recorded["local-ocr"]["failures"] == 1
    assert recorded["claude-proxy"]["failures"] == 1
    assert recorded["capsolver"]["failures"] == 1


def test_rejected_answers_reach_the_local_and_proxy_tiers(tiers):
    answers, log = tiers
    answers["proxy"] = "b8Yh5"
    dispatcher = CaptchaDispatcher("capsolver", "key", require_model=False)

    dispatcher.solve_image(b"png", previous_attempts=["K7XQ2", "a9Bd4"])

    assert log["local"][0][1] == ["K7XQ2", "a9Bd4"]
    assert log["proxy"][0][1]["previous"] == ["K7XQ2", "a9Bd4"]


def test_force_proxy_skips_the_local_tier(tiers):
    answers, log = tiers
    answers["proxy"] = "K7XQ2"
    dispatcher = get_dispatcher(service="capsolver", api_key="key", force_proxy=True)

    assert dispatcher.solve_image(b"png") == "K7XQ2"
    assert log["local"] == []


def test_the_vendor_tier_needs_a_key(tiers):
    dispatcher = CaptchaDispatcher("capsolver", "")
    dispatcher.api = _RecordingClient("vendor-token")

    assert dispatcher.solve_image(b"png") is None
    assert dispatcher.api.calls == []


def test_a_vendor_dict_answer_is_unwrapped(tiers):
    dispatcher = CaptchaDispatcher("capsolver", "key", require_model=False)
    dispatcher.api = _RecordingClient({"text": "mN4Tz"})

    assert dispatcher.solve_image(b"png") == "mN4Tz"


def test_a_raising_tier_does_not_stop_the_next_one(tiers, monkeypatch):
    from ai_captcha import ocr_engine

    def explode(image_bytes, previous=()):
        raise RuntimeError("engine crashed")

    monkeypatch.setattr(ocr_engine, "read_captcha", explode)
    answers, _log = tiers
    answers["proxy"] = "W4nQ7"
    dispatcher = CaptchaDispatcher("capsolver", "key", require_model=False)

    assert dispatcher.solve_image(b"png") == "W4nQ7"


def test_an_empty_image_is_not_sent_anywhere(tiers):
    answers, log = tiers
    dispatcher = CaptchaDispatcher("capsolver", "key")

    assert dispatcher.solve_image(b"") is None
    assert log["local"] == [] and log["proxy"] == []


class _RecordingClient:
    """Minimal client double used only to observe dispatcher plumbing."""

    def __init__(self, result="token", raises=None):
        self.result = result
        self.raises = raises
        self.calls = []

    def solve(self, task_type, **kwargs):
        self.calls.append((task_type, kwargs))
        if self.raises is not None:
            raise self.raises
        return self.result


# ── Warmup ──────────────────────────────────────────────────────────────────


@pytest.fixture()
def ocr_module(monkeypatch):
    """Replace the OCR engine module's probes with controllable stand-ins."""
    from ai_captcha import ocr_engine

    state = {"enabled": True, "available": True, "built": 0, "raises": None}

    class _Engine:
        def engine(self):
            state["built"] += 1
            if state["raises"] is not None:
                raise state["raises"]
            return object()

    monkeypatch.setattr(ocr_engine, "ocr_enabled", lambda: state["enabled"])
    monkeypatch.setattr(ocr_engine, "is_available", lambda: state["available"])
    monkeypatch.setattr(ocr_engine, "get_engine", lambda: _Engine())
    return state


def test_prewarm_builds_the_engine_once(ocr_module):
    dispatcher = CaptchaDispatcher("capsolver", "key")

    assert dispatcher.prewarm() is True
    assert ocr_module["built"] == 1


def test_prewarm_is_skipped_when_the_tier_is_off(ocr_module):
    dispatcher = CaptchaDispatcher("capsolver", "key", use_local_ocr=False)

    assert dispatcher.prewarm() is False
    assert ocr_module["built"] == 0


def test_prewarm_is_skipped_when_the_package_is_missing(ocr_module):
    ocr_module["available"] = False
    dispatcher = CaptchaDispatcher("capsolver", "key")

    assert dispatcher.prewarm() is False
    assert ocr_module["built"] == 0


def test_prewarm_is_skipped_when_the_tier_is_disabled_by_env(ocr_module):
    ocr_module["enabled"] = False
    dispatcher = CaptchaDispatcher("capsolver", "key")

    assert dispatcher.prewarm() is False
    assert ocr_module["built"] == 0


def test_a_failing_prewarm_is_reported_not_raised(ocr_module):
    ocr_module["raises"] = RuntimeError("model files missing")
    dispatcher = CaptchaDispatcher("capsolver", "key")

    assert dispatcher.prewarm() is False
