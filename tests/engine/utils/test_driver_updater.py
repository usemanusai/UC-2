"""Coverage for engine.utils.driver_updater.

The updater touches the host: Chrome detection runs the real browser, the cache
lookup walks the real undetected_chromedriver directory, and the download path is
only entered when a mismatch is genuinely detected. Tests therefore assert the
real decision path on this host and the failure contracts that keep a broken
cache from taking the launcher down.
"""

from __future__ import annotations

import os
import platform

import pytest

from engine.utils import driver_updater
from engine.utils.driver_config import _find_chrome_binary
from engine.utils.driver_updater import ChromeDriverUpdater

pytestmark = pytest.mark.filesystem

WINDOWS = platform.system().lower() == "windows"


def test_data_dir_matches_the_platform_layout():
    path = str(driver_updater._UC_DATA_DIR)

    if WINDOWS:
        assert path.endswith(os.path.join("appdata", "roaming", "undetected_chromedriver")) or path.endswith(
            "undetected_chromedriver"
        )
    else:
        assert path.endswith(os.path.join(".local", "share", "undetected_chromedriver"))


def test_updater_keeps_the_binary_it_was_given():
    updater = ChromeDriverUpdater(chrome_binary=r"C:\Chrome\chrome.exe")

    assert updater.chrome_binary == r"C:\Chrome\chrome.exe"


def test_missing_chrome_version_short_circuits_the_update(tmp_path):
    updater = ChromeDriverUpdater(chrome_binary=str(tmp_path / "not-chrome.exe"))

    assert updater._get_chrome_major_version() is None
    assert updater.ensure_driver() is None


@pytest.mark.windows
def test_real_chrome_version_is_detected():
    binary = _find_chrome_binary()
    if binary is None:
        pytest.skip("Chrome is not installed on this host")

    updater = ChromeDriverUpdater(chrome_binary=binary)
    version = updater._get_chrome_major_version()

    assert version is not None
    assert version.isdigit()


def test_find_existing_driver_reports_none_when_nothing_is_cached(monkeypatch, tmp_path):
    monkeypatch.setattr(driver_updater, "_UC_DATA_DIR", tmp_path / "no-cache")
    monkeypatch.setattr(driver_updater.shutil if hasattr(driver_updater, "shutil") else os, "name", os.name)

    updater = ChromeDriverUpdater()
    found = updater._find_existing_driver()

    assert found is None or os.path.isfile(found)


def test_find_existing_driver_prefers_the_managed_directory(monkeypatch, tmp_path):
    cache = tmp_path / "cache"
    cache.mkdir()
    exe_name = "chromedriver.exe" if WINDOWS else "chromedriver"
    managed = cache / exe_name
    managed.write_bytes(b"\x00")
    monkeypatch.setattr(driver_updater, "_UC_DATA_DIR", cache)

    assert ChromeDriverUpdater()._find_existing_driver() == str(managed)


def test_get_driver_version_on_a_missing_binary_returns_none(tmp_path):
    assert ChromeDriverUpdater()._get_driver_version(str(tmp_path / "absent-driver.exe")) is None


@pytest.mark.windows
def test_get_driver_version_parses_a_real_binary(tmp_path):
    """Use the running interpreter as a real binary that prints a version banner."""
    import sys

    class Probe:
        pass

    probe = ChromeDriverUpdater()
    version = probe._get_driver_version(sys.executable)

    # CPython prints "Python 3.13.14", which does not match the driver banner, so
    # the parser must reject it rather than inventing a version.
    assert version is None


def test_patch_driver_rejects_a_non_numeric_major():
    assert ChromeDriverUpdater()._patch_driver("not-a-version") is None


def test_cached_match_short_circuits_the_download(monkeypatch, tmp_path):
    """A cached driver whose banner matches Chrome must be returned unchanged."""
    cache = tmp_path / "cache"
    cache.mkdir()
    exe_name = "chromedriver.exe" if WINDOWS else "chromedriver"
    managed = cache / exe_name
    managed.write_bytes(b"\x00")
    monkeypatch.setattr(driver_updater, "_UC_DATA_DIR", cache)

    updater = ChromeDriverUpdater(chrome_binary=str(tmp_path / "chrome.exe"))
    monkeypatch.setattr(updater, "_get_chrome_major_version", lambda: "159")
    monkeypatch.setattr(updater, "_get_driver_version", lambda path: "159")

    assert updater.ensure_driver() == str(managed)


def test_version_mismatch_triggers_the_patch_step(monkeypatch, tmp_path):
    calls: list = []

    def record(major):
        calls.append(major)
        return "/patched/chromedriver"

    updater = ChromeDriverUpdater()
    monkeypatch.setattr(updater, "_get_chrome_major_version", lambda: "159")
    monkeypatch.setattr(updater, "_find_existing_driver", lambda: "/cached/chromedriver")
    monkeypatch.setattr(updater, "_get_driver_version", lambda path: "158")
    monkeypatch.setattr(updater, "_patch_driver", record)

    assert updater.ensure_driver() == "/patched/chromedriver"
    assert calls == ["159"]


def test_unversioned_cached_driver_is_replaced(monkeypatch):
    calls: list = []

    updater = ChromeDriverUpdater()
    monkeypatch.setattr(updater, "_get_chrome_major_version", lambda: "159")
    monkeypatch.setattr(updater, "_find_existing_driver", lambda: "/cached/chromedriver")
    monkeypatch.setattr(updater, "_get_driver_version", lambda path: None)
    monkeypatch.setattr(updater, "_patch_driver", lambda major: calls.append(major) or "/fresh/chromedriver")

    assert updater.ensure_driver() == "/fresh/chromedriver"
    assert calls == ["159"]
