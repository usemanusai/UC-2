"""Coverage for `engine.registry.gui_captcha_stats`.

The dashboard is a real `tk.Toplevel`, so these cases build a real Tk root
(withdrawn, so nothing flashes on the desktop), seed a real stats file through
`CaptchaStatsManager`, and read the widget text back. Where Tk cannot open a
display the module is genuinely unusable, and the test asserts that contract.
"""

from __future__ import annotations

import json
import sys

import pytest

from engine.registry.captcha_stats import CaptchaStatsManager
from engine.registry.gui_captcha_stats import CaptchaStatsDashboard

tkinter = pytest.importorskip("tkinter")


@pytest.fixture
def root():
    try:
        window = tkinter.Tk()
    except tkinter.TclError as exc:  # pragma: no cover - no display available
        pytest.skip(f"Tk display unavailable on this host: {exc}")
    window.withdraw()
    yield window
    window.destroy()


@pytest.fixture
def seeded_stats(tmp_path, monkeypatch):
    """Point the manager singleton at a real stats document in a tmp directory."""
    stats_file = tmp_path / "captcha_stats.json"
    stats_file.write_text(
        json.dumps(
            {
                "total_requests": 9,
                "successful_solves": 6,
                "failed_solves": 3,
                "service_stats": {
                    "capsolver": {"requests": 5, "successes": 4, "failures": 1, "total_time": 12.5},
                    "twocaptcha": {"requests": 4, "successes": 2, "failures": 2, "total_time": 8.0},
                },
            }
        ),
        encoding="utf-8",
    )
    monkeypatch.setattr(CaptchaStatsManager, "_instance", None)
    manager = CaptchaStatsManager(filepath=str(stats_file))
    yield stats_file
    monkeypatch.setattr(CaptchaStatsManager, "_instance", None)


@pytest.mark.filesystem
def test_dashboard_renders_the_persisted_statistics(root, seeded_stats):
    dashboard = CaptchaStatsDashboard(master=root)
    try:
        assert dashboard.title() == "Local-First Captcha Solver Stats"
        assert dashboard.lbl_total.cget("text") == "Total Requests: 9"
        assert dashboard.lbl_success.cget("text") == "Successful Solves: 6"
        assert dashboard.lbl_failed.cget("text") == "Failed Solves: 3"

        rows = [dashboard.tree.item(item, "values") for item in dashboard.tree.get_children()]
        assert rows == [
            ("capsolver", "5", "4", "1"),
            ("twocaptcha", "4", "2", "2"),
        ]
    finally:
        dashboard.destroy()


@pytest.mark.filesystem
def test_dashboard_refresh_replaces_the_previous_rows(root, seeded_stats):
    dashboard = CaptchaStatsDashboard(master=root)
    try:
        before = len(dashboard.tree.get_children())
        dashboard.load_stats()
        assert len(dashboard.tree.get_children()) == before == 2
    finally:
        dashboard.destroy()


@pytest.mark.filesystem
def test_dashboard_falls_back_to_a_relative_document(root, tmp_path, monkeypatch):
    (tmp_path / "engine" / "registry" / "configs").mkdir(parents=True)
    (tmp_path / "engine" / "registry" / "configs" / "captcha_stats.json").write_text(
        json.dumps(
            {
                "total_requests": 1,
                "successful_solves": 1,
                "failed_solves": 0,
                "service_stats": {"breaker": {"requests": 1, "successes": 1, "failures": 0}},
            }
        ),
        encoding="utf-8",
    )
    monkeypatch.chdir(tmp_path)
    monkeypatch.setitem(sys.modules, "engine.registry.captcha_stats", None)
    monkeypatch.setitem(sys.modules, "locator", None)

    dashboard = CaptchaStatsDashboard(master=root)
    try:
        assert dashboard.lbl_total.cget("text") == "Total Requests: 1"
        rows = [dashboard.tree.item(item, "values") for item in dashboard.tree.get_children()]
        assert rows == [("breaker", "1", "1", "0")]
    finally:
        dashboard.destroy()


@pytest.mark.filesystem
def test_dashboard_shows_zeros_when_no_document_exists(root, tmp_path, monkeypatch):
    monkeypatch.chdir(tmp_path)
    monkeypatch.setitem(sys.modules, "engine.registry.captcha_stats", None)
    monkeypatch.setitem(sys.modules, "locator", None)

    dashboard = CaptchaStatsDashboard(master=root)
    try:
        assert dashboard.lbl_total.cget("text") == "Total Requests: 0"
        assert dashboard.lbl_success.cget("text") == "Successful Solves: 0"
        assert dashboard.lbl_failed.cget("text") == "Failed Solves: 0"
        assert dashboard.tree.get_children() == ()
    finally:
        dashboard.destroy()


@pytest.mark.filesystem
def test_dashboard_shows_zeros_for_a_corrupt_document(root, tmp_path, monkeypatch):
    config_dir = tmp_path / "engine" / "registry" / "configs"
    config_dir.mkdir(parents=True)
    (config_dir / "captcha_stats.json").write_text("{not json", encoding="utf-8")
    monkeypatch.chdir(tmp_path)
    monkeypatch.setitem(sys.modules, "engine.registry.captcha_stats", None)
    monkeypatch.setitem(sys.modules, "locator", None)

    dashboard = CaptchaStatsDashboard(master=root)
    try:
        assert dashboard.lbl_total.cget("text") == "Total Requests: 0"
        assert dashboard.tree.get_children() == ()
    finally:
        dashboard.destroy()


@pytest.mark.filesystem
def test_dashboard_tolerates_services_without_counters(root, seeded_stats, monkeypatch):
    monkeypatch.setattr(
        CaptchaStatsManager,
        "get_stats",
        lambda self: {"service_stats": {"bare": {}}},
    )

    dashboard = CaptchaStatsDashboard(master=root)
    try:
        assert dashboard.lbl_total.cget("text") == "Total Requests: 0"
        rows = [dashboard.tree.item(item, "values") for item in dashboard.tree.get_children()]
        assert rows == [("bare", "0", "0", "0")]
    finally:
        dashboard.destroy()
