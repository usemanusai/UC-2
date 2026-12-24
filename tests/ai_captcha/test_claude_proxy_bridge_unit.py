"""Coverage for the executable half of ai_captcha.claude_proxy_bridge.

The health probe and the config builder are what the GUI toggle depends on, and
the Z3 gate is what stops an unverifiable action sequence from being replayed.
Both are exercised against the live implementations: a local HTTP server for the
probe, the real SMT verifier for the gate.
"""

from __future__ import annotations

import json
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

import pytest

from ai_captcha import claude_proxy_bridge as bridge

pytestmark = pytest.mark.network

_MODEL_LISTING = {
    "data": [
        {"id": "openai/gpt-oss-20b", "live_targets": 1, "priority": 90, "health": "healthy"},
        {"id": "qwen/qwen3.8-27b", "live_targets": 1, "priority": 87, "health": "healthy"},
    ]
}


class _HealthServer:
    def __init__(self, status=200, body=b"ok", delay=0.0):
        self.status = status
        self.body = body
        self.delay = delay
        server = self

        class Handler(BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"

            def do_GET(self):  # noqa: N802 - http.server API
                if server.delay:
                    time.sleep(server.delay)
                if self.path.endswith("/v1/models"):
                    body = json.dumps(_MODEL_LISTING).encode("utf-8")
                    content_type = "application/json"
                else:
                    body = server.body
                    content_type = "text/plain"
                self.send_response(server.status)
                self.send_header("Content-Type", content_type)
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


@pytest.fixture()
def proxy_url(monkeypatch):
    """Point the module's proxy constants at a live local server."""

    def apply(url):
        monkeypatch.setattr(bridge, "_PROXY_DEFAULT_URL", url)

    return apply


# ── Defaults ────────────────────────────────────────────────────────────────


@pytest.mark.unit
def test_proxy_model_resolves_from_the_live_catalogue():
    from engine.utils import ai_models

    catalog = {
        "version": ai_models.CATALOG_VERSION,
        "providers": [
            {
                "provider": ai_models.CLAUDE_PROXY_PROVIDER,
                "fetched_at": int(time.time()),
                "source": "http://localhost:8080/v1/models",
                "models": [
                    ai_models.make_entry(
                        "openai/gpt-oss-20b", live_targets=1, priority=90, health="healthy"
                    ),
                    ai_models.make_entry(
                        "qwen/qwen3.8-27b", live_targets=1, priority=87, health="healthy"
                    ),
                ],
            }
        ],
    }

    assert (
        bridge.resolve_proxy_model("http://localhost:8080", catalog=catalog, refresh=False)
        == "qwen/qwen3.8-27b"
    )


@pytest.mark.unit
def test_proxy_model_can_be_pinned(monkeypatch):
    monkeypatch.setenv("CLAUDE_PROXY_MODEL", "pinned/model")

    assert bridge.resolve_proxy_model("http://localhost:8080", refresh=False) == "pinned/model"


@pytest.mark.unit
def test_proxy_endpoint_is_the_openai_compatible_path():
    assert bridge._PROXY_CHAT_ENDPOINT.endswith("/v1/chat/completions")
    assert bridge._PROXY_CHAT_ENDPOINT.startswith(bridge._PROXY_DEFAULT_URL.rstrip("/"))


# ── Health probe ────────────────────────────────────────────────────────────


def test_healthy_proxy_is_detected(proxy_url):
    with _HealthServer(200) as server:
        proxy_url(server.url)
        assert bridge.is_proxy_healthy() is True


def test_unhealthy_status_is_reported(proxy_url):
    with _HealthServer(503, b"down") as server:
        proxy_url(server.url)
        assert bridge.is_proxy_healthy() is False


def test_unreachable_proxy_is_reported(proxy_url):
    proxy_url("http://127.0.0.1:1")
    assert bridge.is_proxy_healthy(timeout=1.0) is False


# ── Config building ─────────────────────────────────────────────────────────


@pytest.mark.unit
def test_proxy_config_routes_every_workflow_key():
    config = bridge.build_proxy_config(model="gemini-3.5-flash-lite", base_url="http://127.0.0.1:9000", auth_token="tok")

    assert config["OPENROUTER_API_KEY"] == "tok"
    assert config["OPENROUTER_API_ENDPOINT"] == "http://127.0.0.1:9000/v1/chat/completions"
    assert config["AI_VISION_MODEL"] == "gemini-3.5-flash-lite"
    assert config["AI_AUDIO_MODEL"] == "gemini-3.5-flash-lite"
    assert config["OPENROUTER_TIMEOUT"] == 60
    assert config["RETRY_DELAY"] == 3.0
    assert config["ENABLE_CACHING"] is True
    assert config["CACHE_TTL"] == 3600
    assert config["_via_claude_proxy"] is True


@pytest.mark.unit
def test_proxy_config_defaults_resolve_the_model_from_the_catalogue():
    from engine.utils import ai_models

    catalog = {
        "version": ai_models.CATALOG_VERSION,
        "providers": [
            {
                "provider": ai_models.CLAUDE_PROXY_PROVIDER,
                "fetched_at": int(time.time()),
                "source": ai_models.models_url_for_base(bridge._PROXY_DEFAULT_URL),
                "models": [
                    ai_models.make_entry(
                        "qwen/qwen3.8-27b", live_targets=1, priority=87, health="healthy"
                    )
                ],
            }
        ],
    }
    ai_models.save_catalog(catalog)

    config = bridge.build_proxy_config()

    assert config["AI_VISION_MODEL"] == "qwen/qwen3.8-27b"
    assert config["OPENROUTER_API_KEY"] == bridge._PROXY_DEFAULT_TOKEN
    assert config["OPENROUTER_API_ENDPOINT"].startswith(bridge._PROXY_DEFAULT_URL)


@pytest.mark.unit
def test_proxy_config_merges_extra_overrides():
    config = bridge.build_proxy_config(extra={"CACHE_TTL": 60, "_extra_flag": True})

    assert config["CACHE_TTL"] == 60
    assert config["_extra_flag"] is True
    assert config["ENABLE_CACHING"] is True


def test_available_proxy_is_returned_when_no_openrouter_keys(proxy_url):
    with _HealthServer(200) as server:
        proxy_url(server.url)
        config = bridge.get_proxy_config_if_available(openrouter_keys=[], force_proxy=False)

    assert config is not None
    assert config["_via_claude_proxy"] is True


def test_proxy_is_returned_when_forced(proxy_url):
    with _HealthServer(200) as server:
        proxy_url(server.url)
        config = bridge.get_proxy_config_if_available(openrouter_keys=["key"], force_proxy=True)

    assert config is not None


def test_openrouter_keys_bypass_the_proxy(proxy_url):
    with _HealthServer(200) as server:
        proxy_url(server.url)
        assert bridge.get_proxy_config_if_available(openrouter_keys=["key"], force_proxy=False) is None


def test_blank_keys_do_not_count_as_configured(proxy_url):
    with _HealthServer(200) as server:
        proxy_url(server.url)
        assert bridge.get_proxy_config_if_available(openrouter_keys=["  ", ""]) is not None


def test_dead_proxy_yields_no_config(proxy_url):
    proxy_url("http://127.0.0.1:1")
    assert bridge.get_proxy_config_if_available(openrouter_keys=[], force_proxy=False) is None


# ── Z3 verification gate ───────────────────────────────────────────────────


@pytest.mark.unit
def test_benign_action_sequence_passes_the_smt_gate():
    actions = [{"action": "type", "target": "email", "value": "user@example.com"}]

    assert bridge.verify_llm_action_sequence(actions) is True


@pytest.mark.unit
def test_empty_sequence_passes_the_smt_gate():
    assert bridge.verify_llm_action_sequence([]) is True


@pytest.mark.unit
def test_interception_returns_the_response_unchanged():
    payload = {"choices": [{"message": {"content": '{"email_field": "#email"}'}}]}

    assert bridge.intercept_and_verify_response(payload) is payload


@pytest.mark.unit
def test_interception_accepts_a_fenced_action_list():
    actions = json.dumps([{"action": "click", "target": "submit"}])
    payload = {"choices": [{"message": {"content": f"```json\n{actions}\n```"}}]}

    assert bridge.intercept_and_verify_response(payload) is payload


@pytest.mark.unit
def test_interception_handles_a_response_without_choices():
    payload = {"error": "no completions"}

    assert bridge.intercept_and_verify_response(payload) is payload


@pytest.mark.unit
def test_interception_tolerates_unparseable_content():
    payload = {"choices": [{"message": {"content": "not json"}}]}

    assert bridge.intercept_and_verify_response(payload) is payload


@pytest.mark.unit
def test_interception_extracts_actions_from_named_keys():
    for key in ("actions", "steps", "sequence", "action_sequence"):
        content = json.dumps({key: [{"action": "type", "target": "email", "value": "a@b.co"}]})
        payload = {"choices": [{"message": {"content": content}}]}
        assert bridge.intercept_and_verify_response(payload) is payload


# ── Image CAPTCHA solving ───────────────────────────────────────────────────


class _ChatServer:
    """A proxy stand-in that records the posted body and answers with a completion."""

    def __init__(self, content="K7XQ2", status=200):
        self.content = content
        self.status = status
        self.requests = []
        self.model_requests = []
        server = self

        class Handler(BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"

            def do_GET(self):  # noqa: N802 - http.server API
                server.model_requests.append(self.path)
                body = json.dumps(_MODEL_LISTING).encode("utf-8")
                self.send_response(200)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)

            def do_POST(self):  # noqa: N802 - http.server API
                length = int(self.headers.get("Content-Length", "0"))
                server.requests.append(json.loads(self.rfile.read(length) or b"{}"))
                body = json.dumps(
                    {"choices": [{"message": {"content": server.content}}]}
                ).encode("utf-8")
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


def test_the_vision_call_sends_the_image_and_returns_the_answer():
    with _ChatServer("K7XQ2") as server:
        answer = bridge.solve_image_via_proxy(b"\x89PNG", base_url=server.url)

    assert answer == "K7XQ2"
    message = server.requests[0]["messages"][0]["content"]
    assert message[0]["image_url"]["url"].startswith("data:image/png;base64,")
    assert message[1]["type"] == "text"


def test_the_vision_call_names_the_rejected_answers():
    with _ChatServer("a9Bd4") as server:
        bridge.solve_image_via_proxy(b"\x89PNG", previous=["K7XQ2"], base_url=server.url)

    prompt = server.requests[0]["messages"][0]["content"][1]["text"]
    assert "K7XQ2" in prompt


def test_the_vision_answer_is_reduced_to_alphanumerics():
    with _ChatServer("  K7-XQ 2. ") as server:
        assert bridge.solve_image_via_proxy(b"\x89PNG", base_url=server.url) == "K7XQ2"


def test_a_fenced_vision_answer_is_unwrapped():
    with _ChatServer("```\nK7XQ2\n```") as server:
        assert bridge.solve_image_via_proxy(b"\x89PNG", base_url=server.url) == "K7XQ2"


def test_a_repeated_vision_answer_is_refused():
    with _ChatServer("K7XQ2") as server:
        assert bridge.solve_image_via_proxy(b"\x89PNG", previous=["k7xq2"], base_url=server.url) is None


def test_a_failed_vision_status_is_no_answer():
    with _ChatServer("K7XQ2", status=500) as server:
        assert bridge.solve_image_via_proxy(b"\x89PNG", base_url=server.url) is None


def test_an_unreachable_proxy_is_no_answer():
    assert bridge.solve_image_via_proxy(b"\x89PNG", base_url="http://127.0.0.1:1", timeout=1.0) is None


def test_an_empty_image_is_never_sent():
    assert bridge.solve_image_via_proxy(b"") is None


def test_the_local_tier_answers_before_the_proxy(monkeypatch):
    from ai_captcha import ocr_engine

    monkeypatch.setattr(ocr_engine, "read_captcha", lambda image, previous=(): "K7XQ2")

    def explode(*_args, **_kwargs):
        raise AssertionError("the proxy must not be called when OCR answers")

    monkeypatch.setattr(bridge, "solve_image_via_proxy", explode)
    assert bridge.solve_captcha_image(b"\x89PNG") == "K7XQ2"


def test_the_proxy_answers_when_the_local_tier_declines(monkeypatch):
    from ai_captcha import ocr_engine

    monkeypatch.setattr(ocr_engine, "read_captcha", lambda image, previous=(): None)
    with _ChatServer("a9Bd4") as server:
        assert bridge.solve_captcha_image(b"\x89PNG", base_url=server.url) == "a9Bd4"


def test_prefer_local_ocr_false_goes_straight_to_the_model(monkeypatch):
    from ai_captcha import ocr_engine

    def explode(*_args, **_kwargs):
        raise AssertionError("the local tier must be skipped")

    monkeypatch.setattr(ocr_engine, "read_captcha", explode)
    with _ChatServer("58321") as server:
        assert bridge.solve_captcha_image(b"\x89PNG", prefer_local_ocr=False, base_url=server.url) == "58321"


def test_a_broken_local_tier_falls_through_to_the_proxy(monkeypatch):
    from ai_captcha import ocr_engine

    def explode(*_args, **_kwargs):
        raise RuntimeError("engine crashed")

    monkeypatch.setattr(ocr_engine, "read_captcha", explode)
    with _ChatServer("mN4Tz") as server:
        assert bridge.solve_captcha_image(b"\x89PNG", base_url=server.url) == "mN4Tz"
