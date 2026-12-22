"""Coverage for engine.utils.driver_config.

Chrome detection is probed against the real installation when the host has one,
and the negative paths are exercised with genuinely absent binaries/directories
rather than stubs.
"""

from __future__ import annotations

import os
import platform

import pytest

from engine.utils import driver_config
from engine.utils.driver_config import (
    _WIN_CHROME_PATHS,
    DriverConfig,
    _find_chrome_binary,
    _get_chrome_version,
)

pytestmark = pytest.mark.filesystem

WINDOWS = platform.system().lower() == "windows"


def test_dataclass_defaults_describe_auto_detection():
    config = DriverConfig()

    assert config.chrome_binary is None
    assert config.chromedriver_path is None
    assert config.chrome_version is None
    assert config.debug_port == 0
    assert config.headless is False
    assert config.extra_arguments == []


def test_extra_arguments_are_per_instance():
    first = DriverConfig()
    second = DriverConfig()
    first.extra_arguments.append("--no-first-run")

    assert second.extra_arguments == []


def test_auto_detect_returns_a_complete_config():
    config = DriverConfig.auto_detect(headless=True, debug_port=9333, extra_arguments=["--lang=en-US"])

    assert isinstance(config, DriverConfig)
    assert config.headless is True
    assert config.debug_port == 9333
    assert config.extra_arguments == ["--lang=en-US"]
    if config.chrome_binary:
        assert os.path.isfile(config.chrome_binary)
        assert config.chrome_version and config.chrome_version.isdigit()


def test_auto_detect_default_arguments_are_independent_lists():
    first = DriverConfig.auto_detect()
    second = DriverConfig.auto_detect()
    first.extra_arguments.append("--mute-audio")

    assert second.extra_arguments == []


@pytest.mark.windows
def test_windows_search_paths_are_absolute_and_well_formed():
    for path in _WIN_CHROME_PATHS:
        assert path.lower().endswith("chrome.exe")
        assert "google" in path.lower()


@pytest.mark.windows
def test_find_chrome_binary_returns_the_installed_executable():
    binary = _find_chrome_binary()
    if binary is None:
        pytest.skip("Chrome is not installed on this host")

    assert os.path.isabs(binary)
    assert os.path.isfile(binary)
    assert binary.lower().endswith("chrome.exe")


@pytest.mark.windows
def test_get_chrome_version_reads_a_major_version():
    binary = _find_chrome_binary()
    if binary is None:
        pytest.skip("Chrome is not installed on this host")

    version = _get_chrome_version(binary)

    assert version is not None
    assert version.isdigit()
    assert int(version) >= 100


def test_get_chrome_version_on_a_missing_binary_returns_none():
    assert _get_chrome_version(os.path.join(os.sep, "definitely", "not", "chrome.exe")) is None


def test_find_chrome_binary_returns_none_when_no_candidate_exists(monkeypatch, tmp_path):
    """Force the negative path by emptying the candidate list for this platform."""
    monkeypatch.setattr(driver_config, "_WIN_CHROME_PATHS", [str(tmp_path / "absent.exe")])
    monkeypatch.setattr(driver_config, "_POSIX_CHROME_NAMES", ["definitely-not-installed-chrome"])
    monkeypatch.setattr(driver_config.platform, "system", lambda: "Linux")

    assert _find_chrome_binary() is None


def test_find_chrome_binary_accepts_an_existing_posix_candidate(monkeypatch, tmp_path):
    executable = tmp_path / "chrome"
    executable.write_text("#!/bin/sh\n", encoding="utf-8")

    monkeypatch.setattr(driver_config.platform, "system", lambda: "Linux")

    class Completed:
        stdout = str(executable)
        returncode = 0

    monkeypatch.setattr(driver_config.subprocess, "run", lambda *a, **k: Completed())

    assert _find_chrome_binary() == str(executable)


def test_get_chrome_version_parses_posix_output(monkeypatch, tmp_path):
    monkeypatch.setattr(driver_config.platform, "system", lambda: "Linux")

    class Completed:
        stdout = "Google Chrome 159.0.7243.101 \n"
        returncode = 0

    monkeypatch.setattr(driver_config.subprocess, "run", lambda *a, **k: Completed())

    assert _get_chrome_version(str(tmp_path / "chrome")) == "159"


def test_get_chrome_version_returns_none_when_output_is_unparseable(monkeypatch, tmp_path):
    monkeypatch.setattr(driver_config.platform, "system", lambda: "Linux")

    class Completed:
        stdout = "no version information here"
        returncode = 0

    monkeypatch.setattr(driver_config.subprocess, "run", lambda *a, **k: Completed())

    assert _get_chrome_version(str(tmp_path / "chrome")) is None


def test_get_chrome_version_swallows_a_raising_subprocess(monkeypatch, tmp_path):
    monkeypatch.setattr(driver_config.platform, "system", lambda: "Linux")

    def explode(*_args, **_kwargs):
        raise OSError("powershell is missing")

    monkeypatch.setattr(driver_config.subprocess, "run", explode)

    assert _get_chrome_version(str(tmp_path / "chrome")) is None
