"""Render a coverage.xml report as a Markdown summary for a CI job page.

Usage: python scripts/coverage_summary.py [build/coverage.xml]
"""

from __future__ import annotations

import sys
import xml.etree.ElementTree as ET
from pathlib import Path

DEFAULT_REPORT = Path("build") / "coverage.xml"
MIN_STATEMENTS = 20
WORST_COUNT = 15


def _rate(element: ET.Element, name: str) -> float:
    return float(element.get(name) or 0.0)


def summarize(report_path: Path) -> str:
    root = ET.parse(report_path).getroot()
    line_rate = _rate(root, "line-rate") * 100
    branch_rate = _rate(root, "branch-rate") * 100

    files: list[tuple[float, float, str]] = []
    for class_element in root.iter("class"):
        filename = class_element.get("filename") or ""
        statements = 0
        covered = 0
        for line in class_element.iter("line"):
            statements += 1
            if int(line.get("hits") or 0) > 0:
                covered += 1
        if statements < MIN_STATEMENTS:
            continue
        files.append((covered / statements * 100, statements, filename))

    files.sort(key=lambda entry: (entry[0], -entry[1]))

    lines = [
        "## Python coverage",
        "",
        f"- line: **{line_rate:.1f}%**",
        f"- branch: **{branch_rate:.1f}%**",
        "",
        f"### Weakest {WORST_COUNT} modules",
        "",
        "| module | lines | covered |",
        "| --- | --- | --- |",
    ]
    for percent, statements, filename in files[:WORST_COUNT]:
        lines.append(f"| `{filename}` | {statements} | {percent:.1f}% |")
    lines.append("")
    return "\n".join(lines)


def main(argv: list[str]) -> int:
    report = Path(argv[1]) if len(argv) > 1 else DEFAULT_REPORT
    if not report.is_file():
        print(f"coverage report not found: {report}", file=sys.stderr)
        return 1
    sys.stdout.write(summarize(report))
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv))
