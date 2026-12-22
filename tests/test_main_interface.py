"""Coverage for `main_interface`, the Tkinter launcher menu.

The GUI is built for real inside a withdrawn Tk root; the OS boundaries it drives
(pip, a child Python process, the default browser, Tk dialogs) are substituted so
the suite never installs a package, opens a browser, or blocks in `mainloop`.
"""

from __future__ import annotations

import json
import os
import subprocess
import threading
import types

import pytest

import main_interface as mi

tkinter = pytest.importorskip("tkinter")


@pytest.fixture(scope="module", autouse=True)
def close_module_log_file():
    """`main_interface` installs a FileHandler on import; release it afterwards."""
    yield
    import logging

    for handler in list(logging.getLogger().handlers):
        if isinstance(handler, logging.FileHandler):
            handler.close()
            logging.getLogger().removeHandler(handler)


@pytest.fixture(scope="module")
def root():
    """One Tk interpreter for the module: Tk cannot be re-initialised reliably."""
    try:
        window = tkinter.Tk()
    except tkinter.TclError as exc:  # pragma: no cover - no display available
        pytest.skip(f"Tk display unavailable on this host: {exc}")
    window.withdraw()
    yield window
    try:
        window.destroy()
    except tkinter.TclError:  # pragma: no cover - already torn down
        pass


class Recorder:
    """Records dialog calls instead of blocking on a Tk modal."""

    def __init__(self):
        self.errors = []
        self.infos = []

    def showerror(self, title, message):
        self.errors.append((title, message))

    def showinfo(self, title, message=None):
        self.infos.append((title, message))


@pytest.fixture
def dialogs(monkeypatch):
    recorder = Recorder()
    monkeypatch.setattr(mi, "messagebox", recorder)
    return recorder


@pytest.fixture
def run_pip(monkeypatch):
    """Record `pip` invocations instead of executing them."""
    calls = []

    class _Result:
        def __init__(self, returncode=0, stdout=""):
            self.returncode = returncode
            self.stdout = stdout
            self.stderr = ""

    def _check_call(cmd, **kwargs):
        calls.append(("check_call", list(cmd), kwargs))
        return 0

    def _check_output(cmd, **kwargs):
        calls.append(("check_output", list(cmd), kwargs))
        return b""

    def _run(cmd, **kwargs):
        calls.append(("run", list(cmd), kwargs))
        return _Result()

    monkeypatch.setattr(subprocess, "check_call", _check_call)
    monkeypatch.setattr(subprocess, "check_output", _check_output)
    monkeypatch.setattr(subprocess, "run", _run)
    return calls


# ── open_html_file ────────────────────────────────────────────────────────


@pytest.mark.unit
def test_open_html_file_uses_the_default_browser(monkeypatch):
    opened = []
    monkeypatch.setattr(mi.webbrowser, "open", lambda url: opened.append(url))
    monkeypatch.setattr(mi.locator, "get_absolute_path", lambda *parts: os.path.join("root", *parts))

    mi.open_html_file()

    assert opened == [os.path.join("root", "resources/info.html")]


@pytest.mark.unit
def test_open_html_file_reports_a_failure(dialogs, monkeypatch):
    def _explode(url):
        raise RuntimeError("no browser registered")

    monkeypatch.setattr(mi.webbrowser, "open", _explode)
    monkeypatch.setattr(mi.locator, "get_absolute_path", lambda *parts: "missing.html")

    mi.open_html_file()

    assert dialogs.errors and "info.html" in dialogs.errors[0][1]


# ── check_python_version ──────────────────────────────────────────────────


@pytest.mark.unit
def test_check_python_version_accepts_the_running_interpreter():
    mi.check_python_version()  # 3.13 on the supported matrix; must not raise


@pytest.mark.unit
def test_check_python_version_rejects_an_old_interpreter(dialogs, monkeypatch):
    monkeypatch.setattr(mi.platform, "python_version", lambda: "3.10.9")

    with pytest.raises(SystemExit) as exit_info:
        mi.check_python_version()

    assert exit_info.value.code == 1
    assert dialogs.errors[0][0] == "Python Version Mismatch"
    assert "3.10.9" in dialogs.errors[0][1]


# ── Package management ────────────────────────────────────────────────────


@pytest.mark.unit
def test_install_package_runs_pip(run_pip):
    assert mi.install_or_upgrade_package("requests") is True

    verb, command, kwargs = run_pip[-1]
    assert verb == "check_call"
    assert command[-1] == "requests"
    assert "--upgrade" not in command
    assert kwargs["timeout"] == 180


@pytest.mark.unit
def test_install_package_passes_the_upgrade_flag(run_pip):
    mi.install_or_upgrade_package("requests", upgrade=True)

    assert "--upgrade" in run_pip[-1][1]


@pytest.mark.unit
def test_install_package_reports_a_failure(run_pip, monkeypatch):
    def _explode(cmd, **kwargs):
        raise subprocess.CalledProcessError(1, cmd)

    monkeypatch.setattr(subprocess, "check_call", _explode)

    assert mi.install_or_upgrade_package("requests") is False


@pytest.mark.unit
def test_check_package_installs_when_missing(run_pip, monkeypatch):
    def _missing(cmd, **kwargs):
        raise subprocess.CalledProcessError(2, cmd)

    monkeypatch.setattr(subprocess, "check_output", _missing)

    mi.check_package_installed_upgraded("missing-pkg")

    kinds = [kind for kind, _command, _kwargs in run_pip]
    assert kinds == ["check_call"]


@pytest.mark.unit
def test_check_package_leaves_an_installed_package_alone(run_pip):
    mi.check_package_installed_upgraded("present-pkg")

    assert all(kind != "check_call" for kind, _command, _kwargs in run_pip)


@pytest.mark.unit
def test_outdated_packages_reads_the_pip_report(run_pip, monkeypatch):
    class _Result:
        returncode = 0
        stdout = json.dumps([{"name": "Requests"}, {"name": "NumPy"}, "ignored"])

    monkeypatch.setattr(subprocess, "run", lambda cmd, **kwargs: _Result())

    assert mi._get_outdated_packages() == {"requests", "numpy"}


@pytest.mark.unit
def test_outdated_packages_handles_a_failing_pip(run_pip, monkeypatch):
    class _Result:
        returncode = 1
        stdout = ""

    monkeypatch.setattr(subprocess, "run", lambda cmd, **kwargs: _Result())

    assert mi._get_outdated_packages() == set()


@pytest.mark.unit
def test_outdated_packages_survives_an_execution_error(run_pip, monkeypatch):
    def _explode(cmd, **kwargs):
        raise OSError("pip is unavailable")

    monkeypatch.setattr(subprocess, "run", _explode)

    assert mi._get_outdated_packages() == set()


@pytest.mark.unit
def test_check_requirements_installs_missing_and_upgrades_outdated(run_pip, monkeypatch):
    """The background thread is run synchronously so its phases can be asserted."""
    ran = []

    class _InlineThread:
        def __init__(self, target, daemon=None):
            self.target = target
            ran.append(target)

        def start(self):
            self.target()

    monkeypatch.setattr(mi.threading, "Thread", _InlineThread)
    monkeypatch.setattr(mi, "check_python_version", lambda: None)
    monkeypatch.setattr(mi, "_get_outdated_packages", lambda: {"requests"})

    import importlib.util

    real_find_spec = importlib.util.find_spec

    def _find_spec(name, *args):
        if name == "selenium":
            return types.SimpleNamespace(name=name)
        if name == "pyautogui":
            raise ModuleNotFoundError(name)
        return real_find_spec(name, *args)

    monkeypatch.setattr(importlib.util, "find_spec", _find_spec)

    mi.check_requirements()

    assert ran, "check_requirements must start the dependency thread"
    commands = [command for kind, command, _kwargs in run_pip if kind == "check_call"]
    assert any("pyautogui" in command for command in commands)
    assert any("--upgrade" in command and "requests" in command for command in commands)


@pytest.mark.unit
def test_check_requirements_reports_when_everything_is_current(run_pip, monkeypatch):
    class _InlineThread:
        def __init__(self, target, daemon=None):
            self.target = target

        def start(self):
            self.target()

    monkeypatch.setattr(mi.threading, "Thread", _InlineThread)
    monkeypatch.setattr(mi, "check_python_version", lambda: None)
    monkeypatch.setattr(mi, "_get_outdated_packages", lambda: set())
    import importlib.util

    monkeypatch.setattr(
        importlib.util, "find_spec", lambda name, *args: types.SimpleNamespace(name=name)
    )

    mi.check_requirements()

    assert not [kind for kind, _command, _kwargs in run_pip if kind == "check_call"]


# ── Script launching ──────────────────────────────────────────────────────


@pytest.mark.unit
def test_run_script_launches_a_child_process(monkeypatch):
    launched = []
    monkeypatch.setattr(mi.locator, "get_absolute_path", lambda *parts: __file__)
    monkeypatch.setattr(subprocess, "Popen", lambda cmd, **kwargs: launched.append(list(cmd)))

    mi.run_script("some_script.py")

    assert launched and launched[0][0]
    assert launched[0][1] == os.path.abspath(__file__)


@pytest.mark.unit
def test_run_script_reports_a_missing_script(dialogs, monkeypatch):
    monkeypatch.setattr(
        mi.locator, "get_absolute_path", lambda *parts: os.path.join(os.getcwd(), "absent.py")
    )

    mi.run_script("absent.py")

    assert dialogs.errors and "absent.py" in dialogs.errors[0][1]


@pytest.mark.unit
def test_run_system_audit_hashes_the_tree(tmp_path, monkeypatch):
    (tmp_path / "a.py").write_text("print(1)", encoding="utf-8")
    (tmp_path / "nested").mkdir()
    (tmp_path / "nested" / "b.txt").write_text("data", encoding="utf-8")
    monkeypatch.chdir(tmp_path)
    monkeypatch.setattr(mi.locator, "get_absolute_path", lambda *parts: str(tmp_path))

    mi.run_system_audit()

    log = json.loads((tmp_path / "System_Audit_Log.json").read_text(encoding="utf-8"))
    assert len(log) == 2
    assert all(len(digest) == 32 for digest in log.values())


@pytest.mark.unit
def test_run_system_audit_reports_a_failure(tmp_path, monkeypatch):
    monkeypatch.chdir(tmp_path)

    def _explode(*parts):
        raise RuntimeError("cannot resolve the project root")

    monkeypatch.setattr(mi.locator, "get_absolute_path", _explode)

    mi.run_system_audit()  # logged, not raised

    assert not (tmp_path / "System_Audit_Log.json").exists()


@pytest.mark.unit
def test_launch_validator_v2_hands_off_and_exits(monkeypatch):
    launched = []
    destroyed = []

    class _Root:
        def destroy(self):
            destroyed.append(True)

    monkeypatch.setattr(mi.locator, "get_absolute_path", lambda *parts: __file__)
    monkeypatch.setattr(subprocess, "Popen", lambda cmd, **kwargs: launched.append(list(cmd)))

    with pytest.raises(SystemExit) as exit_info:
        mi.launch_validator_v2(_Root())

    assert exit_info.value.code == 0
    assert destroyed == [True]
    assert launched


@pytest.mark.unit
def test_launch_validator_v2_reports_a_failure(dialogs, monkeypatch):
    class _Root:
        def destroy(self):  # pragma: no cover - must not be reached
            raise AssertionError("the menu must stay open")

    def _explode(*parts):
        raise RuntimeError("validator_pro_v2.py is missing")

    monkeypatch.setattr(mi.locator, "get_absolute_path", _explode)

    mi.launch_validator_v2(_Root())

    assert dialogs.errors and "Validator Pro V2" in dialogs.errors[0][1]


# ── Buttons and the GUI ───────────────────────────────────────────────────


def _clear(root):
    for child in list(root.grid_slaves()):
        child.destroy()


@pytest.mark.unit
def test_create_button_wires_the_script(root, monkeypatch):
    _clear(root)
    monkeypatch.setattr(mi.locator, "get_absolute_path", lambda *parts: __file__)

    mi.create_button(root, "PROCESSOR", "engine/kernel/processor.py", 2, 1)

    buttons = [child for child in root.grid_slaves() if isinstance(child, tkinter.Button)]
    assert len(buttons) == 1
    button = buttons[0]
    assert button.cget("text") == "PROCESSOR"
    assert button.cget("bg") == "#1e1e1e"
    assert button.grid_info()["row"] == 2
    assert button.grid_info()["column"] == 1


@pytest.mark.unit
def test_create_button_highlights_the_validator(root):
    _clear(root)
    mi.create_button(root, "VALIDATOR PRO V2", "validator_pro_v2.py", 6, 1)

    button = root.grid_slaves()[0]
    assert button.cget("bg") == "#8B5CF6"
    assert button.cget("activebackground") == "#7C3AED"


@pytest.mark.unit
def test_create_button_accepts_a_custom_command(root):
    _clear(root)
    clicked = []
    mi.create_button(root, "CUSTOM", "", 0, 0, custom_command=lambda: clicked.append(True))

    button = root.grid_slaves()[0]
    button.invoke()
    assert clicked == [True]


@pytest.mark.unit
def test_main_gui_builds_every_button(root, monkeypatch):
    _clear(root)
    created = []

    monkeypatch.setattr(mi.tk, "Tk", lambda: root)
    monkeypatch.setattr(type(root), "mainloop", lambda self: created.append("mainloop"))
    monkeypatch.setattr(mi, "ModelOrchestrator", None)

    mi.main_gui()

    labels = {
        child.cget("text")
        for child in root.grid_slaves()
        if isinstance(child, tkinter.Button)
    }
    assert "INFO & INSTRUCTIONS" in labels
    assert "VALIDATOR PRO V2" in labels
    assert "PROFILE EDITOR" in labels
    assert root.title() == " | Portfolio"
    assert created == ["mainloop"]


@pytest.mark.unit
def test_main_gui_starts_the_model_sync(root, monkeypatch):
    _clear(root)
    started = []

    class _InlineThread:
        def __init__(self, target, daemon=None):
            self.target = target

        def start(self):
            started.append(self.target)

    orchestrator = types.SimpleNamespace(sync_models=lambda: None)
    monkeypatch.setattr(mi.tk, "Tk", lambda: root)
    monkeypatch.setattr(type(root), "mainloop", lambda self: None)
    monkeypatch.setattr(mi.threading, "Thread", _InlineThread)
    monkeypatch.setattr(mi, "ModelOrchestrator", orchestrator)

    mi.main_gui()

    assert len(started) == 1


@pytest.mark.unit
def test_main_runs_the_dependency_check_then_the_gui(monkeypatch):
    calls = []
    monkeypatch.setattr(mi, "check_requirements", lambda: calls.append("deps"))
    monkeypatch.setattr(mi, "main_gui", lambda: calls.append("gui"))

    mi.main()

    assert calls == ["deps", "gui"]


@pytest.mark.unit
def test_main_reports_a_critical_failure(dialogs, monkeypatch):
    def _explode():
        raise RuntimeError("Tk could not start")

    monkeypatch.setattr(mi, "check_requirements", lambda: None)
    monkeypatch.setattr(mi, "main_gui", _explode)

    with pytest.raises(SystemExit) as exit_info:
        mi.main()

    assert exit_info.value.code == 1
    assert dialogs.errors[0][0] == "Critical Error"
    assert "Tk could not start" in dialogs.errors[0][1]
