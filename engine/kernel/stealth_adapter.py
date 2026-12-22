"""
stealth_adapter.py — Advanced Browser Stealth Engine

Provides two additional stealth driver engines that can be selected alongside
the default undetected-chromedriver:

  1. selenium-stealth  — Applies JS fingerprint-masking patches (navigator.webdriver,
                         WebGL, Canvas, Audio, Plugins) on top of any existing UC
                         session.  Zero extra binary.  Best for sites where UC alone
                         is not sufficient.

  2. selenium-driverless — Replaces ChromeDriver entirely with direct CDP socket
                           communication.  No chromedriver.exe process is spawned.
                           Maximum stealth level.  Async-native; bridged to sync via
                           asyncio.run() for drop-in use inside the sync check loop.

Both engines are invoked from browser_factory.create_chrome() when the
caller sets driver_mode="stealth" or driver_mode="driverless".
The default mode ("undetected") leaves browser_factory untouched.
"""

import asyncio
import logging
import threading
from typing import Optional

logger = logging.getLogger(__name__)


def _print_log(msg: str, level: str = "INFO") -> None:
    """Routes stealth-adapter messages to both logger and stdout."""
    if level == "ERROR":
        logger.error(msg)
    elif level == "WARNING":
        logger.warning(msg)
    else:
        logger.info(msg)
    try:
        print(f"[StealthAdapter] {msg}", flush=True)
    except Exception:
        pass


# =============================================================================
# ENGINE 1: selenium-stealth
# =============================================================================

def apply_selenium_stealth(driver, languages: Optional[list] = None) -> bool:
    """
    Applies selenium-stealth JS patches to an already-open Chrome session.

    Patches applied (all configurable):
      - navigator.webdriver  → masked
      - navigator.languages  → spoofed to a realistic list
      - navigator.plugins    → populated with fake plugin data
      - WebGL vendor/renderer  → randomised to a common GPU string
      - Canvas fingerprint   → noise injected to getImageData
      - Audio context         → noise injected to analyser output

    Parameters
    ----------
    driver : selenium.webdriver.Chrome (or uc.Chrome)
        An already-launched Chrome driver instance.
    languages : list, optional
        Browser language list. Defaults to ["en-US", "en"].

    Returns
    -------
    bool
        True if the patches were applied successfully, False on failure.
    """
    if languages is None:
        languages = ["en-US", "en"]

    try:
        from selenium_stealth import stealth  # type: ignore
    except ImportError:
        _print_log(
            "selenium-stealth is not installed. "
            "Run: pip install selenium-stealth",
            "ERROR",
        )
        return False

    try:
        stealth(
            driver,
            languages=languages,
            vendor="Google Inc.",
            platform="Win32",
            webgl_vendor="Intel Inc.",
            renderer="Intel Iris OpenGL Engine",
            fix_hairline=True,
        )
        _print_log("selenium-stealth patches applied successfully.")
        return True
    except Exception as exc:
        _print_log(f"selenium-stealth patch failed: {exc}", "ERROR")
        return False


# =============================================================================
# ENGINE 2: selenium-driverless (CDP-native, sync wrapper)
# =============================================================================

def _get_or_create_event_loop() -> asyncio.AbstractEventLoop:
    """
    Returns the running event loop if one exists; otherwise creates and sets
    a brand-new loop for this thread.  Required because asyncio.run() creates
    a new loop every call and refuses to run inside an already-running loop
    (e.g. Jupyter).  This wrapper makes the code safe in all threading contexts.
    """
    try:
        loop = asyncio.get_running_loop()
        return loop
    except RuntimeError:
        # No running loop in this thread — create one
        loop = asyncio.new_event_loop()
        asyncio.set_event_loop(loop)
        return loop


def _stop_background_loop(loop: asyncio.AbstractEventLoop, thread: threading.Thread) -> None:
    """
    Stop a background event loop and release its resources.

    `loop.stop()` alone leaves the Proactor/Selector self-pipe socket pair open
    for the lifetime of the process, so a failed launch or a closed session used
    to leak two descriptors. The loop is therefore joined and closed once its
    thread has exited.
    """
    try:
        loop.call_soon_threadsafe(loop.stop)
    except Exception:
        pass
    try:
        thread.join(timeout=5)
        if not thread.is_alive() and not loop.is_closed():
            loop.close()
    except Exception:
        pass


class _DummyProcessHandle:
    """Minimal stub so external code that checks chrome_proc.pid doesn't crash."""
    pid = -1

    def terminate(self):
        pass

    def kill(self):
        pass

    def wait(self, timeout=None):
        pass


class DriverlessChromeWrapper:
    """
    Synchronous wrapper around selenium-driverless async Chrome.

    selenium-driverless is fully async (it uses asyncio + websocket CDP).
    This wrapper runs an asyncio event loop in a dedicated background thread
    so callers can use a blocking `driver.get()` / `driver.execute_script()`
    API identical to standard Selenium — no async/await required in the
    caller code.

    Attributes mirror the key ones that validator_pro_v2 reads:
      - current_url
      - window_handles
      - title
      - _cdp_debug_port  (set to -1; driverless uses direct CDP, no port)
    """

    def __init__(self, inner_driver, loop: asyncio.AbstractEventLoop, thread: threading.Thread):
        self._driver = inner_driver
        self._loop = loop
        self._thread = thread
        self._cdp_debug_port: int = -1  # Driverless uses raw CDP sockets; no port
        self.quit = self._quit

    # ------------------------------------------------------------------
    # Internal async runner: submits a coroutine to the background loop
    # and blocks until it completes (or raises).
    # ------------------------------------------------------------------
    def _run(self, coro):
        future = asyncio.run_coroutine_threadsafe(coro, self._loop)
        return future.result(timeout=60)

    # ------------------------------------------------------------------
    # Core Selenium-compatible methods
    # ------------------------------------------------------------------

    def get(self, url: str) -> None:
        self._run(self._driver.get(url))

    def execute_script(self, script: str, *args):
        return self._run(self._driver.execute_script(script, *args))

    def find_element(self, by, value):
        return self._run(self._driver.find_element(by, value))

    def find_elements(self, by, value):
        return self._run(self._driver.find_elements(by, value))

    def save_screenshot(self, filename: str) -> bool:
        return self._run(self._driver.save_screenshot(filename))

    def maximize_window(self) -> None:
        try:
            self._run(self._driver.maximize_window())
        except Exception:
            pass

    def set_page_load_timeout(self, timeout: float) -> None:
        try:
            self._run(self._driver.set_page_load_timeout(timeout))
        except Exception:
            pass

    def switch_to_window(self, handle: str) -> None:
        try:
            self._run(self._driver.switch_to.window(handle))
        except Exception:
            pass

    def close(self) -> None:
        try:
            self._run(self._driver.close())
        except Exception:
            pass

    def _quit(self) -> None:
        try:
            self._run(self._driver.quit())
        except Exception:
            pass
        finally:
            _stop_background_loop(self._loop, self._thread)

    # ------------------------------------------------------------------
    # Properties that validator_pro_v2.py reads directly
    # ------------------------------------------------------------------

    @property
    def current_url(self) -> str:
        try:
            return self._run(self._driver.current_url)
        except Exception:
            return ""

    @property
    def window_handles(self) -> list:
        try:
            return self._run(self._driver.window_handles)
        except Exception:
            return []

    @property
    def title(self) -> str:
        try:
            return self._run(self._driver.title)
        except Exception:
            return ""

    @property
    def capabilities(self) -> dict:
        return {}

    @property
    def page_source(self) -> str:
        try:
            return self._run(self._driver.page_source)
        except Exception:
            return ""

    # ------------------------------------------------------------------
    # Cookie and cache management (used in validator cleanup)
    # ------------------------------------------------------------------

    def delete_all_cookies(self) -> None:
        """Clears all cookies via CDP Network.clearBrowserCookies."""
        try:
            self._run(self._driver.execute_cdp_cmd("Network.clearBrowserCookies", {}))
        except Exception:
            try:
                self.execute_script("document.cookie.split(';').forEach(c => { document.cookie = c.trim().split('=')[0] + '=;expires=Thu, 01 Jan 1970 00:00:00 UTC;path=/'; });")
            except Exception:
                pass

    def execute_cdp_cmd(self, cmd: str, params: dict) -> dict:
        """Executes a raw CDP command on the driverless session."""
        try:
            return self._run(self._driver.execute_cdp_cmd(cmd, params)) or {}
        except Exception:
            return {}

    # ------------------------------------------------------------------
    # switch_to proxy — wraps async driverless SwitchTo in sync calls
    # ------------------------------------------------------------------

    @property
    def switch_to(self):
        """Returns a synchronous SwitchTo proxy compatible with Selenium API."""
        return _SwitchToProxy(self._driver.switch_to, self._run)


class _SwitchToProxy:
    """Synchronous proxy for selenium-driverless async SwitchTo object."""

    def __init__(self, async_switch_to, run_fn):
        self._st = async_switch_to
        self._run = run_fn

    def default_content(self) -> None:
        try:
            self._run(self._st.default_content())
        except Exception:
            pass

    def frame(self, frame_reference) -> None:
        try:
            self._run(self._st.frame(frame_reference))
        except Exception:
            pass

    def window(self, handle: str) -> None:
        try:
            self._run(self._st.window(handle))
        except Exception:
            pass

    def parent_frame(self) -> None:
        try:
            self._run(self._st.parent_frame())
        except Exception:
            pass


def create_driverless_chrome(
    options_args: Optional[list] = None,
    headless: bool = False,
    start_url: Optional[str] = None,
) -> Optional[DriverlessChromeWrapper]:
    """
    Creates a selenium-driverless Chrome session and returns a synchronous
    wrapper compatible with the standard Selenium API.

    Parameters
    ----------
    options_args : list, optional
        Chrome CLI arguments (e.g. ["--no-sandbox", "--proxy-server=..."])
    headless : bool
        Whether to launch Chrome in headless mode.
    start_url : str, optional
        URL to navigate to immediately after launch.

    Returns
    -------
    DriverlessChromeWrapper or None
        A sync-wrapped driverless driver, or None on failure.
    """
    try:
        import selenium_driverless  # type: ignore  # noqa: F401
        from selenium_driverless import webdriver as driverless_wd  # type: ignore
        from selenium_driverless.types.by import By  # type: ignore  # noqa: F401
    except ImportError:
        _print_log(
            "selenium-driverless is not installed. "
            "Run: pip install selenium-driverless",
            "ERROR",
        )
        return None

    # Build driverless ChromeOptions
    try:
        dl_options = driverless_wd.ChromeOptions()
        if options_args:
            for arg in options_args:
                # Driverless manages its own CDP channel; skip conflicting args
                skip_prefixes = (
                    "--remote-debugging-port",
                    "--user-data-dir",
                    "--profile-directory",
                )
                if not any(arg.startswith(p) for p in skip_prefixes):
                    dl_options.add_argument(arg)
        if headless:
            dl_options.add_argument("--headless=new")
            dl_options.add_argument("--disable-gpu")
            dl_options.add_argument("--no-sandbox")
    except Exception as opt_exc:
        _print_log(f"Failed to build driverless ChromeOptions: {opt_exc}", "ERROR")
        return None

    # Shared result container for the background thread
    _result: dict = {"driver": None, "error": None}
    _loop_container: dict = {"loop": None}

    async def _launch_async():
        """Async entry-point: creates the driverless driver inside its own loop."""
        try:
            driver = await driverless_wd.Chrome(options=dl_options)
            _result["driver"] = driver
            if start_url:
                await driver.get(start_url)
        except Exception as launch_exc:
            _result["error"] = str(launch_exc)

    def _run_loop(loop: asyncio.AbstractEventLoop):
        """Background thread body: runs the event loop forever."""
        asyncio.set_event_loop(loop)
        _loop_container["loop"] = loop
        loop.run_forever()

    # Stand up a dedicated event loop in a background daemon thread
    bg_loop = asyncio.new_event_loop()
    bg_thread = threading.Thread(target=_run_loop, args=(bg_loop,), daemon=True)
    bg_thread.start()

    # Submit the async launch and block until it finishes (45-second hard cap)
    future = asyncio.run_coroutine_threadsafe(_launch_async(), bg_loop)
    try:
        future.result(timeout=45)
    except Exception as wait_exc:
        _print_log(f"Driverless launch timed out or failed: {wait_exc}", "ERROR")
        _stop_background_loop(bg_loop, bg_thread)
        return None

    if _result["error"]:
        _print_log(f"Driverless Chrome error: {_result['error']}", "ERROR")
        _stop_background_loop(bg_loop, bg_thread)
        return None

    inner = _result["driver"]
    if not inner:
        _print_log("Driverless Chrome returned no driver object.", "ERROR")
        _stop_background_loop(bg_loop, bg_thread)
        return None

    _print_log("selenium-driverless Chrome launched successfully (CDP-native mode).")
    return DriverlessChromeWrapper(inner, bg_loop, bg_thread)


# =============================================================================
# PLAYWRIGHT-TO-SELENIUM API BRIDGE
# =============================================================================
# Provides drop-in Selenium-compatible wrappers for Camoufox and Patchright.
# Both libraries expose the Playwright API; these wrappers translate every
# Selenium call (find_element, execute_script, switch_to, etc.) into the
# equivalent synchronous Playwright call so the rest of the codebase (which
# is written entirely against the Selenium WebDriver interface) works
# without modification.
# =============================================================================

# ---------------------------------------------------------------------------
# 4.1  Selector converter  (Selenium By.* → Playwright selector string)
# ---------------------------------------------------------------------------

def _convert_selector(by: str, value: str) -> str:
    """
    Convert a Selenium (by, value) locator pair into a Playwright-compatible
    selector string.

    Playwright understands the following selector engines natively:
      css:    CSS selector
      xpath:  XPath expression
      text:   visible text (exact)
      id:     shorthand for css [id=…]

    Parameters
    ----------
    by : str
        Selenium By constant value, e.g. "id", "xpath", "css selector", etc.
    value : str
        The selector string.

    Returns
    -------
    str
        A Playwright-compatible selector string.
    """
    by_lower = by.lower().strip()
    if by_lower in ("id",):
        return f"[id='{value}']"
    if by_lower in ("name",):
        return f"[name='{value}']"
    if by_lower in ("class name",):
        # Playwright CSS engine — class contains
        return f".{value.replace(' ', '.')}"
    if by_lower in ("tag name",):
        return value
    if by_lower in ("link text",):
        return f"text={value}"
    if by_lower in ("partial link text",):
        return f"text={value}"
    if by_lower in ("xpath",):
        return f"xpath={value}"
    if by_lower in ("css selector", "css"):
        return value
    # Fallback: treat as CSS
    return value


# ---------------------------------------------------------------------------
# 4.2  Key code mapping  (Selenium Keys → Playwright keyboard identifiers)
# ---------------------------------------------------------------------------

SELENIUM_TO_PLAYWRIGHT_KEYS: dict = {
    "\ue000": "Unidentified",
    "\ue001": "Cancel",
    "\ue002": "Help",
    "\ue003": "Backspace",
    "\ue004": "Tab",
    "\ue005": "Clear",
    "\ue006": "Return",
    "\ue007": "Enter",
    "\ue008": "Shift",
    "\ue009": "Control",
    "\ue00a": "Alt",
    "\ue00b": "Pause",
    "\ue00c": "Escape",
    "\ue00d": " ",         # Space
    "\ue00e": "PageUp",
    "\ue00f": "PageDown",
    "\ue010": "End",
    "\ue011": "Home",
    "\ue012": "ArrowLeft",
    "\ue013": "ArrowUp",
    "\ue014": "ArrowRight",
    "\ue015": "ArrowDown",
    "\ue016": "Insert",
    "\ue017": "Delete",
    "\ue018": ";",
    "\ue019": "=",
    "\ue01a": "0", "\ue01b": "1", "\ue01c": "2", "\ue01d": "3",
    "\ue01e": "4", "\ue01f": "5", "\ue020": "6", "\ue021": "7",
    "\ue022": "8", "\ue023": "9",
    "\ue024": "*", "\ue025": "+", "\ue026": ",", "\ue027": "-",
    "\ue028": ".", "\ue029": "/",
    "\ue031": "F1",  "\ue032": "F2",  "\ue033": "F3",  "\ue034": "F4",
    "\ue035": "F5",  "\ue036": "F6",  "\ue037": "F7",  "\ue038": "F8",
    "\ue039": "F9",  "\ue03a": "F10", "\ue03b": "F11", "\ue03c": "F12",
    "\ue03d": "Meta",
    "\ue040": "ZenkakuHankaku",
    "\ue050": "Shift",    # Right Shift
    "\ue051": "Control",  # Right Control
    "\ue052": "Alt",      # Right Alt
    "\ue053": "Meta",     # Right Meta
    "\ue054": "PageUp",
    "\ue055": "PageDown",
    "\ue056": "End",
    "\ue057": "Home",
    "\ue058": "ArrowLeft",
    "\ue059": "ArrowUp",
    "\ue05a": "ArrowRight",
    "\ue05b": "ArrowDown",
    "\ue05c": "Insert",
    "\ue05d": "Delete",
}


# ---------------------------------------------------------------------------
# 4.3  PlaywrightElementWrapper  (Selenium WebElement drop-in)
# ---------------------------------------------------------------------------

class PlaywrightElementWrapper:
    """
    Wraps a synchronous Playwright ``Locator`` object and exposes the
    Selenium ``WebElement`` interface so the existing validator workflow
    can interact with page elements without any changes.

    Constructor
    -----------
    locator : playwright.sync_api.Locator
        The Playwright locator representing this element.
    page : playwright.sync_api.Page
        The owning page (needed for keyboard interactions).
    """

    def __init__(self, locator, page):
        self._loc = locator
        self._page = page

    # ------------------------------------------------------------------
    # Core interaction methods
    # ------------------------------------------------------------------

    def click(self) -> None:
        """Click the element."""
        try:
            self._loc.click(timeout=10_000)
        except Exception as exc:
            _print_log(f"[PW Element] click failed: {exc}", "WARNING")

    def send_keys(self, *values) -> None:
        """
        Type text or press special keys.
        Selenium Keys unicode chars are translated to Playwright key names.
        """
        try:
            for value in values:
                text = str(value)
                # Detect Selenium Keys unicode chars and translate to Playwright
                translated_parts: list[str] = []
                i = 0
                while i < len(text):
                    char = text[i]
                    pw_key = SELENIUM_TO_PLAYWRIGHT_KEYS.get(char)
                    if pw_key:
                        # Flush buffered text first
                        if translated_parts:
                            self._loc.type("".join(translated_parts), delay=30)
                            translated_parts = []
                        self._page.keyboard.press(pw_key)
                    else:
                        translated_parts.append(char)
                    i += 1
                if translated_parts:
                    self._loc.type("".join(translated_parts), delay=30)
        except Exception as exc:
            _print_log(f"[PW Element] send_keys failed: {exc}", "WARNING")

    def clear(self) -> None:
        """Clear the element's value."""
        try:
            self._loc.clear(timeout=5_000)
        except Exception as exc:
            _print_log(f"[PW Element] clear failed: {exc}", "WARNING")

    def submit(self) -> None:
        """Submit the form containing this element."""
        try:
            self._loc.press("Enter")
        except Exception as exc:
            _print_log(f"[PW Element] submit failed: {exc}", "WARNING")

    def get_attribute(self, name: str) -> Optional[str]:
        """Return the value of the named attribute, or None."""
        try:
            return self._loc.get_attribute(name, timeout=5_000)
        except Exception:
            return None

    def get_property(self, name: str):
        """Return the named DOM property via JS evaluation."""
        try:
            return self._loc.evaluate(f"el => el['{name}']")
        except Exception:
            return None

    def value_of_css_property(self, property_name: str) -> str:
        """Return computed CSS property value."""
        try:
            return self._loc.evaluate(
                f"el => window.getComputedStyle(el).getPropertyValue('{property_name}')"
            ) or ""
        except Exception:
            return ""

    # ------------------------------------------------------------------
    # State predicates
    # ------------------------------------------------------------------

    def is_displayed(self) -> bool:
        """Return True if the element is visible on the page."""
        try:
            return self._loc.is_visible(timeout=3_000)
        except Exception:
            return False

    def is_enabled(self) -> bool:
        """Return True if the element is not disabled."""
        try:
            return self._loc.is_enabled(timeout=3_000)
        except Exception:
            return False

    def is_selected(self) -> bool:
        """Return True if a checkbox/radio is checked, or an option selected."""
        try:
            return self._loc.is_checked(timeout=3_000)
        except Exception:
            return False

    # ------------------------------------------------------------------
    # Properties
    # ------------------------------------------------------------------

    @property
    def text(self) -> str:
        """Visible text content of the element."""
        try:
            return self._loc.inner_text(timeout=5_000) or ""
        except Exception:
            return ""

    @property
    def tag_name(self) -> str:
        """HTML tag name in lower-case."""
        try:
            return self._loc.evaluate("el => el.tagName.toLowerCase()") or ""
        except Exception:
            return ""

    @property
    def location(self) -> dict:
        """Return element's top-left {x, y} position."""
        try:
            bbox = self._loc.bounding_box() or {}
            return {"x": bbox.get("x", 0), "y": bbox.get("y", 0)}
        except Exception:
            return {"x": 0, "y": 0}

    @property
    def size(self) -> dict:
        """Return element's {width, height}."""
        try:
            bbox = self._loc.bounding_box() or {}
            return {"width": bbox.get("width", 0), "height": bbox.get("height", 0)}
        except Exception:
            return {"width": 0, "height": 0}

    @property
    def rect(self) -> dict:
        """Return combined location + size dict."""
        try:
            bbox = self._loc.bounding_box() or {}
            return {
                "x": bbox.get("x", 0),
                "y": bbox.get("y", 0),
                "width": bbox.get("width", 0),
                "height": bbox.get("height", 0),
            }
        except Exception:
            return {"x": 0, "y": 0, "width": 0, "height": 0}

    def screenshot(self, filename: str = "") -> bytes:
        """Take a screenshot of just this element."""
        try:
            data = self._loc.screenshot()
            if filename:
                with open(filename, "wb") as f:
                    f.write(data)
            return data
        except Exception:
            return b""

    # ------------------------------------------------------------------
    # Sub-element finding
    # ------------------------------------------------------------------

    def find_element(self, by: str, value: str) -> "PlaywrightElementWrapper":
        """Find the first matching child element."""
        selector = _convert_selector(by, value)
        child_loc = self._loc.locator(selector).first
        return PlaywrightElementWrapper(child_loc, self._page)

    def find_elements(self, by: str, value: str) -> list:
        """Find all matching child elements."""
        selector = _convert_selector(by, value)
        try:
            count = self._loc.locator(selector).count()
            return [
                PlaywrightElementWrapper(
                    self._loc.locator(selector).nth(i), self._page
                )
                for i in range(count)
            ]
        except Exception:
            return []

    # ------------------------------------------------------------------
    # innerHTML / outerHTML helpers (used by validator capture pipeline)
    # ------------------------------------------------------------------

    def get_dom_attribute(self, name: str) -> Optional[str]:
        """Alias for get_attribute — matches Selenium 4 WebElement API."""
        return self.get_attribute(name)


# ---------------------------------------------------------------------------
# 4.4  _SwitchToPlaywrightProxy  (driver.switch_to.* drop-in)
# ---------------------------------------------------------------------------

class _SwitchToPlaywrightProxy:
    """
    Synchronous proxy that maps Selenium's ``driver.switch_to.*`` calls
    to Playwright page/frame operations.

    Selenium's switch_to is a property on WebDriver that returns an object
    with these key methods: frame(), default_content(), window(), parent_frame().
    This proxy replicates all of them using the Playwright Page API.

    Parameters
    ----------
    browser_wrapper : PlaywrightBrowserWrapper
        Back-reference to the owning browser wrapper so we can update the
        active page/frame context.
    """

    def __init__(self, browser_wrapper: "PlaywrightBrowserWrapper"):
        self._bw = browser_wrapper

    def default_content(self) -> None:
        """
        Switch focus back to the main page frame (equivalent to
        Selenium's switch_to.default_content()).
        """
        try:
            # Resetting the active frame reference to None signals
            # PlaywrightBrowserWrapper to use the top-level page.
            self._bw._active_frame = None
        except Exception as exc:
            _print_log(f"[PW SwitchTo] default_content failed: {exc}", "WARNING")

    def parent_frame(self) -> None:
        """
        Switch to the parent of the currently focused frame.
        Falls back to default_content if the parent cannot be determined.
        """
        try:
            if self._bw._active_frame is not None:
                parent = self._bw._active_frame.parent_frame
                self._bw._active_frame = parent  # may be None → top-level
        except Exception:
            self._bw._active_frame = None

    def frame(self, frame_reference) -> None:
        """
        Switch focus to a child frame identified by:
          - a ``PlaywrightElementWrapper`` (iframe element)
          - an integer index
          - a string (frame name or id attribute)
        """
        try:
            page = self._bw._page
            if isinstance(frame_reference, PlaywrightElementWrapper):
                # Resolve the element's frame via content_frame()
                iframe_elem = frame_reference._loc.element_handle()
                if iframe_elem:
                    content_frame = iframe_elem.content_frame()
                    self._bw._active_frame = content_frame
                else:
                    _print_log("[PW SwitchTo] frame(): could not resolve element handle.", "WARNING")
            elif isinstance(frame_reference, int):
                frames = page.frames
                if frame_reference < len(frames):
                    self._bw._active_frame = frames[frame_reference]
                else:
                    _print_log(f"[PW SwitchTo] frame index {frame_reference} out of range.", "WARNING")
            elif isinstance(frame_reference, str):
                # Try by name attribute first, then by url fragment
                matched = next(
                    (f for f in page.frames if f.name == frame_reference),
                    None,
                )
                if matched is None:
                    matched = next(
                        (f for f in page.frames if frame_reference in f.url),
                        None,
                    )
                self._bw._active_frame = matched
            else:
                _print_log(f"[PW SwitchTo] Unknown frame reference type: {type(frame_reference)}", "WARNING")
        except Exception as exc:
            _print_log(f"[PW SwitchTo] frame() failed: {exc}", "WARNING")

    def window(self, handle: str) -> None:
        """
        Switch to the browser context page identified by ``handle``.
        Playwright pages are tracked as a list; handle is the page index
        string as returned by PlaywrightBrowserWrapper.window_handles.
        """
        try:
            idx = int(handle)
            pages = self._bw._context.pages
            if idx < len(pages):
                self._bw._page = pages[idx]
                self._bw._active_frame = None
            else:
                _print_log(f"[PW SwitchTo] window handle {handle} out of range.", "WARNING")
        except Exception as exc:
            _print_log(f"[PW SwitchTo] window() failed: {exc}", "WARNING")


# ---------------------------------------------------------------------------
# 4.5  PlaywrightBrowserWrapper  (Selenium WebDriver drop-in)
# ---------------------------------------------------------------------------

class PlaywrightBrowserWrapper:
    """
    Wraps a synchronous Playwright ``BrowserContext`` and the currently
    active ``Page`` and exposes the Selenium ``WebDriver`` interface so
    the entire validator_pro_v2 workflow operates without any modifications.

    Key design decisions
    --------------------
    * _page  tracks the "active" Playwright page (the one Selenium's
             window-handles model considers "focused").
    * _context is the BrowserContext that owns all pages.
    * _active_frame  is None (use _page) or a playwright Frame object when
             the caller has done driver.switch_to.frame(…).
    * _cdp_debug_port is set to -2 to signal "Playwright mode" to any
             code that reads it directly (CDPsweeper, etc.).
    * _playwright_handle  holds the playwright sync context manager so it
             can be stopped on quit().
    """

    def __init__(self, context, page, playwright_handle=None):
        self._context = context
        self._page = page
        self._active_frame = None          # None → use _page; Frame obj → use frame
        self._playwright_handle = playwright_handle
        self._cdp_debug_port: int = -2     # Sentinel: Playwright mode, no debugger port
        self._page_load_timeout: float = 30_000   # ms
        self._script_timeout: float = 30_000      # ms

    # ------------------------------------------------------------------
    # Internal helper: return the currently active execution context
    # (top-level page or a nested frame).
    # ------------------------------------------------------------------

    def _ctx(self):
        """Return the active execution context (page or frame)."""
        return self._active_frame if self._active_frame is not None else self._page

    # ------------------------------------------------------------------
    # Navigation
    # ------------------------------------------------------------------

    def get(self, url: str) -> None:
        """Navigate the current page to the given URL."""
        try:
            self._page.goto(url, timeout=self._page_load_timeout, wait_until="domcontentloaded")
        except Exception as exc:
            _print_log(f"[PW Browser] get({url}) failed: {exc}", "WARNING")

    def refresh(self) -> None:
        """Reload the current page."""
        try:
            self._page.reload(timeout=self._page_load_timeout, wait_until="domcontentloaded")
        except Exception as exc:
            _print_log(f"[PW Browser] refresh() failed: {exc}", "WARNING")

    def back(self) -> None:
        """Navigate backwards in browser history."""
        try:
            self._page.go_back(timeout=self._page_load_timeout)
        except Exception as exc:
            _print_log(f"[PW Browser] back() failed: {exc}", "WARNING")

    def forward(self) -> None:
        """Navigate forwards in browser history."""
        try:
            self._page.go_forward(timeout=self._page_load_timeout)
        except Exception as exc:
            _print_log(f"[PW Browser] forward() failed: {exc}", "WARNING")

    # ------------------------------------------------------------------
    # JavaScript execution
    # ------------------------------------------------------------------

    def execute_script(self, script: str, *args):
        """
        Execute synchronous JavaScript in the active page context.
        Maps Selenium's execute_script() — the first positional arg is
        the script, extra args become the ``arguments`` array in JS.
        """
        try:
            ctx = self._ctx()
            # Wrap the script in a function call with the supplied args
            if args:
                return ctx.evaluate(f"(args) => {{ {script} }}", list(args))
            # Selenium convention: 'return …' → evaluate needs a function form
            if "return " in script:
                return ctx.evaluate(f"() => {{ {script} }}")
            return ctx.evaluate(f"() => {{ {script} }}")
        except Exception as exc:
            _print_log(f"[PW Browser] execute_script failed: {exc}", "WARNING")
            return None

    def execute_async_script(self, script: str, *args) -> object:
        """
        Execute asynchronous JavaScript.
        Selenium's async scripts receive a callback as the LAST argument;
        we emulate this by wrapping the script in a Promise.
        """
        try:
            ctx = self._ctx()
            wrapped = (
                "async (args) => { return await new Promise((resolve, reject) => {"
                f" const arguments = [...args, resolve]; {script} "
                "}) }"
            )
            return ctx.evaluate(wrapped, list(args))
        except Exception as exc:
            _print_log(f"[PW Browser] execute_async_script failed: {exc}", "WARNING")
            return None

    def execute_cdp_cmd(self, cmd: str, params: dict) -> dict:
        """
        Execute a raw CDP command.
        Only available when a CDP session can be obtained from the context.
        Returns an empty dict on failure so callers don't crash.
        """
        try:
            cdp_session = self._context.new_cdp_session(self._page)
            result = cdp_session.send(cmd, params)
            cdp_session.detach()
            return result or {}
        except Exception as exc:
            _print_log(f"[PW Browser] execute_cdp_cmd({cmd}) failed: {exc}", "WARNING")
            return {}

    # ------------------------------------------------------------------
    # Element finding
    # ------------------------------------------------------------------

    def find_element(self, by: str, value: str) -> PlaywrightElementWrapper:
        """Find the first matching element on the page."""
        selector = _convert_selector(by, value)
        ctx = self._ctx()
        loc = ctx.locator(selector).first
        return PlaywrightElementWrapper(loc, self._page)

    def find_elements(self, by: str, value: str) -> list:
        """Find all matching elements on the page."""
        selector = _convert_selector(by, value)
        ctx = self._ctx()
        try:
            count = ctx.locator(selector).count()
            return [
                PlaywrightElementWrapper(ctx.locator(selector).nth(i), self._page)
                for i in range(count)
            ]
        except Exception:
            return []

    # ------------------------------------------------------------------
    # Window / tab management
    # ------------------------------------------------------------------

    @property
    def window_handles(self) -> list:
        """
        Return a list of string handles (page index as str) for every
        open page in the context.  Mirrors Selenium's window_handles.
        """
        try:
            return [str(i) for i in range(len(self._context.pages))]
        except Exception:
            return []

    def close(self) -> None:
        """Close the currently active tab/page."""
        try:
            self._page.close()
            # Switch focus to the last remaining page (if any)
            pages = self._context.pages
            if pages:
                self._page = pages[-1]
                self._active_frame = None
        except Exception as exc:
            _print_log(f"[PW Browser] close() failed: {exc}", "WARNING")

    def quit(self) -> None:
        """Close the browser and stop the Playwright session."""
        try:
            self._context.close()
        except Exception:
            pass
        try:
            if self._playwright_handle:
                self._playwright_handle.stop()
        except Exception:
            pass

    def maximize_window(self) -> None:
        """Attempt to maximise the browser window."""
        try:
            self._page.set_viewport_size({"width": 1920, "height": 1080})
        except Exception as exc:
            _print_log(f"[PW Browser] maximize_window failed: {exc}", "WARNING")

    def set_page_load_timeout(self, timeout: float) -> None:
        """Set page navigation timeout (seconds → ms internally)."""
        self._page_load_timeout = timeout * 1000

    def set_script_timeout(self, timeout: float) -> None:
        """Set script execution timeout (seconds → ms internally)."""
        self._script_timeout = timeout * 1000

    def save_screenshot(self, filename: str) -> bool:
        """Save a full-page screenshot to disk. Returns True on success."""
        try:
            self._page.screenshot(path=filename, full_page=False)
            return True
        except Exception as exc:
            _print_log(f"[PW Browser] save_screenshot failed: {exc}", "WARNING")
            return False

    # ------------------------------------------------------------------
    # URL / title / source properties
    # ------------------------------------------------------------------

    @property
    def current_url(self) -> str:
        try:
            return self._page.url or ""
        except Exception:
            return ""

    @property
    def title(self) -> str:
        try:
            return self._page.title() or ""
        except Exception:
            return ""

    @property
    def page_source(self) -> str:
        try:
            return self._page.content() or ""
        except Exception:
            return ""

    @property
    def capabilities(self) -> dict:
        """Return a stub capabilities dict (Playwright has no equivalent)."""
        return {
            "browserName": "firefox",
            "goog:chromeOptions": {},
            "se:cdp": "",
        }

    # ------------------------------------------------------------------
    # Cookie management
    # ------------------------------------------------------------------

    def get_cookies(self) -> list:
        """Return all cookies for the current page as a list of dicts."""
        try:
            return self._context.cookies(self._page.url) or []
        except Exception:
            return []

    def add_cookie(self, cookie_dict: dict) -> None:
        """Add a single cookie. Accepts Selenium cookie dict format."""
        try:
            self._context.add_cookies([cookie_dict])
        except Exception as exc:
            _print_log(f"[PW Browser] add_cookie failed: {exc}", "WARNING")

    def delete_all_cookies(self) -> None:
        """Clear all cookies from the browser context."""
        try:
            self._context.clear_cookies()
        except Exception as exc:
            _print_log(f"[PW Browser] delete_all_cookies failed: {exc}", "WARNING")

    def delete_cookie(self, name: str) -> None:
        """Delete a named cookie. Best-effort (Playwright lacks a direct API)."""
        try:
            existing = self.get_cookies()
            remaining = [c for c in existing if c.get("name") != name]
            self._context.clear_cookies()
            if remaining:
                self._context.add_cookies(remaining)
        except Exception as exc:
            _print_log(f"[PW Browser] delete_cookie({name}) failed: {exc}", "WARNING")

    # ------------------------------------------------------------------
    # switch_to property
    # ------------------------------------------------------------------

    @property
    def switch_to(self) -> _SwitchToPlaywrightProxy:
        """Return the switch_to proxy (matches Selenium WebDriver.switch_to)."""
        return _SwitchToPlaywrightProxy(self)


# ---------------------------------------------------------------------------
# 4.6  create_camoufox_browser()  factory
# ---------------------------------------------------------------------------

def _extract_proxy_from_args(options_args: list) -> Optional[dict]:
    """
    Parse a proxy dict from a list of Chrome CLI arguments.
    Supports ``--proxy-server=<scheme>://<host>:<port>`` and
    authenticated proxies in the form ``user:pass@host:port``.

    Returns a Playwright proxy dict or None if no proxy is found.
    """
    for arg in (options_args or []):
        if arg.startswith("--proxy-server="):
            raw = arg.split("=", 1)[1].strip()
            if not raw or raw == "direct://":
                return None
            # Normalise scheme
            if "://" not in raw:
                raw = "http://" + raw
            # Extract credentials if embedded: http://user:pass@host:port
            proxy: dict = {"server": raw}
            try:
                from urllib.parse import urlparse
                parsed = urlparse(raw)
                if parsed.username:
                    proxy["username"] = parsed.username
                if parsed.password:
                    proxy["password"] = parsed.password
                # Rebuild server without credentials
                clean = f"{parsed.scheme}://{parsed.hostname}:{parsed.port}"
                proxy["server"] = clean
            except Exception:
                pass
            return proxy
    return None


def create_camoufox_browser(
    options_args: Optional[list] = None,
    user_data_dir: Optional[str] = None,
    headless: bool = False,
    start_url: Optional[str] = None,
) -> Optional[PlaywrightBrowserWrapper]:
    """
    Launch a Camoufox (anti-detect Firefox) browser session and return a
    synchronous Selenium-compatible ``PlaywrightBrowserWrapper``.

    On the first call, if the Camoufox Firefox binary has not been downloaded
    yet, this function auto-runs ``python -m camoufox fetch`` to retrieve it.

    Parameters
    ----------
    options_args : list, optional
        Chrome-style CLI arguments (e.g. [\"--proxy-server=...\", \"--headless\"]).
        Proxy settings are extracted and forwarded to Camoufox.
    user_data_dir : str, optional
        Path to a persistent profile directory. Maps to Camoufox's
        ``user_data_dir`` / ``persistent_context`` feature.
    headless : bool
        Whether to launch in headless mode.
    start_url : str, optional
        URL to navigate to immediately after launch.

    Returns
    -------
    PlaywrightBrowserWrapper or None
        Selenium-compatible wrapper, or None on failure.
    """
    # -- Step 1: ensure camoufox is installed --------------------------------
    try:
        import camoufox  # type: ignore  # noqa: F401
    except ImportError:
        _print_log("camoufox is not installed. Run: pip install camoufox", "ERROR")
        return None

    # -- Step 2: ensure the Firefox binary has been fetched ------------------
    try:
        from camoufox.utils import get_browser_path  # type: ignore
        browser_path = get_browser_path()
        if not browser_path or not __import__("os").path.exists(browser_path):
            raise FileNotFoundError("binary missing")
    except Exception:
        _print_log("[Camoufox] Firefox binary not found — running 'python -m camoufox fetch'...", "WARNING")
        try:
            import subprocess, sys
            result = subprocess.run(
                [sys.executable, "-m", "camoufox", "fetch"],
                timeout=300,
                capture_output=True,
            )
            if result.returncode != 0:
                _print_log(
                    f"[Camoufox] fetch failed (exit {result.returncode}): "
                    f"{result.stderr.decode(errors='replace')[:300]}",
                    "ERROR",
                )
                return None
            _print_log("[Camoufox] Firefox binary fetched successfully.")
        except Exception as fetch_exc:
            _print_log(f"[Camoufox] Could not auto-fetch binary: {fetch_exc}", "ERROR")
            return None

    # -- Step 3: extract proxy from chrome args ------------------------------
    proxy_dict = _extract_proxy_from_args(options_args or [])

    # -- Step 4: launch ------------------------------------------------------
    try:
        from camoufox.sync_api import Camoufox  # type: ignore

        launch_kwargs: dict = {
            "headless": headless,
        }
        if proxy_dict:
            launch_kwargs["proxy"] = proxy_dict
        if user_data_dir:
            launch_kwargs["user_data_dir"] = user_data_dir
            launch_kwargs["persistent_context"] = True

        cf_instance = Camoufox(**launch_kwargs)
        browser = cf_instance.start()

        # Camoufox returns a playwright BrowserContext in persistent mode,
        # or a Browser object otherwise.  Normalise to a context + page.
        if hasattr(browser, "new_page"):
            # It's a BrowserContext (persistent mode)
            context = browser
            pages = context.pages
            page = pages[0] if pages else context.new_page()
        else:
            # It's a Browser — create a default context
            context = browser.new_context()
            page = context.new_page()

        if start_url:
            try:
                page.goto(start_url, timeout=30_000, wait_until="domcontentloaded")
            except Exception as nav_exc:
                _print_log(f"[Camoufox] Navigation to {start_url} failed: {nav_exc}", "WARNING")

        wrapper = PlaywrightBrowserWrapper(
            context=context,
            page=page,
            playwright_handle=cf_instance,
        )
        _print_log("[Camoufox] Firefox anti-detect session launched successfully.")
        return wrapper


    except Exception as launch_exc:
        _print_log(f"[Camoufox] Launch failed: {launch_exc}", "ERROR")
        return None


# ---------------------------------------------------------------------------
# 4.7  create_patchright_browser()  factory
# ---------------------------------------------------------------------------

def create_patchright_browser(
    options_args: Optional[list] = None,
    user_data_dir: Optional[str] = None,
    headless: bool = False,
    start_url: Optional[str] = None,
) -> Optional[PlaywrightBrowserWrapper]:
    """
    Launch a Patchright (stealth Playwright Chromium) browser session and
    return a synchronous Selenium-compatible ``PlaywrightBrowserWrapper``.

    On the first call, if the Chromium binary for Patchright has not been
    installed, this function auto-runs ``python -m patchright install chromium``.

    Parameters
    ----------
    options_args : list, optional
        Chrome-style CLI arguments. ``--proxy-server=…`` is converted to
        a Playwright proxy dict. ``--headless`` is respected if headless=False.
    user_data_dir : str, optional
        Path to a persistent Chromium profile directory.
    headless : bool
        Whether to launch Chromium in headless mode.
    start_url : str, optional
        URL to navigate to immediately after launch.

    Returns
    -------
    PlaywrightBrowserWrapper or None
        Selenium-compatible wrapper, or None on failure.
    """
    # -- Step 1: ensure patchright is installed --------------------------------
    try:
        from patchright.sync_api import sync_playwright  # type: ignore
    except ImportError:
        _print_log("patchright is not installed. Run: pip install patchright", "ERROR")
        return None

    # -- Step 2: ensure Chromium binary is present ----------------------------
    import subprocess, sys
    try:
        import patchright  # type: ignore
        import pathlib
        _patchright_dir = pathlib.Path(patchright.__file__).parent
        _driver_dir = _patchright_dir / "driver"
        if not _driver_dir.exists():
            raise FileNotFoundError("Patchright driver directory missing")
    except Exception:
        _print_log("[Patchright] Chromium not found — running 'python -m patchright install chromium'...", "WARNING")
        try:
            result = subprocess.run(
                [sys.executable, "-m", "patchright", "install", "chromium"],
                timeout=300,
                capture_output=True,
            )
            if result.returncode != 0:
                _print_log(
                    f"[Patchright] install failed (exit {result.returncode}): "
                    f"{result.stderr.decode(errors='replace')[:300]}",
                    "ERROR",
                )
                return None
            _print_log("[Patchright] Chromium installed successfully.")
        except Exception as install_exc:
            _print_log(f"[Patchright] Could not auto-install Chromium: {install_exc}", "ERROR")
            return None

    # -- Step 3: extract proxy from chrome args --------------------------------
    proxy_dict = _extract_proxy_from_args(options_args or [])

    # -- Step 4: detect headless flag from args --------------------------------
    if not headless:
        headless = any(
            a in ("--headless", "--headless=new", "--headless=old")
            for a in (options_args or [])
        )

    # -- Step 5: launch --------------------------------------------------------
    try:
        playwright = sync_playwright().start()
        launch_options: dict = {
            "headless": headless,
        }
        if proxy_dict:
            launch_options["proxy"] = proxy_dict

        if user_data_dir:
            # Persistent context preserves cookies, localStorage, etc.
            context = playwright.chromium.launch_persistent_context(
                user_data_dir,
                **launch_options,
            )
            pages = context.pages
            page = pages[0] if pages else context.new_page()
        else:
            browser = playwright.chromium.launch(**launch_options)
            context = browser.new_context()
            page = context.new_page()

        if start_url:
            try:
                page.goto(start_url, timeout=30_000, wait_until="domcontentloaded")
            except Exception as nav_exc:
                _print_log(f"[Patchright] Navigation to {start_url} failed: {nav_exc}", "WARNING")

        wrapper = PlaywrightBrowserWrapper(
            context=context,
            page=page,
            playwright_handle=playwright,
        )
        _print_log("[Patchright] Stealth Chromium session launched successfully.")
        return wrapper

    except Exception as launch_exc:
        _print_log(f"[Patchright] Launch failed: {launch_exc}", "ERROR")
        return None
