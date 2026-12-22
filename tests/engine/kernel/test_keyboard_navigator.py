"""Coverage for `engine.kernel.keyboard_navigator`.

The engine is a scripted key sequence over a browser handle, so the cases drive
it with a recording browser double and assert on the exact keys that reach the
page, on when the sequence stops, and on the heuristics that decide whether a
focused element is a dismissal target.
"""

from __future__ import annotations

import pytest
from selenium.webdriver.common.keys import Keys

from engine.kernel import keyboard_navigator as kn


class Clock:
    def __init__(self):
        self.sleeps = []

    def sleep(self, seconds):
        self.sleeps.append(seconds)

    def time(self):
        return 0.0


@pytest.fixture(autouse=True)
def clock(monkeypatch):
    fake = Clock()
    monkeypatch.setattr(kn, "time", fake)
    return fake


class Element:
    def __init__(self, name="element", error=None):
        self.name = name
        self.keys = []
        self.clicks = 0
        self._error = error

    def send_keys(self, *values):
        if self._error:
            raise self._error
        self.keys.extend(values)

    def click(self):
        self.clicks += 1
        if self._error:
            raise self._error


class Browser:
    """A Selenium-shaped browser whose answers are scripted per call."""

    def __init__(self, *, overlay=False, focus=None, body_error=None, script_error=None):
        self.overlay = overlay
        self.focus = focus
        self.body = Element("body", error=body_error)
        self.script_error = script_error
        self.scripts = []
        self.finds = []

    def execute_script(self, script, *args):
        self.scripts.append(script)
        if self.script_error:
            raise self.script_error
        if "querySelectorAll('*')" in script:
            return self.overlay
        if "document.activeElement" in script:
            return self.focus
        return None

    def find_element(self, by, value):
        self.finds.append((by, value))
        return self.body

    def keys_sent(self):
        return list(self.body.keys)


# ── _print_log and lazy Keys import ───────────────────────────────────────


@pytest.mark.unit
@pytest.mark.parametrize("level", ["INFO", "WARNING", "ERROR"])
def test_print_log_writes_a_prefixed_line(level, capsys):
    kn._print_log("nav message", level)

    assert "[KeyboardNav] nav message" in capsys.readouterr().out


@pytest.mark.unit
def test_print_log_survives_a_closed_stdout(monkeypatch):
    monkeypatch.setattr("builtins.print", lambda *a, **k: (_ for _ in ()).throw(OSError("closed")))

    kn._print_log("still fine")


@pytest.mark.unit
def test_get_keys_caches_the_selenium_import():
    kn._Keys = None

    first = kn._get_keys()

    assert first is Keys
    assert kn._get_keys() is first
    kn._Keys = None


@pytest.mark.unit
def test_keyword_sets_cover_accept_and_reject():
    assert kn._DISMISS_KEYWORDS == kn._ACCEPT_KEYWORDS | kn._REJECT_KEYWORDS
    assert "accept all" in kn._ACCEPT_KEYWORDS
    assert "reject all" in kn._REJECT_KEYWORDS
    assert not kn._ACCEPT_KEYWORDS & kn._REJECT_KEYWORDS


# ── is_overlay_present ────────────────────────────────────────────────────


@pytest.mark.unit
def test_is_overlay_present_true_and_false():
    assert kn.is_overlay_present(Browser(overlay=True)) is True
    assert kn.is_overlay_present(Browser(overlay=False)) is False


@pytest.mark.unit
def test_is_overlay_present_runs_the_z_index_probe():
    browser = Browser(overlay=False)

    kn.is_overlay_present(browser)

    script = browser.scripts[0]
    assert "zIndex" in script
    assert "offsetWidth" in script


@pytest.mark.unit
def test_is_overlay_present_is_false_when_the_probe_fails(caplog):
    browser = Browser(script_error=RuntimeError("stale window"))

    with caplog.at_level("DEBUG"):
        assert kn.is_overlay_present(browser) is False
    assert "is_overlay_present check failed" in caplog.text


# ── keyboard_nav_escape ───────────────────────────────────────────────────


@pytest.mark.unit
def test_keyboard_nav_escape_sends_a_key_to_the_body(capsys):
    browser = Browser()

    assert kn.keyboard_nav_escape(browser) is True
    assert browser.keys_sent() == [Keys.ESCAPE]
    assert "Sent ESC key to page body." in capsys.readouterr().out


@pytest.mark.unit
def test_keyboard_nav_escape_reports_a_dispatch_failure(capsys):
    browser = Browser(body_error=RuntimeError("element is not interactable"))

    assert kn.keyboard_nav_escape(browser) is False
    assert "ESC key dispatch failed" in capsys.readouterr().out


# ── _focused_element_looks_like_dismiss ───────────────────────────────────


def _focus(**overrides):
    info = {
        "tag": "button",
        "text": "accept all",
        "ariaLabel": "",
        "value": "",
        "role": "",
        "inputType": "",
    }
    info.update(overrides)
    return info


@pytest.mark.unit
@pytest.mark.parametrize(
    ("info", "expected"),
    [
        (_focus(text="accept all"), True),
        (_focus(tag="a", text="i agree"), True),
        (_focus(tag="input", inputType="submit", text=""), False),
        (_focus(tag="input", inputType="button", ariaLabel="close"), True),
        (_focus(tag="div", role="button", text="got it"), True),
        (_focus(tag="div", role="link", value="accept cookies"), True),
        (_focus(tag="div", text="accept", role=""), False),
        (_focus(text="reject all"), True),
        (_focus(tag="span", text="cookies"), False),
        (_focus(tag="button", text="×"), True),
        (_focus(tag="button", text="x"), False),
        (_focus(tag="button", text="close"), True),
        (None, False),
        ({}, False),
        (_focus(tag="input", inputType="submit", text="confirm order"), True),
    ],
)
def test_focused_element_heuristic(info, expected, capsys):
    class _Browser:
        def execute_script(self, script, *args):
            return info

    assert kn._focused_element_looks_like_dismiss(_Browser()) is expected


@pytest.mark.unit
def test_focused_element_heuristic_logs_the_match(capsys):
    class _Browser:
        def execute_script(self, script, *args):
            return _focus(text="accept all cookies")

    assert kn._focused_element_looks_like_dismiss(_Browser()) is True
    out = capsys.readouterr().out
    assert "Dismiss target found" in out


@pytest.mark.unit
def test_focused_element_heuristic_logs_a_close_icon(capsys):
    class _Browser:
        def execute_script(self, script, *args):
            return _focus(text="✕", role="")

    assert kn._focused_element_looks_like_dismiss(_Browser()) is True
    assert "Close-icon target found" in capsys.readouterr().out


@pytest.mark.unit
def test_focused_element_heuristic_swallows_script_errors(caplog):
    class _Browser:
        def execute_script(self, script, *args):
            raise RuntimeError("no such frame")

    with caplog.at_level("DEBUG"):
        assert kn._focused_element_looks_like_dismiss(_Browser()) is False
    assert "looks_like_dismiss error" in caplog.text


# ── tab_and_enter_dismiss ─────────────────────────────────────────────────


@pytest.mark.unit
def test_escape_dismiss_short_circuits_when_the_overlay_clears(capsys):
    browser = Browser(overlay=False)

    assert kn.tab_and_enter_dismiss(browser) is True
    assert browser.keys_sent() == [Keys.ESCAPE]
    assert "Overlay dismissed by ESC" in capsys.readouterr().out


@pytest.mark.unit
def test_tabs_until_a_dismiss_target_appears(monkeypatch, capsys):
    focus = Element("accept-button")
    browser = Browser(overlay=True, focus=focus)
    monkeypatch.setattr(browser, "execute_script", _script_with_dismiss(iter([0, 0, 1]), browser.focus))

    dismissed = kn.tab_and_enter_dismiss(browser, max_tabs=5, pause_ms=50, esc_first=False)

    assert dismissed is True
    assert focus.keys == [Keys.TAB, Keys.TAB, Keys.TAB, Keys.ENTER]
    assert browser.body.clicks == 1
    assert "ENTER sent on TAB iteration 3" in capsys.readouterr().out


def _script_with_dismiss(dismiss_flags, focus=None):
    """Answer activeElement probes and TAB-to-dismiss detection on one counter."""
    tab_clicks = {"count": 0}
    focus = focus if focus is not None else Element("active")

    def _execute(script, *args):
        if "querySelectorAll('*')" in script:
            return True  # the overlay is still there until ENTER lands
        # The focused-element inspection also mentions document.activeElement,
        # so it has to be recognised before the bare activeElement probe.
        if "el.tagName.toLowerCase()" in script:
            try:
                flag = next(dismiss_flags)
            except StopIteration:
                flag = 1
            tab_clicks["count"] += 1
            if flag:
                return {
                    "tag": "button",
                    "text": "accept all",
                    "ariaLabel": "",
                    "value": "",
                    "role": "",
                    "inputType": "",
                }
            return {
                "tag": "div",
                "text": "",
                "ariaLabel": "",
                "value": "",
                "role": "",
                "inputType": "",
            }
        if "document.activeElement" in script:
            return focus
        return None

    return _execute


@pytest.mark.unit
def test_tabs_without_a_target_exhaust_the_loop(monkeypatch, capsys):
    active = Element("active")
    browser = Browser(overlay=True, focus=active)
    monkeypatch.setattr(browser, "execute_script", _script_with_dismiss(iter([0] * 10), browser.focus))

    assert kn.tab_and_enter_dismiss(browser, max_tabs=3, esc_first=False) is False
    assert active.keys == [Keys.TAB, Keys.TAB, Keys.TAB]
    assert "exhausted 3 TABs" in capsys.readouterr().out


def _no_focus_script(dismiss_flags):
    """Report no focused element at all, so every key has to go to the body."""

    def _execute(script, *args):
        if "querySelectorAll('*')" in script:
            return True
        if "el.tagName.toLowerCase()" in script:
            try:
                next(dismiss_flags)
            except StopIteration:
                pass
            return None
        return None

    return _execute


@pytest.mark.unit
def test_tabs_fall_back_to_the_body_when_no_element_is_focused(monkeypatch):
    browser = Browser(overlay=True, focus=None)
    monkeypatch.setattr(browser, "execute_script", _no_focus_script(iter([0, 0])))

    kn.tab_and_enter_dismiss(browser, max_tabs=2, esc_first=False)

    assert browser.keys_sent() == [Keys.TAB, Keys.TAB]


@pytest.mark.unit
def test_tab_falls_back_to_the_body_when_the_active_element_rejects_keys(monkeypatch):
    active = Element("active", error=RuntimeError("stale element"))
    browser = Browser(overlay=True, focus=active)
    monkeypatch.setattr(browser, "execute_script", _script_with_dismiss(iter([0]), browser.focus))

    kn.tab_and_enter_dismiss(browser, max_tabs=1, esc_first=False)

    assert browser.keys_sent() == [Keys.TAB]
    assert active.keys == []


@pytest.mark.unit
def test_tab_loop_survives_a_broken_active_element_probe(capsys):
    browser = Browser(overlay=True, focus=None)
    probe_calls = {"count": 0}

    def _execute(script, *args):
        probe_calls["count"] += 1
        if "querySelectorAll('*')" in script:
            return True
        raise RuntimeError("window closed")

    browser.execute_script = _execute

    assert kn.tab_and_enter_dismiss(browser, max_tabs=1, esc_first=False) is False
    assert browser.keys_sent() == [Keys.TAB]


@pytest.mark.unit
def test_enter_falls_back_to_the_body_when_nothing_is_focused(monkeypatch, capsys):
    browser = Browser(overlay=True, focus=None)
    state = {"dismiss": False}

    def _execute(script, *args):
        if "querySelectorAll('*')" in script:
            return True
        if "el.tagName.toLowerCase()" in script:
            state["dismiss"] = not state["dismiss"]
            return (
                {
                    "tag": "button",
                    "text": "accept",
                    "ariaLabel": "",
                    "value": "",
                    "role": "",
                    "inputType": "",
                }
                if state["dismiss"]
                else None
            )
        return None  # activeElement probes always report nothing

    browser.execute_script = _execute

    assert kn.tab_and_enter_dismiss(browser, max_tabs=2, esc_first=False) is True
    assert Keys.ENTER in browser.keys_sent()


@pytest.mark.unit
def test_enter_dispatch_failure_is_reported(monkeypatch, capsys):
    class _Unenterable(Element):
        def send_keys(self, *values):
            raise RuntimeError("element is not interactable")

    focused = _Unenterable("accept")
    browser = Browser(overlay=True, focus=focused)
    monkeypatch.setattr(browser, "execute_script", _script_with_dismiss(iter([1]), browser.focus))

    assert kn.tab_and_enter_dismiss(browser, max_tabs=1, esc_first=False) is True
    assert "ENTER dispatch failed" in capsys.readouterr().out


@pytest.mark.unit
def test_arrow_keys_are_sent_after_the_tab_loop(monkeypatch, capsys):
    focused = Element("slider")
    browser = Browser(overlay=True, focus=focused)
    monkeypatch.setattr(browser, "execute_script", _script_with_dismiss(iter([0, 0]), browser.focus))

    kn.tab_and_enter_dismiss(browser, max_tabs=2, arrow_keys=True, esc_first=False)

    arrows = [key for key in focused.keys if key != Keys.TAB]
    assert arrows == [Keys.ARROW_UP, Keys.ARROW_DOWN, Keys.ARROW_LEFT, Keys.ARROW_RIGHT]
    assert "Sending arrow key sequence" in capsys.readouterr().out


@pytest.mark.unit
def test_arrow_keys_fall_back_to_the_body(monkeypatch):
    browser = Browser(overlay=True, focus=None)
    monkeypatch.setattr(browser, "execute_script", _no_focus_script(iter([0])))

    kn.tab_and_enter_dismiss(browser, max_tabs=1, arrow_keys=True, esc_first=False)

    assert [key for key in browser.keys_sent() if key in (Keys.ARROW_UP, Keys.ARROW_DOWN)] == [
        Keys.ARROW_UP,
        Keys.ARROW_DOWN,
    ]


@pytest.mark.unit
def test_arrow_key_failures_are_logged_not_raised(caplog):
    class _Broken(Element):
        def send_keys(self, *values):
            raise RuntimeError("arrow rejected")

    browser = Browser(overlay=True, focus=_Broken("active"))
    browser.execute_script = _script_with_dismiss(iter([0]), browser.focus)

    with caplog.at_level("DEBUG"):
        kn.tab_and_enter_dismiss(browser, max_tabs=1, arrow_keys=True, esc_first=False)
    assert "Arrow key error" in caplog.text


@pytest.mark.unit
def test_body_focus_failure_does_not_stop_the_sequence(monkeypatch):
    browser = Browser(overlay=True, focus=None, body_error=RuntimeError("body is gone"))
    monkeypatch.setattr(browser, "execute_script", _script_with_dismiss(iter([0]), browser.focus))

    assert kn.tab_and_enter_dismiss(browser, max_tabs=1, esc_first=False) is False


@pytest.mark.unit
def test_pause_is_floored_at_twenty_milliseconds(clock):
    kn.tab_and_enter_dismiss(Browser(overlay=True), max_tabs=2, pause_ms=1, esc_first=True)

    assert all(pause >= 0.02 for pause in clock.sleeps)


@pytest.mark.unit
def test_escape_first_continues_tabbing_when_the_overlay_survives(monkeypatch):
    browser = Browser(overlay=True, focus=None)
    monkeypatch.setattr(browser, "execute_script", _script_with_dismiss(iter([0]), browser.focus))

    assert kn.tab_and_enter_dismiss(browser, max_tabs=1, esc_first=True) is False
    assert browser.keys_sent()[0] == Keys.ESCAPE
