"""Coverage for `human_jitter`: cursor paths, typing schedules, and scrolling.

Nothing here touches the real desktop: `pyautogui` (an OS-level input device) is
substituted by a recorder, and the persona/clock are virtual so the timing
behaviour can be asserted exactly. Everything else — the Bézier maths, the fBm
noise, the typo generator, the scheduler — is the production code.
"""

from __future__ import annotations

import asyncio
import sys
import types

import pytest
from selenium.webdriver.common.keys import Keys

import human_jitter
from human_jitter import HumanJitter


class Clock:
    def __init__(self):
        self.sleeps = []

    def sleep(self, seconds):
        self.sleeps.append(seconds)

    def time(self):
        return 0.0


class FakePyAutoGUI(types.ModuleType):
    """Records OS-level input without driving the real desktop."""

    def __init__(self, *, position=(0, 0), fail=()):
        super().__init__("pyautogui")
        self._position = position
        self.fail = set(fail)
        self.moves = []
        self.clicks = 0
        self.writes = []
        self.key_events = []

    def position(self):
        return self._position

    def moveTo(self, x, y):  # noqa: N802 - mirrors pyautogui
        if "moveTo" in self.fail:
            raise RuntimeError("desktop unavailable")
        self.moves.append((x, y))

    def click(self):
        self.clicks += 1

    def write(self, key):
        if "write" in self.fail:
            raise RuntimeError("cannot write")
        self.writes.append(key)

    def keyDown(self, key):  # noqa: N802
        if "keyDown" in self.fail:
            raise RuntimeError("cannot press")
        self.key_events.append(("down", key))

    def keyUp(self, key):  # noqa: N802
        if "keyUp" in self.fail:
            raise RuntimeError("cannot release")
        self.key_events.append(("up", key))


@pytest.fixture
def clock(monkeypatch):
    fake = Clock()
    monkeypatch.setattr(human_jitter, "time", fake)
    return fake


@pytest.fixture
def pyautogui(monkeypatch):
    fake = FakePyAutoGUI()
    monkeypatch.setitem(sys.modules, "pyautogui", fake)
    return fake


@pytest.fixture(autouse=True)
def restore_persona(monkeypatch):
    monkeypatch.setattr(
        HumanJitter,
        "current_persona",
        {
            "type": "systematic_researcher",
            "wpm": 60,
            "hesitation": 0.05,
            "curve_offset": 50,
            "scroll_aggressiveness": 0.3,
        },
    )
    monkeypatch.setattr(human_jitter, "_USE_HID_SPOOF", False)
    monkeypatch.setattr(human_jitter, "_hid_spoofer", None)


class Spoofer:
    def __init__(self, *, error=None):
        self.error = error
        self.paths = []
        self.key_events = []
        self.typed = []

    def move_path(self, path, inter_delay_ms=None):
        self.paths.append((list(path), inter_delay_ms))

    def key_down(self, key):
        if self.error:
            raise self.error
        self.key_events.append(("down", key))

    def key_up(self, key):
        if self.error:
            raise self.error
        self.key_events.append(("up", key))

    def type_char(self, char, hold_ms=None):
        if self.error:
            raise self.error
        self.typed.append((char, hold_ms))


# ── Persona ───────────────────────────────────────────────────────────────


@pytest.mark.unit
def test_set_persona_merges_the_new_signature(caplog):
    import logging

    with caplog.at_level(logging.INFO):
        HumanJitter.set_persona({"type": "chameleon", "wpm": 95})

    assert HumanJitter.current_persona["type"] == "chameleon"
    assert HumanJitter.current_persona["wpm"] == 95
    assert HumanJitter.current_persona["hesitation"] == 0.05
    assert "Persona updated: chameleon" in caplog.text


# ── Bézier maths ──────────────────────────────────────────────────────────


@pytest.mark.unit
def test_bezier_curve_has_steps_plus_one_points():
    path = HumanJitter.bezier_curve((0, 0), (10, 20), (30, 40), (50, 60), steps=10)

    assert len(path) == 11
    assert path[0] == (0, 0)
    assert path[-1] == (50, 60)


@pytest.mark.unit
def test_bezier_curve_with_easing_defaults_to_a_sine_ease():
    linear = HumanJitter.bezier_curve_with_easing(
        (0, 0), (0, 0), (100, 0), (100, 0), steps=4, easing_fn=lambda u: u
    )
    eased = HumanJitter.bezier_curve_with_easing((0, 0), (0, 0), (100, 0), (100, 0), steps=4)

    assert linear[0] == (0, 0)
    assert eased[0] == (0, 0)
    assert eased[-1] == linear[-1]
    assert [point[0] for point in eased] != [point[0] for point in linear]


@pytest.mark.unit
def test_bezier_curve_is_monotonic_on_x_for_a_forward_path():
    path = HumanJitter.bezier_curve((0, 0), (100, 0), (200, 0), (300, 0), steps=20)
    xs = [point[0] for point in path]

    assert xs == sorted(xs)
    assert xs[0] == 0 and xs[-1] == 300


# ── move_mouse_stealth ────────────────────────────────────────────────────


@pytest.mark.unit
def test_move_mouse_stealth_walks_a_bezier_path(pyautogui, clock, monkeypatch):
    monkeypatch.setattr(human_jitter.random, "random", lambda: 0.5)

    HumanJitter.move_mouse_stealth(400, 300)

    assert pyautogui.moves
    assert pyautogui.moves[-1] == (400, 300)
    assert pyautogui.clicks == 0
    assert all(0.001 <= pause <= 0.005 for pause in clock.sleeps)
    assert len(clock.sleeps) == len(pyautogui.moves)


@pytest.mark.unit
def test_move_mouse_stealth_short_distance_is_a_single_hop(pyautogui, clock, monkeypatch):
    monkeypatch.setattr(human_jitter.random, "random", lambda: 0.5)
    pyautogui._position = (100, 100)

    HumanJitter.move_mouse_stealth(102, 101)

    assert pyautogui.moves == [(102, 101)]


@pytest.mark.unit
def test_move_mouse_stealth_uses_the_hid_spoofer_when_enabled(pyautogui, monkeypatch):
    spoofer = Spoofer()
    monkeypatch.setattr(human_jitter, "_USE_HID_SPOOF", True)
    monkeypatch.setattr(human_jitter, "_hid_spoofer", spoofer)
    monkeypatch.setattr(human_jitter.random, "random", lambda: 0.5)

    HumanJitter.move_mouse_stealth(300, 200)

    assert pyautogui.moves == []
    assert spoofer.paths and spoofer.paths[0][0][-1] == (300, 200)
    assert 1.0 <= spoofer.paths[0][1] <= 5.0


@pytest.mark.unit
def test_move_mouse_stealth_misclick_path_uses_the_element_size(pyautogui, clock, monkeypatch):
    sequence = iter([0.01, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5])
    monkeypatch.setattr(human_jitter.random, "random", lambda: next(sequence, 0.5))
    monkeypatch.setattr(human_jitter.random, "randint", lambda low, high: high)
    monkeypatch.setattr(human_jitter.random, "choice", lambda seq: seq[0])

    class _Element:
        size = {"width": 80, "height": 40}

    HumanJitter.move_mouse_stealth(500, 500, element=_Element())

    assert pyautogui.clicks == 1
    assert pyautogui.moves[-1] == (500, 500)
    assert any(0.15 <= pause <= 0.40 for pause in clock.sleeps)


@pytest.mark.unit
def test_move_mouse_stealth_misclick_clamps_to_the_viewport(pyautogui, monkeypatch):
    monkeypatch.setattr(human_jitter.random, "random", lambda: 0.01)
    monkeypatch.setattr(human_jitter.random, "randint", lambda low, high: high)
    monkeypatch.setattr(human_jitter.random, "choice", lambda seq: seq[1])

    HumanJitter.move_mouse_stealth(10, 10, element_width=4000, element_height=4000)

    # The misclick target itself is clamped; the Bézier control points are not.
    assert (1920, 1080) in pyautogui.moves
    assert pyautogui.moves[-1] == (10, 10)


@pytest.mark.unit
def test_move_mouse_stealth_misclick_tolerates_a_broken_element(pyautogui, monkeypatch):
    monkeypatch.setattr(human_jitter.random, "random", lambda: 0.01)
    monkeypatch.setattr(human_jitter.random, "randint", lambda low, high: low)
    monkeypatch.setattr(human_jitter.random, "choice", lambda seq: seq[0])

    class _Element:
        @property
        def size(self):
            raise RuntimeError("element is stale")

    HumanJitter.move_mouse_stealth(600, 600, element=_Element())

    assert pyautogui.clicks == 1


@pytest.mark.unit
def test_move_mouse_stealth_never_misclicks_when_not_clicking(pyautogui, monkeypatch):
    monkeypatch.setattr(human_jitter.random, "random", lambda: 0.01)

    HumanJitter.move_mouse_stealth(200, 100, is_click=False)

    assert pyautogui.clicks == 0
    assert pyautogui.moves[-1] == (200, 100)


# ── Typing operation generator ────────────────────────────────────────────


@pytest.mark.unit
def test_typing_operations_emit_one_type_per_character(monkeypatch):
    monkeypatch.setattr(human_jitter.random, "random", lambda: 0.99)

    operations = HumanJitter._generate_typing_operations("hello world")

    assert [op.get("char") for op in operations] == list("hello world")
    assert all(op["op"] == "type" for op in operations)


@pytest.mark.unit
def test_typing_operations_insert_a_corrected_typo(monkeypatch):
    sequence = iter([0.0, 0.99])
    monkeypatch.setattr(human_jitter.random, "random", lambda: next(sequence, 0.99))
    monkeypatch.setattr(human_jitter.random, "randint", lambda low, high: 1)
    monkeypatch.setattr(human_jitter.random, "choice", lambda seq: seq[0])

    operations = HumanJitter._generate_typing_operations("hello")

    kinds = [op["op"] for op in operations]
    assert kinds == ["type", "type", "wait", "backspace", "wait", "type", "type", "type", "type"]
    assert operations[0]["char"] == "h"
    assert operations[1]["char"] != "e"
    assert operations[3]["op"] == "backspace"
    assert operations[5]["char"] == "e"
    assert [op["char"] for op in operations[5:]] == ["e", "l", "l", "o"]


@pytest.mark.unit
def test_typing_operations_uppercase_the_typo_for_capital_letters(monkeypatch):
    sequence = iter([0.0, 0.0])
    monkeypatch.setattr(human_jitter.random, "random", lambda: next(sequence, 0.99))
    monkeypatch.setattr(human_jitter.random, "randint", lambda low, high: 0)
    monkeypatch.setattr(human_jitter.random, "choice", lambda seq: "q")

    operations = HumanJitter._generate_typing_operations("World")

    typed = [op for op in operations if op["op"] == "type"]
    assert typed[0]["char"] == "Q"
    assert typed[1]["char"] == "W"


@pytest.mark.unit
def test_typing_operations_handles_single_char_words_and_punctuation(monkeypatch):
    monkeypatch.setattr(human_jitter.random, "random", lambda: 0.99)

    operations = HumanJitter._generate_typing_operations("a, b!")

    assert [op["char"] for op in operations] == ["a", ",", " ", "b", "!"]


@pytest.mark.unit
def test_typing_operations_with_digits_uses_the_numeric_neighbours(monkeypatch):
    sequence = iter([0.0])
    monkeypatch.setattr(human_jitter.random, "random", lambda: next(sequence, 0.99))
    monkeypatch.setattr(human_jitter.random, "randint", lambda low, high: 0)
    monkeypatch.setattr(human_jitter.random, "choice", lambda seq: seq[-1])

    operations = HumanJitter._generate_typing_operations("12")

    assert operations[0]["char"] == "q"  # neighbour list for '1' is "2q"


# ── human_typing (element path) ───────────────────────────────────────────


class TypingElement:
    def __init__(self, *, capabilities=None, click_error=None, send_error_on=None):
        self.typed = []
        self.clicks = 0
        self._capabilities = capabilities or {"headless": False}
        self._click_error = click_error
        self._send_error_on = send_error_on
        self.parent = None

    def click(self):
        self.clicks += 1
        if self._click_error:
            raise self._click_error

    def send_keys(self, *values):
        for value in values:
            if self._send_error_on is not None and value == self._send_error_on:
                raise RuntimeError("element is not interactable")
        self.typed.extend(values)


@pytest.mark.unit
def test_human_typing_sends_every_character_to_the_element(clock, capsys, monkeypatch):
    monkeypatch.setattr(human_jitter.random, "random", lambda: 0.99)
    element = TypingElement()

    HumanJitter.human_typing("abc", element)

    assert element.clicks == 1
    assert element.typed == ["a", "b", "c"]
    assert clock.sleeps


@pytest.mark.unit
def test_human_typing_sends_backspaces_for_typos(clock, monkeypatch):
    sequence = iter([0.0, 0.99, 0.99, 0.99])
    monkeypatch.setattr(human_jitter.random, "random", lambda: next(sequence, 0.99))
    monkeypatch.setattr(human_jitter.random, "randint", lambda low, high: 0)
    monkeypatch.setattr(human_jitter.random, "choice", lambda seq: seq[0])
    element = TypingElement()

    HumanJitter.human_typing("cat", element)

    assert Keys.BACKSPACE in element.typed
    assert element.typed[-2:] == ["a", "t"]


@pytest.mark.unit
def test_human_typing_falls_back_when_the_first_send_fails(clock, monkeypatch):
    monkeypatch.setattr(human_jitter.random, "random", lambda: 0.99)
    element = TypingElement()

    calls = {"count": 0}
    real_send = element.send_keys

    def _send_keys(*values):
        calls["count"] += 1
        if calls["count"] == 1:
            raise RuntimeError("transient")
        return real_send(*values)

    element.send_keys = _send_keys

    HumanJitter.human_typing("ab", element)

    assert element.typed == ["a", "b"]


@pytest.mark.unit
def test_human_typing_swallows_a_permanent_send_failure(clock, monkeypatch, capsys):
    monkeypatch.setattr(human_jitter.random, "random", lambda: 0.99)

    class _Dead(TypingElement):
        def send_keys(self, *values):
            raise RuntimeError("element is gone")

    HumanJitter.human_typing("ab", _Dead())


@pytest.mark.unit
def test_human_typing_survives_a_failing_click(clock, monkeypatch):
    monkeypatch.setattr(human_jitter.random, "random", lambda: 0.99)
    element = TypingElement(click_error=RuntimeError("covered by an overlay"))

    HumanJitter.human_typing("ab", element)

    assert element.typed == ["a", "b"]


@pytest.mark.unit
def test_human_typing_reads_headless_state_from_the_parent(clock, monkeypatch):
    monkeypatch.setattr(human_jitter.random, "random", lambda: 0.99)
    element = TypingElement(capabilities={"browserName": "chrome", "headless": True})
    element.parent = type("Driver", (), {"capabilities": {"args": ["--headless=new"]}})()

    HumanJitter.human_typing("ab", element)

    assert element.typed == ["a", "b"]


@pytest.mark.unit
def test_human_typing_handles_awaitable_element_methods(clock, monkeypatch):
    """selenium-driverless returns coroutines; they must be awaited, not dropped."""
    monkeypatch.setattr(human_jitter.random, "random", lambda: 0.99)
    typed = []

    class _AsyncElement:
        capabilities = {"browserName": "chrome"}

        async def click(self):
            typed.append("click")

        async def send_keys(self, *values):
            typed.extend(values)

        @property
        def parent(self):
            return type("Driver", (), {"capabilities": {"headless": False}})()

    HumanJitter.human_typing("ab", _AsyncElement())

    assert typed == ["click", "a", "b"]


@pytest.mark.unit
def test_human_typing_survives_a_broken_parent_lookup(clock, monkeypatch):
    monkeypatch.setattr(human_jitter.random, "random", lambda: 0.99)
    element = TypingElement()

    class _BrokenParent:
        @property
        def parent(self):
            raise RuntimeError("no parent")

    element.__class__ = type("B", (TypingElement,), {"parent": _BrokenParent.parent})

    HumanJitter.human_typing("a", element)


# ── human_typing (physical path) ──────────────────────────────────────────


@pytest.mark.unit
def test_human_typing_without_an_element_uses_pyautogui(pyautogui, clock, monkeypatch):
    monkeypatch.setattr(human_jitter.random, "random", lambda: 0.99)

    HumanJitter.human_typing("ab")

    assert pyautogui.key_events[:2] == [("down", "a"), ("up", "a")]
    assert pyautogui.key_events[-2:] == [("down", "b"), ("up", "b")]
    assert clock.sleeps


@pytest.mark.unit
def test_human_typing_maps_shifted_characters(pyautogui, clock, monkeypatch):
    monkeypatch.setattr(human_jitter.random, "random", lambda: 0.99)

    HumanJitter.human_typing("A!")

    keys = [event[1] for event in pyautogui.key_events]
    assert keys == ["shift", "a", "a", "shift", "shift", "1", "1", "shift"]


@pytest.mark.unit
def test_human_typing_maps_newline_and_tab(pyautogui, clock, monkeypatch):
    monkeypatch.setattr(human_jitter.random, "random", lambda: 0.99)

    HumanJitter.human_typing("\n\t")

    assert [event[1] for event in pyautogui.key_events] == ["enter", "enter", "tab", "tab"]


@pytest.mark.unit
def test_human_typing_presses_unmapped_characters(pyautogui, clock, monkeypatch):
    monkeypatch.setattr(human_jitter.random, "random", lambda: 0.99)

    HumanJitter.human_typing("€")

    assert pyautogui.writes == ["€"]


@pytest.mark.unit
def test_human_typing_falls_back_to_write_when_key_down_fails(clock, monkeypatch):
    fake = FakePyAutoGUI(fail={"keyDown"})
    monkeypatch.setitem(sys.modules, "pyautogui", fake)
    monkeypatch.setattr(human_jitter.random, "random", lambda: 0.99)

    HumanJitter.human_typing("ab")

    assert fake.writes == ["a", "b"]


@pytest.mark.unit
def test_human_typing_schedules_key_overlaps(pyautogui, clock, monkeypatch):
    monkeypatch.setattr(human_jitter.random, "random", lambda: 0.2)

    HumanJitter.human_typing("abcde")

    assert len(pyautogui.key_events) == 10


# ── _hid_type_events ──────────────────────────────────────────────────────


@pytest.mark.unit
def test_hid_type_events_uses_the_spoofer(clock, monkeypatch):
    spoofer = Spoofer()
    monkeypatch.setattr(human_jitter, "_USE_HID_SPOOF", True)
    monkeypatch.setattr(human_jitter, "_hid_spoofer", spoofer)
    events = [(0.0, "down", "a"), (0.05, "up", "a"), (0.10, "press", "bc")]

    HumanJitter._hid_type_events(events)

    assert spoofer.key_events == [("down", "a"), ("up", "a")]
    assert spoofer.typed == [("b", 60), ("c", 60)]


@pytest.mark.unit
def test_hid_type_events_falls_back_to_pyautogui(clock, monkeypatch):
    fake = FakePyAutoGUI()
    monkeypatch.setitem(sys.modules, "pyautogui", fake)
    events = [(0.0, "down", "a"), (0.05, "up", "a"), (0.10, "press", "b")]

    HumanJitter._hid_type_events(events)

    assert fake.key_events == [("down", "a"), ("up", "a")]
    assert fake.writes == ["b"]


@pytest.mark.unit
def test_hid_type_events_swallows_spoofer_failures(clock, monkeypatch):
    spoofer = Spoofer(error=RuntimeError("driver is gone"))
    monkeypatch.setattr(human_jitter, "_USE_HID_SPOOF", True)
    monkeypatch.setattr(human_jitter, "_hid_spoofer", spoofer)

    HumanJitter._hid_type_events([(0.0, "down", "a"), (0.01, "press", "b")])


@pytest.mark.unit
def test_hid_type_events_falls_back_when_pyautogui_rejects_the_key(clock, monkeypatch):
    fake = FakePyAutoGUI(fail={"keyDown"})
    monkeypatch.setitem(sys.modules, "pyautogui", fake)

    HumanJitter._hid_type_events([(0.0, "down", "a")])

    assert fake.writes == ["a"]


@pytest.mark.unit
def test_hid_type_events_is_silent_when_every_backend_fails(clock, monkeypatch):
    fake = FakePyAutoGUI(fail={"keyDown", "write"})
    monkeypatch.setitem(sys.modules, "pyautogui", fake)

    HumanJitter._hid_type_events([(0.0, "down", "a")])


# ── random_scroll ─────────────────────────────────────────────────────────


class ScrollBrowser:
    def __init__(self):
        self.scripts = []

    def execute_script(self, script):
        self.scripts.append(script)


@pytest.mark.unit
def test_random_scroll_emits_a_bounded_sequence(clock, monkeypatch):
    monkeypatch.setattr(human_jitter.random, "randint", lambda low, high: 5)
    browser = ScrollBrowser()

    HumanJitter.random_scroll(browser)

    assert len(browser.scripts) == 5
    offsets = [int(script.split(", ")[1].rstrip(");")) for script in browser.scripts]
    assert all(abs(offset) <= 300 * (1.0 + 0.3 * 2) + 1 for offset in offsets)
    assert len(clock.sleeps) == 5


@pytest.mark.unit
def test_random_scroll_can_scroll_upwards(clock, monkeypatch):
    monkeypatch.setattr(human_jitter.random, "randint", lambda low, high: 6)
    monkeypatch.setattr(human_jitter.random, "random", lambda: 0.1)
    browser = ScrollBrowser()

    HumanJitter.random_scroll(browser)

    assert all(int(s.split(", ")[1].rstrip(");")) <= 0 for s in browser.scripts)


@pytest.mark.unit
def test_random_scroll_falls_back_to_uniform_steps(clock, monkeypatch):
    import numpy as np

    monkeypatch.setattr(human_jitter.random, "randint", lambda low, high: 4)
    monkeypatch.setattr(human_jitter, "generate_fbm", lambda steps, **kwargs: np.zeros(steps))
    browser = ScrollBrowser()

    HumanJitter.random_scroll(browser)

    assert len(browser.scripts) == 4


@pytest.mark.unit
def test_random_scroll_respects_scroll_aggressiveness(clock, monkeypatch):
    HumanJitter.current_persona["scroll_aggressiveness"] = 0.9
    monkeypatch.setattr(human_jitter.random, "randint", lambda low, high: high)
    browser = ScrollBrowser()
    captured = []

    def _record(script):
        browser.scripts.append(script)
        captured.append(script)

    browser.execute_script = _record

    HumanJitter.random_scroll(browser)

    total = sum(int(s.split(", ")[1].rstrip(");")) for s in captured)
    assert abs(total) <= 300 * (1.0 + 0.9 * 2) + 12
