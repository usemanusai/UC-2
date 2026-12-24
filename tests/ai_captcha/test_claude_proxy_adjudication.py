"""Coverage for model adjudication of the OCR panel's candidates.

The point of this tier is that it is *constrained*: the model chooses among the
strings the panel already proposed and cannot answer anything else. These tests
pin that contract — the candidates reach the prompt, the reply is mapped back to
the panel's own spelling, a decline stays a decline, and a reply outside the set
is refused rather than typed.

The proxy is a real loopback HTTP server, so the request/response path is the
production one; only the model behind it is a stand-in.
"""

from __future__ import annotations

import json
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

import pytest

from ai_captcha import claude_proxy_bridge as bridge
from ai_captcha.claude_proxy_bridge import (
    adjudicate_candidates,
    adjudication_prompt,
    solve_captcha_image,
)
from ai_captcha.ocr_engine import OcrCandidate, OcrReading, PanelOutcome


_MODEL_LISTING = {
    "data": [
        {"id": "openai/gpt-oss-20b", "live_targets": 1, "priority": 90, "health": "healthy"},
        {"id": "qwen/qwen3.8-27b", "live_targets": 1, "priority": 87, "health": "healthy"},
    ]
}


class _ChatServer:
    """A proxy stand-in that records each posted body and answers with a completion."""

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
                body = json.dumps({"choices": [{"message": {"content": server.content}}]}).encode(
                    "utf-8"
                )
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

    @property
    def prompt(self) -> str:
        return self.requests[0]["messages"][0]["content"][1]["text"]


def _candidates(*texts) -> list[str]:
    return list(texts)


# ── The prompt ──────────────────────────────────────────────────────────────


@pytest.mark.unit
def test_the_prompt_names_every_candidate_and_forbids_leaving_the_set():
    prompt = adjudication_prompt(_candidates("K7XQ2", "6B5CJ", "W4nQ7"))

    assert "K7XQ2" in prompt and "6B5CJ" in prompt and "W4nQ7" in prompt
    assert "NONE" in prompt
    assert "exactly one candidate" in prompt


@pytest.mark.unit
def test_the_prompt_names_the_rejected_answers():
    prompt = adjudication_prompt(_candidates("K7XQ2"), ["a9Bd4"])

    assert "a9Bd4" in prompt


# ── The call ────────────────────────────────────────────────────────────────


@pytest.mark.unit
def test_the_model_is_asked_to_choose_and_its_choice_is_returned():
    with _ChatServer("6B5CJ") as server:
        chosen = adjudicate_candidates(b"\x89PNG", _candidates("K7XQ2", "6B5CJ"), base_url=server.url)

    assert chosen == "6B5CJ"
    assert "6B5CJ" in server.prompt
    assert server.requests[0]["messages"][0]["content"][0]["image_url"]["url"].startswith(
        "data:image/png;base64,"
    )


@pytest.mark.unit
def test_the_choice_is_returned_in_the_panels_own_spelling():
    with _ChatServer(" k7xq2 ") as server:
        chosen = adjudicate_candidates(b"\x89PNG", _candidates("K7XQ2", "6B5CJ"), base_url=server.url)

    assert chosen == "K7XQ2"


@pytest.mark.unit
def test_the_call_is_deterministic_and_short():
    with _ChatServer("K7XQ2") as server:
        adjudicate_candidates(b"\x89PNG", _candidates("K7XQ2"), base_url=server.url)

    body = server.requests[0]
    assert body["temperature"] == 0.0
    assert body["max_tokens"] == 24


@pytest.mark.unit
def test_a_decline_stays_a_decline():
    with _ChatServer("NONE") as server:
        assert adjudicate_candidates(b"\x89PNG", _candidates("K7XQ2"), base_url=server.url) is None


@pytest.mark.unit
def test_an_empty_reply_is_no_choice():
    with _ChatServer("   ") as server:
        assert adjudicate_candidates(b"\x89PNG", _candidates("K7XQ2"), base_url=server.url) is None


@pytest.mark.unit
def test_a_reply_outside_the_candidate_set_is_refused():
    """The model may not smuggle in a reading the panel never proposed."""
    with _ChatServer("9D9ER") as server:
        assert adjudicate_candidates(b"\x89PNG", _candidates("K7XQ2", "6B5CJ"), base_url=server.url) is None


@pytest.mark.unit
def test_a_rejected_candidate_cannot_be_chosen():
    with _ChatServer("K7XQ2") as server:
        chosen = adjudicate_candidates(
            b"\x89PNG", _candidates("K7XQ2"), previous=["K7XQ2"], base_url=server.url
        )

    assert chosen is None


@pytest.mark.unit
def test_no_candidates_means_no_request():
    with _ChatServer("K7XQ2") as server:
        assert adjudicate_candidates(b"\x89PNG", [], base_url=server.url) is None
        assert adjudicate_candidates(b"\x89PNG", _candidates("  "), base_url=server.url) is None
        assert adjudicate_candidates(b"", _candidates("K7XQ2"), base_url=server.url) is None

    assert server.requests == []


@pytest.mark.unit
def test_an_unreachable_proxy_is_no_choice():
    assert (
        adjudicate_candidates(b"\x89PNG", _candidates("K7XQ2"), base_url="http://127.0.0.1:9") is None
    )


@pytest.mark.unit
def test_a_failed_status_is_no_choice():
    with _ChatServer("K7XQ2", status=500) as server:
        assert adjudicate_candidates(b"\x89PNG", _candidates("K7XQ2"), base_url=server.url) is None


# ── Tiering: adjudication before the blind read ─────────────────────────────


def _outcome(candidates, reading=None):
    return PanelOutcome(
        reading=reading,
        candidates=tuple(
            OcrCandidate(text=text, weight=1.0, votes=1, best_score=0.7, best_variant="bin")
            for text in candidates
        ),
        share=0.4,
    )


@pytest.mark.unit
def test_the_panels_candidates_are_adjudicated_before_the_image_is_read_blind(monkeypatch):
    from ai_captcha import ocr_engine

    monkeypatch.setattr(ocr_engine, "read_captcha", lambda image, previous=(): None)
    monkeypatch.setattr(
        ocr_engine,
        "analyse_captcha",
        lambda image, previous=(): _outcome(["K7XQ2", "6B5CJ"]),
    )
    monkeypatch.setattr(bridge, "adjudicate_candidates", lambda image, candidates, **kwargs: "6B5CJ")

    def explode(*_args, **_kwargs):
        raise AssertionError("the blind vision read must not run after an adjudication")

    monkeypatch.setattr(bridge, "solve_image_via_proxy", explode)

    assert solve_captcha_image(b"\x89PNG") == "6B5CJ"


@pytest.mark.unit
def test_the_blind_read_runs_when_adjudication_declines(monkeypatch):
    from ai_captcha import ocr_engine

    monkeypatch.setattr(ocr_engine, "read_captcha", lambda image, previous=(): None)
    monkeypatch.setattr(
        ocr_engine, "analyse_captcha", lambda image, previous=(): _outcome(["K7XQ2"])
    )
    monkeypatch.setattr(bridge, "adjudicate_candidates", lambda image, candidates, **kwargs: None)
    monkeypatch.setattr(bridge, "solve_image_via_proxy", lambda image, **kwargs: "a9Bd4")

    assert solve_captcha_image(b"\x89PNG") == "a9Bd4"


@pytest.mark.unit
def test_no_candidates_goes_straight_to_the_blind_read(monkeypatch):
    from ai_captcha import ocr_engine

    monkeypatch.setattr(ocr_engine, "read_captcha", lambda image, previous=(): None)
    monkeypatch.setattr(ocr_engine, "analyse_captcha", lambda image, previous=(): _outcome([]))

    def explode(*_args, **_kwargs):
        raise AssertionError("nothing to adjudicate")

    monkeypatch.setattr(bridge, "adjudicate_candidates", explode)
    monkeypatch.setattr(bridge, "solve_image_via_proxy", lambda image, **kwargs: "a9Bd4")

    assert solve_captcha_image(b"\x89PNG") == "a9Bd4"


@pytest.mark.unit
def test_a_local_answer_never_reaches_the_model(monkeypatch):
    from ai_captcha import ocr_engine

    monkeypatch.setattr(ocr_engine, "read_captcha", lambda image, previous=(): "K7XQ2")

    def explode(*_args, **_kwargs):
        raise AssertionError("the model must not be asked")

    monkeypatch.setattr(bridge, "adjudicate_candidates", explode)
    monkeypatch.setattr(bridge, "solve_image_via_proxy", explode)

    assert solve_captcha_image(b"\x89PNG") == "K7XQ2"


@pytest.mark.unit
def test_a_broken_panel_falls_back_to_the_blind_read(monkeypatch):
    from ai_captcha import ocr_engine

    monkeypatch.setattr(ocr_engine, "read_captcha", lambda image, previous=(): None)

    def explode(*_args, **_kwargs):
        raise RuntimeError("panel crashed")

    monkeypatch.setattr(ocr_engine, "analyse_captcha", explode)
    monkeypatch.setattr(bridge, "solve_image_via_proxy", lambda image, **kwargs: "a9Bd4")

    assert solve_captcha_image(b"\x89PNG") == "a9Bd4"


@pytest.mark.unit
def test_a_reading_supplied_by_the_panel_is_used_as_is(monkeypatch):
    """A panel that voted during the adjudication call answers without the model."""
    from ai_captcha import ocr_engine

    reading = OcrReading(
        text="W4nQ7", score=0.93, variant="bin", mode="line", elapsed_ms=42.0, votes=2
    )
    monkeypatch.setattr(ocr_engine, "read_captcha", lambda image, previous=(): None)
    monkeypatch.setattr(
        ocr_engine, "analyse_captcha", lambda image, previous=(): _outcome([], reading=reading)
    )

    def explode(*_args, **_kwargs):
        raise AssertionError("the panel already answered")

    monkeypatch.setattr(bridge, "adjudicate_candidates", explode)

    assert solve_captcha_image(b"\x89PNG") == "W4nQ7"
