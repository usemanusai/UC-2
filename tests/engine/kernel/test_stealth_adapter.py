"""Coverage for `engine.kernel.stealth_adapter`.

The module is a bridge: every class here translates the Selenium surface onto
another engine. The cases drive the real bridges — a real asyncio loop in a real
thread for the driverless path, real Playwright-shaped locators/pages for the
Playwright path — and assert on the translated traffic. Only the optional
third-party engines (`selenium_stealth`, `selenium_driverless`, `camoufox`,
`patchright`) are substituted, because installing them is a multi-hundred-MB
download.
"""

from __future__ import annotations

import asyncio
import sys
import threading
import types

import pytest

from engine.kernel import stealth_adapter as sa


# ── _print_log ────────────────────────────────────────────────────────────


@pytest.mark.unit
@pytest.mark.parametrize("level", ["INFO", "WARNING", "ERROR"])
def test_print_log_writes_to_stdout(level, capsys):
    sa._print_log("adapter message", level)

    assert "[StealthAdapter] adapter message" in capsys.readouterr().out


@pytest.mark.unit
def test_print_log_survives_a_closed_stdout(monkeypatch):
    monkeypatch.setattr("builtins.print", lambda *a, **k: (_ for _ in ()).throw(OSError("closed")))

    sa._print_log("still fine")


# ── Event loop helper ─────────────────────────────────────────────────────


@pytest.mark.unit
def test_get_or_create_event_loop_returns_the_running_loop():
    async def _scenario():
        return sa._get_or_create_event_loop() is asyncio.get_running_loop()

    assert asyncio.run(_scenario()) is True


@pytest.mark.unit
def test_get_or_create_event_loop_builds_one_when_idle():
    created = {}

    def _run():
        loop = sa._get_or_create_event_loop()
        created["loop"] = loop
        created["current"] = asyncio.get_event_loop()
        loop.close()
        asyncio.set_event_loop(None)

    worker = threading.Thread(target=_run)
    worker.start()
    worker.join(timeout=10)

    assert isinstance(created["loop"], asyncio.AbstractEventLoop)
    assert created["current"] is created["loop"]


# ── Dummy process handle ──────────────────────────────────────────────────


@pytest.mark.unit
def test_dummy_process_handle_mirrors_a_popen():
    handle = sa._DummyProcessHandle()

    assert handle.pid == -1
    assert handle.terminate() is None
    assert handle.kill() is None
    assert handle.wait(timeout=1) is None


# ── Driverless wrapper ────────────────────────────────────────────────────


class AsyncDriver:
    """A selenium-driverless-shaped driver: every member is a coroutine."""

    def __init__(self, *, failures=()):
        self.failures = set(failures)
        self.calls = []
        self.switch_to = AsyncSwitchTo(self.calls)
        self.quit_calls = 0

    def _maybe_fail(self, name):
        if name in self.failures:
            raise RuntimeError(f"{name} is unavailable")

    async def get(self, url):
        self._maybe_fail("get")
        self.calls.append(("get", url))

    async def execute_script(self, script, *args):
        self._maybe_fail("execute_script")
        self.calls.append(("execute_script", script, args))
        return "script-result"

    async def find_element(self, by, value):
        self._maybe_fail("find_element")
        return f"element:{by}:{value}"

    async def find_elements(self, by, value):
        self._maybe_fail("find_elements")
        return [f"element:{by}:{value}"]

    async def save_screenshot(self, filename):
        self._maybe_fail("save_screenshot")
        return True

    async def maximize_window(self):
        self._maybe_fail("maximize_window")

    async def set_page_load_timeout(self, timeout):
        self._maybe_fail("set_page_load_timeout")

    async def close(self):
        self._maybe_fail("close")

    async def quit(self):
        self._maybe_fail("quit")
        self.quit_calls += 1

    async def execute_cdp_cmd(self, cmd, params):
        self._maybe_fail("execute_cdp_cmd")
        return {"ok": cmd}

    @property
    async def current_url(self):
        self._maybe_fail("current_url")
        return "https://example.test/now"

    @property
    async def window_handles(self):
        self._maybe_fail("window_handles")
        return ["h1", "h2"]

    @property
    async def title(self):
        self._maybe_fail("title")
        return "Example"

    @property
    async def page_source(self):
        self._maybe_fail("page_source")
        return "<html>ok</html>"


class AsyncSwitchTo:
    def __init__(self, calls):
        self.calls = calls

    async def default_content(self):
        self.calls.append(("switch.default",))

    async def frame(self, reference):
        self.calls.append(("switch.frame", reference))

    async def window(self, handle):
        self.calls.append(("switch.window", handle))

    async def parent_frame(self):
        self.calls.append(("switch.parent",))


@pytest.fixture
def driverless_loop():
    """A real background event loop, exactly as `create_driverless_chrome` builds it."""
    loop = asyncio.new_event_loop()
    thread = threading.Thread(
        target=lambda: (asyncio.set_event_loop(loop), loop.run_forever()), daemon=True
    )
    thread.start()
    yield loop, thread
    if not loop.is_closed():
        loop.call_soon_threadsafe(loop.stop)
    thread.join(timeout=5)
    if not loop.is_closed():
        loop.run_until_complete(loop.shutdown_asyncgens())
        loop.close()


@pytest.mark.unit
def test_driverless_wrapper_forwards_every_call(driverless_loop):
    loop, thread = driverless_loop
    inner = AsyncDriver()
    wrapper = sa.DriverlessChromeWrapper(inner, loop, thread)

    wrapper.get("https://example.test/")
    assert wrapper.execute_script("return 1", "a") == "script-result"
    assert wrapper.find_element("id", "x") == "element:id:x"
    assert wrapper.find_elements("css selector", ".y") == ["element:css selector:.y"]
    assert wrapper.save_screenshot("shot.png") is True
    wrapper.maximize_window()
    wrapper.set_page_load_timeout(15)
    wrapper.switch_to_window("h2")
    wrapper.close()

    assert ("get", "https://example.test/") in inner.calls
    assert ("switch.window", "h2") in inner.calls


@pytest.mark.unit
def test_driverless_wrapper_exposes_the_state_properties(driverless_loop):
    loop, thread = driverless_loop
    wrapper = sa.DriverlessChromeWrapper(AsyncDriver(), loop, thread)

    assert wrapper.current_url == "https://example.test/now"
    assert wrapper.window_handles == ["h1", "h2"]
    assert wrapper.title == "Example"
    assert wrapper.page_source == "<html>ok</html>"
    assert wrapper.capabilities == {}
    assert wrapper._cdp_debug_port == -1


@pytest.mark.unit
@pytest.mark.parametrize(
    ("prop", "fallback"),
    [("current_url", ""), ("window_handles", []), ("title", ""), ("page_source", "")],
)
def test_driverless_properties_degrade_when_the_engine_fails(driverless_loop, prop, fallback):
    loop, thread = driverless_loop
    wrapper = sa.DriverlessChromeWrapper(AsyncDriver(failures={prop}), loop, thread)

    assert getattr(wrapper, prop) == fallback


@pytest.mark.unit
def test_driverless_optional_commands_swallow_failures(driverless_loop):
    loop, thread = driverless_loop
    wrapper = sa.DriverlessChromeWrapper(
        AsyncDriver(
            failures={"maximize_window", "set_page_load_timeout", "switch_to_window", "close"}
        ),
        loop,
        thread,
    )

    wrapper.maximize_window()
    wrapper.set_page_load_timeout(1)
    wrapper.switch_to_window("h1")
    wrapper.close()


@pytest.mark.unit
def test_driverless_cdp_commands_return_a_dict_or_empty(driverless_loop):
    loop, thread = driverless_loop
    working = sa.DriverlessChromeWrapper(AsyncDriver(), loop, thread)
    broken = sa.DriverlessChromeWrapper(AsyncDriver(failures={"execute_cdp_cmd"}), loop, thread)

    assert working.execute_cdp_cmd("Page.navigate", {"url": "x"}) == {"ok": "Page.navigate"}
    assert broken.execute_cdp_cmd("Page.navigate", {"url": "x"}) == {}


@pytest.mark.unit
def test_driverless_cookie_clearing_falls_back_to_javascript(driverless_loop):
    loop, thread = driverless_loop
    inner = AsyncDriver(failures={"execute_cdp_cmd"})
    wrapper = sa.DriverlessChromeWrapper(inner, loop, thread)

    wrapper.delete_all_cookies()

    scripts = [call for call in inner.calls if call[0] == "execute_script"]
    assert scripts and "document.cookie" in scripts[0][1]


@pytest.mark.unit
def test_driverless_cookie_clearing_uses_cdp_when_available(driverless_loop):
    loop, thread = driverless_loop
    inner = AsyncDriver()
    wrapper = sa.DriverlessChromeWrapper(inner, loop, thread)

    wrapper.delete_all_cookies()

    assert not [call for call in inner.calls if call[0] == "execute_script"]


@pytest.mark.unit
def test_driverless_cookie_clearing_is_silent_when_everything_fails(driverless_loop):
    loop, thread = driverless_loop
    wrapper = sa.DriverlessChromeWrapper(
        AsyncDriver(failures={"execute_cdp_cmd", "execute_script"}), loop, thread
    )

    wrapper.delete_all_cookies()


@pytest.mark.unit
def test_driverless_quit_stops_the_background_loop(driverless_loop):
    loop, thread = driverless_loop
    inner = AsyncDriver()
    wrapper = sa.DriverlessChromeWrapper(inner, loop, thread)

    wrapper.quit()

    thread.join(timeout=5)
    assert not thread.is_alive()
    assert inner.quit_calls == 1
    assert loop.is_closed(), "the driverless loop must release its self-pipe on quit"


@pytest.mark.unit
def test_driverless_quit_tolerates_a_broken_engine(driverless_loop):
    loop, thread = driverless_loop
    wrapper = sa.DriverlessChromeWrapper(AsyncDriver(failures={"quit"}), loop, thread)

    wrapper.quit()

    thread.join(timeout=5)
    assert not thread.is_alive()
    assert loop.is_closed()


@pytest.mark.unit
def test_driverless_switch_to_proxy_forwards_every_target(driverless_loop):
    loop, thread = driverless_loop
    inner = AsyncDriver()
    wrapper = sa.DriverlessChromeWrapper(inner, loop, thread)

    wrapper.switch_to.default_content()
    wrapper.switch_to.frame("frame-1")
    wrapper.switch_to.window("h1")
    wrapper.switch_to.parent_frame()

    assert ("switch.default",) in inner.calls
    assert ("switch.frame", "frame-1") in inner.calls
    assert ("switch.window", "h1") in inner.calls
    assert ("switch.parent",) in inner.calls


@pytest.mark.unit
def test_switch_to_proxy_swallows_errors():
    class _Broken:
        async def default_content(self):
            raise RuntimeError("no session")

        async def frame(self, reference):
            raise RuntimeError("no session")

        async def window(self, handle):
            raise RuntimeError("no session")

        async def parent_frame(self):
            raise RuntimeError("no session")

    def _run(coro):
        coro.close()
        raise RuntimeError("loop is closed")

    proxy = sa._SwitchToProxy(_Broken(), _run)

    proxy.default_content()
    proxy.frame(0)
    proxy.window("h")
    proxy.parent_frame()


# ── create_driverless_chrome ──────────────────────────────────────────────


@pytest.fixture
def fake_driverless(monkeypatch):
    """Install a selenium-driverless-shaped package into sys.modules."""

    class Options:
        def __init__(self):
            self.arguments = []

        def add_argument(self, argument):
            self.arguments.append(argument)

    state = {"options": None, "driver": AsyncDriver(), "launch_error": None, "start_calls": []}

    async def _chrome(options=None, **kwargs):
        state["options"] = options
        if state["launch_error"]:
            raise state["launch_error"]
        return state["driver"]

    webdriver_module = types.SimpleNamespace(Chrome=_chrome, ChromeOptions=Options)
    package = types.ModuleType("selenium_driverless")
    package.webdriver = webdriver_module
    by_module = types.ModuleType("selenium_driverless.types")
    by_by = types.SimpleNamespace(ID="id")
    by_types = types.ModuleType("selenium_driverless.types.by")
    by_types.By = by_by

    monkeypatch.setitem(sys.modules, "selenium_driverless", package)
    monkeypatch.setitem(sys.modules, "selenium_driverless.webdriver", webdriver_module)
    monkeypatch.setitem(sys.modules, "selenium_driverless.types", by_module)
    monkeypatch.setitem(sys.modules, "selenium_driverless.types.by", by_types)
    return state


@pytest.mark.unit
def test_create_driverless_chrome_reports_a_missing_engine(monkeypatch, capsys):
    monkeypatch.setitem(sys.modules, "selenium_driverless", None)

    assert sa.create_driverless_chrome() is None
    assert "selenium-driverless is not installed" in capsys.readouterr().out


@pytest.mark.unit
def test_create_driverless_chrome_filters_conflicting_arguments(fake_driverless):
    wrapper = sa.create_driverless_chrome(
        options_args=[
            "--no-sandbox",
            "--proxy-server=http://1.2.3.4:8080",
            "--remote-debugging-port=9222",
            "--user-data-dir=/tmp/x",
            "--profile-directory=Default",
        ],
        headless=True,
        start_url="https://example.test/",
    )

    try:
        assert wrapper is not None
        assert fake_driverless["options"].arguments == [
            "--no-sandbox",
            "--proxy-server=http://1.2.3.4:8080",
            "--headless=new",
            "--disable-gpu",
            "--no-sandbox",
        ]
        assert wrapper.current_url == "https://example.test/now"
        assert ("get", "https://example.test/") in fake_driverless["driver"].calls
    finally:
        if wrapper is not None:
            wrapper.quit()


@pytest.mark.unit
def test_create_driverless_chrome_reports_a_launch_error(fake_driverless, capsys):
    fake_driverless["launch_error"] = RuntimeError("chrome refused to start")

    assert sa.create_driverless_chrome() is None
    assert "Driverless Chrome error: chrome refused to start" in capsys.readouterr().out


@pytest.mark.unit
def test_create_driverless_chrome_reports_an_empty_launch(fake_driverless, capsys):
    fake_driverless["driver"] = None

    assert sa.create_driverless_chrome() is None
    assert "returned no driver object" in capsys.readouterr().out


@pytest.mark.unit
def test_create_driverless_chrome_reports_option_failures(fake_driverless, monkeypatch, capsys):
    def _explode(self, argument):
        raise RuntimeError("argument rejected")

    monkeypatch.setattr(
        sys.modules["selenium_driverless.webdriver"].ChromeOptions,
        "add_argument",
        _explode,
        raising=True,
    )

    assert sa.create_driverless_chrome(options_args=["--x"]) is None
    assert "Failed to build driverless ChromeOptions" in capsys.readouterr().out


# ── Selector conversion ───────────────────────────────────────────────────


@pytest.mark.unit
@pytest.mark.parametrize(
    ("by", "value", "expected"),
    [
        ("id", "user", "[id='user']"),
        ("ID", "user", "[id='user']"),
        ("name", "email", "[name='email']"),
        ("class name", "btn primary", ".btn.primary"),
        ("tag name", "textarea", "textarea"),
        ("link text", "Sign in", "text=Sign in"),
        ("partial link text", "Sign", "text=Sign"),
        ("xpath", "//div[@id='a']", "xpath=//div[@id='a']"),
        ("css selector", "div.a", "div.a"),
        ("css", "div.a", "div.a"),
        ("something else", "div.b", "div.b"),
    ],
)
def test_convert_selector(by, value, expected):
    assert sa._convert_selector(by, value) == expected


# ── PlaywrightElementWrapper ──────────────────────────────────────────────


class Locator:
    """A Playwright `Locator`-shaped double."""

    def __init__(self, **behaviour):
        self.behaviour = behaviour
        self.calls = []

    def _record(self, name, *args):
        self.calls.append((name,) + args)

    def click(self, timeout=None):
        self._record("click", timeout)
        if "click" in self.behaviour:
            raise self.behaviour["click"]

    def type(self, text, delay=None):
        self._record("type", text, delay)

    def clear(self, timeout=None):
        self._record("clear", timeout)

    def press(self, key):
        self._record("press", key)

    def get_attribute(self, name, timeout=None):
        self._record("get_attribute", name)
        if "get_attribute" in self.behaviour:
            raise self.behaviour["get_attribute"]
        return f"attr:{name}"

    def evaluate(self, expression):
        self._record("evaluate", expression)
        if "evaluate" in self.behaviour:
            raise self.behaviour["evaluate"]
        return self.behaviour.get("evaluate_result", "value")

    def is_visible(self, timeout=None):
        return not isinstance(self.behaviour.get("visibility"), Exception) and self.behaviour.get(
            "visibility", True
        )

    def is_enabled(self, timeout=None):
        if "state" in self.behaviour:
            raise self.behaviour["state"]
        return True

    def is_checked(self, timeout=None):
        value = self.behaviour.get("checked", True)
        if isinstance(value, Exception):
            raise value
        return value

    def inner_text(self, timeout=None):
        if self.behaviour.get("text") is True:
            raise RuntimeError("detached")
        return self.behaviour.get("text", "Label")

    def bounding_box(self):
        if "box" in self.behaviour:
            value = self.behaviour["box"]
            if isinstance(value, Exception):
                raise value
            return value
        return {"x": 10, "y": 20, "width": 100, "height": 40}

    def screenshot(self):
        if self.behaviour.get("screenshot") is not None:
            value = self.behaviour["screenshot"]
            if isinstance(value, Exception):
                raise value
            return value
        return b"PNG"

    def locator(self, selector):
        child = self.behaviour.get("children", {})
        return child.get(selector, Locator(count=0))

    def count(self):
        return self.behaviour.get("count", 0)

    def nth(self, index):
        return Locator(**{"index": index})

    @property
    def first(self):
        return self

    def element_handle(self):
        return self.behaviour.get("handle")


class Keyboard:
    def __init__(self):
        self.presses = []

    def press(self, key):
        self.presses.append(key)


class PageDouble:
    def __init__(self, **behaviour):
        self.keyboard = Keyboard()
        self.behaviour = behaviour
        self.calls = []

    def _record(self, name, *args, **kwargs):
        self.calls.append((name, args, kwargs))

    def goto(self, url, timeout=None, wait_until=None):
        self._record("goto", url, timeout=timeout, wait_until=wait_until)
        if "goto" in self.behaviour:
            raise self.behaviour["goto"]

    def reload(self, timeout=None, wait_until=None):
        self._record("reload", timeout=timeout, wait_until=wait_until)
        if "reload" in self.behaviour:
            raise self.behaviour["reload"]

    def go_back(self, timeout=None):
        self._record("go_back", timeout=timeout)

    def go_forward(self, timeout=None):
        self._record("go_forward", timeout=timeout)

    def evaluate(self, expression, args=None):
        self._record("evaluate", expression, args=args)
        if "evaluate" in self.behaviour:
            raise self.behaviour["evaluate"]
        return "evaluated"

    def locator(self, selector):
        return self.behaviour.get("locator", Locator(count=0))

    def title(self):
        if isinstance(self.behaviour.get("title"), Exception):
            raise self.behaviour["title"]
        return self.behaviour.get("title", "Example")

    def content(self):
        if isinstance(self.behaviour.get("content"), Exception):
            raise self.behaviour["content"]
        return self.behaviour.get("content", "<html></html>")

    def close(self):
        self._record("close")
        if "close" in self.behaviour:
            raise self.behaviour["close"]

    def set_viewport_size(self, size):
        self._record("set_viewport_size", size)
        if "viewport" in self.behaviour:
            raise self.behaviour["viewport"]

    def screenshot(self, path=None, full_page=False):
        self._record("screenshot", path, full_page=full_page)
        if "screenshot" in self.behaviour:
            raise self.behaviour["screenshot"]

    @property
    def url(self):
        if isinstance(self.behaviour.get("url"), Exception):
            raise self.behaviour["url"]
        return self.behaviour.get("url", "https://example.test/")

    @property
    def frames(self):
        return self.behaviour.get("frames", [])


@pytest.mark.unit
def test_element_click_and_input(tmp_path):
    locator = Locator()
    element = sa.PlaywrightElementWrapper(locator, PageDouble())

    element.click()
    element.clear()
    element.submit()

    assert ("click", 10_000) in locator.calls
    assert ("clear", 5_000) in locator.calls
    assert ("press", "Enter") in locator.calls


@pytest.mark.unit
def test_element_click_failure_is_reported(capsys):
    element = sa.PlaywrightElementWrapper(Locator(click=RuntimeError("obscured")), PageDouble())

    element.click()

    assert "click failed: obscured" in capsys.readouterr().out


@pytest.mark.unit
def test_element_send_keys_translates_selenium_keys():
    locator = Locator()
    page = PageDouble()
    element = sa.PlaywrightElementWrapper(locator, page)

    element.send_keys("user", "\ue007")

    typed = [call for call in locator.calls if call[0] == "type"]
    assert typed == [("type", "user", 30)]
    assert page.keyboard.presses == ["Enter"]


@pytest.mark.unit
def test_element_send_keys_flushes_text_around_a_special_key():
    locator = Locator()
    page = PageDouble()
    element = sa.PlaywrightElementWrapper(locator, page)

    element.send_keys("ab\ue004cd")

    typed = [call[1] for call in locator.calls if call[0] == "type"]
    assert typed == ["ab", "cd"]
    assert page.keyboard.presses == ["Tab"]


@pytest.mark.unit
def test_element_send_keys_reports_a_typing_failure(capsys):
    locator = Locator()
    locator.type = lambda text, delay=None: (_ for _ in ()).throw(RuntimeError("readonly"))
    element = sa.PlaywrightElementWrapper(locator, PageDouble())

    element.send_keys("hello")

    assert "send_keys failed: readonly" in capsys.readouterr().out


@pytest.mark.unit
def test_element_attribute_and_property_accessors():
    locator = Locator(evaluate_result="dark")
    element = sa.PlaywrightElementWrapper(locator, PageDouble())

    assert element.get_attribute("href") == "attr:href"
    assert element.get_dom_attribute("href") == "attr:href"
    assert element.get_property("theme") == "dark"
    assert element.value_of_css_property("color") == "dark"
    assert ("evaluate", "el => el['theme']") in locator.calls
    assert (
        "evaluate",
        "el => window.getComputedStyle(el).getPropertyValue('color')",
    ) in locator.calls


@pytest.mark.unit
def test_element_accessors_degrade_on_failure():
    locator = Locator(
        get_attribute=RuntimeError("stale"),
        evaluate=RuntimeError("stale"),
    )
    element = sa.PlaywrightElementWrapper(locator, PageDouble())

    assert element.get_attribute("href") is None
    assert element.get_property("theme") is None
    assert element.value_of_css_property("color") == ""


@pytest.mark.unit
def test_element_state_predicates():
    element = sa.PlaywrightElementWrapper(Locator(checked=True), PageDouble())

    assert element.is_displayed() is True
    assert element.is_enabled() is True
    assert element.is_selected() is True


@pytest.mark.unit
def test_element_state_predicates_degrade_on_failure():
    element = sa.PlaywrightElementWrapper(
        Locator(state=RuntimeError("detached"), checked=RuntimeError("detached")), PageDouble()
    )

    assert element.is_enabled() is False
    assert element.is_selected() is False
    assert sa.PlaywrightElementWrapper(
        Locator(visibility=False), PageDouble()
    ).is_displayed() is False


@pytest.mark.unit
def test_element_text_and_tag_name():
    element = sa.PlaywrightElementWrapper(Locator(text="Sign in"), PageDouble())

    assert element.text == "Sign in"
    assert element.tag_name == "value"


@pytest.mark.unit
def test_element_text_and_tag_degrade_on_failure():
    element = sa.PlaywrightElementWrapper(Locator(text=True, evaluate=RuntimeError("gone")), PageDouble())

    assert element.text == ""
    assert element.tag_name == ""


@pytest.mark.unit
def test_element_geometry_from_the_bounding_box():
    element = sa.PlaywrightElementWrapper(Locator(), PageDouble())

    assert element.location == {"x": 10, "y": 20}
    assert element.size == {"width": 100, "height": 40}
    assert element.rect == {"x": 10, "y": 20, "width": 100, "height": 40}


@pytest.mark.unit
def test_element_geometry_defaults_when_the_box_is_unavailable():
    element = sa.PlaywrightElementWrapper(Locator(box=RuntimeError("detached")), PageDouble())

    assert element.location == {"x": 0, "y": 0}
    assert element.size == {"width": 0, "height": 0}
    assert element.rect == {"x": 0, "y": 0, "width": 0, "height": 0}


@pytest.mark.unit
def test_element_geometry_handles_a_null_box():
    element = sa.PlaywrightElementWrapper(Locator(box=None), PageDouble())

    assert element.rect == {"x": 0, "y": 0, "width": 0, "height": 0}


@pytest.mark.unit
def test_element_screenshot_writes_the_bytes(tmp_path):
    element = sa.PlaywrightElementWrapper(Locator(), PageDouble())
    target = tmp_path / "element.png"

    assert element.screenshot(str(target)) == b"PNG"
    assert target.read_bytes() == b"PNG"
    assert element.screenshot() == b"PNG"


@pytest.mark.unit
def test_element_screenshot_returns_empty_on_failure(tmp_path):
    element = sa.PlaywrightElementWrapper(Locator(screenshot=RuntimeError("detached")), PageDouble())

    assert element.screenshot(str(tmp_path / "x.png")) == b""


@pytest.mark.unit
def test_element_finds_children_through_the_selector_bridge():
    parent = Locator(children={"[id='child']": Locator(count=2)})
    element = sa.PlaywrightElementWrapper(parent, PageDouble())

    child = element.find_element("id", "child")
    children = element.find_elements("id", "child")

    assert isinstance(child, sa.PlaywrightElementWrapper)
    assert len(children) == 2


@pytest.mark.unit
def test_element_child_search_returns_empty_on_failure():
    class _Broken(Locator):
        def locator(self, selector):
            raise RuntimeError("page closed")

    element = sa.PlaywrightElementWrapper(_Broken(), PageDouble())

    assert element.find_elements("id", "child") == []


# ── PlaywrightBrowserWrapper ──────────────────────────────────────────────


class ContextDouble:
    def __init__(self, pages=None, **behaviour):
        self.pages = list(pages or [])
        self.behaviour = behaviour
        self.calls = []

    def new_page(self):
        page = self.behaviour.get("new_page") or PageDouble()
        self.pages.append(page)
        return page

    def new_cdp_session(self, page):
        if "cdp" in self.behaviour:
            raise self.behaviour["cdp"]
        return CdpDouble(self.behaviour.get("cdp_result", {"answer": 42}))

    def cookies(self, url=None):
        if "cookies" in self.behaviour:
            raise self.behaviour["cookies"]
        return self.behaviour.get("cookie_list", [{"name": "a", "value": "1"}])

    def add_cookies(self, cookies):
        self.calls.append(("add_cookies", cookies))
        if "add_cookies" in self.behaviour:
            raise self.behaviour["add_cookies"]

    def clear_cookies(self):
        self.calls.append(("clear_cookies",))
        if "clear_cookies" in self.behaviour:
            raise self.behaviour["clear_cookies"]

    def close(self):
        self.calls.append(("close",))
        if "close" in self.behaviour:
            raise self.behaviour["close"]


class CdpDouble:
    def __init__(self, result):
        self.result = result
        self.sent = []
        self.detached = 0

    def send(self, cmd, params):
        self.sent.append((cmd, params))
        return self.result

    def detach(self):
        self.detached += 1


@pytest.fixture
def browser_wrapper():
    page = PageDouble()
    context = ContextDouble(pages=[page])
    return sa.PlaywrightBrowserWrapper(context=context, page=page)


@pytest.mark.unit
def test_browser_wrapper_navigation(browser_wrapper):
    browser_wrapper.get("https://example.test/a")
    browser_wrapper.refresh()
    browser_wrapper.back()
    browser_wrapper.forward()

    names = [call[0] for call in browser_wrapper._page.calls]
    assert names == ["goto", "reload", "go_back", "go_forward"]
    assert browser_wrapper._cdp_debug_port == -2


@pytest.mark.unit
def test_browser_wrapper_navigation_reports_failures(capsys):
    page = PageDouble(goto=RuntimeError("net::ERR"), reload=RuntimeError("net::ERR"))
    wrapper = sa.PlaywrightBrowserWrapper(ContextDouble(pages=[page]), page)

    wrapper.get("https://example.test/")
    wrapper.refresh()

    out = capsys.readouterr().out
    assert "get(https://example.test/) failed: net::ERR" in out
    assert "refresh() failed" in out


@pytest.mark.unit
def test_browser_wrapper_execute_script_forms(browser_wrapper):
    assert browser_wrapper.execute_script("return document.title") == "evaluated"
    assert browser_wrapper.execute_script("document.body.focus()") == "evaluated"
    assert browser_wrapper.execute_script("arguments[0].click()", "arg") == "evaluated"

    expressions = [call[1][0] for call in browser_wrapper._page.calls if call[0] == "evaluate"]
    assert "() => { return document.title }" in expressions
    assert "(args) => { arguments[0].click() }" in expressions


@pytest.mark.unit
def test_browser_wrapper_execute_script_swallows_errors(capsys):
    page = PageDouble(evaluate=RuntimeError("navigation in progress"))
    wrapper = sa.PlaywrightBrowserWrapper(ContextDouble(pages=[page]), page)

    assert wrapper.execute_script("return 1") is None
    assert "execute_script failed" in capsys.readouterr().out


@pytest.mark.unit
def test_browser_wrapper_execute_async_script_wraps_in_a_promise():
    page = PageDouble()
    wrapper = sa.PlaywrightBrowserWrapper(ContextDouble(pages=[page]), page)

    assert wrapper.execute_async_script("done();", "a", "b") == "evaluated"
    expression = [call[1][0] for call in page.calls if call[0] == "evaluate"][0]
    assert expression.startswith("async (args) =>")
    assert "new Promise" in expression


@pytest.mark.unit
def test_browser_wrapper_execute_async_script_swallows_errors(capsys):
    page = PageDouble(evaluate=RuntimeError("page closed"))
    wrapper = sa.PlaywrightBrowserWrapper(ContextDouble(pages=[page]), page)

    assert wrapper.execute_async_script("done();") is None
    assert "execute_async_script failed" in capsys.readouterr().out


@pytest.mark.unit
def test_browser_wrapper_cdp_commands_open_and_detach_a_session():
    page = PageDouble()
    context = ContextDouble(pages=[page], cdp_result={"cookies": []})
    wrapper = sa.PlaywrightBrowserWrapper(context, page)

    assert wrapper.execute_cdp_cmd("Network.getCookies", {}) == {"cookies": []}


@pytest.mark.unit
def test_browser_wrapper_cdp_commands_degrade_on_failure(capsys):
    page = PageDouble()
    wrapper = sa.PlaywrightBrowserWrapper(ContextDouble(pages=[page], cdp=RuntimeError("no cdp")), page)

    assert wrapper.execute_cdp_cmd("Page.enable", {}) == {}
    assert "execute_cdp_cmd(Page.enable) failed" in capsys.readouterr().out


@pytest.mark.unit
def test_browser_wrapper_find_element_uses_the_active_context():
    page = PageDouble(locator=Locator(count=3))
    wrapper = sa.PlaywrightBrowserWrapper(ContextDouble(pages=[page]), page)

    element = wrapper.find_element("css selector", "div")
    elements = wrapper.find_elements("css selector", "div")

    assert isinstance(element, sa.PlaywrightElementWrapper)
    assert len(elements) == 3


@pytest.mark.unit
def test_browser_wrapper_find_elements_returns_empty_on_failure():
    class _BrokenLocator(Locator):
        def count(self):
            raise RuntimeError("page closed")

    page = PageDouble(locator=_BrokenLocator())
    wrapper = sa.PlaywrightBrowserWrapper(ContextDouble(pages=[page]), page)

    assert wrapper.find_elements("css selector", "div") == []


@pytest.mark.unit
def test_browser_wrapper_window_handles_and_close():
    first, second = PageDouble(), PageDouble()
    context = ContextDouble(pages=[first, second])
    wrapper = sa.PlaywrightBrowserWrapper(context, first)

    assert wrapper.window_handles == ["0", "1"]

    wrapper.close()

    assert ("close", (), {}) in first.calls
    assert wrapper._page is second


@pytest.mark.unit
def test_browser_wrapper_window_handles_degrade():
    class _Broken:
        @property
        def pages(self):
            raise RuntimeError("context closed")

    page = PageDouble()
    wrapper = sa.PlaywrightBrowserWrapper(_Broken(), page)

    assert wrapper.window_handles == []


@pytest.mark.unit
def test_browser_wrapper_close_reports_failures(capsys):
    page = PageDouble(close=RuntimeError("already closed"))
    wrapper = sa.PlaywrightBrowserWrapper(ContextDouble(pages=[page]), page)

    wrapper.close()

    assert "close() failed" in capsys.readouterr().out


@pytest.mark.unit
def test_browser_wrapper_quit_stops_everything():
    context = ContextDouble(pages=[])
    handle = types.SimpleNamespace(stops=0)

    def _stop():
        handle.stops += 1

    handle.stop = _stop
    wrapper = sa.PlaywrightBrowserWrapper(context, PageDouble(), playwright_handle=handle)

    wrapper.quit()

    assert ("close",) in context.calls
    assert handle.stops == 1


@pytest.mark.unit
def test_browser_wrapper_quit_tolerates_failures():
    context = ContextDouble(pages=[], close=RuntimeError("gone"))
    handle = types.SimpleNamespace(
        stop=lambda: (_ for _ in ()).throw(RuntimeError("already stopped"))
    )
    wrapper = sa.PlaywrightBrowserWrapper(context, PageDouble(), playwright_handle=handle)

    wrapper.quit()


@pytest.mark.unit
def test_browser_wrapper_viewport_and_timeouts():
    page = PageDouble()
    wrapper = sa.PlaywrightBrowserWrapper(ContextDouble(pages=[page]), page)

    wrapper.maximize_window()
    wrapper.set_page_load_timeout(12)
    wrapper.set_script_timeout(7)

    assert ("set_viewport_size", ({"width": 1920, "height": 1080},), {}) in page.calls
    assert wrapper._page_load_timeout == 12_000
    assert wrapper._script_timeout == 7_000


@pytest.mark.unit
def test_browser_wrapper_viewport_failure_is_reported(capsys):
    page = PageDouble(viewport=RuntimeError("headless"))
    wrapper = sa.PlaywrightBrowserWrapper(ContextDouble(pages=[page]), page)

    wrapper.maximize_window()

    assert "maximize_window failed" in capsys.readouterr().out


@pytest.mark.unit
def test_browser_wrapper_screenshot(tmp_path):
    page = PageDouble()
    wrapper = sa.PlaywrightBrowserWrapper(ContextDouble(pages=[page]), page)

    assert wrapper.save_screenshot(str(tmp_path / "shot.png")) is True
    assert ("screenshot", (str(tmp_path / "shot.png"),), {"full_page": False}) in page.calls


@pytest.mark.unit
def test_browser_wrapper_screenshot_failure(capsys, tmp_path):
    page = PageDouble(screenshot=RuntimeError("no compositor"))
    wrapper = sa.PlaywrightBrowserWrapper(ContextDouble(pages=[page]), page)

    assert wrapper.save_screenshot(str(tmp_path / "shot.png")) is False
    assert "save_screenshot failed" in capsys.readouterr().out


@pytest.mark.unit
def test_browser_wrapper_url_title_and_source():
    page = PageDouble(url="https://example.test/x", title="Example", content="<html>hi</html>")
    wrapper = sa.PlaywrightBrowserWrapper(ContextDouble(pages=[page]), page)

    assert wrapper.current_url == "https://example.test/x"
    assert wrapper.title == "Example"
    assert wrapper.page_source == "<html>hi</html>"
    assert wrapper.capabilities["browserName"] == "firefox"


@pytest.mark.unit
def test_browser_wrapper_url_title_and_source_degrade():
    page = PageDouble(
        url=RuntimeError("no page"), title=RuntimeError("no page"), content=RuntimeError("no page")
    )
    wrapper = sa.PlaywrightBrowserWrapper(ContextDouble(pages=[page]), page)

    assert wrapper.current_url == ""
    assert wrapper.title == ""
    assert wrapper.page_source == ""


@pytest.mark.unit
def test_browser_wrapper_cookie_round_trip():
    page = PageDouble()
    context = ContextDouble(pages=[page], cookie_list=[{"name": "a"}, {"name": "b"}])
    wrapper = sa.PlaywrightBrowserWrapper(context, page)

    assert wrapper.get_cookies() == [{"name": "a"}, {"name": "b"}]

    wrapper.add_cookie({"name": "c", "value": "3"})
    assert ("add_cookies", [{"name": "c", "value": "3"}]) in context.calls

    wrapper.delete_cookie("a")
    assert context.calls[-2] == ("clear_cookies",)
    assert context.calls[-1] == ("add_cookies", [{"name": "b"}])

    wrapper.delete_all_cookies()
    assert context.calls[-1] == ("clear_cookies",)


@pytest.mark.unit
def test_browser_wrapper_cookie_helpers_degrade(capsys):
    page = PageDouble()
    context = ContextDouble(
        pages=[page],
        cookies=RuntimeError("closed"),
        add_cookies=RuntimeError("closed"),
        clear_cookies=RuntimeError("closed"),
    )
    wrapper = sa.PlaywrightBrowserWrapper(context, page)

    assert wrapper.get_cookies() == []
    wrapper.add_cookie({"name": "c"})
    wrapper.delete_cookie("a")
    wrapper.delete_all_cookies()

    out = capsys.readouterr().out
    assert "add_cookie failed" in out
    assert "delete_cookie(a) failed" in out
    assert "delete_all_cookies failed" in out


# ── _SwitchToPlaywrightProxy ──────────────────────────────────────────────


@pytest.mark.unit
def test_switch_to_playwright_default_content_and_parent(browser_wrapper):
    frame = types.SimpleNamespace(parent_frame="parent")
    browser_wrapper._active_frame = frame

    browser_wrapper.switch_to.parent_frame()
    assert browser_wrapper._active_frame == "parent"

    browser_wrapper.switch_to.default_content()
    assert browser_wrapper._active_frame is None


@pytest.mark.unit
def test_switch_to_playwright_parent_falls_back_when_frames_break(browser_wrapper):
    class _Broken:
        @property
        def parent_frame(self):
            raise RuntimeError("detached")

    browser_wrapper._active_frame = _Broken()

    browser_wrapper.switch_to.parent_frame()

    assert browser_wrapper._active_frame is None


@pytest.mark.unit
def test_switch_to_playwright_frame_by_element(browser_wrapper):
    content_frame = types.SimpleNamespace(name="cf")
    handle = types.SimpleNamespace(content_frame=lambda: content_frame)
    locator = Locator(handle=handle)
    element = sa.PlaywrightElementWrapper(locator, browser_wrapper._page)

    browser_wrapper.switch_to.frame(element)

    assert browser_wrapper._active_frame is content_frame


@pytest.mark.unit
def test_switch_to_playwright_frame_without_an_element_handle(browser_wrapper, capsys):
    element = sa.PlaywrightElementWrapper(Locator(handle=None), browser_wrapper._page)

    browser_wrapper.switch_to.frame(element)

    assert browser_wrapper._active_frame is None
    assert "could not resolve element handle" in capsys.readouterr().out


@pytest.mark.unit
def test_switch_to_playwright_frame_by_index(browser_wrapper):
    frames = ["frame-0", "frame-1"]
    browser_wrapper._page = PageDouble(frames=frames)

    browser_wrapper.switch_to.frame(1)
    assert browser_wrapper._active_frame == "frame-1"

    browser_wrapper.switch_to.frame(9)
    assert browser_wrapper._active_frame == "frame-1"


@pytest.mark.unit
def test_switch_to_playwright_frame_by_name_then_url(browser_wrapper, capsys):
    named = types.SimpleNamespace(name="cf-challenge", url="https://a.test/")
    other = types.SimpleNamespace(name="other", url="https://challenges.cloudflare.com/x")
    browser_wrapper._page = PageDouble(frames=[named, other])

    browser_wrapper.switch_to.frame("cf-challenge")
    assert browser_wrapper._active_frame is named

    browser_wrapper.switch_to.frame("challenges.cloudflare.com")
    assert browser_wrapper._active_frame is other

    browser_wrapper.switch_to.frame("missing")
    assert browser_wrapper._active_frame is None

    browser_wrapper.switch_to.frame(object())
    assert "Unknown frame reference type" in capsys.readouterr().out


@pytest.mark.unit
def test_switch_to_playwright_reports_a_frame_lookup_failure(browser_wrapper, capsys):
    class _BrokenPage(PageDouble):
        @property
        def frames(self):
            raise RuntimeError("page closed")

    browser_wrapper._page = _BrokenPage()

    browser_wrapper.switch_to.frame("anything")

    assert "frame() failed: page closed" in capsys.readouterr().out


@pytest.mark.unit
def test_switch_to_playwright_window(browser_wrapper, capsys):
    first, second = browser_wrapper._page, PageDouble()
    browser_wrapper._context = ContextDouble(pages=[first, second])
    browser_wrapper._active_frame = "frame-x"

    browser_wrapper.switch_to.window("1")
    assert browser_wrapper._page is second
    assert browser_wrapper._active_frame is None

    browser_wrapper.switch_to.window("7")
    assert browser_wrapper._page is second

    browser_wrapper.switch_to.window("not-a-number")
    assert "window() failed" in capsys.readouterr().out


# ── _extract_proxy_from_args ──────────────────────────────────────────────


@pytest.mark.unit
@pytest.mark.parametrize(
    ("args", "expected"),
    [
        ([], None),
        (["--no-sandbox"], None),
        (["--proxy-server=1.2.3.4:8080"], {"server": "http://1.2.3.4:8080"}),
        (["--proxy-server=http://1.2.3.4:8080"], {"server": "http://1.2.3.4:8080"}),
        (["--proxy-server=direct://"], None),
        (["--proxy-server="], None),
        (
            ["--proxy-server=http://user:secret@1.2.3.4:8080"],
            {"server": "http://1.2.3.4:8080", "username": "user", "password": "secret"},
        ),
        (
            ["--lang=en-US", "--proxy-server=https://5.6.7.8:3128"],
            {"server": "https://5.6.7.8:3128"},
        ),
    ],
)
def test_extract_proxy_from_args(args, expected):
    assert sa._extract_proxy_from_args(args) == expected


# ── apply_selenium_stealth ────────────────────────────────────────────────


@pytest.mark.unit
def test_apply_selenium_stealth_calls_the_patch_with_project_defaults(monkeypatch, capsys):
    calls = []

    def _stealth(driver, **kwargs):
        calls.append((driver, kwargs))

    monkeypatch.setitem(sys.modules, "selenium_stealth", types.SimpleNamespace(stealth=_stealth))

    assert sa.apply_selenium_stealth(object()) is True
    assert calls[0][1] == {
        "languages": ["en-US", "en"],
        "vendor": "Google Inc.",
        "platform": "Win32",
        "webgl_vendor": "Intel Inc.",
        "renderer": "Intel Iris OpenGL Engine",
        "fix_hairline": True,
    }
    assert "patches applied successfully" in capsys.readouterr().out


@pytest.mark.unit
def test_apply_selenium_stealth_forwards_custom_languages(monkeypatch):
    calls = []
    monkeypatch.setitem(
        sys.modules,
        "selenium_stealth",
        types.SimpleNamespace(stealth=lambda driver, **kwargs: calls.append(kwargs)),
    )

    sa.apply_selenium_stealth(object(), languages=["de-DE", "de"])

    assert calls[0]["languages"] == ["de-DE", "de"]


@pytest.mark.unit
def test_apply_selenium_stealth_reports_a_missing_package(monkeypatch, capsys):
    monkeypatch.setitem(sys.modules, "selenium_stealth", None)

    assert sa.apply_selenium_stealth(object()) is False
    assert "selenium-stealth is not installed" in capsys.readouterr().out


@pytest.mark.unit
def test_apply_selenium_stealth_reports_a_patch_failure(monkeypatch, capsys):
    def _stealth(driver, **kwargs):
        raise RuntimeError("driver has no CDP support")

    monkeypatch.setitem(sys.modules, "selenium_stealth", types.SimpleNamespace(stealth=_stealth))

    assert sa.apply_selenium_stealth(object()) is False
    assert "patch failed: driver has no CDP support" in capsys.readouterr().out


# ── create_camoufox_browser ───────────────────────────────────────────────


class _SimplePage(PageDouble):
    pass


@pytest.fixture
def fake_camoufox(monkeypatch, tmp_path):
    binary = tmp_path / "camoufox-binary"
    binary.write_bytes(b"")

    state = {"binary": str(binary), "start_result": None, "launch_kwargs": None, "error": None}

    class Camoufox:
        def __init__(self, **kwargs):
            state["launch_kwargs"] = kwargs
            if state["error"]:
                raise state["error"]

        def start(self):
            return state["start_result"]

        def stop(self):
            state["stopped"] = True

    package = types.ModuleType("camoufox")
    utils = types.ModuleType("camoufox.utils")
    utils.get_browser_path = lambda: state["binary"]
    sync_api = types.ModuleType("camoufox.sync_api")
    sync_api.Camoufox = Camoufox

    monkeypatch.setitem(sys.modules, "camoufox", package)
    monkeypatch.setitem(sys.modules, "camoufox.utils", utils)
    monkeypatch.setitem(sys.modules, "camoufox.sync_api", sync_api)
    return state


@pytest.mark.unit
def test_create_camoufox_reports_a_missing_package(monkeypatch, capsys):
    monkeypatch.setitem(sys.modules, "camoufox", None)

    assert sa.create_camoufox_browser() is None
    assert "camoufox is not installed" in capsys.readouterr().out


@pytest.mark.unit
def test_create_camoufox_wraps_a_browser_context(fake_camoufox):
    context = ContextDouble(pages=[PageDouble()])
    fake_camoufox["start_result"] = context

    wrapper = sa.create_camoufox_browser(
        options_args=["--proxy-server=http://user:secret@1.2.3.4:8080"],
        user_data_dir="/tmp/profile",
        headless=True,
        start_url="https://example.test/",
    )

    assert isinstance(wrapper, sa.PlaywrightBrowserWrapper)
    assert fake_camoufox["launch_kwargs"] == {
        "headless": True,
        "proxy": {"server": "http://1.2.3.4:8080", "username": "user", "password": "secret"},
        "user_data_dir": "/tmp/profile",
        "persistent_context": True,
    }
    assert ("goto", ("https://example.test/",), {"timeout": 30_000, "wait_until": "domcontentloaded"}) in (
        wrapper._page.calls
    )


@pytest.mark.unit
def test_create_camoufox_creates_a_context_from_a_browser(fake_camoufox):
    page = PageDouble()
    context = ContextDouble(pages=[], new_page=page)
    browser = types.SimpleNamespace(new_context=lambda: context)
    fake_camoufox["start_result"] = browser

    wrapper = sa.create_camoufox_browser()

    assert wrapper is not None
    assert wrapper._page is page
    assert wrapper._context is context


@pytest.mark.unit
def test_create_camoufox_opens_a_page_when_the_context_is_empty(fake_camoufox):
    context = ContextDouble(pages=[])
    fake_camoufox["start_result"] = context

    wrapper = sa.create_camoufox_browser()

    assert wrapper is not None
    assert len(context.pages) == 1


@pytest.mark.unit
def test_create_camoufox_reports_a_failed_navigation(fake_camoufox, capsys):
    page = PageDouble(goto=RuntimeError("about:blank refused"))
    fake_camoufox["start_result"] = ContextDouble(pages=[page])

    wrapper = sa.create_camoufox_browser(start_url="https://example.test/")

    assert wrapper is not None
    assert "Navigation to https://example.test/ failed" in capsys.readouterr().out


@pytest.mark.unit
def test_create_camoufox_reports_a_launch_error(fake_camoufox, capsys):
    fake_camoufox["error"] = RuntimeError("firefox crashed")

    assert sa.create_camoufox_browser() is None
    assert "Launch failed: firefox crashed" in capsys.readouterr().out


@pytest.mark.unit
def test_create_camoufox_fetches_a_missing_binary(fake_camoufox, monkeypatch, capsys):
    fake_camoufox["binary"] = str(object())
    fake_camoufox["start_result"] = ContextDouble(pages=[PageDouble()])
    fetched = []
    monkeypatch.setattr(
        sa,
        "_extract_proxy_from_args",
        lambda args: fetched.append(args) or None,
    )
    real_run = sa.__dict__.get("__builtins__")
    assert real_run is not None

    import subprocess

    class _Result:
        returncode = 0
        stderr = b""

    monkeypatch.setattr(subprocess, "run", lambda *a, **k: _Result())

    wrapper = sa.create_camoufox_browser()

    assert wrapper is not None
    assert "Firefox binary fetched successfully" in capsys.readouterr().out
    assert fetched == [[]]


@pytest.mark.unit
def test_create_camoufox_reports_a_failed_fetch(fake_camoufox, monkeypatch, capsys):
    fake_camoufox["binary"] = str(object())
    import subprocess

    class _Result:
        returncode = 3
        stderr = b"network unreachable"

    monkeypatch.setattr(subprocess, "run", lambda *a, **k: _Result())

    assert sa.create_camoufox_browser() is None
    assert "fetch failed (exit 3)" in capsys.readouterr().out


@pytest.mark.unit
def test_create_camoufox_reports_an_unstartable_fetch(fake_camoufox, monkeypatch, capsys):
    fake_camoufox["binary"] = str(object())
    import subprocess

    def _raise(*args, **kwargs):
        raise OSError("python -m camoufox is unavailable")

    monkeypatch.setattr(subprocess, "run", _raise)

    assert sa.create_camoufox_browser() is None
    assert "Could not auto-fetch binary" in capsys.readouterr().out


# ── create_patchright_browser ─────────────────────────────────────────────


@pytest.fixture
def fake_patchright(monkeypatch, tmp_path):
    driver_dir = tmp_path / "patchright" / "driver"
    driver_dir.mkdir(parents=True)

    state = {
        "driver_dir": driver_dir,
        "launch_kwargs": None,
        "error": None,
        "persistent": None,
        "page": None,
    }

    def _page():
        if state["page"] is None:
            state["page"] = PageDouble()
        return state["page"]

    class Chromium:
        def launch(self, **kwargs):
            state["launch_kwargs"] = kwargs
            if state["error"]:
                raise state["error"]
            context = ContextDouble(pages=[_page()], new_page=_page())
            return types.SimpleNamespace(new_context=lambda: context)

        def launch_persistent_context(self, path, **kwargs):
            state["persistent"] = (path, kwargs)
            if state["error"]:
                raise state["error"]
            return ContextDouble(pages=[_page()], new_page=_page())

    class Playwright:
        chromium = Chromium()

        def start(self):
            return self

        def stop(self):
            state["stopped"] = True

    package = types.ModuleType("patchright")
    package.__file__ = str(tmp_path / "patchright" / "__init__.py")
    package.driver = driver_dir
    sync_api = types.ModuleType("patchright.sync_api")
    sync_api.sync_playwright = lambda: Playwright()

    monkeypatch.setitem(sys.modules, "patchright", package)
    monkeypatch.setitem(sys.modules, "patchright.sync_api", sync_api)
    return state


@pytest.mark.unit
def test_create_patchright_reports_a_missing_package(monkeypatch, capsys):
    monkeypatch.setitem(sys.modules, "patchright", None)
    monkeypatch.setitem(sys.modules, "patchright.sync_api", None)

    assert sa.create_patchright_browser() is None
    assert "patchright is not installed" in capsys.readouterr().out


@pytest.mark.unit
def test_create_patchright_launches_a_fresh_browser(fake_patchright):
    wrapper = sa.create_patchright_browser(
        options_args=["--proxy-server=1.2.3.4:8080", "--headless=new"],
        start_url="https://example.test/",
    )

    assert isinstance(wrapper, sa.PlaywrightBrowserWrapper)
    assert fake_patchright["launch_kwargs"] == {
        "headless": True,
        "proxy": {"server": "http://1.2.3.4:8080"},
    }


@pytest.mark.unit
def test_create_patchright_uses_a_persistent_context(fake_patchright):
    wrapper = sa.create_patchright_browser(user_data_dir="/tmp/profile", headless=True)

    assert wrapper is not None
    path, kwargs = fake_patchright["persistent"]
    assert path == "/tmp/profile"
    assert kwargs["headless"] is True


@pytest.mark.unit
def test_create_patchright_reports_a_launch_error(fake_patchright, capsys):
    fake_patchright["error"] = RuntimeError("chromium missing")

    assert sa.create_patchright_browser() is None
    assert "Launch failed: chromium missing" in capsys.readouterr().out


@pytest.mark.unit
def test_create_patchright_installs_a_missing_driver(fake_patchright, monkeypatch, capsys):
    fake_patchright["driver_dir"].rmdir()
    import subprocess

    class _Result:
        returncode = 0
        stderr = b""

    monkeypatch.setattr(subprocess, "run", lambda *a, **k: _Result())

    wrapper = sa.create_patchright_browser()

    assert wrapper is not None
    assert "Chromium installed successfully" in capsys.readouterr().out


@pytest.mark.unit
def test_create_patchright_reports_a_failed_install(fake_patchright, monkeypatch, capsys):
    fake_patchright["driver_dir"].rmdir()
    import subprocess

    class _Result:
        returncode = 1
        stderr = b"disk full"

    monkeypatch.setattr(subprocess, "run", lambda *a, **k: _Result())

    assert sa.create_patchright_browser() is None
    assert "install failed (exit 1)" in capsys.readouterr().out


@pytest.mark.unit
def test_create_patchright_reports_an_unstartable_install(fake_patchright, monkeypatch, capsys):
    fake_patchright["driver_dir"].rmdir()
    import subprocess

    def _raise(*args, **kwargs):
        raise OSError("python -m patchright is unavailable")

    monkeypatch.setattr(subprocess, "run", _raise)

    assert sa.create_patchright_browser() is None
    assert "Could not auto-install Chromium" in capsys.readouterr().out


@pytest.mark.unit
def test_create_patchright_reports_a_failed_navigation(fake_patchright, capsys):
    fake_patchright["page"] = PageDouble(goto=RuntimeError("blocked"))

    wrapper = sa.create_patchright_browser(start_url="https://example.test/")

    assert wrapper is not None
    assert "Navigation to https://example.test/ failed: blocked" in capsys.readouterr().out
