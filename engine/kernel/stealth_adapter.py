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
            try:
                self._loop.call_soon_threadsafe(self._loop.stop)
            except Exception:
                pass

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
        bg_loop.call_soon_threadsafe(bg_loop.stop)
        return None

    if _result["error"]:
        _print_log(f"Driverless Chrome error: {_result['error']}", "ERROR")
        bg_loop.call_soon_threadsafe(bg_loop.stop)
        return None

    inner = _result["driver"]
    if not inner:
        _print_log("Driverless Chrome returned no driver object.", "ERROR")
        bg_loop.call_soon_threadsafe(bg_loop.stop)
        return None

    _print_log("selenium-driverless Chrome launched successfully (CDP-native mode).")
    return DriverlessChromeWrapper(inner, bg_loop, bg_thread)
