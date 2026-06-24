# engine/tests/test_persona_generator.py
import sys
import os
import unittest

# Ensure the project root is in the path
project_root = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
if project_root not in sys.path:
    sys.path.insert(0, project_root)

from engine.personas.persona_generator import StealthPersonaGenerator
from engine.integrations.openrouter_integration import OpenRouterIntegration

class TestStealthPersonaGenerator(unittest.TestCase):
    
    def test_keys_exist(self):
        """Assert all comprehensive biometric keys are correctly structured."""
        persona = StealthPersonaGenerator.generate()
        
        required_keys = [
            "type", "name", "backstory", "wpm", "hesitation", 
            "curve_offset", "scroll_aggressiveness", "overshoot_probability", 
            "mistake_rate", "focus_slips", "reading_delay_multiplier", "mouse_style",
            "keystroke_dynamics", "mouse_dynamics", "cognitive_latencies"
        ]
        
        for key in required_keys:
            self.assertIn(key, persona, f"Missing key: {key}")
            
        # Check sub-structures
        self.assertIn("dwell_time_range", persona["keystroke_dynamics"])
        self.assertIn("flight_time_range", persona["keystroke_dynamics"])
        self.assertIn("error_correction_delay", persona["keystroke_dynamics"])
        
        self.assertIn("jerk_minimization_factor", persona["mouse_dynamics"])
        self.assertIn("micro_tremor_amplitude", persona["mouse_dynamics"])
        self.assertIn("submovement_count", persona["mouse_dynamics"])
        
        self.assertIn("focus_to_type_delay", persona["cognitive_latencies"])
        self.assertIn("post_completion_pause", persona["cognitive_latencies"])

    def test_values_within_bounds(self):
        """Assert that generated parameters fall within biological/physical bounds."""
        for _ in range(20):
            p = StealthPersonaGenerator.generate()
            self.assertTrue(25 <= p["wpm"] <= 120, f"WPM out of bounds: {p['wpm']}")
            self.assertTrue(0.01 <= p["hesitation"] <= 0.35, f"Hesitation out of bounds: {p['hesitation']}")
            self.assertTrue(20 <= p["curve_offset"] <= 300, f"Offset out of bounds: {p['curve_offset']}")
            self.assertTrue(0.05 <= p["scroll_aggressiveness"] <= 0.98, f"Scroll out of bounds: {p['scroll_aggressiveness']}")
            self.assertTrue(0.005 <= p["mistake_rate"] <= 0.18, f"Mistake rate out of bounds: {p['mistake_rate']}")
            self.assertTrue(0.002 <= p["focus_slips"] <= 0.20, f"Focus slips out of bounds: {p['focus_slips']}")
            
            # Sub-ranges
            dwell_min, dwell_max = p["keystroke_dynamics"]["dwell_time_range"]
            self.assertTrue(dwell_min < dwell_max)
            self.assertTrue(30 <= dwell_min <= 200)
            
            flight_min, flight_max = p["keystroke_dynamics"]["flight_time_range"]
            self.assertTrue(flight_min < flight_max)

    def test_uniqueness(self):
        """Assert successive generations result in unique personas."""
        personas = [StealthPersonaGenerator.generate() for _ in range(5)]
        
        # Check that names and backstories are different
        names = [p["name"] for p in personas]
        backstories = [p["backstory"] for p in personas]
        wpms = [p["wpm"] for p in personas]
        
        # There should be variety
        self.assertTrue(len(set(names)) > 1, "Names are not unique")
        self.assertTrue(len(set(backstories)) > 1, "Backstories are not unique")

    def test_openrouter_integration_wrapper(self):
        """Assert the integration wrapper delegates and runs fine."""
        integration = OpenRouterIntegration(api_keys=["test-key"])
        persona = integration.generate_stealth_persona_sync()
        self.assertIsNotNone(persona)
        self.assertIn("wpm", persona)

if __name__ == "__main__":
    unittest.main()
