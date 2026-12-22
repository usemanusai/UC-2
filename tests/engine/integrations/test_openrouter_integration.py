"""Coverage for engine.integrations.openrouter_integration.

The client is the single HTTP path to OpenRouter, so the tests drive it over
real sockets against a local chat-completions server: key rotation, retry and
backoff, fence stripping, and the failure contract are all observed, not assumed.
"""

from __future__ import annotations

import json
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

import pytest

from engine.integrations import openrouter_integration as integration_module
from engine.integrations.openrouter_integration import (
    OpenRouterClient,
    OpenRouterIntegration,
    _parse_json_content,
)

pytestmark = pytest.mark.network


class _ChatServer:
    """Local OpenAI-compatible endpoint; each reply is scripted per call."""

    def __init__(self, replies):
        self.replies = list(replies)
        self.requests: list = []
        server = self

        class Handler(BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"

            def do_POST(self):  # noqa: N802 - http.server API
                length = int(self.headers.get("Content-Length") or 0)
                body = json.loads(self.rfile.read(length) or b"{}")
                server.requests.append({"headers": dict(self.headers), "body": body, "path": self.path})
                status, payload = server.replies.pop(0) if server.replies else (500, {"error": "no reply"})
                encoded = (payload if isinstance(payload, str) else json.dumps(payload)).encode("utf-8")
                self.send_response(status)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(encoded)))
                self.end_headers()
                self.wfile.write(encoded)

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
        return f"http://{host}:{port}/v1/chat/completions"


def chat_reply(content: str):
    return 200, {"choices": [{"message": {"content": content}}]}


@pytest.fixture(autouse=True)
def _fast_retries(monkeypatch):
    monkeypatch.setattr(integration_module, "_RETRY_BASE_DELAY", 0.01)


@pytest.fixture()
def pointing_at(monkeypatch):
    """Return a helper that points the client's endpoint at a local server."""

    def apply(url):
        monkeypatch.setattr(integration_module, "_OPENROUTER_BASE", url)

    return apply


# ── Constants ────────────────────────────────────────────────────────────────


@pytest.mark.unit
def test_default_model_matches_the_engine_registry():
    from extension_configurator import BYOK_PROVIDERS

    assert integration_module._DEFAULT_MODEL == BYOK_PROVIDERS["openrouter"]["model"]


@pytest.mark.unit
def test_registry_default_becomes_the_client_default():
    client = OpenRouterClient(["key"])

    assert client.default_model == integration_module._DEFAULT_MODEL
    assert client.timeout == 60
    assert client.site_name.startswith("UC")


@pytest.mark.unit
def test_blank_keys_are_discarded():
    client = OpenRouterClient(["  ", "", "real-key"])

    assert client._keys == ["real-key"]


@pytest.mark.unit
def test_no_keys_raises_before_any_request():
    client = OpenRouterClient([])

    with pytest.raises(RuntimeError, match="No API keys configured"):
        client.chat_json("prompt")
    with pytest.raises(RuntimeError, match="No API keys configured"):
        client.chat_text("prompt")


# ── chat_json ────────────────────────────────────────────────────────────────


def test_chat_json_parses_a_plain_object(pointing_at):
    with _ChatServer([chat_reply('{"email_field": "#email"}')]) as server:
        pointing_at(server.url)
        result = OpenRouterClient(["key"]).chat_json("find selectors")

    assert result == {"email_field": "#email"}


def test_chat_json_strips_a_json_fence(pointing_at):
    fenced = '```json\n{"email_field": "#email", "submit_button": ".go"}\n```'
    with _ChatServer([chat_reply(fenced)]) as server:
        pointing_at(server.url)
        result = OpenRouterClient(["key"]).chat_json("find selectors")

    assert result == {"email_field": "#email", "submit_button": ".go"}


def test_chat_json_strips_a_bare_fence(pointing_at):
    fenced = '```\n{"password_field": "#pw"}\n```'
    with _ChatServer([chat_reply(fenced)]) as server:
        pointing_at(server.url)
        assert OpenRouterClient(["key"]).chat_json("prompt") == {"password_field": "#pw"}


def test_chat_json_sends_the_structured_output_contract(pointing_at):
    with _ChatServer([chat_reply('{"ok": true}')]) as server:
        pointing_at(server.url)
        OpenRouterClient(["secret-key-1234"], default_model="custom/model").chat_json(
            "prompt", temperature=0.25
        )

    request = server.requests[0]
    assert request["path"] == "/v1/chat/completions"
    assert request["headers"]["Authorization"] == "Bearer secret-key-1234"
    assert request["headers"]["HTTP-Referer"].startswith("https://github.com/usemanusai")
    assert request["body"]["model"] == "custom/model"
    assert request["body"]["temperature"] == 0.25
    assert request["body"]["response_format"] == {"type": "json_object"}
    assert request["body"]["messages"] == [{"role": "user", "content": "prompt"}]


def test_chat_json_explicit_model_overrides_the_default(pointing_at):
    with _ChatServer([chat_reply('{"ok": true}')]) as server:
        pointing_at(server.url)
        OpenRouterClient(["key"], default_model="default/model").chat_json("p", model="explicit/model")

    assert server.requests[0]["body"]["model"] == "explicit/model"


def test_chat_json_rotates_the_key_after_a_rate_limit(pointing_at):
    with _ChatServer([(429, {"error": "rate limited"}), chat_reply('{"ok": true}')]) as server:
        pointing_at(server.url)
        client = OpenRouterClient(["key-one", "key-two"])
        assert client.chat_json("prompt") == {"ok": True}

    assert [request["headers"]["Authorization"] for request in server.requests] == [
        "Bearer key-one",
        "Bearer key-two",
    ]
    assert client._key_index == 1


def test_chat_json_rotates_the_key_after_auth_failure(pointing_at):
    with _ChatServer([(401, {"error": "bad key"}), chat_reply('{"ok": true}')]) as server:
        pointing_at(server.url)
        OpenRouterClient(["dead-key", "live-key"]).chat_json("prompt")

    assert server.requests[1]["headers"]["Authorization"] == "Bearer live-key"


def test_chat_json_wraps_around_the_key_ring(pointing_at):
    with _ChatServer([(429, {}), (429, {}), chat_reply('{"ok": true}')]) as server:
        pointing_at(server.url)
        client = OpenRouterClient(["a", "b"], )
        client.chat_json("prompt", max_retries=3)

    assert [request["headers"]["Authorization"] for request in server.requests] == [
        "Bearer a",
        "Bearer b",
        "Bearer a",
    ]


def test_chat_json_retries_a_server_error_then_raises(pointing_at):
    with _ChatServer([(500, {"error": "boom"}), (500, {"error": "boom"})]) as server:
        pointing_at(server.url)
        with pytest.raises(RuntimeError, match="All attempts failed"):
            OpenRouterClient(["key"]).chat_json("prompt", max_retries=2)

    assert len(server.requests) == 2


def test_chat_json_does_not_retry_unparseable_content(pointing_at):
    with _ChatServer([chat_reply("not json at all"), chat_reply('{"never": "used"}')]) as server:
        pointing_at(server.url)
        with pytest.raises(RuntimeError, match="JSON parse error"):
            OpenRouterClient(["key"]).chat_json("prompt")

    assert len(server.requests) == 1


def test_chat_json_reports_a_timeout_after_the_retry_budget(monkeypatch):
    def slow_post(*_args, **_kwargs):
        import requests

        raise requests.exceptions.Timeout("read timed out")

    monkeypatch.setattr(integration_module.requests, "post", slow_post)

    with pytest.raises(RuntimeError, match="Timeout on attempt"):
        OpenRouterClient(["key"]).chat_json("prompt", max_retries=2)


# ── chat_text ────────────────────────────────────────────────────────────────


def test_chat_text_returns_raw_content(pointing_at):
    with _ChatServer([chat_reply("plain sentence, not json")]) as server:
        pointing_at(server.url)
        assert OpenRouterClient(["key"]).chat_text("prompt") == "plain sentence, not json"


def test_chat_text_does_not_request_a_json_contract(pointing_at):
    with _ChatServer([chat_reply("text")]) as server:
        pointing_at(server.url)
        OpenRouterClient(["key"]).chat_text("prompt", temperature=0.7)

    assert "response_format" not in server.requests[0]["body"]
    assert server.requests[0]["body"]["temperature"] == 0.7


def test_chat_text_raises_after_exhausting_retries(pointing_at):
    with _ChatServer([(500, {"error": "boom"})]) as server:
        pointing_at(server.url)
        with pytest.raises(RuntimeError, match="All attempts failed"):
            OpenRouterClient(["key"]).chat_text("prompt", max_retries=1)


# ── Helpers and integration façade ──────────────────────────────────────────


@pytest.mark.unit
@pytest.mark.parametrize(
    "content, expected",
    [
        ('{"a": 1}', {"a": 1}),
        ('  {"a": 1}  ', {"a": 1}),
        ('```json\n{"a": 2}\n```', {"a": 2}),
        ('```\n{"a": 3}\n```', {"a": 3}),
        ('Here you go:\n```json\n{"a": 4}\n```\n', {"a": 4}),
    ],
)
def test_parse_json_content_handles_every_fence_shape(content, expected):
    assert _parse_json_content(content) == expected


@pytest.mark.unit
def test_parse_json_content_propagates_invalid_json():
    with pytest.raises(json.JSONDecodeError):
        _parse_json_content("still not json")


@pytest.mark.unit
def test_integration_persona_generation_returns_a_complete_persona():
    persona = OpenRouterIntegration(api_keys=["key"]).generate_stealth_persona_sync()

    assert isinstance(persona, dict)
    assert persona["wpm"] > 0
    assert 0.0 <= persona["hesitation"] <= 1.0
    assert "type" in persona


@pytest.mark.unit
def test_integration_without_keys_still_builds_a_client():
    integration = OpenRouterIntegration()

    assert integration.api_keys == []
    assert integration.client._keys == []


@pytest.mark.unit
def test_unicode_site_name_is_made_header_safe():
    client = OpenRouterClient(["key"], site_name="UC — Undetected Checker", site_url="https://exämple.test/ü")

    headers = client._headers("key")

    assert headers["X-Title"].startswith("UC")
    assert headers["HTTP-Referer"].startswith("https://")
    headers["X-Title"].encode("latin-1")
    headers["HTTP-Referer"].encode("latin-1")


def test_default_site_name_does_not_break_a_real_request(pointing_at):
    """Regression: the em dash in the default title raised UnicodeEncodeError."""
    with _ChatServer([chat_reply('{"ok": true}')]) as server:
        pointing_at(server.url)
        assert OpenRouterClient(["key"]).chat_json("prompt") == {"ok": True}

    assert server.requests[0]["headers"]["X-Title"].isascii()
