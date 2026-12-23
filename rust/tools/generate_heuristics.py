"""Generate crates/uc-kernel/src/heuristics_data.rs from engine/kernel/heuristics.py.

The Python tables are the single source of truth. Importing them — rather than
re-typing the entries or re-parsing the literals — guarantees byte-identical
coverage in the Rust port, including corpora that are composed from
vocabularies at import time.
"""

from __future__ import annotations

import pathlib
import sys

ROOT = pathlib.Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT))

from engine.kernel.heuristics import (  # noqa: E402
    _ERROR_CSS_SELECTORS,
    _ERROR_TEXT_PATTERNS,
    _HEURISTIC_SELECTORS,
)

TARGET = ROOT / "rust/crates/uc-kernel/src/heuristics_data.rs"


def rust_string(value: str) -> str:
    escaped = (
        value.replace("\\", "\\\\")
        .replace('"', '\\"')
        .replace("\n", "\\n")
        .replace("\r", "\\r")
        .replace("\t", "\\t")
    )
    return f'"{escaped}"'


def emit_map(name: str, table: dict[str, list[str]], doc: str) -> str:
    lines = [f"/// {doc}", f"pub static {name}: &[(&str, &[&str])] = &["]
    for key, values in table.items():
        lines.append("    (")
        lines.append(f"        {rust_string(key)},")
        lines.append("        &[")
        for value in values:
            lines.append(f"            {rust_string(value)},")
        lines.append("        ],")
        lines.append("    ),")
    lines.append("];")
    return "\n".join(lines)


def main() -> None:
    tables = {
        "_HEURISTIC_SELECTORS": _HEURISTIC_SELECTORS,
        "_ERROR_TEXT_PATTERNS": _ERROR_TEXT_PATTERNS,
        "_ERROR_CSS_SELECTORS": _ERROR_CSS_SELECTORS,
    }

    parts = [
        "//! Heuristic selector and error-signal corpus.",
        "//!",
        "//! Generated from `engine/kernel/heuristics.py`; every selector and",
        "//! multi-language detection string is preserved verbatim.",
        "",
        emit_map(
            "HEURISTIC_SELECTORS",
            tables["_HEURISTIC_SELECTORS"],
            "Explicit login-field selectors grouped by field role.",
        ),
        "",
        emit_map(
            "ERROR_TEXT_PATTERNS",
            tables["_ERROR_TEXT_PATTERNS"],
            "Multi-language error text patterns grouped by failure category.",
        ),
        "",
        emit_map(
            "ERROR_CSS_SELECTORS",
            tables["_ERROR_CSS_SELECTORS"],
            "Error-message container selectors grouped by failure category.",
        ),
        "",
    ]
    TARGET.write_text("\n".join(parts), encoding="utf-8")
    counts = {
        name: (len(table), sum(len(values) for values in table.values()))
        for name, table in tables.items()
    }
    print("generated", TARGET, counts)


if __name__ == "__main__":
    main()
