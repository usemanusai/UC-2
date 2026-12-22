"""Coverage for engine.utils.web_updater.

The updater speaks to GitHub over plain HTTPS, so the release check and the
download/apply path are driven against a local server that serves a real release
document and a real zip archive. Nothing about the production code is stubbed.
"""

from __future__ import annotations

import io
import json
import threading
import zipfile
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

import pytest

from engine.utils import web_updater
from engine.utils.web_updater import ApplicationUpdater, _pick_asset_url, _version_tuple

pytestmark = pytest.mark.network


def build_zip(files: dict) -> bytes:
    buffer = io.BytesIO()
    with zipfile.ZipFile(buffer, "w") as archive:
        for name, content in files.items():
            archive.writestr(name, content)
    return buffer.getvalue()


class _GithubServer:
    """Serves a release document and its assets over real HTTP."""

    def __init__(self, release: dict, downloads: dict | None = None, release_status: int = 200):
        self.release = release
        self.downloads = downloads or {}
        self.release_status = release_status
        self.paths: list = []
        server = self

        class Handler(BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"

            def do_GET(self):  # noqa: N802 - http.server API
                server.paths.append(self.path)
                if self.path == "/release":
                    body = json.dumps(server.release).encode()
                    status = server.release_status
                elif self.path in server.downloads:
                    body = server.downloads[self.path]
                    status = 200
                else:
                    body = b"not found"
                    status = 404
                self.send_response(status)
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

    def url(self, path: str) -> str:
        host, port = self.httpd.server_address[:2]
        return f"http://{host}:{port}{path}"


@pytest.fixture()
def pointing_at(monkeypatch):
    def apply(api_url: str):
        monkeypatch.setattr(web_updater, "_GITHUB_API_URL", api_url)

    return apply


# ── Version helpers ────────────────────────────────────────────────────────


@pytest.mark.parametrize(
    "value, expected",
    [
        ("1.2.3", (1, 2, 3)),
        ("2.0.0", (2, 0, 0)),
        ("10.20.30", (10, 20, 30)),
        ("1", (1,)),
        ("1.2.3.4", (1, 2, 3, 4)),
    ],
)
def test_version_tuple_parses_semver(value, expected):
    assert _version_tuple(value) == expected


@pytest.mark.parametrize("value", ["v1.2.3", "1.x.3", "", "abc"])
def test_version_tuple_degrades_to_zero_for_unparsable_input(value):
    assert _version_tuple(value) == (0,)


def test_version_tuple_orders_numerically():
    # Lexicographic comparison of the strings would put "10" before "2"; the
    # parsed tuple must not.
    assert _version_tuple("10.0.0") > _version_tuple("2.0.0")
    assert _version_tuple("2.0.1") > _version_tuple("2.0.0")


# ── Asset selection ────────────────────────────────────────────────────────


def test_windows_zip_is_preferred_on_windows(monkeypatch):
    monkeypatch.setattr(web_updater.platform, "system", lambda: "Windows")
    assets = [
        {"name": "uc-linux.zip", "browser_download_url": "https://example.com/linux.zip"},
        {"name": "uc-windows.zip", "browser_download_url": "https://example.com/windows.zip"},
    ]

    assert _pick_asset_url(assets) == "https://example.com/windows.zip"


def test_linux_zip_is_preferred_on_linux(monkeypatch):
    monkeypatch.setattr(web_updater.platform, "system", lambda: "Linux")
    assets = [
        {"name": "uc-windows.zip", "browser_download_url": "https://example.com/windows.zip"},
        {"name": "uc-linux.zip", "browser_download_url": "https://example.com/linux.zip"},
    ]

    assert _pick_asset_url(assets) == "https://example.com/linux.zip"


def test_macos_zip_is_preferred_on_darwin(monkeypatch):
    monkeypatch.setattr(web_updater.platform, "system", lambda: "Darwin")
    assets = [
        {"name": "uc-windows.zip", "browser_download_url": "https://example.com/windows.zip"},
        {"name": "uc-mac.zip", "browser_download_url": "https://example.com/mac.zip"},
    ]

    assert _pick_asset_url(assets) == "https://example.com/mac.zip"


def test_generic_zip_is_the_fallback(monkeypatch):
    monkeypatch.setattr(web_updater.platform, "system", lambda: "FreeBSD")
    assets = [
        {"name": "notes.txt", "browser_download_url": "https://example.com/notes.txt"},
        {"name": "release.zip", "browser_download_url": "https://example.com/release.zip"},
    ]

    assert _pick_asset_url(assets) == "https://example.com/release.zip"


def test_assets_without_urls_are_skipped():
    assets = [
        {"name": "uc-windows.zip"},
        {"name": "uc-windows.zip", "browser_download_url": "https://example.com/real.zip"},
    ]

    assert _pick_asset_url(assets) == "https://example.com/real.zip"


def test_no_usable_asset_returns_empty():
    assert _pick_asset_url([]) == ""
    assert _pick_asset_url([{"name": "release.tar.gz", "browser_download_url": "https://x/y"}]) == ""


# ── Update checks ──────────────────────────────────────────────────────────


def test_newer_release_is_reported(pointing_at):
    seen: list = []
    with _GithubServer({"tag_name": "v9.9.9", "assets": []}) as server:
        pointing_at(server.url("/release"))
        updater = ApplicationUpdater(
            current_version="1.0.0",
            on_update_available=lambda tag, url: seen.append((tag, url)),
        )
        updater._check_for_update()

    assert seen and seen[0][0] == "9.9.9"
    assert server.paths == ["/release"]


def test_same_version_is_not_reported(pointing_at):
    seen: list = []
    with _GithubServer({"tag_name": "v1.0.0", "assets": []}) as server:
        pointing_at(server.url("/release"))
        ApplicationUpdater(
            current_version="1.0.0", on_update_available=lambda tag, url: seen.append(tag)
        )._check_for_update()

    assert seen == []


def test_older_release_is_not_reported(pointing_at):
    seen: list = []
    with _GithubServer({"tag_name": "v0.9.0", "assets": []}) as server:
        pointing_at(server.url("/release"))
        ApplicationUpdater(
            current_version="1.0.0", on_update_available=lambda tag, url: seen.append(tag)
        )._check_for_update()

    assert seen == []


def test_missing_tag_is_ignored(pointing_at):
    seen: list = []
    with _GithubServer({"assets": []}) as server:
        pointing_at(server.url("/release"))
        ApplicationUpdater(
            current_version="1.0.0", on_update_available=lambda tag, url: seen.append(tag)
        )._check_for_update()

    assert seen == []


def test_platform_asset_url_is_selected(pointing_at, monkeypatch):
    monkeypatch.setattr(web_updater.platform, "system", lambda: "Windows")
    seen: list = []
    release = {
        "tag_name": "v2.0.0",
        "assets": [
            {"name": "uc-windows.zip", "browser_download_url": "https://example.com/uc-windows.zip"}
        ],
    }
    with _GithubServer(release) as server:
        pointing_at(server.url("/release"))
        ApplicationUpdater(
            current_version="1.0.0",
            on_update_available=lambda tag, url: seen.append((tag, url)),
        )._check_for_update()

    assert seen == [("2.0.0", "https://example.com/uc-windows.zip")]


def test_source_tarball_is_the_last_resort(pointing_at):
    seen: list = []
    release = {"tag_name": "v2.0.0", "assets": [], "zipball_url": "https://example.com/source.zip"}
    with _GithubServer(release) as server:
        pointing_at(server.url("/release"))
        ApplicationUpdater(
            current_version="1.0.0",
            on_update_available=lambda tag, url: seen.append((tag, url)),
        )._check_for_update()

    assert seen == [("2.0.0", "https://example.com/source.zip")]


def test_http_failure_propagates_to_the_caller(pointing_at):
    with _GithubServer({}, release_status=500) as server:
        pointing_at(server.url("/release"))
        with pytest.raises(Exception):
            ApplicationUpdater(current_version="1.0.0")._check_for_update()


# ── Download and apply ─────────────────────────────────────────────────────


def test_download_and_apply_replaces_the_install_tree(tmp_path, pointing_at):
    install_root = tmp_path / "install"
    install_root.mkdir()
    (install_root / "old.txt").write_text("old", encoding="utf-8")

    archive = build_zip(
        {
            "UC-2-main/NEW.txt": "new release",
            "UC-2-main/docs/readme.md": "docs",
        }
    )
    with _GithubServer({}, downloads={"/asset.zip": archive}) as server:
        updater = ApplicationUpdater(current_version="1.0.0", install_root=str(install_root))
        updater._download_and_apply("2.0.0", server.url("/asset.zip"))

    assert (install_root / "NEW.txt").read_text(encoding="utf-8") == "new release"
    assert (install_root / "docs" / "readme.md").is_file()
    # Files the release does not carry are left in place.
    assert (install_root / "old.txt").is_file()


def test_download_without_a_wrapper_directory_unpacks_at_the_root(tmp_path):
    install_root = tmp_path / "install"
    install_root.mkdir()
    archive = build_zip({"flat.txt": "flat"})

    with _GithubServer({}, downloads={"/asset.zip": archive}) as server:
        updater = ApplicationUpdater(current_version="1.0.0", install_root=str(install_root))
        updater._download_and_apply("2.0.0", server.url("/asset.zip"))

    assert (install_root / "flat.txt").is_file()


def test_a_broken_archive_leaves_the_install_tree_untouched(tmp_path):
    install_root = tmp_path / "install"
    install_root.mkdir()
    (install_root / "keep.txt").write_text("keep", encoding="utf-8")

    with _GithubServer({}, downloads={"/asset.zip": b"not a zip"}) as server:
        updater = ApplicationUpdater(current_version="1.0.0", install_root=str(install_root))
        with pytest.raises(zipfile.BadZipFile):
            updater._download_and_apply("2.0.0", server.url("/asset.zip"))

    assert (install_root / "keep.txt").read_text(encoding="utf-8") == "keep"


def test_auto_download_applies_the_release(tmp_path, pointing_at):
    install_root = tmp_path / "install"
    install_root.mkdir()
    archive = build_zip({"Wrapped/APPLIED.txt": "applied"})

    release = {
        "tag_name": "v9.0.0",
        "assets": [{"name": "uc-windows.zip", "browser_download_url": ""}],
    }
    with _GithubServer(release, downloads={"/asset.zip": archive}) as server:
        release_url = server.url("/asset.zip")
        release["assets"] = [{"name": "uc-windows.zip", "browser_download_url": release_url}]
        pointing_at(server.url("/release"))
        updater = ApplicationUpdater(
            current_version="1.0.0", install_root=str(install_root), auto_download=True
        )
        updater._check_for_update()

    assert (install_root / "APPLIED.txt").read_text(encoding="utf-8") == "applied"


# ── Thread lifecycle ───────────────────────────────────────────────────────


def test_single_shot_thread_exits_after_one_check(pointing_at):
    with _GithubServer({"tag_name": "v1.0.0", "assets": []}) as server:
        pointing_at(server.url("/release"))
        updater = ApplicationUpdater(current_version="1.0.0", check_interval=0)
        updater.start()
        updater.join(timeout=20)

        assert updater.is_alive() is False
        # Exactly one release check was performed.
        assert server.paths == ["/release"]


def test_stop_end_before_start_is_harmless(pointing_at):
    with _GithubServer({"tag_name": "v1.0.0", "assets": []}) as server:
        pointing_at(server.url("/release"))
        updater = ApplicationUpdater(current_version="1.0.0", check_interval=0)
        updater.stop()
        updater.start()
        updater.join(timeout=20)

        assert updater.is_alive() is False


def test_thread_reports_errors_through_the_callback(pointing_at):
    errors: list = []
    with _GithubServer({}, release_status=500) as server:
        pointing_at(server.url("/release"))
        updater = ApplicationUpdater(
            current_version="1.0.0",
            check_interval=0,
            on_error=errors.append,
        )
        updater.daemon = True
        updater.start()
        updater.join(timeout=20)

    assert errors
    assert "500" in errors[0] or "HTTP" in errors[0]
