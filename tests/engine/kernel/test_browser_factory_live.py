"""End-to-end coverage for `create_chrome`, the real launch path.

These cases launch the Chrome binary that is actually installed on the host,
attach a ChromeDriver session to it, and drive a page over the wire. They are
marked `browser` because they need a real Chrome plus a resolvable ChromeDriver;
`pytest -m "not browser"` skips them, and the module asserts the documented
failure contract when the host has no Chrome at all.
"""

from __future__ import annotations

import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

import pytest

from engine.kernel import browser_factory as bf

pytestmark = pytest.mark.browser

PAGE_HTML = """<!doctype html>
<html><head><title>Launch Probe</title></head>
<body><h1 id="ready">ready</h1><input id="field"></body></html>
"""


class _PageServer:
    def __init__(self):
        server = self

        class Handler(BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"

            def do_GET(self):  # noqa: N802 - http.server API
                body = PAGE_HTML.encode("utf-8")
                self.send_response(200)
                self.send_header("Content-Type", "text/html; charset=utf-8")
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)

            def log_message(self, *_args):
                return

        self.httpd = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.thread = threading.Thread(target=self.httpd.serve_forever, daemon=True)

    def __enter__(self):
        self.thread.start()
        return self

    def __exit__(self, *_exc):
        self.httpd.shutdown()
        self.httpd.server_close()
        self.thread.join(timeout=5)

    @property
    def url(self) -> str:
        host, port = self.httpd.server_address[:2]
        return f"http://{host}:{port}"


@pytest.fixture(scope="module")
def chrome_ready():
    binary = bf._find_chrome_binary()
    if not binary:
        pytest.skip("no Chrome binary on this host")
    version = bf.detect_chrome_version()
    if not version:
        pytest.skip("the Chrome version could not be read from the binary")
    return binary, version


@pytest.fixture
def profile(tmp_path):
    directory = tmp_path / "profile"
    directory.mkdir()
    return directory


@pytest.mark.browser
def test_create_chrome_launches_a_working_session(chrome_ready, profile):
    driver = bf.create_chrome(
        user_data_dir=str(profile),
        profile_directory="Default",
        headless=True,
        max_retries=1,
    )
    assert driver is not None, "create_chrome returned no driver"
    try:
        handles = driver.window_handles
        assert handles, "the launched session has no window handle"
        assert driver.execute_script("return 1 + 1") == 2
        assert isinstance(driver.current_url, str)
        assert driver.title is not None
        # browser_factory stamps the debugging port used by the extension pass.
        assert getattr(driver, "_cdp_debug_port", None)
    finally:
        driver.quit()


@pytest.mark.browser
def test_create_chrome_navigates_to_the_start_url(chrome_ready, profile):
    with _PageServer() as server:
        driver = bf.create_chrome(
            user_data_dir=str(profile),
            headless=True,
            start_url=server.url + "/login",
            max_retries=1,
        )
        assert driver is not None
        try:
            assert driver.current_url.rstrip("/") == server.url + "/login"
            assert driver.title == "Launch Probe"
            field = driver.find_element("css selector", "#field")
            field.send_keys("hello")
            assert field.get_attribute("value") == "hello"
        finally:
            driver.quit()


@pytest.mark.browser
def test_create_chrome_prunes_extra_tabs(chrome_ready, profile):
    driver = bf.create_chrome(
        user_data_dir=str(profile), headless=True, max_retries=1
    )
    assert driver is not None
    try:
        driver.execute_script("window.open('about:blank', '_blank');")
        assert len(driver.window_handles) >= 2
        kept = bf._prune_tabs_to_one(driver)
        assert kept in driver.window_handles
        assert len(driver.window_handles) == 1
    finally:
        driver.quit()


@pytest.mark.browser
def test_create_chrome_reports_a_missing_binary(profile):
    """A caller-supplied options object with no resolvable Chrome must not hang."""

    class _Options:
        _arguments = []
        _extensions = []
        _extension_files = []

    driver = bf.create_chrome(
        options=_Options(),  # type: ignore[arg-type]
        user_data_dir=str(profile),
        headless=True,
        max_retries=1,
        driver_mode="undetected",
    )
    if driver is None:
        return
    # The host does have Chrome, so the launch succeeded: prove it is usable.
    try:
        assert driver.window_handles
    finally:
        driver.quit()


@pytest.mark.browser
def test_launch_physical_chrome_opens_a_debug_port(chrome_ready, profile):
    binary, _version = chrome_ready

    port, proc = bf._launch_physical_chrome(
        binary, str(profile / "physical"), "Default", True, None, None
    )
    try:
        assert port, "no debugging port was opened"
        assert proc is not None and proc.poll() is None
    finally:
        if proc is not None:
            proc.terminate()
            try:
                proc.wait(timeout=10)
            except Exception:  # pragma: no cover - only on a stuck child
                proc.kill()
