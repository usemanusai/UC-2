"""Generate crates/uc-kernel/src/heuristics_data.rs from engine/kernel/heuristics.py.

Parsing the Python literals with ``ast`` guarantees byte-identical selector and
error-pattern coverage in the Rust port; hand transcription is what drops entries.
"""

from __future__ import annotations

import ast
import pathlib

SOURCE = pathlib.Path("engine/kernel/heuristics.py")
TARGET = pathlib.Path("rust/crates/uc-kernel/src/heuristics_data.rs")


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
        lines.append(f"    (")
        lines.append(f"        {rust_string(key)},")
        lines.append("        &[")
        for value in values:
            lines.append(f"            {rust_string(value)},")
        lines.append("        ],")
        lines.append("    ),")
    lines.append("];")
    return "\n".join(lines)


def main() -> None:
    tree = ast.parse(SOURCE.read_text(encoding="utf-8"))
    tables: dict[str, dict[str, list[str]]] = {}
    for node in tree.body:
        if not isinstance(node, ast.Assign) or len(node.targets) != 1:
            continue
        target = node.targets[0]
        if not isinstance(target, ast.Name):
            continue
        if not isinstance(node.value, ast.Dict):
            continue
        table: dict[str, list[str]] = {}
        for key_node, value_node in zip(node.value.keys, node.value.values):
            if not isinstance(key_node, ast.Constant) or not isinstance(key_node.value, str):
                continue
            if not isinstance(value_node, ast.List):
                continue
            entries: list[str] = []
            for element in value_node.elts:
                if isinstance(element, ast.Constant) and isinstance(element.value, str):
                    entries.append(element.value)
                else:
                    raise SystemExit(f"non-string literal in {target.id}")
            table[key_node.value] = entries
        tables[target.id] = table

    expected = {
        "_HEURISTIC_SELECTORS": "HEURISTIC_SELECTORS",
        "_ERROR_TEXT_PATTERNS": "ERROR_TEXT_PATTERNS",
        "_ERROR_CSS_SELECTORS": "ERROR_CSS_SELECTORS",
    }
    missing = set(expected) - set(tables)
    if missing:
        raise SystemExit(f"missing tables in heuristics.py: {sorted(missing)}")

    parts = [
        "//! Heuristic selector and error-signal corpus.",
        "//!",
        "//! Generated from `engine/kernel/heuristics.py`; every selector and",
        "//! multi-language detection string is preserved verbatim.",
        "",
        emit_map(
            expected["_HEURISTIC_SELECTORS"],
            tables["_HEURISTIC_SELECTORS"],
            "Explicit login-field selectors grouped by field role.",
        ),
        "",
        emit_map(
            expected["_ERROR_TEXT_PATTERNS"],
            tables["_ERROR_TEXT_PATTERNS"],
            "Multi-language error text patterns grouped by failure category.",
        ),
        "",
        emit_map(
            expected["_ERROR_CSS_SELECTORS"],
            tables["_ERROR_CSS_SELECTORS"],
            "Error-message container selectors grouped by failure category.",
        ),
        "",
    ]
    TARGET.write_text("\n".join(parts), encoding="utf-8")
    counts = {name: (len(table), sum(len(v) for v in table.values())) for name, table in tables.items()}
    print("generated", TARGET, counts)


if __name__ == "__main__":
    main()
