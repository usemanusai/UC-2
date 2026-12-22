"""Tests for scripts/coverage_summary.py, the CI coverage renderer."""

from __future__ import annotations

import importlib.util
import sys
from pathlib import Path

import pytest

REPO_ROOT = Path(__file__).resolve().parent.parent
SCRIPT = REPO_ROOT / "scripts" / "coverage_summary.py"


def _load_script():
    spec = importlib.util.spec_from_file_location("coverage_summary", SCRIPT)
    assert spec is not None and spec.loader is not None
    module = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = module
    spec.loader.exec_module(module)
    return module


def _write_report(path: Path, body: str) -> Path:
    path.write_text(body, encoding="utf-8")
    return path


def _class_block(filename: str, covered: int, total: int) -> str:
    lines = []
    for index in range(total):
        hits = 1 if index < covered else 0
        lines.append(f'<line number="{index + 1}" hits="{hits}"/>')
    return (
        f'<class filename="{filename}" line-rate="0">'
        f'<lines>{"".join(lines)}</lines></class>'
    )


@pytest.mark.unit
def test_script_exists_and_imports():
    assert SCRIPT.is_file()
    module = _load_script()
    assert module.MIN_STATEMENTS == 20
    assert module.WORST_COUNT == 15


@pytest.mark.unit
def test_python_3_13_syntax_flavours_are_used():
    source = SCRIPT.read_text(encoding="utf-8")
    assert "from __future__ import annotations" in source
    assert "raise SystemExit(main(sys.argv))" in source


@pytest.mark.filesystem
def test_summarize_reports_totals_and_weakest_modules(tmp_path):
    module = _load_script()
    report = _write_report(
        tmp_path / "coverage.xml",
        '<coverage line-rate="0.756" branch-rate="0.5">'
        f'<packages><package name="engine"><classes>'
        f"{_class_block('engine/weak.py', 2, 40)}"
        f"{_class_block('engine/strong.py', 38, 40)}"
        f"{_class_block('engine/tiny.py', 0, 5)}"
        "</classes></package></packages></coverage>",
    )

    summary = module.summarize(report)

    assert "- line: **75.6%**" in summary
    assert "- branch: **50.0%**" in summary
    assert "engine/weak.py" in summary
    assert "engine/strong.py" in summary
    assert "engine/tiny.py" not in summary
    assert summary.index("engine/weak.py") < summary.index("engine/strong.py")
    assert "| `engine/weak.py` | 40 | 5.0% |" in summary


@pytest.mark.filesystem
def test_summarize_counts_only_line_hits_as_covered(tmp_path):
    module = _load_script()
    lines = "".join(
        f'<line number="{index + 1}" hits="{3 if index < 15 else 0}"/>'
        for index in range(30)
    )
    report = _write_report(
        tmp_path / "coverage.xml",
        '<coverage line-rate="0" branch-rate="0"><packages><package name="p"><classes>'
        f'<class filename="engine/partial.py" line-rate="0"><lines>{lines}'
        "</lines></class></classes></package></packages></coverage>",
    )

    summary = module.summarize(report)

    assert "| `engine/partial.py` | 30 | 50.0% |" in summary


@pytest.mark.filesystem
def test_main_returns_zero_and_prints_markdown(tmp_path, capsys):
    module = _load_script()
    report = _write_report(
        tmp_path / "coverage.xml",
        '<coverage line-rate="0.5" branch-rate="0.25"><packages/></coverage>',
    )

    exit_code = module.main(["coverage_summary.py", str(report)])

    captured = capsys.readouterr()
    assert exit_code == 0
    assert captured.out.startswith("## Python coverage")
    assert "**50.0%**" in captured.out
    assert "| module | lines | covered |" in captured.out


@pytest.mark.filesystem
def test_main_uses_the_configured_default_report(tmp_path, monkeypatch, capsys):
    module = _load_script()
    (tmp_path / "build").mkdir()
    _write_report(
        tmp_path / "build" / "coverage.xml",
        '<coverage line-rate="1" branch-rate="1"><packages/></coverage>',
    )
    monkeypatch.chdir(tmp_path)

    exit_code = module.main(["coverage_summary.py"])

    captured = capsys.readouterr()
    assert exit_code == 0
    assert "**100.0%**" in captured.out


@pytest.mark.filesystem
def test_main_reports_a_missing_report_on_stderr(tmp_path, monkeypatch, capsys):
    module = _load_script()
    monkeypatch.chdir(tmp_path)

    exit_code = module.main(["coverage_summary.py"])

    captured = capsys.readouterr()
    assert exit_code == 1
    assert captured.out == ""
    assert "coverage report not found" in captured.err
    assert "build" in captured.err.replace("\\", "/")
