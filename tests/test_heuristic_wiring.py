"""Wiring checks for the Tier-2 heuristic finder in ``validator_pro_v2.py``.

The validator module cannot be imported in every environment (it pulls in
Tkinter and undetected-chromedriver), so the two functions that implement the
tier are compiled out of the module's AST and exercised against stubs. That
keeps the batched-probe contract — one page-side pass, budgeted sweep only when
the probe is unavailable — under test without a browser.
"""

from __future__ import annotations

import ast
import pathlib

import pytest

pytestmark = pytest.mark.unit

SOURCE = pathlib.Path(__file__).resolve().parents[1] / "validator_pro_v2.py"

WANTED = ("_sequential_heuristic_sweep", "_fast_heuristic_find_element")


class _SwitchTo:
    def __init__(self):
        self.calls = 0

    def default_content(self):
        self.calls += 1


class _Browser:
    def __init__(self):
        self.switch_to = _SwitchTo()


def _load_finder():
    tree = ast.parse(SOURCE.read_text(encoding="utf-8"))
    body = [
        node
        for node in tree.body
        if isinstance(node, ast.FunctionDef) and node.name in WANTED
    ]
    assert {node.name for node in body} == set(WANTED), "finder functions moved"

    namespace = {
        "time": __import__("time"),
        "By": type("By", (), {"CSS_SELECTOR": "css selector"}),
        "Fore": type("Fore", (), {"CYAN": "", "GREEN": "", "YELLOW": "", "RED": ""}),
        "Style": type("Style", (), {"RESET_ALL": ""}),
        "_HEURISTIC_SELECTORS": {"email": ["input#email", "input[type='email']"]},
        "_HEURISTIC_SWEEP_BUDGET_S": 20.0,
        "_find_element_in_frames": lambda browser, by, selector: None,
        "_save_discovered_selector_to_gui": lambda field, selector: None,
        "print_action": lambda message: None,
        "_run_sync": lambda value: value,
    }
    module = ast.Module(body=body, type_ignores=[])
    exec(compile(module, str(SOURCE), "exec"), namespace)
    return namespace


def test_batch_probe_result_is_returned_and_saved():
    namespace = _load_finder()
    saved = []
    element = object()
    namespace["_save_discovered_selector_to_gui"] = lambda field, selector: saved.append(
        (field, selector)
    )
    namespace["probe_frames"] = lambda browser, selectors, kind, run_sync=None: (
        "input#email",
        element,
    )

    result = namespace["_fast_heuristic_find_element"](_Browser(), "email")

    assert result is element
    assert saved == [("email", "input#email")]


def test_batch_probe_failure_falls_back_to_the_sweep():
    namespace = _load_finder()
    element = object()
    namespace["probe_frames"] = lambda *args, **kwargs: (_ for _ in ()).throw(
        RuntimeError("no script evaluation")
    )
    namespace["_find_element_in_frames"] = lambda browser, by, selector: element

    result = namespace["_fast_heuristic_find_element"](_Browser(), "email")

    assert result is element


def test_no_match_does_not_run_the_sweep():
    namespace = _load_finder()
    calls = []
    namespace["probe_frames"] = lambda *args, **kwargs: None
    namespace["_find_element_in_frames"] = lambda *args: calls.append(args)

    result = namespace["_fast_heuristic_find_element"](_Browser(), "email")

    assert result is None
    assert calls == []


def test_unknown_field_returns_none_without_probing():
    namespace = _load_finder()
    namespace["probe_frames"] = lambda *args, **kwargs: pytest.fail("probed")

    assert namespace["_fast_heuristic_find_element"](_Browser(), "otp") is None
