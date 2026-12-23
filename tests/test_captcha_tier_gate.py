"""Wiring checks for the CAPTCHA tier gate in ``validator_pro_v2.py``.

The validator module cannot be imported in every environment (it pulls in
Tkinter and undetected-chromedriver), so ``_captcha_tiers_available`` is compiled
out of the module's AST and exercised against stubs. What is under test is the
rule the solve loop depends on: the block runs when any tier can answer, and the
credential-free local OCR tier counts.
"""

from __future__ import annotations

import ast
import pathlib
import sys
import types

import pytest

pytestmark = pytest.mark.unit

SOURCE = pathlib.Path(__file__).resolve().parents[1] / "validator_pro_v2.py"
WANTED = "_captcha_tiers_available"


class _Toggle:
    def __init__(self, value: bool):
        self.value = value

    def get(self) -> bool:
        return self.value


def _load_gate(proxy_enabled: bool = False):
    tree = ast.parse(SOURCE.read_text(encoding="utf-8"))
    body = [
        node
        for node in tree.body
        if isinstance(node, ast.FunctionDef) and node.name == WANTED
    ]
    assert body, "the CAPTCHA tier gate moved"

    namespace = {"var_claude_proxy_enabled": _Toggle(proxy_enabled)}
    module = ast.Module(body=body, type_ignores=[])
    exec(compile(module, str(SOURCE), "exec"), namespace)
    return namespace[WANTED]


def _install_ocr(monkeypatch, *, enabled: bool, available: bool):
    """Register a stand-in ai_captcha.ocr_engine for the gate's lazy import."""
    module = types.ModuleType("ai_captcha.ocr_engine")
    module.ocr_enabled = lambda: enabled
    module.is_available = lambda: available
    monkeypatch.setitem(sys.modules, "ai_captcha.ocr_engine", module)


def test_keys_alone_open_the_gate():
    assert _load_gate()(["sk-or-v1-abc"]) is True


def test_blank_keys_do_not_open_the_gate(monkeypatch):
    _install_ocr(monkeypatch, enabled=True, available=False)

    assert _load_gate()(["", "   "]) is False


def test_the_proxy_toggle_opens_the_gate(monkeypatch):
    _install_ocr(monkeypatch, enabled=True, available=False)

    assert _load_gate(proxy_enabled=True)(None) is True


def test_the_local_ocr_tier_opens_the_gate_without_credentials(monkeypatch):
    _install_ocr(monkeypatch, enabled=True, available=True)

    assert _load_gate()(None) is True


def test_a_disabled_or_missing_ocr_tier_leaves_the_gate_shut(monkeypatch):
    _install_ocr(monkeypatch, enabled=False, available=True)
    assert _load_gate()(None) is False

    _install_ocr(monkeypatch, enabled=True, available=False)
    assert _load_gate()(None) is False


def test_a_broken_ocr_import_leaves_the_gate_shut(monkeypatch):
    monkeypatch.setitem(sys.modules, "ai_captcha.ocr_engine", None)

    assert _load_gate()(None) is False
