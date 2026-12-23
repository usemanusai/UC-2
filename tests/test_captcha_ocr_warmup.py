"""Wiring checks for the run-start OCR warmup in ``validator_pro_v2.py``.

The validator module cannot be imported in every environment (it pulls in
Tkinter and undetected-chromedriver), so ``_prewarm_local_ocr`` is compiled out
of the module's AST and exercised against stubs. What is under test is the rule
the run depends on: the engine is warmed once, in the background, and a disabled
or missing tier costs nothing.
"""

from __future__ import annotations

import ast
import pathlib
import sys
import threading
import types

import pytest

pytestmark = pytest.mark.unit

SOURCE = pathlib.Path(__file__).resolve().parents[1] / "validator_pro_v2.py"
WANTED = "_prewarm_local_ocr"


class _Engine:
    """Records the calls the warmup thread makes, and signals when it is done."""

    def __init__(self, done: threading.Event, raises: Exception | None = None):
        self.done = done
        self.raises = raises
        self.built = 0
        self.reads = []

    def engine(self):
        self.built += 1
        if self.raises is not None:
            raise self.raises
        return object()

    def read(self, image_bytes):
        self.reads.append(image_bytes)
        self.done.set()
        return None


def _load_warmup(messages):
    tree = ast.parse(SOURCE.read_text(encoding="utf-8"))
    body = [
        node
        for node in tree.body
        if isinstance(node, ast.FunctionDef) and node.name == WANTED
    ]
    assert body, "the OCR warmup moved"

    namespace = {
        "threading": threading,
        "print_action": messages.append,
        "Fore": type("Fore", (), {"CYAN": "", "YELLOW": ""}),
        "Style": type("Style", (), {"RESET_ALL": ""}),
    }
    module = ast.Module(body=body, type_ignores=[])
    exec(compile(module, str(SOURCE), "exec"), namespace)
    return namespace[WANTED]


def _install(monkeypatch, *, enabled: bool, available: bool, engine: _Engine):
    ocr_engine = types.ModuleType("ai_captcha.ocr_engine")
    ocr_engine.ocr_enabled = lambda: enabled
    ocr_engine.is_available = lambda: available
    ocr_engine.get_engine = lambda: engine
    monkeypatch.setitem(sys.modules, "ai_captcha.ocr_engine", ocr_engine)

    daemon = types.ModuleType("ai_captcha.ocr_daemon")
    daemon._warmup_png = lambda: b"\x89PNG-warmup"
    monkeypatch.setitem(sys.modules, "ai_captcha.ocr_daemon", daemon)


def test_an_enabled_tier_is_warmed_in_the_background(monkeypatch):
    done = threading.Event()
    engine = _Engine(done)
    _install(monkeypatch, enabled=True, available=True, engine=engine)
    messages = []

    assert _load_warmup(messages)() is True
    assert done.wait(5.0), "the warmup thread must run the first inference"
    assert engine.built == 1
    assert engine.reads == [b"\x89PNG-warmup"]
    assert any("warm and ready" in message for message in messages)


def test_a_disabled_tier_starts_nothing(monkeypatch):
    done = threading.Event()
    engine = _Engine(done)
    _install(monkeypatch, enabled=False, available=True, engine=engine)

    assert _load_warmup([])() is False
    assert not done.wait(0.2)
    assert engine.built == 0


def test_a_missing_package_starts_nothing(monkeypatch):
    done = threading.Event()
    engine = _Engine(done)
    _install(monkeypatch, enabled=True, available=False, engine=engine)

    assert _load_warmup([])() is False
    assert engine.built == 0


def test_a_failing_warmup_is_reported_and_not_fatal(monkeypatch):
    done = threading.Event()
    engine = _Engine(done, raises=RuntimeError("model files missing"))
    _install(monkeypatch, enabled=True, available=True, engine=engine)
    messages = []

    assert _load_warmup(messages)() is True
    for _ in range(100):
        if any("Warmup failed" in message for message in messages):
            break
        threading.Event().wait(0.02)
    assert any("model files missing" in message for message in messages)


def test_a_broken_import_reports_no_warmup(monkeypatch):
    monkeypatch.setitem(sys.modules, "ai_captcha.ocr_engine", None)

    assert _load_warmup([])() is False
