"""Coverage for `engine.kernel.cloudflare_solver`.

The solver is pure orchestration over a browser handle, so the cases here drive
it with a recording driver/page double that answers script, CDP, and element
queries exactly as Selenium and Playwright do, and assert on the real protocol
traffic (CDP command names, frame switches, click coordinates) rather than on
internal calls. Time is virtual so the retry ladders run instantly.
"""

from __future__ import annotations

import pytest

from engine.kernel import cloudflare_solver as cf


class _Clock:
    def __init__(self):
        self.sleeps = []
        self.now = 0.0

    def sleep(self, seconds):
        self.sleeps.append(seconds)
        self.now += seconds

    def time(self):
        return self.now


@pytest.fixture(autouse=True)
def clock(monkeypatch):
    fake = _Clock()
    monkeypatch.setattr(cf, "time", fake)
    return fake


class _SwitchTo:
    def __init__(self, driver):
        self.driver = driver

    def frame(self, target):
        self.driver.events.append(("switch_to.frame", target))
        if self.driver.frame_switch_error is not None:
            raise self.driver.frame_switch_error

    def default_content(self):
        self.driver.events.append(("switch_to.default", None))
        if self.driver.default_switch_error is not None:
            raise self.driver.default_switch_error


class Driver:
    """A Selenium-shaped driver whose answers are supplied per call."""

    def __init__(self, *, title="", page_source="", script=None, cdp=None, finds=None):
        self.title = title
        self.page_source = page_source
        self.script = script or (lambda source, args: None)
        self.cdp = cdp or (lambda command, params: {})
        self.finds = finds or (lambda by, selector: [])
        self.script_calls = []
        self.cdp_calls = []
        self.find_calls = []
        self.events = []
        self.switch_to = _SwitchTo(self)
        self.frame_switch_error = None
        self.default_switch_error = None

    def execute_script(self, source, *args):
        self.script_calls.append((source, args))
        return self.script(source, args)

    def execute_cdp_cmd(self, command, params):
        self.cdp_calls.append((command, params))
        return self.cdp(command, params)

    def find_elements(self, by, selector):
        self.find_calls.append((by, selector))
        return self.finds(by, selector)

    def commands(self, name):
        return [params for command, params in self.cdp_calls if command == name]


class Locator:
    def __init__(self, *, count=1, click_error=None, evaluate_error=None, checked=True, box=None):
        self._count = count
        self._click_error = click_error
        self._evaluate_error = evaluate_error
        self._checked = checked
        self._box = box
        self.hovered = 0
        self.clicked = 0
        self.evaluated = []

    @property
    def first(self):
        return self

    def count(self):
        return self._count

    def hover(self, timeout=None):
        self.hovered += 1

    def click(self, timeout=None, delay=None):
        self.clicked += 1
        if self._click_error:
            raise self._click_error

    def evaluate(self, expression):
        self.evaluated.append(expression)
        if self._evaluate_error:
            raise self._evaluate_error

    def is_checked(self, timeout=None):
        if isinstance(self._checked, Exception):
            raise self._checked
        return self._checked

    def bounding_box(self):
        return self._box


class Frame:
    def __init__(self, url, locator=None):
        self.url = url
        self.locators = {}

    def locator(self, selector):
        return self.locators.get(selector, Locator(count=0))


class Mouse:
    def __init__(self):
        self.clicks = []

    def click(self, x, y):
        self.clicks.append((x, y))


class Page:
    def __init__(self, frames=(), title="", content="", iframe_box=None):
        self.frames = list(frames)
        self._title = title
        self._content = content
        self._iframe_box = iframe_box
        self.mouse = Mouse()
        self.iframe_locator = Locator(count=1, box=iframe_box)

    def title(self):
        if isinstance(self._title, Exception):
            raise self._title
        return self._title

    def content(self):
        return self._content

    def locator(self, selector):
        return self.iframe_locator


class Box:
    def __init__(self, tag="INPUT"):
        self.tagName = tag

    def click(self):
        pass


class Checkbox:
    def __init__(self, selected=True):
        self._selected = selected

    def is_selected(self):
        return self._selected

    def click(self):
        pass


# ── _print_log ────────────────────────────────────────────────────────────


@pytest.mark.unit
@pytest.mark.parametrize("level", ["INFO", "WARNING", "ERROR", "SUCCESS"])
def test_print_log_emits_a_prefixed_line(level, capsys):
    cf._print_log("hello", level)

    out = capsys.readouterr().out
    assert "[CloudflareSolver]" in out
    assert "hello" in out


# ── _detect_challenge ─────────────────────────────────────────────────────


@pytest.mark.unit
def test_detect_interstitial_from_the_title():
    driver = Driver(title="Just a moment...")

    assert cf._detect_challenge(driver, "undetected") == "interstitial"


@pytest.mark.unit
def test_detect_interstitial_from_please_wait():
    driver = Driver(title="Please Wait | Example")

    assert cf._detect_challenge(driver, "driverless") == "interstitial"


@pytest.mark.unit
def test_detect_interstitial_from_the_selenium_source():
    driver = Driver(title="Example", page_source="<div class='cf-challenge-running'>")

    assert cf._detect_challenge(driver, "undetected") == "interstitial"


@pytest.mark.unit
def test_detect_turnstile_through_a_playwright_locator():
    frame = Frame("https://challenges.cloudflare.com/cdn-cgi/challenge-platform/x")
    page = Page(frames=[frame])
    browser = type("Browser", (), {"_page": page, "title": "Example"})()

    assert cf._detect_challenge(browser, "camoufox") == "turnstile"


@pytest.mark.unit
def test_detect_turnstile_through_the_shadow_dom_probe():
    driver = Driver(
        title="Example",
        page_source="",
        script=lambda source, args: "shadow" in source and True,
    )

    assert cf._detect_challenge(driver, "undetected") == "turnstile"
    assert "collect(document)" in driver.script_calls[0][0]


@pytest.mark.unit
def test_detect_turnstile_through_the_xpath_fallback():
    driver = Driver(
        title="Example",
        script=lambda source, args: (_ for _ in ()).throw(RuntimeError("stale")),
        finds=lambda by, selector: ["iframe"],
    )

    assert cf._detect_challenge(driver, "undetected") == "turnstile"
    assert driver.find_calls[0][0] == "xpath"


@pytest.mark.unit
def test_detect_turnstile_from_the_source_marker():
    driver = Driver(title="Example", page_source="<div class='cf-turnstile'></div>")

    assert cf._detect_challenge(driver, "undetected") == "turnstile"


@pytest.mark.unit
def test_detect_reports_no_challenge():
    driver = Driver(title="Example", page_source="<html>welcome</html>")

    assert cf._detect_challenge(driver, "undetected") is None


@pytest.mark.unit
def test_detect_swallows_a_broken_browser():
    class _Broken:
        @property
        def title(self):
            raise RuntimeError("window closed")

    assert cf._detect_challenge(_Broken(), "undetected") is None


@pytest.mark.unit
def test_detect_reads_playwright_content_through_the_page():
    class _Page:
        def content(self):
            return "<div class='cf-challenge'>"

    browser = type("Browser", (), {"_page": _Page(), "title": "Example"})()

    assert cf._detect_challenge(browser, "patchright") == "interstitial"


# ── _cdp_frame_click ──────────────────────────────────────────────────────


def _frame_tree(*urls):
    """Build a nested frame tree from the given frame URLs."""
    nodes = [{"frame": {"id": f"frame-{index}", "url": url}} for index, url in enumerate(urls)]
    for node, child in zip(nodes, nodes[1:]):
        node["childFrames"] = [child]
    return {"frameTree": nodes[0]}


@pytest.mark.unit
def test_cdp_frame_click_requires_a_challenge_frame(capsys):
    driver = Driver(cdp=lambda command, params: {"frameTree": {"frame": {"id": "main"}}})

    assert cf._cdp_frame_click(driver) is False
    assert "Could not find Turnstile frame" in capsys.readouterr().out


@pytest.mark.unit
def test_cdp_frame_click_finds_a_nested_challenge_frame(capsys):
    tree = _frame_tree("https://example.test/", "https://challenges.cloudflare.com/x")

    def _cdp(command, params):
        if command == "Page.getFrameTree":
            return tree
        if command == "Page.createIsolatedWorld":
            assert params["frameId"] == "frame-1"
            assert params["worldName"] == "turnstile_solver"
            return {"executionContextId": 7}
        if command == "Runtime.evaluate":
            assert params["contextId"] == 7
            return {"result": {"value": "clicked:INPUT"}}
        raise AssertionError(command)

    driver = Driver(cdp=_cdp)

    assert cf._cdp_frame_click(driver) is True
    assert "CDP frame click result: clicked:INPUT" in capsys.readouterr().out


@pytest.mark.unit
def test_cdp_frame_click_reports_a_missing_isolated_world(capsys):
    def _cdp(command, params):
        if command == "Page.getFrameTree":
            return _frame_tree("https://challenges.cloudflare.com/x")
        return {}

    driver = Driver(cdp=_cdp)

    assert cf._cdp_frame_click(driver) is False
    assert "Failed to create isolated world" in capsys.readouterr().out


@pytest.mark.unit
@pytest.mark.parametrize(
    ("value", "expected"),
    [
        ("already_checked", True),
        ("clicked:span", True),
        ("no_target", False),
        ("", False),
        (None, False),
        (12, False),
    ],
)
def test_cdp_frame_click_interprets_the_evaluation_result(value, expected):
    def _cdp(command, params):
        if command == "Page.getFrameTree":
            return _frame_tree("https://challenges.cloudflare.com/x")
        if command == "Page.createIsolatedWorld":
            return {"executionContextId": 3}
        return {"result": {"value": value}}

    assert cf._cdp_frame_click(Driver(cdp=_cdp)) is expected


@pytest.mark.unit
def test_cdp_frame_click_survives_a_protocol_error(capsys):
    def _cdp(command, params):
        raise RuntimeError("devtools is gone")

    assert cf._cdp_frame_click(Driver(cdp=_cdp)) is False
    assert "CDP frame click failed: devtools is gone" in capsys.readouterr().out


# ── _cdp_click ────────────────────────────────────────────────────────────


@pytest.mark.unit
def test_cdp_click_dispatches_a_full_press_sequence():
    driver = Driver()

    cf._cdp_click(driver, 42.5, 19.0)

    pressed = driver.commands("Input.dispatchMouseEvent")
    assert [step["type"] for step in pressed] == ["mouseMoved", "mousePressed", "mouseReleased"]
    assert all(step["x"] == 42.5 and step["y"] == 19.0 for step in pressed)
    assert pressed[1]["button"] == "left" and pressed[1]["clickCount"] == 1
    assert pressed[2]["button"] == "left"


@pytest.mark.unit
def test_cdp_click_is_silent_when_the_protocol_fails(caplog):
    def _cdp(command, params):
        raise RuntimeError("no input domain")

    with caplog.at_level("DEBUG"):
        cf._cdp_click(Driver(cdp=_cdp), 1.0, 2.0)
    assert "CDP click failed" in caplog.text


# ── Playwright Turnstile ──────────────────────────────────────────────────


@pytest.mark.unit
def test_playwright_turnstile_retries_until_the_iframe_appears():
    page = Page(frames=[])
    clock = cf.time

    assert cf._solve_playwright_turnstile(page, max_attempts=3, attempt_delay=4) is False
    assert clock.sleeps == [4, 4, 4]


@pytest.mark.unit
def test_playwright_turnstile_clicks_the_checkbox_and_confirms(capsys):
    frame = Frame("https://challenges.cloudflare.com/x")
    checkbox = Locator(count=1, checked=True)
    frame.locators['input[type="checkbox"]'] = checkbox
    page = Page(frames=[frame])

    assert cf._solve_playwright_turnstile(page, max_attempts=2, attempt_delay=1) is True
    assert checkbox.hovered == 1 and checkbox.clicked == 1
    assert "resolved successfully" in capsys.readouterr().out


@pytest.mark.unit
def test_playwright_turnstile_falls_back_to_a_js_click():
    frame = Frame("https://challenges.cloudflare.com/x")
    checkbox = Locator(count=1, checked=True, click_error=RuntimeError("intercepted"))
    frame.locators['input[type="checkbox"]'] = checkbox
    page = Page(frames=[frame])

    assert cf._solve_playwright_turnstile(page, max_attempts=1, attempt_delay=1) is True
    assert checkbox.evaluated == ["el => el.click()"]


@pytest.mark.unit
def test_playwright_turnstile_uses_the_iframe_coordinates_when_no_selector_matches(capsys):
    frame = Frame("https://challenges.cloudflare.com/x")
    # Present but unclickable and unchecked: the selector pass finds nothing to
    # click, so the coordinate fallback has to take the shot.
    frame.locators['input[type="checkbox"]'] = Locator(count=0, checked=False)
    page = Page(frames=[frame], iframe_box={"x": 100, "y": 200, "height": 60})

    assert cf._solve_playwright_turnstile(page, max_attempts=1, attempt_delay=1) is False
    assert page.mouse.clicks == [(135, 230)]
    assert "Fallback: Clicking coordinates" in capsys.readouterr().out


@pytest.mark.unit
def test_playwright_turnstile_keeps_trying_when_the_checkbox_is_unchecked():
    frame = Frame("https://challenges.cloudflare.com/x")
    frame.locators['input[type="checkbox"]'] = Locator(count=1, checked=False)
    page = Page(frames=[frame])

    assert cf._solve_playwright_turnstile(page, max_attempts=2, attempt_delay=1) is False


@pytest.mark.unit
def test_playwright_turnstile_treats_a_broken_check_probe_as_unsolved():
    frame = Frame("https://challenges.cloudflare.com/x")
    frame.locators['input[type="checkbox"]'] = Locator(count=1, checked=RuntimeError("detached"))
    page = Page(frames=[frame])

    assert cf._solve_playwright_turnstile(page, max_attempts=1, attempt_delay=1) is False


@pytest.mark.unit
def test_playwright_turnstile_survives_an_exploding_frame_list():
    class _Page:
        @property
        def frames(self):
            raise RuntimeError("target crashed")

    assert cf._solve_playwright_turnstile(_Page(), max_attempts=2, attempt_delay=1) is False


@pytest.mark.unit
def test_playwright_turnstile_reports_a_failed_selector_hit(capsys):
    frame = Frame("https://challenges.cloudflare.com/x")
    frame.locators['input[type="checkbox"]'] = Locator(count=0)
    frame.locators["span.mark"] = Locator(count=0)
    frame.locators[".mark"] = Locator(count=0)
    frame.locators[".cb-lb"] = Locator(count=0)
    frame.locators["#challenge-stage"] = Locator(count=1, checked=True)
    page = Page(frames=[frame], iframe_box=None)

    assert cf._solve_playwright_turnstile(page, max_attempts=1, attempt_delay=1) is True
    assert page.mouse.clicks == []


# ── Selenium Turnstile ────────────────────────────────────────────────────


def _iframe_lookup(source):
    return "challenges.cloudflare.com" in source and "var found = null" in source


@pytest.mark.unit
def test_selenium_turnstile_retries_without_an_iframe():
    driver = Driver(script=lambda source, args: None, finds=lambda by, selector: [])

    assert cf._solve_selenium_turnstile(driver, max_attempts=2, attempt_delay=3) is False
    assert cf.time.sleeps == [3, 3]


@pytest.mark.unit
def test_selenium_turnstile_succeeds_through_the_cdp_frame_click(capsys):
    iframe = object()
    state = {"cdp_frame": True}

    def _script(source, args):
        if _iframe_lookup(source):
            return iframe
        return None

    def _cdp(command, params):
        if command == "Runtime.evaluate" and "isTrusted" in str(params.get("expression", "")):
            return {"result": {"type": "boolean", "value": True}}
        if command == "Page.getFrameTree":
            return _frame_tree("https://challenges.cloudflare.com/x")
        if command == "Page.createIsolatedWorld":
            return {"executionContextId": 1}
        if command == "Runtime.evaluate":
            return {"result": {"value": "clicked:INPUT"}}
        raise AssertionError(command)

    driver = Driver(
        script=_script,
        cdp=_cdp,
        finds=lambda by, selector: (
            [] if state["cdp_frame"] and selector.endswith("cloudflare.com')]") and False else []
        ),
    )

    assert cf._solve_selenium_turnstile(driver, max_attempts=1, attempt_delay=1) is True
    assert "CDP frame click succeeded!" in capsys.readouterr().out
    assert ("switch_to.default", None) not in driver.events


@pytest.mark.unit
def test_selenium_turnstile_clicks_inside_the_switched_frame():
    iframe = Box("IFRAME")
    checkbox = Box("INPUT")

    def _script(source, args):
        if _iframe_lookup(source):
            return iframe
        if "arguments[0]" in source and "matches(selector)" in source:
            return [checkbox]
        return None

    driver = Driver(
        script=_script,
        cdp=lambda command, params: {"frameTree": {"frame": {"id": "main"}}},
        finds=lambda by, selector: [],
    )

    assert cf._solve_selenium_turnstile(driver, max_attempts=1, attempt_delay=1) is True
    assert ("switch_to.frame", iframe) in driver.events
    assert ("switch_to.default", None) in driver.events


@pytest.mark.unit
def test_selenium_turnstile_falls_back_to_a_javascript_click():
    iframe = Box("IFRAME")

    class _Unclickable(Box):
        def click(self):
            raise RuntimeError("element intercepted")

    checkbox = _Unclickable()

    def _script(source, args):
        if _iframe_lookup(source):
            return iframe
        if "matches(selector)" in source:
            return [checkbox]
        return None

    js_clicks = []

    def _script_with_js(source, args):
        if source.startswith("arguments[0].click();"):
            js_clicks.append(args[0])
            return None
        return _script(source, args)

    driver = Driver(
        script=_script_with_js,
        cdp=lambda command, params: {"frameTree": {"frame": {"id": "main"}}},
        finds=lambda by, selector: [],
    )

    assert cf._solve_selenium_turnstile(driver, max_attempts=1, attempt_delay=1) is True
    assert js_clicks == [checkbox]


@pytest.mark.unit
def test_selenium_turnstile_uses_coordinates_when_no_element_is_clickable():
    iframe = Box("IFRAME")
    rect = {"x": 300, "y": 400, "width": 300, "height": 65}

    def _script(source, args):
        if _iframe_lookup(source):
            return iframe
        if "matches(selector)" in source:
            return []
        if "getBoundingClientRect" in source:
            return rect
        return None

    checked_input = Checkbox(selected=True)

    def _script_checked(source, args):
        if "node.tagName === 'INPUT'" in source:
            return [checked_input]
        return _script(source, args)

    driver = Driver(
        script=_script_checked,
        cdp=lambda command, params: {"frameTree": {"frame": {"id": "main"}}},
        finds=lambda by, selector: [iframe],
    )

    assert cf._solve_selenium_turnstile(driver, max_attempts=1, attempt_delay=1) is True
    pressed = driver.commands("Input.dispatchMouseEvent")
    assert pressed and pressed[0]["x"] == 335.0


@pytest.mark.unit
def test_selenium_turnstile_reports_an_unchecked_checkbox():
    iframe = Box("IFRAME")

    def _script(source, args):
        if _iframe_lookup(source):
            return iframe
        if "matches(selector)" in source:
            return []
        if "getBoundingClientRect" in source:
            return {"x": 10, "y": 20, "width": 30, "height": 60}
        if "node.tagName === 'INPUT'" in source:
            return [Checkbox(selected=False)]
        return None

    driver = Driver(
        script=_script,
        cdp=lambda command, params: {"frameTree": {"frame": {"id": "main"}}},
        finds=lambda by, selector: [iframe],
    )

    assert cf._solve_selenium_turnstile(driver, max_attempts=1, attempt_delay=1) is False


@pytest.mark.unit
def test_selenium_turnstile_reaches_the_action_chains_fallback():
    iframe = Box("IFRAME")

    def _script(source, args):
        if _iframe_lookup(source):
            return iframe
        if "matches(selector)" in source:
            raise RuntimeError("frame detached")
        if "getBoundingClientRect" in source:
            raise RuntimeError("no layout")
        return None

    driver = Driver(
        script=_script,
        cdp=lambda command, params: {"frameTree": {"frame": {"id": "main"}}},
        finds=lambda by, selector: [iframe],
    )
    driver.frame_switch_error = RuntimeError("cannot switch")

    # ActionChains needs a real WebDriver; against a double it raises and the
    # solver records the failure instead of propagating it.
    assert cf._solve_selenium_turnstile(driver, max_attempts=1, attempt_delay=1) is False


@pytest.mark.unit
def test_selenium_turnstile_restores_the_default_context_after_a_switch_failure():
    iframe = Box("IFRAME")

    def _script(source, args):
        if _iframe_lookup(source):
            return iframe
        return None

    driver = Driver(
        script=_script,
        cdp=lambda command, params: {"frameTree": {"frame": {"id": "main"}}},
        finds=lambda by, selector: [iframe],
    )
    driver.frame_switch_error = RuntimeError("frame is gone")

    # The stale frame cannot be entered, so the solve attempt ends without a
    # resolution and the loop gives up after its single attempt.
    assert cf._solve_selenium_turnstile(driver, max_attempts=1, attempt_delay=1) is False
    assert ("switch_to.frame", iframe) in driver.events


@pytest.mark.unit
def test_selenium_turnstile_still_resolves_after_a_frame_that_will_not_release():
    iframe = Box("IFRAME")

    def _script(source, args):
        if _iframe_lookup(source):
            return iframe
        if "matches(selector)" in source:
            return []
        return None

    driver = Driver(
        script=_script,
        cdp=lambda command, params: {"frameTree": {"frame": {"id": "main"}}},
        finds=lambda by, selector: [],
    )
    driver.default_switch_error = RuntimeError("session is gone")

    # The frame is entered, cannot be left cleanly, and the follow-up probe finds
    # no challenge frame left, so the attempt still counts as resolved.
    assert cf._solve_selenium_turnstile(driver, max_attempts=1, attempt_delay=1) is True
    assert [event[0] for event in driver.events].count("switch_to.default") >= 2


@pytest.mark.unit
def test_selenium_turnstile_survives_a_broken_top_level_probe():
    def _script(source, args):
        raise RuntimeError("page is unresponsive")

    driver = Driver(script=_script, finds=lambda by, selector: [])

    assert cf._solve_selenium_turnstile(driver, max_attempts=1, attempt_delay=1) is False


# ── Interstitial ──────────────────────────────────────────────────────────


@pytest.mark.unit
def test_playwright_interstitial_solves_the_nested_turnstile_first(capsys):
    frame = Frame("https://challenges.cloudflare.com/x")
    frame.locators['input[type="checkbox"]'] = Locator(count=1, checked=True)
    page = Page(frames=[frame], title="Example Domain", content="<html>ok</html>")

    assert cf._solve_playwright_interstitial(page, max_attempts=1, attempt_delay=1) is True
    out = capsys.readouterr().out
    assert "Turnstile iframe found inside Interstitial" in out
    assert "Interstitial challenge resolved successfully!" in out


@pytest.mark.unit
def test_playwright_interstitial_keeps_retrying_while_the_challenge_holds():
    page = Page(frames=[], title="Just a moment...", content="cf-challenge-running")

    assert cf._solve_playwright_interstitial(page, max_attempts=2, attempt_delay=2) is False
    assert cf.time.sleeps == [2, 2]


@pytest.mark.unit
def test_playwright_interstitial_survives_a_broken_page():
    class _Page:
        frames = []

        def title(self):
            raise RuntimeError("page closed")

    assert cf._solve_playwright_interstitial(_Page(), max_attempts=1, attempt_delay=1) is False


@pytest.mark.unit
def test_playwright_interstitial_reports_a_content_hit():
    page = Page(frames=[], title="Example", content="challenges.cloudflare.com/widget")

    assert cf._solve_playwright_interstitial(page, max_attempts=1, attempt_delay=1) is False


@pytest.mark.unit
def test_selenium_interstitial_solves_the_nested_turnstile_first(capsys):
    iframe = Box("IFRAME")
    checkbox = Box("INPUT")

    def _script(source, args):
        if _iframe_lookup(source):
            return iframe
        if "matches(selector)" in source:
            return [checkbox]
        return None

    driver = Driver(
        title="Example",
        page_source="<html>ok</html>",
        script=_script,
        cdp=lambda command, params: {"frameTree": {"frame": {"id": "main"}}},
        finds=lambda by, selector: [],
    )

    assert cf._solve_selenium_interstitial(driver, max_attempts=1, attempt_delay=1) is True
    out = capsys.readouterr().out
    assert "Turnstile iframe found inside Interstitial" in out
    assert "Interstitial challenge resolved successfully!" in out


@pytest.mark.unit
def test_selenium_interstitial_treats_a_raising_lookup_as_no_iframe():
    def _script(source, args):
        raise RuntimeError("iframe probe failed")

    driver = Driver(
        title="Example",
        page_source="<html>ok</html>",
        script=_script,
        finds=lambda by, selector: [],
    )

    assert cf._solve_selenium_interstitial(driver, max_attempts=1, attempt_delay=1) is True


@pytest.mark.unit
def test_selenium_interstitial_retries_while_the_title_holds():
    driver = Driver(title="Just a moment...", page_source="")

    assert cf._solve_selenium_interstitial(driver, max_attempts=3, attempt_delay=1) is False
    assert cf.time.sleeps == [1, 1, 1]


@pytest.mark.unit
def test_selenium_interstitial_survives_a_broken_title():
    class _Driver:
        page_source = ""

        @property
        def title(self):
            raise RuntimeError("session deleted")

        @staticmethod
        def execute_script(source, *args):
            return None

        @staticmethod
        def find_elements(by, selector):
            return []

    assert cf._solve_selenium_interstitial(_Driver(), max_attempts=1, attempt_delay=1) is False


# ── solve_cloudflare_challenge ────────────────────────────────────────────


@pytest.mark.unit
def test_solve_returns_true_when_no_challenge_is_present():
    driver = Driver(title="Example Domain", page_source="<html>ok</html>")

    assert cf.solve_cloudflare_challenge(driver, "undetected") is True


@pytest.mark.unit
def test_solve_dispatches_turnstile_to_the_selenium_path(monkeypatch, capsys):
    driver = Driver(title="Example", page_source="cf-turnstile")
    seen = {}

    def _fake(driver_arg, max_attempts, attempt_delay):
        seen["driver"] = driver_arg
        seen["max_attempts"] = max_attempts
        return True

    monkeypatch.setattr(cf, "_solve_selenium_turnstile", _fake)

    assert cf.solve_cloudflare_challenge(driver, "undetected", max_attempts=2, attempt_delay=9) is True
    assert seen == {"driver": driver, "max_attempts": 2}
    assert "Detected active Cloudflare turnstile challenge" in capsys.readouterr().out


@pytest.mark.unit
def test_solve_dispatches_turnstile_to_the_playwright_path(monkeypatch):
    frame = Frame("https://challenges.cloudflare.com/x")
    frame.locators['input[type="checkbox"]'] = Locator(count=1, checked=True)
    page = Page(frames=[frame], title="Example")
    browser = type("Browser", (), {"_page": page, "title": "Example"})()
    seen = {}

    def _fake(page_arg, max_attempts, attempt_delay):
        seen["page"] = page_arg
        return True

    monkeypatch.setattr(cf, "_solve_playwright_turnstile", _fake)

    assert cf.solve_cloudflare_challenge(browser, "camoufox", max_attempts=3, attempt_delay=1) is True
    assert seen["page"] is page


@pytest.mark.unit
def test_solve_dispatches_interstitial_to_the_selenium_path(monkeypatch):
    driver = Driver(title="Just a moment...")
    monkeypatch.setattr(cf, "_solve_selenium_interstitial", lambda *a, **k: True)

    assert cf.solve_cloudflare_challenge(driver, "driverless") is True


@pytest.mark.unit
def test_solve_dispatches_interstitial_to_the_playwright_path(monkeypatch):
    browser = type(
        "Browser",
        (),
        {"_page": Page(frames=[], title="Just a moment...", content=""), "title": "Just a moment..."},
    )()
    monkeypatch.setattr(cf, "_solve_playwright_interstitial", lambda *a, **k: True)

    assert cf.solve_cloudflare_challenge(browser, "patchright") is True


@pytest.mark.unit
def test_solve_injects_the_is_trusted_patch_for_selenium(monkeypatch):
    driver = Driver(title="Just a moment...")
    injected = []
    monkeypatch.setattr(
        "engine.kernel.hid_spoof.isTrustedPatcher.inject", staticmethod(lambda target: injected.append(target))
    )
    monkeypatch.setattr(cf, "_solve_selenium_interstitial", lambda *a, **k: True)

    cf.solve_cloudflare_challenge(driver, "undetected")

    assert injected == [driver]


@pytest.mark.unit
def test_solve_tolerates_an_unavailable_is_trusted_patcher(monkeypatch):
    import sys

    driver = Driver(title="Just a moment...")
    monkeypatch.setitem(sys.modules, "engine.kernel.hid_spoof", None)
    monkeypatch.setattr(cf, "_solve_selenium_interstitial", lambda *a, **k: True)

    assert cf.solve_cloudflare_challenge(driver, "undetected") is True
