"""Coverage for `engine.kernel.hid_spoof`.

The spoofer's only job is to hand Win32 `SendInput` correctly flagged structures,
so these cases substitute that single call (`_send_input`, the OS boundary) with a
recorder and assert on the structures that would be sent. Nothing here moves the
real cursor, presses a real key, or requires an interactive desktop.
"""

from __future__ import annotations

import sys

import pytest

from engine.kernel import hid_spoof as hs

WINDOWS_ONLY = pytest.mark.skipif(sys.platform != "win32", reason="SendInput is Windows-only")


class Clock:
    def __init__(self):
        self.sleeps = []

    def sleep(self, seconds):
        self.sleeps.append(seconds)


@pytest.fixture
def clock(monkeypatch):
    fake = Clock()
    monkeypatch.setattr(hs, "time", fake)
    return fake


@pytest.fixture
def sent(monkeypatch):
    """Record every structure that would be handed to SendInput."""
    events = []
    monkeypatch.setattr(hs, "_send_input", lambda *inputs: events.append(list(inputs)) or len(inputs))
    monkeypatch.setattr(hs.HIDEventSpoofer, "_available", True)
    return events


def _mouse_flags(event):
    return event[0]._input.mi.dwFlags


def _key_flags(event):
    return event[0]._input.ki.dwFlags


def _key_scan(event):
    return event[0]._input.ki.wScan


# ── Constants ─────────────────────────────────────────────────────────────


@WINDOWS_ONLY
@pytest.mark.windows
@pytest.mark.unit
def test_input_constants_match_the_win32_header_values():
    assert hs.INPUT_MOUSE == 0
    assert hs.INPUT_KEYBOARD == 1
    assert hs.MOUSEEVENTF_MOVE == 0x0001
    assert hs.MOUSEEVENTF_LEFTDOWN == 0x0002
    assert hs.MOUSEEVENTF_LEFTUP == 0x0004
    assert hs.MOUSEEVENTF_RIGHTDOWN == 0x0008
    assert hs.MOUSEEVENTF_RIGHTUP == 0x0010
    assert hs.MOUSEEVENTF_ABSOLUTE == 0x8000
    assert hs.MOUSEEVENTF_VIRTUALDESK == 0x4000
    assert hs.KEYEVENTF_KEYUP == 0x0002
    assert hs.KEYEVENTF_UNICODE == 0x0004


# ── Coordinate mapping ────────────────────────────────────────────────────


@WINDOWS_ONLY
@pytest.mark.windows
@pytest.mark.unit
def test_screen_to_absolute_maps_the_corners():
    width, height = hs._get_screen_size()
    assert width > 0 and height > 0

    assert hs._screen_to_absolute(0, 0) == (0, 0)
    ax, ay = hs._screen_to_absolute(width, height)
    assert ax == 65535 and ay == 65535
    half_x, _ = hs._screen_to_absolute(width // 2, 0)
    assert 0 < half_x < 65535


@WINDOWS_ONLY
@pytest.mark.windows
@pytest.mark.unit
def test_screen_size_falls_back_when_the_metrics_are_zero(monkeypatch):
    class _User32:
        @staticmethod
        def GetSystemMetrics(index):
            return 0

    monkeypatch.setattr(hs, "_user32", _User32)

    assert hs._get_screen_size() == (65535, 65535)
    assert hs._screen_to_absolute(100, 100) == (100, 100)


# ── Availability guard ────────────────────────────────────────────────────


@pytest.mark.unit
def test_unavailable_spoofer_warns_and_sends_nothing(monkeypatch, caplog):
    events = []
    monkeypatch.setattr(hs, "_send_input", lambda *inputs: events.append(inputs))
    monkeypatch.setattr(hs.HIDEventSpoofer, "_available", False)

    spoofer = hs.HIDEventSpoofer()
    spoofer.move_mouse(10, 20)
    spoofer.move_path([(1, 2), (3, 4)])
    spoofer.left_down()
    spoofer.left_up()
    spoofer.left_click()
    spoofer.right_click()
    spoofer.key_down("a")
    spoofer.key_up("a")
    spoofer.type_char("a")

    assert events == []
    assert "Windows-only" in caplog.text


# ── Mouse injection ───────────────────────────────────────────────────────


@WINDOWS_ONLY
@pytest.mark.windows
@pytest.mark.unit
def test_move_mouse_sends_an_absolute_virtual_desk_motion(sent, clock):
    spoofer = hs.HIDEventSpoofer()

    spoofer.move_mouse(400, 300, delay_ms=5.0)

    assert len(sent) == 1
    event = sent[0][0]
    assert event.type == hs.INPUT_MOUSE
    flags = _mouse_flags(sent[0])
    assert flags & hs.MOUSEEVENTF_MOVE
    assert flags & hs.MOUSEEVENTF_ABSOLUTE
    assert flags & hs.MOUSEEVENTF_VIRTUALDESK
    assert clock.sleeps == [0.005]


@WINDOWS_ONLY
@pytest.mark.windows
@pytest.mark.unit
def test_move_mouse_can_skip_the_delay(sent, clock):
    hs.HIDEventSpoofer().move_mouse(1, 1, delay_ms=0)

    assert clock.sleeps == []


@WINDOWS_ONLY
@pytest.mark.windows
@pytest.mark.unit
def test_move_path_injects_every_waypoint(sent, clock):
    hs.HIDEventSpoofer().move_path([(10, 10), (20, 20), (30, 30)], inter_delay_ms=1.0)

    assert len(sent) == 3
    assert clock.sleeps == [0.001, 0.001, 0.001]


@WINDOWS_ONLY
@pytest.mark.windows
@pytest.mark.unit
def test_left_and_right_clicks_use_the_matching_flags(sent, clock):
    spoofer = hs.HIDEventSpoofer()

    spoofer.left_down()
    spoofer.left_up()
    spoofer.right_click(hold_ms=25.0)

    assert _mouse_flags([sent[0][0]]) == hs.MOUSEEVENTF_LEFTDOWN
    assert _mouse_flags([sent[1][0]]) == hs.MOUSEEVENTF_LEFTUP
    assert _mouse_flags([sent[2][0]]) == hs.MOUSEEVENTF_RIGHTDOWN
    assert _mouse_flags([sent[3][0]]) == hs.MOUSEEVENTF_RIGHTUP
    assert clock.sleeps == [0.025]


@WINDOWS_ONLY
@pytest.mark.windows
@pytest.mark.unit
def test_left_click_holds_for_the_requested_time(sent, clock):
    hs.HIDEventSpoofer().left_click(hold_ms=120.0)

    assert len(sent) == 2
    assert clock.sleeps == [0.12]


# ── Keyboard injection ────────────────────────────────────────────────────


@WINDOWS_ONLY
@pytest.mark.windows
@pytest.mark.unit
def test_key_down_sends_a_unicode_scancode(sent):
    hs.HIDEventSpoofer().key_down("A")

    event = sent[0][0]
    assert event.type == hs.INPUT_KEYBOARD
    assert _key_scan(sent[0]) == ord("A")
    assert _key_flags(sent[0]) == hs.KEYEVENTF_UNICODE


@WINDOWS_ONLY
@pytest.mark.windows
@pytest.mark.unit
def test_key_up_adds_the_release_flag(sent):
    hs.HIDEventSpoofer().key_up("Z")

    assert _key_flags(sent[0]) == (hs.KEYEVENTF_UNICODE | hs.KEYEVENTF_KEYUP)
    assert _key_scan(sent[0]) == ord("Z")


@WINDOWS_ONLY
@pytest.mark.windows
@pytest.mark.unit
def test_empty_characters_are_ignored(sent):
    spoofer = hs.HIDEventSpoofer()

    spoofer.key_down("")
    spoofer.key_up("")

    assert sent == []


@WINDOWS_ONLY
@pytest.mark.windows
@pytest.mark.unit
def test_type_char_presses_then_releases(sent, clock):
    hs.HIDEventSpoofer().type_char("q", hold_ms=40.0)

    assert [event[0].type for event in sent] == [hs.INPUT_KEYBOARD, hs.INPUT_KEYBOARD]
    assert _key_flags(sent[0]) == hs.KEYEVENTF_UNICODE
    assert _key_flags(sent[1]) == (hs.KEYEVENTF_UNICODE | hs.KEYEVENTF_KEYUP)
    assert clock.sleeps == [0.04]


# ── isTrustedPatcher ──────────────────────────────────────────────────────


class CdpDriver:
    def __init__(self, *, evaluate_result=None, cdp_error=None, script_error=None):
        self.evaluate_result = evaluate_result
        self.cdp_error = cdp_error
        self.script_error = script_error
        self.cdp_calls = []
        self.script_calls = []

    def execute_cdp_cmd(self, command, params):
        self.cdp_calls.append((command, params))
        if self.cdp_error:
            raise self.cdp_error
        return self.evaluate_result if self.evaluate_result is not None else {"result": {"type": "boolean"}}

    def execute_script(self, script):
        self.script_calls.append(script)
        if self.script_error:
            raise self.script_error
        return True


@pytest.mark.unit
def test_inject_uses_a_runtime_evaluation():
    driver = CdpDriver()

    assert hs.isTrustedPatcher.inject(driver) is True
    command, params = driver.cdp_calls[0]
    assert command == "Runtime.evaluate"
    assert "__ucIsTrustedPatched" in params["expression"]
    assert "isTrusted" in params["expression"]


@pytest.mark.unit
def test_inject_falls_back_to_execute_script():
    class _NoCdp:
        def __init__(self):
            self.scripts = []

        def execute_script(self, script):
            self.scripts.append(script)
            return True

    driver = _NoCdp()

    assert hs.isTrustedPatcher.inject(driver) is True
    assert "__ucIsTrustedPatched" in driver.scripts[0]


@pytest.mark.unit
def test_inject_reports_a_protocol_failure(caplog):
    driver = CdpDriver(cdp_error=RuntimeError("target closed"))

    assert hs.isTrustedPatcher.inject(driver) is False
    assert "injection failed" in caplog.text


@pytest.mark.unit
def test_inject_patches_every_event_prototype():
    driver = CdpDriver()

    hs.isTrustedPatcher.inject(driver)

    payload = driver.cdp_calls[0][1]["expression"]
    for prototype in ("InputEvent", "MouseEvent", "KeyboardEvent", "PointerEvent", "WheelEvent", "TouchEvent"):
        assert prototype in payload
    assert "Event.prototype" in payload


@pytest.mark.unit
def test_verify_reports_the_patched_state():
    assert hs.isTrustedPatcher.verify(CdpDriver()) is True


@pytest.mark.unit
def test_verify_returns_false_when_the_probe_fails():
    driver = CdpDriver(script_error=RuntimeError("no such frame"))

    assert hs.isTrustedPatcher.verify(driver) is False


@pytest.mark.unit
def test_verify_wraps_the_probe_in_a_return_statement():
    driver = CdpDriver()

    hs.isTrustedPatcher.verify(driver)

    assert driver.script_calls[0].startswith("return ")
    assert "isTrusted" in driver.script_calls[0]
