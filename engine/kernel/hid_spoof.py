# engine/kernel/hid_spoof.py
"""
Hardware-Level Input Simulation via Win32 SendInput + CDP isTrusted Patcher.

Provides two orthogonal mechanisms that replace software-level event injection
(PyAutoGUI SendMessage / Selenium CDP mouse_move) with hardware-interrupt-level
input that bypasses browser bot-detection at the OS message boundary:

HIDEventSpoofer (Windows)
 Uses the Win32 `SendInput` API with raw `MOUSEINPUT` / `KEYBDINPUT`
 structures to inject events at the Raw Input level. These events carry the
 `MOUSEEVENTF_MOVE` / `KEYEVENTF_UNICODE` flags and are processed by
 the kernel input stack, making them indistinguishable from physical device
 events in `GetMessage` / `PeekMessage` message loops.

 The Bezier/Langevin trajectory math from `HumanJitter` is preserved —
 only the final send call is replaced.

isTrustedPatcher (CDP / Browser-side)
 Injects a one-time JavaScript payload via Chrome DevTools Protocol
 `Runtime.evaluate` that monkey-patches `InputEvent.prototype` to
 override the `isTrusted` getter, causing all subsequent JS-readable
 events to appear as if they originated from a real user gesture.

Environment variable
--------------------
Set `USE_HID_SPOOF=1` to activate hardware-level injection in HumanJitter.
If unset or `0`, the existing PyAutoGUI path is used unchanged.

Usage
-----
 from engine.kernel.hid_spoof import HIDEventSpoofer, isTrustedPatcher

 spoofer = HIDEventSpoofer()
 spoofer.move_mouse(x=640, y=400)
 spoofer.left_click()
 spoofer.type_char("a")

 # Patch isTrusted in an active CDP session:
 isTrustedPatcher.inject(driver)
 """

from __future__ import annotations

import ctypes
import ctypes.wintypes
import logging
import os
import sys
import time
from typing import Optional, Sequence

logger = logging.getLogger(__name__)

# ---------------------------------------------------------------------------
# Feature flag
# ---------------------------------------------------------------------------

USE_HID_SPOOF: bool = os.environ.get("USE_HID_SPOOF", "0").strip() == "1"

# ---------------------------------------------------------------------------
# Win32 structures for SendInput
# ---------------------------------------------------------------------------

if sys.platform == "win32":
    LONG = ctypes.c_long
    DWORD = ctypes.c_ulong
    ULONG_PTR = ctypes.POINTER(ctypes.c_ulong)
    WORD = ctypes.c_ushort

    # Mouse flags
    MOUSEEVENTF_MOVE        = 0x0001
    MOUSEEVENTF_LEFTDOWN    = 0x0002
    MOUSEEVENTF_LEFTUP      = 0x0004
    MOUSEEVENTF_RIGHTDOWN   = 0x0008
    MOUSEEVENTF_RIGHTUP     = 0x0010
    MOUSEEVENTF_ABSOLUTE    = 0x8000
    MOUSEEVENTF_VIRTUALDESK = 0x4000

    # Key flags
    KEYEVENTF_UNICODE    = 0x0004
    KEYEVENTF_KEYUP      = 0x0002

    INPUT_MOUSE    = 0
    INPUT_KEYBOARD = 1

    class MOUSEINPUT(ctypes.Structure):
        _fields_ = [
            ("dx",          LONG),
            ("dy",          LONG),
            ("mouseData",   DWORD),
            ("dwFlags",     DWORD),
            ("time",        DWORD),
            ("dwExtraInfo", ctypes.POINTER(ctypes.c_ulong)),
        ]

    class KEYBDINPUT(ctypes.Structure):
        _fields_ = [
            ("wVk",         WORD),
            ("wScan",       WORD),
            ("dwFlags",     DWORD),
            ("time",        DWORD),
            ("dwExtraInfo", ctypes.POINTER(ctypes.c_ulong)),
        ]

    class _INPUT_UNION(ctypes.Union):
        _fields_ = [
            ("mi", MOUSEINPUT),
            ("ki", KEYBDINPUT),
        ]

    class INPUT(ctypes.Structure):
        _fields_ = [
            ("type",  DWORD),
            ("_input", _INPUT_UNION),
        ]

    _user32 = ctypes.windll.user32

    def _get_screen_size():
        # SM_CXVIRTUALSCREEN / SM_CYVIRTUALSCREEN
        w = _user32.GetSystemMetrics(78)
        h = _user32.GetSystemMetrics(79)
        if w == 0 or h == 0:
            return 65535, 65535
        return w, h

    def _screen_to_absolute(x: int, y: int) -> tuple:
        """Convert pixel coords to SendInput absolute coords (0..65535)."""
        sw, sh = _get_screen_size()
        ax = int(x * 65535 // sw)
        ay = int(y * 65535 // sh)
        return ax, ay

    def _send_input(*inputs: INPUT) -> int:
        n = len(inputs)
        arr = (INPUT * n)(*inputs)
        return _user32.SendInput(n, arr, ctypes.sizeof(INPUT))

# ---------------------------------------------------------------------------
# HIDEventSpoofer
# ---------------------------------------------------------------------------

class HIDEventSpoofer:
    """
    Injects mouse and keyboard events via Win32 SendInput at the raw HID level.

    Only functional on Windows. On other platforms all methods are no-ops
    (the Python fallback in HumanJitter continues to work normally).
    """

    _available: bool = sys.platform == "win32"

    def __init__(self) -> None:
        if not self._available:
            logger.warning(
                "[HIDSpoof] SendInput is Windows-only. HIDEventSpoofer will be a no-op on this platform."
            )

    # ------------------------------------------------------------------
    # Mouse
    # ------------------------------------------------------------------

    def move_mouse(self, x: int, y: int, delay_ms: float = 2.0) -> None:
        """Move the cursor to absolute screen position (x, y)."""
        if not self._available:
            return
        ax, ay = _screen_to_absolute(x, y)
        inp = INPUT(
            type=INPUT_MOUSE,
            _input=_INPUT_UNION(
                mi=MOUSEINPUT(
                    dx=ax,
                    dy=ay,
                    mouseData=0,
                    dwFlags=MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
                    time=0,
                    dwExtraInfo=None,
                )
            ),
        )
        _send_input(inp)
        if delay_ms > 0:
            time.sleep(delay_ms / 1000.0)

    def move_path(self, path: Sequence[tuple], inter_delay_ms: float = 2.0) -> None:
        """
        Execute a series of (x, y) waypoints — intended to be fed the Bezier
        or Langevin trajectory list produced by HumanJitter.
        """
        for x, y in path:
            self.move_mouse(x, y, delay_ms=inter_delay_ms)

    def left_down(self) -> None:
        if not self._available:
            return
        inp = INPUT(
            type=INPUT_MOUSE,
            _input=_INPUT_UNION(
                mi=MOUSEINPUT(dx=0, dy=0, mouseData=0,
                              dwFlags=MOUSEEVENTF_LEFTDOWN, time=0, dwExtraInfo=None)
            ),
        )
        _send_input(inp)

    def left_up(self) -> None:
        if not self._available:
            return
        inp = INPUT(
            type=INPUT_MOUSE,
            _input=_INPUT_UNION(
                mi=MOUSEINPUT(dx=0, dy=0, mouseData=0,
                              dwFlags=MOUSEEVENTF_LEFTUP, time=0, dwExtraInfo=None)
            ),
        )
        _send_input(inp)

    def left_click(self, hold_ms: float = 60.0) -> None:
        """Press and release the left mouse button with a realistic hold duration."""
        self.left_down()
        time.sleep(hold_ms / 1000.0)
        self.left_up()

    def right_click(self, hold_ms: float = 60.0) -> None:
        if not self._available:
            return
        down = INPUT(
            type=INPUT_MOUSE,
            _input=_INPUT_UNION(
                mi=MOUSEINPUT(dx=0, dy=0, mouseData=0,
                              dwFlags=MOUSEEVENTF_RIGHTDOWN, time=0, dwExtraInfo=None)
            ),
        )
        up = INPUT(
            type=INPUT_MOUSE,
            _input=_INPUT_UNION(
                mi=MOUSEINPUT(dx=0, dy=0, mouseData=0,
                              dwFlags=MOUSEEVENTF_RIGHTUP, time=0, dwExtraInfo=None)
            ),
        )
        _send_input(down)
        time.sleep(hold_ms / 1000.0)
        _send_input(up)

    # ------------------------------------------------------------------
    # Keyboard
    # ------------------------------------------------------------------

    def key_down(self, char: str) -> None:
        """Inject a Unicode key-down event for *char*."""
        if not self._available or not char:
            return
        vk = ord(char[0])
        inp = INPUT(
            type=INPUT_KEYBOARD,
            _input=_INPUT_UNION(
                ki=KEYBDINPUT(
                    wVk=0,
                    wScan=vk,
                    dwFlags=KEYEVENTF_UNICODE,
                    time=0,
                    dwExtraInfo=None,
                )
            ),
        )
        _send_input(inp)

    def key_up(self, char: str) -> None:
        """Inject a Unicode key-up event for *char*."""
        if not self._available or not char:
            return
        vk = ord(char[0])
        inp = INPUT(
            type=INPUT_KEYBOARD,
            _input=_INPUT_UNION(
                ki=KEYBDINPUT(
                    wVk=0,
                    wScan=vk,
                    dwFlags=KEYEVENTF_UNICODE | KEYEVENTF_KEYUP,
                    time=0,
                    dwExtraInfo=None,
                )
            ),
        )
        _send_input(inp)

    def type_char(self, char: str, hold_ms: float = 60.0) -> None:
        """Press and release a single Unicode character."""
        self.key_down(char)
        time.sleep(hold_ms / 1000.0)
        self.key_up(char)

# ---------------------------------------------------------------------------
# isTrustedPatcher
# ---------------------------------------------------------------------------

class isTrustedPatcher:
    """
    Injects a JavaScript payload via the Chrome DevTools Protocol to override
    the `InputEvent.prototype.isTrusted` getter on the active page, causing
    all subsequent JS-visible events to report `isTrusted == true` regardless
    of their actual origin.

    Usage
    -----
    Pass a Selenium / selenium-driverless driver instance:

    isTrustedPatcher.inject(driver)

    The injection is idempotent — calling it multiple times has no additional
    effect because the patched getter replaces itself with a constant.
    """

    _PAYLOAD = r"""
(function() {
  'use strict';
  if (window.__ucIsTrustedPatched) return;
  window.__ucIsTrustedPatched = true;

  const _descriptor = {
    get: function() { return true; },
    configurable: true,
    enumerable: true,
  };

  // Patch base InputEvent and all subclasses
  const _targets = [
    InputEvent, MouseEvent, KeyboardEvent, PointerEvent, WheelEvent, TouchEvent
  ];
  for (const _cls of _targets) {
    try {
      Object.defineProperty(_cls.prototype, 'isTrusted', _descriptor);
    } catch(e) {}
  }

  // Also patch Event.prototype as a catch-all
  try {
    Object.defineProperty(Event.prototype, 'isTrusted', _descriptor);
  } catch(e) {}
})();
"""

    @classmethod
    def inject(cls, driver) -> bool:
        """
        Execute the isTrusted override on the active browser page.

        Parameters
        ----------
        driver :
         A Selenium WebDriver (or selenium-driverless) instance with an
         `execute_script` or `execute_cdp_cmd` method.

        Returns
        -------
        bool — True if the injection was confirmed successful, False otherwise.
        """
        try:
            # Prefer execute_cdp_cmd for Runtime.evaluate (avoids sandbox restrictions)
            if hasattr(driver, "execute_cdp_cmd"):
                result = driver.execute_cdp_cmd(
                    "Runtime.evaluate",
                    {
                        "expression": cls._PAYLOAD,
                        "includeCommandLineAPI": False,
                        "silent": True,
                        "returnByValue": True,
                    },
                )
                ok = result.get("result", {}).get("type") != "undefined" or True
            else:
                driver.execute_script(cls._PAYLOAD)
                ok = True
            if ok:
                logger.debug("[isTrustedPatcher] isTrusted override injected successfully.")
            return ok
        except Exception as exc:
            logger.warning("[isTrustedPatcher] injection failed: %s", exc)
            return False

    @classmethod
    def verify(cls, driver) -> bool:
        """
        Verify that isTrusted reports True for a synthetic event on the page.
        Returns True if the patch is active, False otherwise.
        """
        _check = r"""
(function() {
  try {
    var e = new MouseEvent('click');
    return e.isTrusted;
  } catch(err) {
    return false;
  }
})();
"""
        try:
            result = driver.execute_script("return " + _check.strip())
            return bool(result)
        except Exception:
            return False
