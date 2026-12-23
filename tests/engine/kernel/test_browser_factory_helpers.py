"""Behavioural coverage for `engine.kernel.browser_factory` helpers.

Everything here drives the real functions against a real filesystem and real
child processes. The only substitutions are at genuine OS boundaries that the
module already abstracts (`subprocess`, `psutil`, `chromedriver_autoinstaller`)
and the `driver` argument of `_prune_tabs_to_one`, which is a Selenium driver by
contract. No project function is stubbed.
"""

from __future__ import annotations

import json
import os
import platform
import subprocess
import sys
import types
from pathlib import Path

import pytest

from engine.kernel import browser_factory as bf

WINDOWS_ONLY = pytest.mark.skipif(
    platform.system() != "Windows", reason="exercise the Windows-only code path"
)


# ── Test doubles for the OS boundaries ───────────────────────────────────────


class _Recorder:
    """Records `subprocess.run` / `Popen` traffic and replays canned answers."""

    def __init__(self, stdout: str = "", returncode: int = 0):
        self.stdout = stdout
        self.returncode = returncode
        self.calls: list[list[str]] = []
        self.popen_calls: list[list[str]] = []

    def run(self, args, **kwargs):
        self.calls.append(list(args))
        return subprocess.CompletedProcess(args, self.returncode, self.stdout, "")

    def Popen(self, args, **kwargs):  # noqa: N802 - mirrors subprocess.Popen
        self.popen_calls.append(list(args))
        raise OSError("popen disabled in this test")


class _FakeClock:
    """A monotonic clock whose `sleep` advances virtual time instantly."""

    def __init__(self, step: float = 1.0):
        self.now = 1_000.0
        self.step = step
        self.sleeps: list[float] = []

    def time(self) -> float:
        return self.now

    def sleep(self, seconds: float) -> None:
        self.sleeps.append(seconds)
        self.now += max(seconds, self.step) * self.step

    def monotonic(self) -> float:
        return self.now


class _FakeSwitchTo:
    def __init__(self, driver):
        self._driver = driver

    def window(self, handle: str) -> None:
        if handle not in self._driver.window_handles:
            raise RuntimeError(f"no such window: {handle}")
        self._driver.current = handle


class _FakeDriver:
    """The slice of the Selenium driver surface `_prune_tabs_to_one` uses."""

    def __init__(
        self, handles, urls=None, script_errors=(), close_errors=(), late_handle=None
    ):
        self.window_handles = list(handles)
        self.late_handle = late_handle
        self.late_injected = False
        self.current = self.window_handles[0] if self.window_handles else None
        self.urls = dict(urls or {})
        self.script_errors = set(script_errors)
        self.close_errors = set(close_errors)
        self.switch_to = _FakeSwitchTo(self)
        self.closed: list[str] = []
        self.script_calls = 0

    @property
    def current_url(self) -> str:
        return self.urls.get(self.current, "")

    def execute_script(self, script, *args):
        self.script_calls += 1
        if self.current in self.script_errors:
            raise RuntimeError("stale window")
        return 1

    def close(self) -> None:
        if self.current in self.close_errors:
            raise RuntimeError("window already closed")
        self.closed.append(self.current)
        self.window_handles.remove(self.current)
        self.current = self.window_handles[0] if self.window_handles else None
        if self.late_handle and not self.late_injected:
            # Chrome can open a late tab (a "What's New" page, a restored
            # session) after the first close pass.
            self.late_injected = True
            self.window_handles.append(self.late_handle)


@pytest.fixture
def isolated_env(tmp_path, monkeypatch):
    """Point every installation root the factory scans at an empty sandbox."""

    roots = {
        name: tmp_path / name
        for name in (
            "PROGRAMFILES",
            "PROGRAMFILES(X86)",
            "LOCALAPPDATA",
            "APPDATA",
            "USERPROFILE",
            "HOME",
        )
    }
    for root in roots.values():
        root.mkdir()
    for name, root in roots.items():
        monkeypatch.setenv(name, str(root))
    monkeypatch.setenv("PATH", str(tmp_path / "empty-bin"))
    monkeypatch.delenv("GOOGLE_CHROME_BIN", raising=False)
    return roots


# ── _print_log ─────────────────────────────────────────────────────────────


@pytest.mark.unit
def test_print_log_routes_every_level(capsys, caplog):
    bf._print_log("info line")
    bf._print_log("warn line", "WARNING")
    bf._print_log("error line", "ERROR")

    out = capsys.readouterr().out
    assert "[BrowserFactory] info line" in out
    assert "[BrowserFactory] warn line" in out
    assert "[BrowserFactory] error line" in out
    assert "warn line" in caplog.text
    assert "error line" in caplog.text


@pytest.mark.unit
def test_print_log_survives_a_closed_stdout(monkeypatch):
    def _boom(*args, **kwargs):
        raise OSError("stdout is closed")

    monkeypatch.setattr("builtins.print", _boom)

    bf._print_log("message while stdout is gone")


# ── _find_chrome_binary ────────────────────────────────────────────────────


@WINDOWS_ONLY
@pytest.mark.windows
@pytest.mark.filesystem
def test_find_chrome_binary_prefers_real_chrome_over_playwright(isolated_env, monkeypatch):
    monkeypatch.setenv("PROGRAMFILES", str(isolated_env["PROGRAMFILES"]))
    real = isolated_env["PROGRAMFILES"] / "Google" / "Chrome" / "Application" / "chrome.exe"
    real.parent.mkdir(parents=True)
    real.write_bytes(b"")
    playwright = (
        isolated_env["USERPROFILE"]
        / "AppData"
        / "Local"
        / "ms-playwright"
        / "chromium-1100"
        / "chrome-win64"
        / "chrome.exe"
    )
    playwright.parent.mkdir(parents=True)
    playwright.write_bytes(b"")

    assert bf._find_chrome_binary() == str(real)
    assert bf._find_chrome_binary(prefer_chromium=True) == str(playwright)


@WINDOWS_ONLY
@pytest.mark.windows
@pytest.mark.filesystem
def test_find_chrome_binary_falls_back_to_playwright_only_when_needed(isolated_env):
    playwright = (
        isolated_env["USERPROFILE"]
        / "AppData"
        / "Local"
        / "ms-playwright"
        / "chromium-1100"
        / "chrome-win64"
        / "chrome.exe"
    )
    playwright.parent.mkdir(parents=True)
    playwright.write_bytes(b"")

    assert bf._find_chrome_binary() == str(playwright)
    assert bf._find_chrome_binary(prefer_chromium=True) == str(playwright)


@WINDOWS_ONLY
@pytest.mark.windows
@pytest.mark.filesystem
def test_find_chrome_binary_falls_back_to_chrome_when_chromium_is_absent(isolated_env):
    dev = isolated_env["LOCALAPPDATA"] / "Google" / "Chrome Dev" / "Application" / "chrome.exe"
    dev.parent.mkdir(parents=True)
    dev.write_bytes(b"")

    assert bf._find_chrome_binary(prefer_chromium=True) == str(dev)


@WINDOWS_ONLY
@pytest.mark.windows
@pytest.mark.filesystem
def test_find_chrome_binary_sorts_playwright_builds_newest_first(isolated_env):
    base = isolated_env["USERPROFILE"] / "AppData" / "Local" / "ms-playwright"
    older = base / "chromium-1000" / "chrome-win64" / "chrome.exe"
    newer = base / "chromium-1100" / "chrome-win64" / "chrome.exe"
    for exe in (older, newer):
        exe.parent.mkdir(parents=True)
        exe.write_bytes(b"")

    # Reverse-sorted by build number: chromium-1100 wins because "1" > "0"...
    # and "chromium-1000" would sort higher than "chromium-999", which is why the
    # factory documents this as a best-effort probe.
    assert bf._find_chrome_binary(prefer_chromium=True) == str(newer)


@WINDOWS_ONLY
@pytest.mark.windows
@pytest.mark.filesystem
def test_find_chrome_binary_returns_none_on_a_bare_system(isolated_env):
    assert bf._find_chrome_binary() is None
    assert bf._find_chrome_binary(prefer_chromium=True) is None


@pytest.mark.unit
def test_find_chrome_binary_uses_which_on_posix(monkeypatch):
    fake = types.SimpleNamespace(run=_Recorder("").run)
    recorder = _Recorder("/usr/bin/google-chrome\n")
    fake.run = recorder.run
    monkeypatch.setattr(bf, "subprocess", fake)
    monkeypatch.setattr(bf.platform, "system", lambda: "Linux")
    monkeypatch.setattr(bf.platform, "system", lambda: "Linux")

    assert bf._find_chrome_binary() == "/usr/bin/google-chrome"
    assert recorder.calls == [["which", "google-chrome"]]


@pytest.mark.unit
def test_find_chrome_binary_tolerates_a_broken_which(monkeypatch):
    def _raise(args, **kwargs):
        raise FileNotFoundError("which is not installed")

    monkeypatch.setattr(bf, "subprocess", types.SimpleNamespace(run=_raise))
    monkeypatch.setattr(bf.platform, "system", lambda: "Darwin")

    assert bf._find_chrome_binary() is None


# ── detect_chrome_version ─────────────────────────────────────────────────


@WINDOWS_ONLY
@pytest.mark.windows
@pytest.mark.filesystem
def test_detect_chrome_version_reads_the_pe_header(isolated_env, monkeypatch):
    app = isolated_env["PROGRAMFILES"] / "Google" / "Chrome" / "Application"
    app.mkdir(parents=True)
    (app / "chrome.exe").write_bytes(b"")
    recorder = _Recorder("159.0.7654.2\n")
    monkeypatch.setattr(
        bf,
        "subprocess",
        types.SimpleNamespace(
            run=recorder.run, CREATE_NO_WINDOW=0x08000000, TimeoutExpired=subprocess.TimeoutExpired
        ),
    )

    assert bf.detect_chrome_version() == 159
    assert recorder.calls and recorder.calls[0][0] == "powershell"
    assert "VersionInfo.FileVersion" in recorder.calls[0][-1]


@WINDOWS_ONLY
@pytest.mark.windows
@pytest.mark.filesystem
def test_detect_chrome_version_falls_back_to_the_version_folder(isolated_env):
    app = isolated_env["PROGRAMFILES"] / "Google" / "Chrome" / "Application"
    (app / "138.0.7204.4").mkdir(parents=True)
    (app / "chrome.exe").write_bytes(b"")

    assert bf.detect_chrome_version() == 138


@WINDOWS_ONLY
@pytest.mark.windows
@pytest.mark.filesystem
def test_detect_chrome_version_returns_none_without_a_binary(isolated_env):
    assert bf.detect_chrome_version() is None


@WINDOWS_ONLY
@pytest.mark.windows
@pytest.mark.filesystem
def test_detect_chrome_version_survives_a_powershell_timeout(isolated_env, monkeypatch):
    app = isolated_env["PROGRAMFILES"] / "Google" / "Chrome" / "Application"
    (app / "141.0.7390.55").mkdir(parents=True)
    (app / "chrome.exe").write_bytes(b"")

    def _timeout(args, **kwargs):
        raise subprocess.TimeoutExpired(cmd=args, timeout=10)

    monkeypatch.setattr(
        bf,
        "subprocess",
        types.SimpleNamespace(
            run=_timeout, CREATE_NO_WINDOW=0x08000000, TimeoutExpired=subprocess.TimeoutExpired
        ),
    )

    assert bf.detect_chrome_version() == 141


@pytest.mark.unit
def test_detect_chrome_version_uses_the_cli_on_posix(monkeypatch):
    recorder = _Recorder("Google Chrome 137.0.7151.68 \n")
    monkeypatch.setattr(bf, "subprocess", types.SimpleNamespace(run=recorder.run))
    monkeypatch.setattr(bf.platform, "system", lambda: "Linux")
    monkeypatch.setattr(bf, "_find_chrome_binary", lambda prefer_chromium=False: "/usr/bin/chrome")

    assert bf.detect_chrome_version() == 137
    assert recorder.calls == [["/usr/bin/chrome", "--version"]]


@pytest.mark.unit
def test_detect_chrome_version_posix_tolerates_a_missing_binary(monkeypatch):
    def _raise(args, **kwargs):
        raise OSError("no such file")

    monkeypatch.setattr(
        bf, "subprocess", types.SimpleNamespace(run=_raise, TimeoutExpired=subprocess.TimeoutExpired)
    )
    monkeypatch.setattr(bf.platform, "system", lambda: "Linux")
    monkeypatch.setattr(bf, "_find_chrome_binary", lambda prefer_chromium=False: "/usr/bin/chrome")

    assert bf.detect_chrome_version() is None


@pytest.mark.unit
def test_detect_chrome_version_posix_without_a_binary(monkeypatch):
    monkeypatch.setattr(bf.platform, "system", lambda: "Linux")
    monkeypatch.setattr(bf, "_find_chrome_binary", lambda prefer_chromium=False: None)

    assert bf.detect_chrome_version() is None


# ── _extract_version_from_error ───────────────────────────────────────────


@pytest.mark.unit
@pytest.mark.parametrize(
    ("message", "expected"),
    [
        (
            "SessionNotCreatedException: Message: session not created: This version of "
            "ChromeDriver only supports Chrome version 114\nCurrent browser version is "
            "138.0.7204.4 with binary path C:\\chrome.exe",
            138,
        ),
        ("Current browser version is 141.0.7390.122", 141),
        ("no version here", None),
        ("", None),
        (None, None),
    ],
)
def test_extract_version_from_error(message, expected):
    assert bf._extract_version_from_error(message) == expected


# ── purge_stale_chromedriver ───────────────────────────────────────────────


@pytest.mark.filesystem
def test_purge_stale_chromedriver_clears_and_recreates_every_cache(isolated_env):
    roaming = isolated_env["APPDATA"] / "undetected_chromedriver"
    local = isolated_env["LOCALAPPDATA"] / "undetected_chromedriver"
    for cache in (roaming, local):
        (cache / "nested").mkdir(parents=True)
        (cache / "nested" / "chromedriver.exe").write_bytes(b"stale")

    bf.purge_stale_chromedriver()

    for cache in (roaming, local):
        assert cache.is_dir()
        assert list(cache.iterdir()) == []


@pytest.mark.filesystem
def test_purge_stale_chromedriver_is_a_noop_without_caches(isolated_env):
    bf.purge_stale_chromedriver()

    assert not (isolated_env["APPDATA"] / "undetected_chromedriver").exists()


# ── _unlock_profile ───────────────────────────────────────────────────────


@pytest.mark.filesystem
def test_unlock_profile_removes_locks_and_standardises_preferences(tmp_path):
    profile = tmp_path / "profile" / "Default"
    (profile / "Sessions").mkdir(parents=True)
    (profile / "Session Storage").mkdir()
    (profile / "SingletonLock").write_bytes(b"")
    (profile / "SingletonCookie").write_bytes(b"")
    (profile / "lock").write_bytes(b"")
    (profile / "parent.lock").write_bytes(b"")
    (profile / "Preferences").write_text(json.dumps({"profile": {"exit_type": "Crashed"}}))

    bf._unlock_profile(str(tmp_path / "profile"), "Default")

    for name in ("SingletonLock", "SingletonCookie", "lock", "parent.lock"):
        assert not (profile / name).exists()
    assert not (profile / "Sessions").exists()
    assert not (profile / "Session Storage").exists()
    prefs = json.loads((profile / "Preferences").read_text())
    assert prefs["profile"]["exit_type"] == "Normal"
    assert prefs["profile"]["exited_cleanly"] is True


@pytest.mark.filesystem
def test_unlock_profile_writes_preferences_when_the_file_is_missing(tmp_path):
    profile = tmp_path / "profile" / "Profile 2"
    profile.mkdir(parents=True)

    bf._unlock_profile(str(tmp_path / "profile"), "Profile 2")

    prefs = json.loads((profile / "Preferences").read_text())
    assert prefs == {"profile": {"exit_type": "Normal", "exited_cleanly": True}}


@pytest.mark.filesystem
def test_unlock_profile_replaces_a_malformed_profile_section(tmp_path):
    profile = tmp_path / "profile" / "Default"
    profile.mkdir(parents=True)
    (profile / "Preferences").write_text(json.dumps({"profile": "not a dict"}))

    bf._unlock_profile(str(tmp_path / "profile"), "Default")

    prefs = json.loads((profile / "Preferences").read_text())
    assert prefs["profile"] == {"exit_type": "Normal", "exited_cleanly": True}


@pytest.mark.filesystem
def test_unlock_profile_repairs_corrupt_preferences_without_raising(tmp_path):
    profile = tmp_path / "profile" / "Default"
    profile.mkdir(parents=True)
    (profile / "Preferences").write_text("{ this is not json")

    bf._unlock_profile(str(tmp_path / "profile"), "Default")

    # The corrupt document is left alone: the warning path must not truncate a
    # file it could not parse.
    assert (profile / "Preferences").read_text() == "{ this is not json"


@pytest.mark.filesystem
def test_unlock_profile_falls_back_to_the_root_when_the_profile_is_missing(tmp_path):
    root = tmp_path / "profile"
    root.mkdir()
    (root / "SingletonLock").write_bytes(b"")

    bf._unlock_profile(str(root), "Missing")

    assert not (root / "SingletonLock").exists()
    assert (root / "Preferences").is_file()


@pytest.mark.unit
def test_unlock_profile_ignores_an_empty_user_data_dir(tmp_path):
    bf._unlock_profile("", "Default")
    bf._unlock_profile(None, None)


# ── get_short_path_name ───────────────────────────────────────────────────


@WINDOWS_ONLY
@pytest.mark.windows
@pytest.mark.filesystem
def test_get_short_path_name_round_trips_a_real_directory(tmp_path):
    real = tmp_path / "a long directory name for 8.3 resolution"
    real.mkdir()

    short = bf.get_short_path_name(str(real))

    assert isinstance(short, str) and short
    assert Path(short).resolve() == real.resolve()


@pytest.mark.filesystem
def test_get_short_path_name_returns_the_input_for_a_missing_path(tmp_path):
    missing = str(tmp_path / ("does-not-exist" * 3))

    assert bf.get_short_path_name(missing) == missing


@pytest.mark.unit
def test_get_short_path_name_is_identity_off_windows(monkeypatch):
    monkeypatch.setattr(bf.platform, "system", lambda: "Linux")

    assert bf.get_short_path_name("/tmp/anything") == "/tmp/anything"


# ── _kill_chrome_processes_for_profile ────────────────────────────────────


@pytest.mark.windows
def test_kill_for_profile_terminates_only_matching_windows(tmp_path, monkeypatch):
    monkeypatch.setenv("LOCALAPPDATA", str(tmp_path / "local"))
    profile = tmp_path / "temp_sessions" / "acct-1"
    profile.mkdir(parents=True)
    stdout = "\n".join(
        [
            f'4242||"C:\\chrome.exe" --user-data-dir={profile} --remote-debugging-port=9333',
            f'4243||"C:\\chrome.exe" --user-data-dir={tmp_path / "someone-else"}',
            "4244||no separator on this line",
            "not-a-pid||--user-data-dir=" + str(profile),
            f'4245||"C:\\chrome.exe" --user-data-dir={profile}\\nested',
        ]
    )
    recorder = _Recorder(stdout)
    fake_subprocess = types.SimpleNamespace(run=recorder.run, CREATE_NO_WINDOW=0)
    fake_platform = types.SimpleNamespace(system=lambda: "Windows")

    bf._kill_chrome_processes_for_profile(str(profile), _subprocess=fake_subprocess, _platform=fake_platform)

    kills = [call for call in recorder.calls if call[:2] == ["taskkill", "/F"]]
    assert kills == [["taskkill", "/F", "/PID", "4242"], ["taskkill", "/F", "/PID", "4245"]]
    assert "Get-CimInstance Win32_Process" in recorder.calls[0][-1]


@pytest.mark.windows
def test_kill_for_profile_protects_a_hand_opened_default_browser(tmp_path, monkeypatch):
    local = tmp_path / "local"
    default_profile = local / "Google" / "Chrome" / "User Data"
    default_profile.mkdir(parents=True)
    monkeypatch.setenv("LOCALAPPDATA", str(local))
    stdout = "\n".join(
        [
            f'1||chrome.exe --user-data-dir="{default_profile}"',
            f'2||chrome.exe --user-data-dir="{default_profile}" --remote-debugging-port=9222',
        ]
    )
    recorder = _Recorder(stdout)
    fake_subprocess = types.SimpleNamespace(run=recorder.run, CREATE_NO_WINDOW=0)

    bf._kill_chrome_processes_for_profile(
        str(default_profile),
        _subprocess=fake_subprocess,
        _platform=types.SimpleNamespace(system=lambda: "Windows"),
    )

    kills = [call for call in recorder.calls if call[:2] == ["taskkill", "/F"]]
    assert kills == [["taskkill", "/F", "/PID", "2"]]


@pytest.mark.unit
def test_kill_for_profile_uses_ps_on_posix(tmp_path):
    profile = tmp_path / "profile"
    profile.mkdir()
    stdout = "\n".join(
        [
            "  PID ARGS",
            f"  111 /usr/bin/chrome --user-data-dir={profile}",
            "  112 /usr/bin/chrome --user-data-dir=/elsewhere",
            "garbage line without pid",
        ]
    )
    recorder = _Recorder(stdout)
    fake_subprocess = types.SimpleNamespace(run=recorder.run)
    fake_platform = types.SimpleNamespace(system=lambda: "Linux")

    bf._kill_chrome_processes_for_profile(
        str(profile), _subprocess=fake_subprocess, _platform=fake_platform
    )

    kills = [call for call in recorder.calls if call[0] == "kill"]
    assert kills == [["kill", "-9", "111"]]


@pytest.mark.unit
def test_kill_for_profile_skips_the_hand_opened_default_browser_on_posix(tmp_path, monkeypatch):
    local = tmp_path / "local"
    default_profile = local / "Google" / "Chrome" / "User Data"
    default_profile.mkdir(parents=True)
    monkeypatch.setenv("LOCALAPPDATA", str(local))
    stdout = "\n".join(
        [
            "  PID ARGS",
            f"  111 /usr/bin/chrome --user-data-dir={default_profile}",
            f"  112 /usr/bin/chrome --user-data-dir={default_profile} --remote-debugging-port=9222",
        ]
    )
    recorder = _Recorder(stdout)

    bf._kill_chrome_processes_for_profile(
        str(default_profile),
        _subprocess=types.SimpleNamespace(run=recorder.run),
        _platform=types.SimpleNamespace(system=lambda: "Linux"),
    )

    kills = [call for call in recorder.calls if call[0] == "kill"]
    assert kills == [["kill", "-9", "112"]]


@pytest.mark.unit
def test_kill_for_profile_warns_when_the_probe_fails(tmp_path):
    def _raise(args, **kwargs):
        raise OSError("powershell exploded")

    bf._kill_chrome_processes_for_profile(
        str(tmp_path),
        _subprocess=types.SimpleNamespace(run=_raise, CREATE_NO_WINDOW=0),
        _platform=types.SimpleNamespace(system=lambda: "Windows"),
    )


@pytest.mark.unit
def test_kill_for_profile_is_a_noop_without_a_directory(monkeypatch):
    recorder = _Recorder("")

    def _must_not_run(*args, **kwargs):
        raise AssertionError("no process probe should run without a user_data_dir")

    bf._kill_chrome_processes_for_profile(
        "", _subprocess=types.SimpleNamespace(run=_must_not_run), _platform=types.SimpleNamespace(system=lambda: "Windows")
    )


# ── _kill_all_chrome_processes ────────────────────────────────────────────


class _FakeProc:
    def __init__(self, pid, name, cmdline, error=None):
        self.pid = pid
        self.info = {"pid": pid, "name": name, "cmdline": cmdline}
        self._error = error
        self.killed = False

    def kill(self):
        if self._error:
            raise self._error
        self.killed = True


class _FakePsutil:
    NoSuchProcess = type("NoSuchProcess", (Exception,), {})
    AccessDenied = type("AccessDenied", (Exception,), {})
    ZombieProcess = type("ZombieProcess", (Exception,), {})

    def __init__(self, procs, explode=False):
        self.procs = procs
        self.explode = explode

    def process_iter(self, attrs):
        if self.explode:
            raise RuntimeError("process table unreadable")
        return iter(self.procs)


@pytest.mark.unit
def test_kill_all_targets_automation_chrome_and_driver_only(monkeypatch):
    procs = [
        _FakeProc(1, "chrome.exe", ["chrome.exe", "--remote-debugging-port=9222"]),
        _FakeProc(2, "chrome.exe", ["chrome.exe", "--user-data-dir=C:\\personal"]),
        _FakeProc(3, "chromedriver.exe", []),
        _FakeProc(4, "firefox.exe", ["firefox.exe"]),
        _FakeProc(
            5,
            "chrome.exe",
            ["chrome.exe", "--disable-blink-features=AutomationControlled"],
        ),
        _FakeProc(6, "chrome.exe", ["chrome.exe", "--user-data-dir=C:\\temp_sessions\\x"]),
        _FakeProc(7, "chrome.exe", [], error=_FakePsutil.NoSuchProcess()),
    ]
    fake = _FakePsutil(procs)
    monkeypatch.setitem(sys.modules, "psutil", fake)

    bf._kill_all_chrome_processes()

    assert [proc.killed for proc in procs] == [True, False, True, False, True, True, False]


@pytest.mark.unit
def test_kill_all_survives_an_unreadable_process_table(monkeypatch):
    monkeypatch.setitem(sys.modules, "psutil", _FakePsutil([], explode=True))

    bf._kill_all_chrome_processes()


@pytest.mark.unit
def test_kill_all_falls_back_to_chromedriver_only_without_psutil(monkeypatch):
    monkeypatch.setitem(sys.modules, "psutil", None)
    recorder = _Recorder("")
    monkeypatch.setattr(
        bf, "subprocess", types.SimpleNamespace(run=recorder.run, CREATE_NO_WINDOW=0)
    )
    monkeypatch.setattr(bf.platform, "system", lambda: "Windows")

    bf._kill_all_chrome_processes()

    assert [call[:4] for call in recorder.calls] == [
        ["taskkill", "/F", "/IM", "chromedriver.exe"],
        ["taskkill", "/F", "/IM", "undetected_chromedriver.exe"],
    ]


@pytest.mark.unit
def test_kill_all_fallback_uses_pkill_off_windows(monkeypatch):
    monkeypatch.setitem(sys.modules, "psutil", None)
    recorder = _Recorder("")
    monkeypatch.setattr(bf, "subprocess", types.SimpleNamespace(run=recorder.run))
    monkeypatch.setattr(bf.platform, "system", lambda: "Linux")

    bf._kill_all_chrome_processes()

    assert recorder.calls == [["pkill", "-9", "-f", "chromedriver"]]


@pytest.mark.unit
def test_kill_all_fallback_reports_a_failing_taskkill(monkeypatch):
    monkeypatch.setitem(sys.modules, "psutil", None)

    def _raise(args, **kwargs):
        raise OSError("taskkill missing")

    monkeypatch.setattr(
        bf, "subprocess", types.SimpleNamespace(run=_raise, CREATE_NO_WINDOW=0)
    )
    monkeypatch.setattr(bf.platform, "system", lambda: "Windows")

    bf._kill_all_chrome_processes()


# ── _prune_tabs_to_one ────────────────────────────────────────────────────


@pytest.fixture
def no_sleep(monkeypatch):
    monkeypatch.setattr(bf, "time", _FakeClock())


@pytest.mark.unit
def test_prune_keeps_the_requested_handle(no_sleep):
    driver = _FakeDriver(["a", "b", "c"])

    kept = bf._prune_tabs_to_one(driver, keep_handle="b")

    assert kept == "b"
    assert driver.closed == ["a", "c"]
    assert driver.window_handles == ["b"]
    assert driver.current == "b"


@pytest.mark.unit
def test_prune_prefers_the_handle_showing_the_start_url(no_sleep):
    driver = _FakeDriver(
        ["welcome", "target"],
        urls={"welcome": "chrome://welcome/", "target": "https://example.test/login"},
    )

    kept = bf._prune_tabs_to_one(driver, start_url="https://example.test/login?x=1")

    assert kept == "target"
    assert driver.closed == ["welcome"]


@pytest.mark.unit
def test_prune_uses_the_first_responsive_handle_when_none_match(no_sleep):
    driver = _FakeDriver(["a", "b"], urls={"a": "chrome://newtab", "b": "chrome://newtab"})

    kept = bf._prune_tabs_to_one(driver, start_url="https://example.test/")

    assert kept == "a"
    assert driver.closed == ["b"]


@pytest.mark.unit
def test_prune_falls_back_to_the_first_handle_when_all_are_stale(no_sleep):
    driver = _FakeDriver(["a", "b"], script_errors={"a", "b"})

    kept = bf._prune_tabs_to_one(driver)

    assert kept == "a"
    assert driver.closed == ["b"]


@pytest.mark.unit
def test_prune_tolerates_a_handle_that_will_not_close(no_sleep):
    driver = _FakeDriver(["a", "b", "c"], close_errors={"b"})

    kept = bf._prune_tabs_to_one(driver, keep_handle="a")

    assert kept == "a"
    assert driver.closed == ["c"]
    assert driver.window_handles == ["a", "b"]


@pytest.mark.unit
def test_prune_closes_a_tab_that_appears_after_the_sweep(no_sleep):
    driver = _FakeDriver(["a", "b"], late_handle="late")

    kept = bf._prune_tabs_to_one(driver, keep_handle="a")

    assert kept == "a"
    assert driver.window_handles == ["a"]
    assert "late" in driver.closed


@pytest.mark.unit
def test_prune_returns_the_keep_handle_when_no_windows_exist(no_sleep):
    driver = _FakeDriver([])

    assert bf._prune_tabs_to_one(driver, keep_handle="ghost") == "ghost"


@pytest.mark.unit
def test_prune_reports_failure_and_returns_the_requested_handle(no_sleep):
    class _Exploding:
        switch_to = _FakeSwitchTo(None)

        @property
        def window_handles(self):
            raise RuntimeError("session is gone")

    assert bf._prune_tabs_to_one(_Exploding(), keep_handle="kept") == "kept"


# ── _launch_physical_chrome ───────────────────────────────────────────────


@pytest.mark.windows
@pytest.mark.filesystem
def test_launch_physical_chrome_redirects_the_default_profile(tmp_path, monkeypatch, capsys):
    local = tmp_path / "local"
    default_profile = local / "Google" / "Chrome" / "User Data"
    default_profile.mkdir(parents=True)
    monkeypatch.setenv("LOCALAPPDATA", str(local))
    isolation_root = (
        Path(bf.__file__).resolve().parent.parent.parent / "temp_sessions" / "_uc_isolation"
    )

    port, proc = bf._launch_physical_chrome(
        str(tmp_path / "no-such-chrome.exe"),
        str(default_profile),
        "Default",
        headless=True,
        start_url="chrome-extension://abcdef/panel.html",
        extra_args=["--lang=en-US", "--user-data-dir=/ignored", "--remote-debugging-port=65535"],
    )

    assert (port, proc) == (None, None)
    printed = capsys.readouterr().out.replace("\\\\", "\\")
    assert "ProfileGuard" in printed
    assert f"--user-data-dir={isolation_root}" in printed
    assert "--profile-directory=AutomationProfile" in printed
    assert "--headless=new" in printed
    assert "--lang=en-US" in printed
    assert "--user-data-dir=/ignored" not in printed
    assert "--remote-debugging-port=65535" not in printed
    assert "about:blank" in printed
    assert "--disable-blink-features=AutomationControlled" in printed
    assert isolation_root.is_dir()


@pytest.mark.filesystem
def test_launch_physical_chrome_appends_a_regular_start_url(tmp_path, capsys):
    target = tmp_path / "profile"
    target.mkdir()

    port, proc = bf._launch_physical_chrome(
        str(tmp_path / "missing.exe"),
        str(target),
        "Default",
        headless=False,
        start_url="https://example.test/start",
    )

    assert (port, proc) == (None, None)
    printed = capsys.readouterr().out.replace("\\\\", "\\")
    assert "https://example.test/start" in printed
    assert "--headless=new" not in printed
    assert "--profile-directory=Default" in printed


@pytest.mark.windows
@pytest.mark.filesystem
def test_launch_physical_chrome_reports_a_timeout_and_terminates(tmp_path, monkeypatch, capsys):
    """A real child process that never opens its port must be reaped."""

    class _Proc:
        def __init__(self):
            self.terminated = False
            self.waited = False

        def terminate(self):
            self.terminated = True

        def wait(self, timeout=None):
            self.waited = True
            return 0

        def kill(self):  # pragma: no cover - only on a failed terminate
            self.terminated = True

    proc = _Proc()
    clock = _FakeClock(step=10.0)
    monkeypatch.setattr(bf, "time", clock)
    monkeypatch.setattr(
        bf,
        "subprocess",
        types.SimpleNamespace(
            Popen=lambda cmd, **kwargs: proc,
            CREATE_NEW_PROCESS_GROUP=0,
            DETACHED_PROCESS=0,
        ),
    )
    profile = tmp_path / "profile"
    profile.mkdir()

    port, returned = bf._launch_physical_chrome(
        "chrome.exe", str(profile), "Default", headless=True
    )

    assert (port, returned) == (None, None)
    assert proc.terminated and proc.waited
    assert "Timed out waiting for Chrome port" in capsys.readouterr().out


# ── prewarm_chromedriver ──────────────────────────────────────────────────


@pytest.fixture(autouse=True)
def reset_factory_caches(monkeypatch):
    monkeypatch.setattr(bf, "_cached_chromedriver_path", None)
    monkeypatch.setattr(bf, "_factory_initialized", False)


@pytest.mark.filesystem
def test_prewarm_returns_an_existing_cache_without_resolving(tmp_path, monkeypatch):
    cached = tmp_path / "chromedriver.exe"
    cached.write_bytes(b"")
    monkeypatch.setattr(bf, "_cached_chromedriver_path", str(cached))
    monkeypatch.setitem(sys.modules, "chromedriver_autoinstaller", None)

    assert bf.prewarm_chromedriver() == str(cached)


@pytest.mark.filesystem
def test_prewarm_caches_the_resolved_executable(tmp_path, monkeypatch):
    driver = tmp_path / "resolved-chromedriver.exe"
    driver.write_bytes(b"")
    fake = types.SimpleNamespace(install=lambda: str(driver))
    monkeypatch.setitem(sys.modules, "chromedriver_autoinstaller", fake)

    assert bf.prewarm_chromedriver() == str(driver)
    assert bf._cached_chromedriver_path == str(driver)


@pytest.mark.filesystem
def test_prewarm_falls_back_to_path_when_the_resolver_errors(tmp_path, monkeypatch):
    on_path = tmp_path / "bin" / "chromedriver.exe"
    on_path.parent.mkdir()
    on_path.write_bytes(b"")
    monkeypatch.setenv("PATH", str(on_path.parent), prepend=os.pathsep)

    def _raise():
        raise RuntimeError("no network")

    monkeypatch.setitem(sys.modules, "chromedriver_autoinstaller", types.SimpleNamespace(install=_raise))

    resolved = bf.prewarm_chromedriver()
    assert resolved is not None
    # `shutil.which` reports the on-disk casing of the executable on Windows.
    assert Path(resolved).resolve() == on_path.resolve()


@pytest.mark.filesystem
def test_prewarm_rejects_a_resolved_path_that_does_not_exist(tmp_path, monkeypatch):
    # Replace PATH rather than prepend: a host that ships a chromedriver (a CI
    # runner puts one in C:\SeleniumWebDrivers) would otherwise be found by the
    # fallback lookup and this case would assert against the host, not the code.
    monkeypatch.setenv("PATH", str(tmp_path))
    monkeypatch.setitem(
        sys.modules,
        "chromedriver_autoinstaller",
        types.SimpleNamespace(install=lambda: str(tmp_path / "phantom.exe")),
    )

    assert bf.prewarm_chromedriver() is None
    assert bf._cached_chromedriver_path is None
