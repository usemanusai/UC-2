"""End-to-end coverage for engine.core.discovery_bridge.

The bridge is driven against real local services: a page server that serves a
login form, and an OpenAI-compatible endpoint that answers as the Claude proxy
or OpenRouter would. That exercises the whole pipeline — fetch, DOM extraction,
prompt construction, AI call, schema validation, caching — over real sockets.
"""

from __future__ import annotations

import json
import sqlite3
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

import pytest

from engine.core import discovery_bridge as bridge
from engine.core.discovery_schema import DiscoveryResult, DiscoveryValidationError

pytestmark = pytest.mark.network

LOGIN_HTML = """<!doctype html>
<html><head><title>Sign in</title></head>
<body>
  <form action="/session" method="post">
    <input type="email" id="email" name="username" placeholder="Email" required>
    <input type="password" id="password" name="password" placeholder="Password">
    <button type="submit" id="login-btn" class="btn primary">Sign in</button>
    <input type="hidden" name="csrf" value="tok">
  </form>
  <div class="error" role="alert"></div>
  <a href="/signup">Create account</a>
</body></html>
"""

SELECTOR_ANSWER = {
    "email_field": "#email",
    "password_field": "#password",
    "submit_button": "#login-btn",
    "auth_pattern": 1,
    "login_url": "https://example.com/login",
}


class _Server:
    """Local HTTP server with scripted JSON replies and recorded requests."""

    def __init__(self, get_body=LOGIN_HTML, post_replies=None):
        self.get_body = get_body
        self.post_replies = list(post_replies or [])
        self.requests: list = []
        server = self

        class Handler(BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"

            def do_GET(self):  # noqa: N802 - http.server API
                server.requests.append(("GET", self.path, None))
                body = server.get_body.encode("utf-8")
                self.send_response(200)
                self.send_header("Content-Type", "text/html; charset=utf-8")
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)

            def do_POST(self):  # noqa: N802 - http.server API
                length = int(self.headers.get("Content-Length") or 0)
                payload = json.loads(self.rfile.read(length) or b"{}")
                server.requests.append(("POST", self.path, payload))
                status, reply = server.post_replies.pop(0) if server.post_replies else (500, {"error": "no reply"})
                encoded = (reply if isinstance(reply, str) else json.dumps(reply)).encode("utf-8")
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
        return f"http://{host}:{port}"

    def posts(self) -> list:
        return [entry for entry in self.requests if entry[0] == "POST"]

    def gets(self) -> list:
        return [entry for entry in self.requests if entry[0] == "GET"]


@pytest.fixture(autouse=True)
def _hermetic(monkeypatch, tmp_path):
    """Keep the cache in the sandbox and keep agent-browser out of the suite."""
    monkeypatch.setenv(bridge.DISCOVERY_CACHE_DB_ENV, str(tmp_path / "cache.db"))
    monkeypatch.setattr(bridge, "_run_agent_browser", lambda *a, **k: ("", "agent-browser unavailable", 1))
    yield


def chat_reply(content: str):
    return 200, {"choices": [{"message": {"content": content}}]}


# ── Page fetch ──────────────────────────────────────────────────────────────


def test_fetch_page_html_returns_the_served_body():
    with _Server() as server:
        html = bridge._fetch_page_html(server.url + "/login", lambda _msg: None)

    assert "<form" in html
    assert 'id="email"' in html


def test_fetch_page_html_returns_empty_on_failure():
    html = bridge._fetch_page_html("http://127.0.0.1:1/login", lambda _msg: None)

    assert html == ""


def test_fetch_page_html_sends_a_browser_like_user_agent():
    seen: dict = {}

    class Handler(BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"

        def do_GET(self):  # noqa: N802
            seen.update(dict(self.headers))
            body = b"<html></html>"
            self.send_response(200)
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def log_message(self, *_args):
            return

    httpd = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    thread = threading.Thread(target=httpd.serve_forever, daemon=True)
    thread.start()
    try:
        bridge._fetch_page_html(f"http://127.0.0.1:{httpd.server_address[1]}/", lambda _m: None)
    finally:
        httpd.shutdown()
        httpd.server_close()
        thread.join(timeout=5)

    assert "Mozilla/5.0" in seen.get("User-Agent", "")
    assert "text/html" in seen.get("Accept", "")


# ── DOM extraction ──────────────────────────────────────────────────────────


def test_extract_dom_elements_finds_the_login_fields():
    elements = bridge._extract_dom_elements(LOGIN_HTML)

    inputs = [element for element in elements if element["tag"] == "INPUT"]
    ids = {element["id"] for element in inputs if element["id"]}
    names = {element["name"] for element in inputs if element["name"]}
    assert ids == {"email", "password"}
    assert names == {"username", "password", "csrf"}

    email = next(element for element in inputs if element["id"] == "email")
    assert email["type"] == "email"
    assert email["name"] == "username"
    assert email["placeholder"] == "Email"

    csrf = next(element for element in inputs if element["name"] == "csrf")
    assert csrf["type"] == "hidden"


def test_extract_dom_elements_returns_buttons_and_links():
    elements = bridge._extract_dom_elements(LOGIN_HTML)

    by_tag = {}
    for element in elements:
        by_tag.setdefault(element["tag"], []).append(element)
    assert by_tag["BUTTON"][0]["id"] == "login-btn"
    assert by_tag["BUTTON"][0]["text"] == "Sign in"
    assert by_tag["FORM"][0]["action"] == "/session"
    assert by_tag["FORM"][0]["method"] == "post"
    assert by_tag["ERROR_CONTAINER"][0]["class"] == "error"


def test_extract_dom_elements_on_empty_html_returns_nothing():
    assert bridge._extract_dom_elements("") == []


def test_extract_attr_reads_double_single_and_bare_values():
    attrs = ''' id="a" class='b c' placeholder=Email required '''

    assert bridge._extract_attr(attrs, "id") == "a"
    assert bridge._extract_attr(attrs, "class") == "b c"
    assert bridge._extract_attr(attrs, "placeholder") == "Email"
    assert bridge._extract_attr(attrs, "missing") == ""


# ── AI call ─────────────────────────────────────────────────────────────────


def test_ask_ai_uses_the_claude_proxy_when_enabled(monkeypatch):
    with _Server(post_replies=[chat_reply(json.dumps(SELECTOR_ANSWER))]) as server:
        monkeypatch.setattr(bridge, "OPENROUTER_CHAT_ENDPOINT", server.url + "/v1/chat/completions")
        answer = bridge._ask_ai(
            prompt="find the selectors",
            api_keys=[],
            claude_proxy_url=server.url,
            claude_proxy_model="gemini-3.5-flash-lite",
            claude_proxy_enabled=True,
        )

    assert answer == SELECTOR_ANSWER
    body = server.posts()[0][2]
    assert body["model"] == "gemini-3.5-flash-lite"
    assert body["messages"][0]["content"] == "find the selectors"


def test_ask_ai_proxy_path_is_appended_when_missing(monkeypatch):
    with _Server(post_replies=[chat_reply(json.dumps(SELECTOR_ANSWER))]) as server:
        bridge._ask_ai(
            prompt="p",
            api_keys=[],
            claude_proxy_url=server.url,
            claude_proxy_enabled=True,
        )

    assert server.posts()[0][1] == "/v1/chat/completions"


def test_ask_ai_falls_back_to_openrouter(monkeypatch):
    with _Server(post_replies=[chat_reply('```json\n' + json.dumps(SELECTOR_ANSWER) + '\n```')]) as server:
        monkeypatch.setattr(bridge, "OPENROUTER_CHAT_ENDPOINT", server.url + "/chat/completions")
        answer = bridge._ask_ai(prompt="p", api_keys=["key-one"])

    assert answer == SELECTOR_ANSWER
    request = server.posts()[0]
    assert request[2]["response_format"] == {"type": "json_object"}
    assert request[2]["model"] == bridge._default_openrouter_model()


def test_ask_ai_tries_every_openrouter_key():
    calls: list = []

    class Handler(BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"

        def do_POST(self):  # noqa: N802
            length = int(self.headers.get("Content-Length") or 0)
            self.rfile.read(length)
            calls.append(self.headers.get("Authorization"))
            if len(calls) == 1:
                body = b'{"error": "rate limited"}'
                self.send_response(429)
            else:
                body = json.dumps({"choices": [{"message": {"content": json.dumps(SELECTOR_ANSWER)}}]}).encode()
                self.send_response(200)
            self.send_header("Content-Length", str(len(body)))
            self.send_header("Content-Type", "application/json")
            self.end_headers()
            self.wfile.write(body)

        def log_message(self, *_args):
            return

    httpd = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    thread = threading.Thread(target=httpd.serve_forever, daemon=True)
    thread.start()
    try:
        import os

        endpoint = f"http://127.0.0.1:{httpd.server_address[1]}/chat/completions"
        os.environ["UC_OPENROUTER_CHAT_ENDPOINT"] = endpoint
        bridge.OPENROUTER_CHAT_ENDPOINT = endpoint
        answer = bridge._ask_ai(prompt="p", api_keys=["first-key", "second-key"])
    finally:
        httpd.shutdown()
        httpd.server_close()
        thread.join(timeout=5)
        os.environ.pop("UC_OPENROUTER_CHAT_ENDPOINT", None)

    assert answer == SELECTOR_ANSWER
    assert calls == ["Bearer first-key", "Bearer second-key"]


def test_ask_ai_raises_when_every_path_fails(monkeypatch):
    with _Server(post_replies=[(500, {"error": "down"}), (500, {"error": "down"})]) as server:
        monkeypatch.setattr(bridge, "OPENROUTER_CHAT_ENDPOINT", server.url + "/chat/completions")
        with pytest.raises(RuntimeError, match="AI query failed"):
            bridge._ask_ai(prompt="p", api_keys=["key"])


# ── Full pipeline ───────────────────────────────────────────────────────────


def test_run_and_validate_produces_a_validated_result(monkeypatch):
    with _Server(post_replies=[chat_reply(json.dumps(SELECTOR_ANSWER))]) as server:
        monkeypatch.setattr(bridge, "OPENROUTER_CHAT_ENDPOINT", server.url + "/v1/chat/completions")
        result = bridge.run_and_validate(
            target_url=server.url + "/login",
            api_keys=[],
            claude_proxy_url=server.url,
            claude_proxy_enabled=True,
        )

    assert isinstance(result, DiscoveryResult)
    assert result.email_field == "#email"
    assert result.missing_fields() == []

    # The DOM snapshot that reached the model came from the served page.
    prompt = server.posts()[0][2]["messages"][0]["content"]
    assert "id=\"email\"" in prompt or "#email" in prompt
    assert server.gets()[0][1] == "/login"


def test_run_and_validate_rejects_an_invalid_ai_answer(monkeypatch):
    with _Server(post_replies=[chat_reply(json.dumps({"submit_button": "http://hallucination"}))]) as server:
        monkeypatch.setattr(bridge, "OPENROUTER_CHAT_ENDPOINT", server.url + "/v1/chat/completions")
        with pytest.raises(DiscoveryValidationError):
            bridge.run_and_validate(
                target_url=server.url + "/",
                api_keys=[],
                claude_proxy_url=server.url,
                claude_proxy_enabled=True,
            )


def test_run_and_validate_raises_when_no_provider_answers(monkeypatch):
    monkeypatch.setattr(bridge, "OPENROUTER_CHAT_ENDPOINT", "http://127.0.0.1:1/chat/completions")
    with pytest.raises(RuntimeError, match="Discovery pipeline failed"):
        bridge.run_and_validate(target_url="http://127.0.0.1:1/login", api_keys=["key"])


def test_run_and_validate_survives_an_unreachable_target(monkeypatch):
    with _Server(post_replies=[chat_reply(json.dumps(SELECTOR_ANSWER))]) as server:
        monkeypatch.setattr(bridge, "OPENROUTER_CHAT_ENDPOINT", server.url + "/v1/chat/completions")
        result = bridge.run_and_validate(
            target_url="http://127.0.0.1:1/login",
            api_keys=[],
            claude_proxy_url=server.url,
            claude_proxy_enabled=True,
        )

    assert result.email_field == "#email"
    prompt = server.posts()[0][2]["messages"][0]["content"]
    assert "Could not fetch page HTML" in prompt


# ── Cache ───────────────────────────────────────────────────────────────────


def test_cache_round_trips_a_result(tmp_path):
    result = DiscoveryResult(**SELECTOR_ANSWER)

    bridge._save_to_cache("https://example.com/login", result)
    loaded = bridge._load_from_cache("https://example.com/login")

    assert loaded is not None
    assert loaded.email_field == "#email"
    assert (tmp_path / "cache.db").is_file()


def test_cache_ignores_unknown_urls():
    assert bridge._load_from_cache("https://never-seen.example/login") is None


def test_cache_expires_after_seven_days(tmp_path):
    result = DiscoveryResult(**SELECTOR_ANSWER)
    bridge._save_to_cache("https://example.com/login", result)

    conn = sqlite3.connect(str(tmp_path / "cache.db"))
    conn.execute(
        "UPDATE discovery_cache SET created_at = ? WHERE url = ?",
        (time.time() - 8 * 86400, "https://example.com/login"),
    )
    conn.commit()
    conn.close()

    assert bridge._load_from_cache("https://example.com/login") is None
    conn = sqlite3.connect(str(tmp_path / "cache.db"))
    remaining = conn.execute("SELECT COUNT(*) FROM discovery_cache").fetchone()[0]
    conn.close()
    assert remaining == 0


def test_cache_saves_a_batch(tmp_path):
    batch = {
        "https://a.example/login": DiscoveryResult(email_field="#a", submit_button="#go-a"),
        "https://b.example/login": DiscoveryResult(email_field="#b", submit_button="#go-b"),
    }

    bridge._save_to_cache(batch)

    assert bridge._load_from_cache("https://a.example/login").email_field == "#a"
    assert bridge._load_from_cache("https://b.example/login").email_field == "#b"


def test_cache_requires_a_result_for_a_single_url():
    with pytest.raises(ValueError, match="result must be provided"):
        bridge._save_to_cache("https://example.com/login", None)


def test_cached_run_skips_the_second_ai_call(monkeypatch):
    with _Server(post_replies=[chat_reply(json.dumps(SELECTOR_ANSWER))]) as server:
        monkeypatch.setattr(bridge, "OPENROUTER_CHAT_ENDPOINT", server.url + "/v1/chat/completions")
        first = bridge.run_and_validate_cached(
            target_url=server.url + "/login",
            api_keys=[],
            claude_proxy_url=server.url,
            claude_proxy_enabled=True,
        )
        posts_after_first = len(server.posts())
        second = bridge.run_and_validate_cached(
            target_url=server.url + "/login",
            api_keys=[],
            claude_proxy_url=server.url,
            claude_proxy_enabled=True,
        )

    assert first.email_field == second.email_field == "#email"
    assert len(server.posts()) == posts_after_first


def test_cached_run_ignores_the_cache_when_database_is_disabled(monkeypatch):
    with _Server(post_replies=[chat_reply(json.dumps(SELECTOR_ANSWER)), chat_reply(json.dumps(SELECTOR_ANSWER))]) as server:
        monkeypatch.setattr(bridge, "OPENROUTER_CHAT_ENDPOINT", server.url + "/v1/chat/completions")
        for _ in range(2):
            bridge.run_and_validate_cached(
                target_url=server.url + "/login",
                api_keys=[],
                claude_proxy_url=server.url,
                claude_proxy_enabled=True,
                use_database=False,
            )

    assert len(server.posts()) == 2


def test_corrupt_cache_row_is_ignored(tmp_path):
    bridge._save_to_cache("https://example.com/login", DiscoveryResult(**SELECTOR_ANSWER))
    conn = sqlite3.connect(str(tmp_path / "cache.db"))
    conn.execute("UPDATE discovery_cache SET result_json = ? WHERE url = ?", ("{broken", "https://example.com/login"))
    conn.commit()
    conn.close()

    assert bridge._load_from_cache("https://example.com/login") is None
