#!/usr/bin/env python3
"""Render the Rust mirror of the personality catalogue.

``engine/personas/personalities.py`` is the single source of truth; this script
emits ``rust/crates/uc-personas/src/personalities.rs`` from it. Run with
``--check`` to fail when the checked-in Rust file has drifted.
"""

from __future__ import annotations

import argparse
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
if str(ROOT) not in sys.path:
    sys.path.insert(0, str(ROOT))

from engine.personas.personalities import PERSONALITIES, TRAIT_KEYS  # noqa: E402

TARGET = ROOT / "rust" / "crates" / "uc-personas" / "src" / "personalities.rs"

TRAIT_DOCS = {
    "wpm": "Typing speed multiplier.",
    "hesitation": "Pause multiplier.",
    "error": "Typing mistake multiplier.",
    "overshoot": "Cursor overshoot multiplier.",
    "focus_slip": "Focus-slip multiplier.",
    "reading": "Reading pace multiplier.",
    "scroll": "Scroll aggressiveness multiplier.",
    "curve": "Cursor curve-offset multiplier.",
    "tremor": "Micro-tremor multiplier.",
    "jerk": "Jerk-minimisation multiplier.",
    "submovement": "Delta on the ballistic/corrective pulse count.",
}

HEADER = """//! Catalogue of named user personalities.
//!
//! Generated from `engine/personas/personalities.py` by
//! `scripts/generate_personalities_rs.py`. Edit the Python module and re-run
//! the script rather than editing this file.

use serde::{Deserialize, Serialize};

/// Trait multipliers applied to the sampled behavioural parameters.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct PersonalityTraits {
{traits}
}

/// One named personality archetype.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Personality {
    /// Stable snake_case identifier.
    pub id: &'static str,
    /// Human-readable display name.
    pub label: &'static str,
    /// Temperament label the archetype builds on.
    pub temperament: &'static str,
    /// Pointing device the archetype uses.
    pub device: &'static str,
    /// Profession quoted in the backstory.
    pub profession: &'static str,
    /// Habit appended to the backstory.
    pub habit: &'static str,
    /// Behavioural multipliers.
    pub traits: PersonalityTraits,
}

/// Every catalogue entry, in declaration order.
pub static PERSONALITIES: [Personality; {count}] = [
"""


def _float(value: float) -> str:
    text = repr(float(value))
    return text


def render() -> str:
    trait_fields = "\n".join(
        f"    /// {TRAIT_DOCS[key]}\n    pub {key}: {'i64' if key == 'submovement' else 'f64'},"
        for key in TRAIT_KEYS
    )
    parts = [HEADER.replace("{traits}", trait_fields).replace("{count}", str(len(PERSONALITIES)))]
    for entry in PERSONALITIES:
        traits = entry["traits"]
        trait_lines = "\n".join(
            f"            {key}: {int(traits[key]) if key == 'submovement' else _float(traits[key])},"
            for key in TRAIT_KEYS
        )
        parts.append(
            "    Personality {\n"
            f'        id: "{entry["id"]}",\n'
            f'        label: "{entry["label"]}",\n'
            f'        temperament: "{entry["temperament"]}",\n'
            f'        device: "{entry["device"]}",\n'
            f'        profession: "{entry["profession"]}",\n'
            f'        habit: "{entry["habit"]}",\n'
            "        traits: PersonalityTraits {\n"
            f"{trait_lines}\n"
            "        },\n"
            "    },\n"
        )
    parts.append("];\n")
    return "".join(parts)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true", help="fail when the Rust file is stale")
    args = parser.parse_args()

    rendered = render()
    if args.check:
        current = TARGET.read_text(encoding="utf-8") if TARGET.exists() else ""
        if current != rendered:
            print(f"{TARGET} is stale; run scripts/generate_personalities_rs.py", file=sys.stderr)
            return 1
        print(f"{TARGET} is up to date ({len(PERSONALITIES)} personalities)")
        return 0

    TARGET.parent.mkdir(parents=True, exist_ok=True)
    TARGET.write_text(rendered, encoding="utf-8", newline="\n")
    print(f"wrote {TARGET} ({len(PERSONALITIES)} personalities)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
