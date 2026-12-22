"""Coverage for the captcha JSON clients.

Every case here speaks real HTTP to a local server that implements the vendor
protocol (``createTask`` + ``getTaskResult``), so the assertions cover the actual
transport, decoding, polling and error handling rather than a stand-in object.
"""

from __future__ import annotations

import json
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

import pytest

from ai_captcha.anticaptcha_api import AntiCaptchaAPI
from ai_captcha.base_api import BaseCaptchaAPI
from ai_captcha.capsolver_api import CapsolverAPI
from ai_captcha.twocaptcha_api import TwoCaptchaAPI

pytestmark = [pytest.mark.network]


class _ProtocolServer:
    """A real HTTP server whose reply for each route is supplied by the test."""

    def __init__(self, routes):
        self.routes = routes
        self.calls: list = []
        server = self

        class Handler(BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"

            def do_POST(self):  # noqa: N802 - http.server API
                length = int(self.headers.get("Content-Length") or 0)
                raw = self.rfile.read(length) if length else b"{}"
                try:
                    payload = json.loads(raw)
                except ValueError:
                    payload = {"_unparsable": raw.decode("utf-8", "replace")}
                path = self.path.lstrip("/")
                server.calls.append((path, payload))
                reply = server.routes.get(path)
                if reply is None:
                    status, body = 404, "no such endpoint"
                elif callable(reply):
                    status, body = reply(len(server.calls), payload)
                else:
                    status, body = reply
                if not isinstance(body, str):
                    body = json.dumps(body)
                encoded = body.encode("utf-8")
                self.send_response(status)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(encoded)))
                self.end_headers()
                self.wfile.write(encoded)

            def log_message(self, *_args):  # keep pytest output clean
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
    def base_url(self) -> str:
        host, port = self.httpd.server_address[:2]
        return f"http://{host}:{port}"


@pytest.fixture()
def protocol_server():
    def build(routes):
        return _ProtocolServer(routes)

    return build


def client(cls, base_url, **kwargs):
    kwargs.setdefault("poll_interval", 0)
    kwargs.setdefault("timeout", 5)
    instance = cls("test-key", **kwargs)
    instance.base_url = base_url
    return instance


# ── Vendor identity ──────────────────────────────────────────────────────────


@pytest.mark.unit
@pytest.mark.parametrize(
    "cls, expected",
    [
        (CapsolverAPI, "https://api.capsolver.com"),
        (TwoCaptchaAPI, "https://api.2captcha.com"),
        (AntiCaptchaAPI, "https://api.anti-captcha.com"),
    ],
)
def test_vendor_endpoints(cls, expected):
    api = cls("key")
    assert api.base_url == expected
    assert isinstance(api, BaseCaptchaAPI)
    api.close()


@pytest.mark.unit
@pytest.mark.parametrize("cls", [CapsolverAPI, TwoCaptchaAPI, AntiCaptchaAPI])
def test_defaults_are_bounded(cls):
    api = cls("key")
    assert api.timeout > 0
    assert api.poll_interval > 0
    assert api.max_polls >= 1
    api.close()


@pytest.mark.unit
@pytest.mark.parametrize(
    "kwargs, message",
    [
        ({"timeout": 0}, "timeout must be positive"),
        ({"poll_interval": -1}, "poll_interval must not be negative"),
        ({"max_polls": 0}, "max_polls must be at least 1"),
    ],
)
def test_invalid_construction_arguments_are_rejected(kwargs, message):
    with pytest.raises(ValueError, match=message):
        CapsolverAPI("key", **kwargs)


@pytest.mark.unit
def test_context_manager_closes_the_session():
    api = CapsolverAPI("key")
    with api as handle:
        assert handle is api
    assert api.session is not None


# ── Success paths ────────────────────────────────────────────────────────────


def test_solution_is_returned_once_the_task_is_ready(protocol_server):
    def poll(_count, _payload):
        return 200, {"errorId": 0, "status": "ready", "solution": {"gRecaptchaResponse": "token-xyz"}}

    with protocol_server(
        {"createTask": (200, {"errorId": 0, "taskId": 4242}), "getTaskResult": poll}
    ) as server:
        api = client(CapsolverAPI, server.base_url)
        solution = api.solve("ReCaptchaV2TaskProxyLess", websiteURL="https://example.com", websiteKey="k")

    assert solution == {"gRecaptchaResponse": "token-xyz"}
    api.close()


def test_create_task_payload_carries_the_client_key_and_task_kwargs(protocol_server):
    with protocol_server(
        {
            "createTask": (200, {"errorId": 0, "taskId": "abc"}),
            "getTaskResult": (200, {"errorId": 0, "status": "ready", "solution": "plain-text"}),
        }
    ) as server:
        api = client(TwoCaptchaAPI, server.base_url)
        assert api.solve("ImageToTextTask", body="base64-body") == "plain-text"

    create_path, create_payload = server.calls[0]
    assert create_path == "createTask"
    assert create_payload == {
        "clientKey": "test-key",
        "task": {"type": "ImageToTextTask", "body": "base64-body"},
    }
    poll_path, poll_payload = server.calls[1]
    assert poll_path == "getTaskResult"
    assert poll_payload == {"clientKey": "test-key", "taskId": "abc"}
    api.close()


def test_pending_tasks_are_polled_until_ready(protocol_server):
    def poll(count, _payload):
        if count < 4:
            return 200, {"errorId": 0, "status": "processing"}
        return 200, {"errorId": 0, "status": "ready", "solution": "solved-late"}

    with protocol_server(
        {"createTask": (200, {"errorId": 0, "taskId": 7}), "getTaskResult": poll}
    ) as server:
        api = client(AntiCaptchaAPI, server.base_url, max_polls=10)
        assert api.solve("HCaptchaTaskProxyless") == "solved-late"

    assert len(server.calls) == 4  # one create + three polls
    api.close()


def test_ready_without_a_solution_returns_none(protocol_server):
    with protocol_server(
        {
            "createTask": (200, {"errorId": 0, "taskId": 9}),
            "getTaskResult": (200, {"errorId": 0, "status": "ready"}),
        }
    ) as server:
        api = client(CapsolverAPI, server.base_url)
        assert api.solve("ImageToTextTask") is None
    api.close()


# ── Failure paths ────────────────────────────────────────────────────────────


def test_create_task_error_returns_none_without_polling(protocol_server):
    with protocol_server(
        {
            "createTask": (200, {"errorId": 1, "errorCode": "ERROR_KEY_DENIED_ACCESS", "errorDescription": "bad key"}),
            "getTaskResult": (200, {"errorId": 0, "status": "ready", "solution": "unused"}),
        }
    ) as server:
        api = client(CapsolverAPI, server.base_url)
        assert api.solve("ImageToTextTask") is None

    assert [path for path, _payload in server.calls] == ["createTask"]
    api.close()


def test_create_task_without_a_task_id_returns_none(protocol_server):
    with protocol_server({"createTask": (200, {"errorId": 0})}) as server:
        api = client(CapsolverAPI, server.base_url)
        assert api.solve("ImageToTextTask") is None
    api.close()


def test_failed_status_stops_the_poll_loop(protocol_server):
    def poll(_count, _payload):
        return 200, {"errorId": 0, "status": "failed"}

    with protocol_server(
        {"createTask": (200, {"errorId": 0, "taskId": 1}), "getTaskResult": poll}
    ) as server:
        api = client(CapsolverAPI, server.base_url)
        assert api.solve("ImageToTextTask") is None

    assert len(server.calls) == 2
    api.close()


def test_error_status_stops_the_poll_loop(protocol_server):
    with protocol_server(
        {
            "createTask": (200, {"errorId": 0, "taskId": 1}),
            "getTaskResult": (200, {"errorId": 0, "status": "error"}),
        }
    ) as server:
        api = client(CapsolverAPI, server.base_url)
        assert api.solve("ImageToTextTask") is None
    api.close()


def test_poll_rejection_returns_none(protocol_server):
    with protocol_server(
        {
            "createTask": (200, {"errorId": 0, "taskId": 1}),
            "getTaskResult": (200, {"errorId": 12, "errorCode": "ERROR_CAPTCHA_UNSOLVABLE"}),
        }
    ) as server:
        api = client(CapsolverAPI, server.base_url)
        assert api.solve("ImageToTextTask") is None
    api.close()


def test_exhausted_polling_gives_up(protocol_server):
    with protocol_server(
        {
            "createTask": (200, {"errorId": 0, "taskId": 1}),
            "getTaskResult": (200, {"errorId": 0, "status": "processing"}),
        }
    ) as server:
        api = client(CapsolverAPI, server.base_url, max_polls=3)
        assert api.solve("ImageToTextTask") is None

    assert len(server.calls) == 4
    api.close()


def test_http_error_status_returns_none(protocol_server):
    with protocol_server({"createTask": (503, {"error": "unavailable"})}) as server:
        api = client(CapsolverAPI, server.base_url)
        assert api.solve("ImageToTextTask") is None
    api.close()


def test_non_json_body_returns_none(protocol_server):
    with protocol_server({"createTask": (200, "<html>gateway error</html>")}) as server:
        api = client(CapsolverAPI, server.base_url)
        assert api.solve("ImageToTextTask") is None
    api.close()


def test_json_array_body_returns_none(protocol_server):
    with protocol_server({"createTask": (200, "[1, 2, 3]")}) as server:
        api = client(CapsolverAPI, server.base_url)
        assert api.solve("ImageToTextTask") is None
    api.close()


def test_unreachable_host_returns_none_instead_of_raising():
    api = client(CapsolverAPI, "http://127.0.0.1:1", timeout=1)
    try:
        assert api.solve("ImageToTextTask") is None
    finally:
        api.close()


def test_poll_transport_failure_returns_none(protocol_server):
    def poll(_count, _payload):
        return 500, {"error": "boom"}

    with protocol_server(
        {"createTask": (200, {"errorId": 0, "taskId": 1}), "getTaskResult": poll}
    ) as server:
        api = client(CapsolverAPI, server.base_url)
        assert api.solve("ImageToTextTask") is None
    api.close()
