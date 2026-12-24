"""Coverage for the strictest mode: an OCR answer typed only when a model agrees.

The panels are one engine looking at one image, so they can share a blind spot.
A model reading the image on its own is a different reader, and its agreement is
the only evidence the tier cannot manufacture for itself. These tests pin the
three outcomes — agreement types the answer, disagreement types nothing, and an
unreachable proxy types nothing either — because the last two are what make the
mode worth having.
"""

from __future__ import annotations

import json
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

import pytest

from ai_captcha import claude_proxy_bridge as bridge
from ai_captcha.captcha_dispatcher import (
    SERVICE_LOCAL_OCR,
    SERVICE_LOCAL_OCR_ADJUDICATED,
    CaptchaDispatcher,
)
from ai_captcha.claude_proxy_bridge import confirm_with_model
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


class _ChatServer:
    """A proxy stand-in that answers with a fixed completion."""

    def __init__(self, content="K7XQ2", status=200):
        self.content = content
        self.status = status
        self.requests = []
        self.headers = []
        server = self

        class Handler(BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"

            def do_POST(self):  # noqa: N802 - http.server API
                length = int(self.headers.get("Content-Length", "0"))
                server.headers.append(dict(self.headers))
                server.requests.append(json.loads(self.rfile.read(length) or b"{}"))
                body = json.dumps({"choices": [{"message": {"content": server.content}}]}).encode()
                self.send_response(server.status)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)

            def log_message(self, *_args):
                return

        self.httpd = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.thread = threading.Thread(target=self.httpd.serve_forever, daemon=True)

    def __enter__(self):
        self.thread.start()
        return self

    def __exit__(self, *_exc):
        self.httpd.shutdown()
        self.httpd.server_close()
        self.thread.join(timeout=5)

    @property
    def url(self) -> str:
        host, port = self.httpd.server_address[:2]
        return f"http://{host}:{port}"


# ── The confirmation call ───────────────────────────────────────────────────


@pytest.mark.unit
def test_an_agreeing_model_confirms():
    with _ChatServer("K7XQ2") as server:
        assert confirm_with_model(b"\x89PNG", "K7XQ2", base_url=server.url) is True


@pytest.mark.unit
def test_the_comparison_ignores_case_and_padding():
    with _ChatServer(" k7xq2 ") as server:
        assert confirm_with_model(b"\x89PNG", "K7XQ2", base_url=server.url) is True


@pytest.mark.unit
def test_a_disagreeing_model_does_not_confirm():
    with _ChatServer("6B5CJ") as server:
        assert confirm_with_model(b"\x89PNG", "K7XQ2", base_url=server.url) is False


@pytest.mark.unit
def test_an_unreachable_proxy_is_not_agreement():
    assert confirm_with_model(b"\x89PNG", "K7XQ2", base_url="http://127.0.0.1:9") is None


@pytest.mark.unit
def test_a_failed_status_is_not_agreement():
    with _ChatServer("K7XQ2", status=500) as server:
        assert confirm_with_model(b"\x89PNG", "K7XQ2", base_url=server.url) is None


@pytest.mark.unit
def test_an_empty_reply_is_not_agreement():
    with _ChatServer("   ") as server:
        assert confirm_with_model(b"\x89PNG", "K7XQ2", base_url=server.url) is None


@pytest.mark.unit
def test_nothing_to_confirm_means_no_call():
    with _ChatServer("K7XQ2") as server:
        assert confirm_with_model(b"\x89PNG", "", base_url=server.url) is None
        assert confirm_with_model(b"", "K7XQ2", base_url=server.url) is None

    assert server.requests == []


@pytest.mark.unit
def test_the_confirmation_uses_the_benchmarked_model_by_default():
    assert bridge._CONFIRM_DEFAULT_MODEL == "Hassim-Sellata/Qwen3.8-27B-OBLITERATED"
    with _ChatServer("K7XQ2") as server:
        assert confirm_with_model(b"\x89PNG", "K7XQ2", base_url=server.url) is True

    assert server.requests[0]["model"] == bridge._CONFIRM_DEFAULT_MODEL


@pytest.mark.unit
def test_the_confirmation_endpoint_and_token_can_be_pointed_elsewhere(monkeypatch):
    with _ChatServer("K7XQ2") as server:
        monkeypatch.setattr(bridge, "_CONFIRM_DEFAULT_URL", server.url)
        monkeypatch.setattr(bridge, "_CONFIRM_DEFAULT_TOKEN", "gateway-key")
        assert confirm_with_model(b"\x89PNG", "K7XQ2") is True

    assert server.headers[0]["Authorization"] == "Bearer gateway-key"


# ── The mode ────────────────────────────────────────────────────────────────


@pytest.fixture()
def tiers(monkeypatch):
    from ai_captcha import ocr_engine

    state = {"local": None, "agrees": None, "vision": None}
    log = {"confirm": [], "vision": []}

    monkeypatch.setattr(ocr_engine, "read_captcha", lambda image, previous=(): state["local"])

    def fake_confirm(image, expected, **kwargs):
        log["confirm"].append((expected, kwargs))
        return state["agrees"]

    monkeypatch.setattr(bridge, "confirm_with_model", fake_confirm)
    monkeypatch.setattr(
        bridge,
        "solve_image_via_proxy",
        lambda image, **kwargs: log["vision"].append(kwargs) or state["vision"],
    )
    return state, log


def test_a_confirmed_answer_is_typed(tiers, stats):
    state, log = tiers
    state["local"] = "K7XQ2"
    state["agrees"] = True
    dispatcher = CaptchaDispatcher("capsolver", "key", require_model=True)

    assert dispatcher.solve_image(b"png") == "K7XQ2"

    assert log["confirm"][0][0] == "K7XQ2"
    recorded = stats.get_stats()["service_stats"]
    assert recorded[SERVICE_LOCAL_OCR]["successes"] == 1
    assert recorded[SERVICE_LOCAL_OCR_ADJUDICATED]["successes"] == 1


def test_a_disagreeing_model_types_nothing_at_all(tiers, stats):
    state, log = tiers
    state["local"] = "K7XQ2"
    state["agrees"] = False
    state["vision"] = "a9Bd4"
    dispatcher = CaptchaDispatcher("capsolver", "key", require_model=True)

    assert dispatcher.solve_image(b"png") is None, "the blind read must not run either"
    assert log["vision"] == []
    assert stats.get_stats()["service_stats"][SERVICE_LOCAL_OCR_ADJUDICATED]["failures"] == 1


def test_an_unreachable_model_types_nothing_at_all(tiers, stats):
    state, _log = tiers
    state["local"] = "K7XQ2"
    state["agrees"] = None
    dispatcher = CaptchaDispatcher("capsolver", "key", require_model=True)

    assert dispatcher.solve_image(b"png") is None


def test_a_tier_with_no_answer_declines_without_asking(tiers, stats):
    state, log = tiers
    state["local"] = None
    dispatcher = CaptchaDispatcher("capsolver", "key", require_model=True)

    assert dispatcher.solve_image(b"png") is None
    assert log["confirm"] == []


def test_the_mode_is_on_by_default(monkeypatch):
    monkeypatch.delenv("UC_OCR_REQUIRE_MODEL", raising=False)

    assert CaptchaDispatcher("capsolver", "key").require_model is True


def test_the_mode_can_be_switched_off(monkeypatch):
    monkeypatch.setenv("UC_OCR_REQUIRE_MODEL", "0")

    assert CaptchaDispatcher("capsolver", "key").require_model is False


def test_the_mode_follows_the_environment(monkeypatch):
    monkeypatch.setenv("UC_OCR_REQUIRE_MODEL", "1")

    assert CaptchaDispatcher("capsolver", "key").require_model is True


def test_confirmation_is_the_standing_behaviour(tiers, stats, monkeypatch):
    monkeypatch.delenv("UC_OCR_REQUIRE_MODEL", raising=False)
    state, log = tiers
    state["local"] = "K7XQ2"
    state["agrees"] = True
    dispatcher = CaptchaDispatcher("capsolver", "key")

    assert dispatcher.solve_image(b"png") == "K7XQ2"
    assert len(log["confirm"]) == 1


def test_no_model_to_confirm_with_keeps_the_panel_as_the_last_word(tiers, stats):
    state, log = tiers
    state["local"] = "K7XQ2"
    dispatcher = CaptchaDispatcher("capsolver", "key", use_proxy=False)

    assert dispatcher.solve_image(b"png") == "K7XQ2"
    assert log["confirm"] == []


def test_the_forced_proxy_toggle_still_sends_the_image_to_the_model(tiers, stats):
    state, log = tiers
    state["local"] = "K7XQ2"
    state["vision"] = "a9Bd4"
    dispatcher = CaptchaDispatcher("capsolver", "key", use_local_ocr=False)

    assert dispatcher.solve_image(b"png") == "a9Bd4"
    assert log["confirm"] == []
