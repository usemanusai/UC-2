# tests/engine/personas/test_personalities.py
import importlib.util
import os
import sys
import unittest
from pathlib import Path

project_root = Path(__file__).resolve().parents[3]
if str(project_root) not in sys.path:
    sys.path.insert(0, str(project_root))

from engine.personas.persona_generator import StealthPersonaGenerator
from engine.personas.personalities import (
    DEVICES,
    PERSONALITIES,
    TEMPERAMENTS,
    TRAIT_BOUNDS,
    TRAIT_KEYS,
    personality_by_id,
    personality_ids,
    validate_catalogue,
)


def _load_codegen():
    script = project_root / "scripts" / "generate_personalities_rs.py"
    spec = importlib.util.spec_from_file_location("generate_personalities_rs", script)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


class TestPersonalityCatalogue(unittest.TestCase):

    def test_catalogue_holds_two_hundred_entries(self):
        self.assertEqual(len(PERSONALITIES), 200)
        self.assertEqual(len(personality_ids()), 200)

    def test_catalogue_is_sound(self):
        self.assertEqual(validate_catalogue(), [])

    def test_ids_and_labels_are_unique(self):
        self.assertEqual(len({entry["id"] for entry in PERSONALITIES}), 200)
        self.assertEqual(len({entry["label"] for entry in PERSONALITIES}), 200)

    def test_every_temperament_is_represented(self):
        counts = {temperament: 0 for temperament in TEMPERAMENTS}
        for entry in PERSONALITIES:
            counts[entry["temperament"]] += 1
        self.assertEqual(set(counts), set(TEMPERAMENTS))
        for temperament, count in counts.items():
            self.assertEqual(count, 50, f"{temperament} has {count} entries")

    def test_every_device_is_represented(self):
        devices = {entry["device"] for entry in PERSONALITIES}
        self.assertEqual(devices, set(DEVICES))

    def test_traits_stay_inside_their_bounds(self):
        for entry in PERSONALITIES:
            self.assertEqual(set(entry["traits"]), set(TRAIT_KEYS))
            for key, value in entry["traits"].items():
                low, high = TRAIT_BOUNDS[key]
                self.assertTrue(low <= value <= high, f"{entry['id']}: {key}={value}")

    def test_unknown_trait_is_rejected(self):
        from engine.personas.personalities import _p

        with self.assertRaises(ValueError):
            _p("x", "X", "impatient_rushed", "Optical Mouse", "Tester", "tests", nope=1.0)

    def test_lookup_helpers(self):
        self.assertEqual(personality_by_id("night_shift_nurse")["label"], "Night-Shift Nurse")
        with self.assertRaises(KeyError):
            personality_by_id("not_a_personality")

    def test_generator_exposes_the_catalogue(self):
        self.assertEqual(len(StealthPersonaGenerator.personalities()), 200)
        self.assertEqual(StealthPersonaGenerator.personality("watchmaker")["label"], "Watchmaker")

    def test_personalities_returns_copies(self):
        snapshot = StealthPersonaGenerator.personalities()
        snapshot[0]["label"] = "Mutated"
        snapshot[0]["traits"]["wpm"] = 99.0
        self.assertNotEqual(PERSONALITIES[0]["label"], "Mutated")
        self.assertNotEqual(PERSONALITIES[0]["traits"]["wpm"], 99.0)


class TestPersonalityGeneration(unittest.TestCase):

    def test_every_personality_generates_inside_the_clamps(self):
        for index, entry in enumerate(PERSONALITIES):
            persona = StealthPersonaGenerator.generate_seeded(index, index % 24, entry["id"])
            self.assertEqual(persona["personality"]["id"], entry["id"])
            self.assertEqual(persona["type"], entry["temperament"])
            self.assertIn(entry["habit"], persona["backstory"])
            self.assertIn(entry["profession"], persona["backstory"])
            self.assertTrue(25 <= persona["wpm"] <= 120, entry["id"])
            self.assertTrue(0.01 <= persona["hesitation"] <= 0.35, entry["id"])
            self.assertTrue(20 <= persona["curve_offset"] <= 300, entry["id"])
            self.assertTrue(0.05 <= persona["scroll_aggressiveness"] <= 0.98, entry["id"])
            self.assertTrue(0.01 <= persona["overshoot_probability"] <= 0.50, entry["id"])
            self.assertTrue(0.005 <= persona["mistake_rate"] <= 0.18, entry["id"])
            self.assertTrue(0.002 <= persona["focus_slips"] <= 0.20, entry["id"])
            self.assertTrue(1 <= persona["mouse_dynamics"]["submovement_count"] <= 3, entry["id"])
            dwell_min, dwell_max = persona["keystroke_dynamics"]["dwell_time_range"]
            flight_min, flight_max = persona["keystroke_dynamics"]["flight_time_range"]
            self.assertLess(dwell_min, dwell_max, entry["id"])
            self.assertLess(flight_min, flight_max, entry["id"])

    def test_pinned_personas_are_reproducible(self):
        first = StealthPersonaGenerator.generate_seeded(11, 21, "night_shift_nurse")
        second = StealthPersonaGenerator.generate_seeded(11, 21, "night_shift_nurse")
        self.assertEqual(first, second)
        self.assertEqual(first["personality"]["label"], "Night-Shift Nurse")

    def test_unknown_personality_is_rejected(self):
        with self.assertRaises(KeyError):
            StealthPersonaGenerator.generate(personality_id="not_a_personality")

    def test_unpinned_generation_draws_from_the_catalogue(self):
        seen = {
            StealthPersonaGenerator.generate_seeded(seed, 12)["personality"]["id"]
            for seed in range(200)
        }
        self.assertGreater(len(seen), 100)
        self.assertTrue(seen.issubset(set(personality_ids())))

    def test_night_hours_favour_tired_personalities(self):
        night = [
            StealthPersonaGenerator.generate_seeded(seed, 3)["type"]
            for seed in range(400)
        ]
        day = [
            StealthPersonaGenerator.generate_seeded(seed, 10)["type"]
            for seed in range(400)
        ]
        night_share = night.count("sleepy_fatigued") / len(night)
        day_share = day.count("sleepy_fatigued") / len(day)
        self.assertGreater(night_share, 0.40)
        self.assertLess(day_share, 0.35)

    def test_personality_block_is_serialisable(self):
        import json

        persona = StealthPersonaGenerator.generate_seeded(3, 9, "forensic_accountant")
        payload = json.loads(json.dumps(persona))
        self.assertEqual(payload["personality"]["id"], "forensic_accountant")
        self.assertEqual(payload["personality"]["label"], "Forensic Accountant")
        self.assertTrue(payload["personality"]["habit"])


class TestRustMirror(unittest.TestCase):

    def test_rust_catalogue_matches_the_python_source(self):
        codegen = _load_codegen()
        rendered = codegen.render()
        on_disk = codegen.TARGET.read_text(encoding="utf-8")
        self.assertEqual(
            on_disk,
            rendered,
            "rust/crates/uc-personas/src/personalities.rs is stale; "
            "run scripts/generate_personalities_rs.py",
        )

    def test_rust_catalogue_contains_every_id(self):
        codegen = _load_codegen()
        source = codegen.TARGET.read_text(encoding="utf-8")
        for entry in PERSONALITIES:
            self.assertIn(f'id: "{entry["id"]}"', source)
            self.assertIn(f'label: "{entry["label"]}"', source)


if __name__ == "__main__":
    unittest.main()
