"""
keyboard_navigator.py — Oldschool Tab + Enter + Arrow Keys Last-Resort Engine

Provides a fallback interaction strategy for pages where normal Selenium
element-targeting methods fail (e.g. unknown cookie banners, GDPR overlays,
full-screen modal pop-ups with no stable CSS selector).

Strategy (in order):
  1. Optionally send ESC to try a soft dismiss.
  2. TAB through focusable elements up to `max_tabs` times.
  3. After each TAB, inspect the currently-focused element.
     If it looks like an accept / dismiss / close button (heuristic keyword
     match on tag + text + aria-label + value), send ENTER immediately.
  4. If no ENTER target was found after all TABs, and `arrow_keys=True`,
     cycle through UP / DOWN / LEFT / RIGHT once to unstick sliders or
     navigate listboxes.

All operations are wrapped in per-step try/except so a single stale-element
error never aborts the whole sequence.  The engine is intentionally
conservative — it never types text, never submits forms, and never follows
links.  It only presses navigation / confirm keys.

Public API
----------
tab_and_enter_dismiss(browser, max_tabs, pause_ms, arrow_keys, esc_first)
keyboard_nav_escape(browser)
is_overlay_present(browser)
"""

import logging
import time
from typing import Optional

logger = logging.getLogger(__name__)

# ---------------------------------------------------------------------------
# Heuristic keyword sets for "this looks like a dismiss / accept button"
# ---------------------------------------------------------------------------
_ACCEPT_KEYWORDS = frozenset([
    "accept", "agree", "allow", "ok", "okay", "got it", "got it!",
    "i agree", "i accept", "understood", "confirm", "continue",
    "proceed", "close", "dismiss", "done", "yes", "consent",
    "accept all", "allow all", "accept cookies", "accept & continue",
])

_REJECT_KEYWORDS = frozenset([
    "reject", "deny", "decline", "reject all", "no thanks",
    "no, thanks", "refuse", "disagree",
])

# Both accept AND reject are valid dismissal targets for cookie banners
_DISMISS_KEYWORDS = _ACCEPT_KEYWORDS | _REJECT_KEYWORDS

# Selenium Keys constants (imported lazily to avoid hard dep at module level)
_Keys = None


def _get_keys():
    """Lazy-import selenium Keys so the module loads even without selenium installed."""
    global _Keys
    if _Keys is None:
        from selenium.webdriver.common.keys import Keys  # type: ignore
        _Keys = Keys
    return _Keys


def _print_log(msg: str, level: str = "INFO") -> None:
    if level == "ERROR":
        logger.error(msg)
    elif level == "WARNING":
        logger.warning(msg)
    else:
        logger.info(msg)
    try:
        print(f"[KeyboardNav] {msg}", flush=True)
    except Exception:
        pass


# ---------------------------------------------------------------------------
# Public helper: check for overlay / modal presence
# ---------------------------------------------------------------------------

def is_overlay_present(browser) -> bool:
    """
    Quick JS heuristic: returns True if there is at least one visible
    fixed/absolute element with z-index >= 100 and non-zero dimensions.
    Used to decide whether keyboard-nav is worth attempting.

    Returns False on any error so the caller can safely treat it as
    "no overlay detected" without crashing.
    """
    _JS_OVERLAY_CHECK = """
    (function() {
        var els = document.querySelectorAll('*');
        for (var i = 0; i < els.length; i++) {
            var st = window.getComputedStyle(els[i]);
            var zi = parseInt(st.zIndex, 10);
            var pos = st.position;
            if (!isNaN(zi) && zi >= 100
                && (pos === 'fixed' || pos === 'absolute')
                && els[i].offsetWidth > 0
                && els[i].offsetHeight > 0
                && st.display !== 'none'
                && st.visibility !== 'hidden'
                && parseFloat(st.opacity) > 0) {
                return true;
            }
        }
        return false;
    })();
    """
    try:
        result = browser.execute_script(_JS_OVERLAY_CHECK)
        return bool(result)
    except Exception as exc:
        logger.debug(f"[KeyboardNav] is_overlay_present check failed: {exc}")
        return False


# ---------------------------------------------------------------------------
# Public helper: soft ESC dismiss
# ---------------------------------------------------------------------------

def keyboard_nav_escape(browser) -> bool:
    """
    Sends a single ESC key to the page body.  Some overlays dismiss on ESC.
    Returns True if the key was sent successfully, False on error.
    """
    Keys = _get_keys()
    try:
        body = browser.find_element("tag name", "body")
        body.send_keys(Keys.ESCAPE)
        _print_log("Sent ESC key to page body.")
        return True
    except Exception as exc:
        _print_log(f"ESC key dispatch failed: {exc}", "WARNING")
        return False


# ---------------------------------------------------------------------------
# Internal helpers
# ---------------------------------------------------------------------------

def _focused_element_looks_like_dismiss(browser) -> bool:
    """
    Inspect the currently-focused element via JS and decide whether pressing
    ENTER on it would likely dismiss an overlay / accept a cookie banner.

    Checks (in order, any match → True):
      • tag is button, a, input[type=button/submit], or [role=button]
      • innerText / aria-label / value contains a known dismiss keyword
      • aria-label contains "close" or "x"
    """
    _JS_INSPECT_FOCUSED = """
    (function() {
        var el = document.activeElement;
        if (!el || el === document.body) return null;
        return {
            tag:        el.tagName.toLowerCase(),
            text:       (el.innerText || el.textContent || '').trim().toLowerCase(),
            ariaLabel:  (el.getAttribute('aria-label') || '').trim().toLowerCase(),
            value:      (el.getAttribute('value') || '').trim().toLowerCase(),
            role:       (el.getAttribute('role') || '').trim().toLowerCase(),
            inputType:  (el.getAttribute('type') || '').trim().toLowerCase(),
        };
    })();
    """
    try:
        info = browser.execute_script(_JS_INSPECT_FOCUSED)
        if not info:
            return False

        tag = info.get("tag", "")
        text = info.get("text", "")
        aria = info.get("ariaLabel", "")
        value = info.get("value", "")
        role = info.get("role", "")
        input_type = info.get("inputType", "")

        # Must be an interactive element
        is_interactive = (
            tag in ("button", "a")
            or (tag == "input" and input_type in ("button", "submit", "reset"))
            or role == "button"
            or role == "link"
        )
        if not is_interactive:
            return False

        # Check all text sources against dismiss keywords
        combined = f"{text} {aria} {value}"
        for kw in _DISMISS_KEYWORDS:
            if kw in combined:
                _print_log(f"Dismiss target found: tag='{tag}' text='{text[:60]}' keyword='{kw}'")
                return True

        # Catch generic close/X patterns
        if any(x in combined for x in ("×", "✕", "✖", "close", " x ", "[x]")):
            _print_log(f"Close-icon target found: tag='{tag}' text='{text[:60]}'")
            return True

        return False

    except Exception as exc:
        logger.debug(f"[KeyboardNav] _focused_element_looks_like_dismiss error: {exc}")
        return False


# ---------------------------------------------------------------------------
# Main public entry point
# ---------------------------------------------------------------------------

def tab_and_enter_dismiss(
    browser,
    max_tabs: int = 15,
    pause_ms: int = 120,
    arrow_keys: bool = False,
    esc_first: bool = True,
) -> bool:
    """
    Last-resort keyboard navigation: TAB + ENTER through interactive elements.

    Parameters
    ----------
    browser     : Selenium WebDriver (or compatible sync wrapper)
    max_tabs    : Maximum number of TAB presses before giving up. Default 15.
    pause_ms    : Milliseconds to pause between each TAB press.  Default 120.
    arrow_keys  : If True, also send UP/DOWN/LEFT/RIGHT after all TABs
                  (useful for sliders, carousels, or keyboard-only menus).
    esc_first   : If True, try a single ESC keypress before starting to TAB.
                  Many standard cookie banners dismiss on ESC.  Default True.

    Returns
    -------
    bool
        True if ENTER was sent to a likely dismiss target, False otherwise.
        (The caller does not need to branch on the return value — the engine
        is fire-and-forget; if it fails the normal flow continues.)
    """
    Keys = _get_keys()
    pause_sec = max(0.02, pause_ms / 1000.0)

    _print_log(
        f"Activating Tab+Enter last-resort (max_tabs={max_tabs}, "
        f"pause_ms={pause_ms}, arrow_keys={arrow_keys}, esc_first={esc_first})"
    )

    # ── Step 0: Optional ESC soft dismiss ────────────────────────────────────
    if esc_first:
        keyboard_nav_escape(browser)
        time.sleep(pause_sec)
        # If overlay disappeared after ESC, we are done
        if not is_overlay_present(browser):
            _print_log("Overlay dismissed by ESC — keyboard nav complete.")
            return True

    # ── Step 1: Focus the page body first so TABs start from a clean state ──
    try:
        body = browser.find_element("tag name", "body")
        body.click()
        time.sleep(0.05)
    except Exception:
        pass  # body click is best-effort

    # ── Step 2: TAB loop ─────────────────────────────────────────────────────
    dismissed = False
    for i in range(max_tabs):
        try:
            # Send TAB to the active element (or body if nothing focused)
            active = None
            try:
                active = browser.execute_script("return document.activeElement;")
            except Exception:
                pass

            if active:
                try:
                    active.send_keys(Keys.TAB)
                except Exception:
                    # Fallback: send TAB via body
                    try:
                        browser.find_element("tag name", "body").send_keys(Keys.TAB)
                    except Exception:
                        pass
            else:
                try:
                    browser.find_element("tag name", "body").send_keys(Keys.TAB)
                except Exception:
                    pass

            time.sleep(pause_sec)

            # Inspect newly-focused element
            if _focused_element_looks_like_dismiss(browser):
                # Send ENTER
                try:
                    focused = browser.execute_script("return document.activeElement;")
                    if focused:
                        focused.send_keys(Keys.ENTER)
                    else:
                        browser.find_element("tag name", "body").send_keys(Keys.ENTER)
                except Exception as enter_exc:
                    _print_log(f"ENTER dispatch failed: {enter_exc}", "WARNING")

                time.sleep(pause_sec * 2)
                dismissed = True
                _print_log(f"ENTER sent on TAB iteration {i + 1}. Dismiss attempted.")
                break  # Stop TABbing — one ENTER is enough

        except Exception as tab_exc:
            logger.debug(f"[KeyboardNav] TAB iteration {i + 1} error: {tab_exc}")
            time.sleep(pause_sec)

    # ── Step 3: Optional arrow keys ──────────────────────────────────────────
    if arrow_keys:
        _print_log("Sending arrow key sequence (UP / DOWN / LEFT / RIGHT).")
        for key in (Keys.ARROW_UP, Keys.ARROW_DOWN, Keys.ARROW_LEFT, Keys.ARROW_RIGHT):
            try:
                focused = browser.execute_script("return document.activeElement;")
                target = focused if focused else browser.find_element("tag name", "body")
                target.send_keys(key)
                time.sleep(pause_sec)
            except Exception as ak_exc:
                logger.debug(f"[KeyboardNav] Arrow key error: {ak_exc}")

    if dismissed:
        _print_log("Tab+Enter sequence completed — dismiss action sent.")
    else:
        _print_log(
            f"Tab+Enter sequence exhausted {max_tabs} TABs without finding a dismiss target.",
            "WARNING",
        )

    return dismissed
