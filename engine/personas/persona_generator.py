# engine/personas/persona_generator.py
import random
import datetime
import math
from typing import Dict, Any

class StealthPersonaGenerator:
    """
    Generates highly comprehensive, hybrid mathematical and humanized biological
    personas in 2026. Avoids repetitive profiles by utilizing high-entropy
    randomization, circadian rhythm variations, statistical distributions, and
    biomechanical dynamics.
    """

    FIRST_NAMES = [
        "James", "Mary", "John", "Patricia", "Robert", "Jennifer", "Michael", "Elizabeth",
        "William", "Linda", "David", "Richard", "Barbara", "Joseph", "Susan",
        "Thomas", "Jessica", "Charles", "Sarah", "Christopher", "Karen", "Daniel", "Nancy",
        "Matthew", "Lisa", "Anthony", "Betty", "Mark", "Margaret", "Donald", "Sandra",
        "Steven", "Ashley", "Paul", "Kimberly", "Andrew", "Emily", "Joshua", "Donna",
        "Kenneth", "Michelle", "Kevin", "Carol", "Brian", "Amanda", "George", "Dorothy"
    ]

    LAST_NAMES = [
        "Smith", "Johnson", "Williams", "Brown", "Jones", "Garcia", "Miller", "Davis",
        "Rodriguez", "Martinez", "Hernandez", "Lopez", "Gonzalez", "Wilson", "Anderson",
        "Thomas", "Taylor", "Moore", "Jackson", "Martin", "Lee", "Perez", "Thompson",
        "White", "Harris", "Sanchez", "Clark", "Ramirez", "Lewis", "Robinson", "Walker",
        "Young", "Allen", "King", "Wright", "Scott", "Torres", "Nguyen", "Hill", "Flores"
    ]

    PROFESSIONS = [
        "Accountant", "Software Engineer", "Retired School Teacher", "University Student",
        "Office Assistant", "Data Entry Operator", "Sales Associate", "Customer Support Rep",
        "Graphic Designer", "Freelance Writer", "Financial Analyst", "Cybersecurity Auditor",
        "Logistics Coordinator", "Research Analyst", "Administrative Partner"
    ]

    DEVICE_TYPES = [
        {"type": "Optical Mouse", "jitter_min": 0.5, "jitter_max": 1.2, "overshoot_base": 0.08, "offset_scale": 1.0, "style": "linear_hasty"},
        {"type": "Laptop Trackpad", "jitter_min": 1.2, "jitter_max": 3.0, "overshoot_base": 0.22, "offset_scale": 1.8, "style": "parabolic_careful"},
        {"type": "Precision Gaming Mouse", "jitter_min": 0.2, "jitter_max": 0.7, "overshoot_base": 0.04, "offset_scale": 0.8, "style": "linear_hasty"},
        {"type": "Ergonomic Vertical Mouse", "jitter_min": 0.8, "jitter_max": 1.8, "overshoot_base": 0.15, "offset_scale": 1.3, "style": "trembling_slow"}
    ]

    COGNITIVE_TEMPERAMENTS = [
        {
            "label": "impatient_rushed",
            "wpm_bounds": (85, 115),
            "error_scale": 1.6,
            "hesitation_scale": 0.5,
            "overshoot_scale": 1.5,
            "focus_slip_scale": 0.4,
            "reading_multiplier_bounds": (0.4, 0.75),
            "style_override": "linear_hasty"
        },
        {
            "label": "precise_meticulous",
            "wpm_bounds": (45, 65),
            "error_scale": 0.2,
            "hesitation_scale": 1.3,
            "overshoot_scale": 0.4,
            "focus_slip_scale": 0.2,
            "reading_multiplier_bounds": (1.4, 2.2),
            "style_override": "parabolic_careful"
        },
        {
            "label": "sleepy_fatigued",
            "wpm_bounds": (30, 48),
            "error_scale": 2.2,
            "hesitation_scale": 2.1,
            "overshoot_scale": 1.2,
            "focus_slip_scale": 1.8,
            "reading_multiplier_bounds": (1.6, 2.8),
            "style_override": "trembling_slow"
        },
        {
            "label": "distracted_casual",
            "wpm_bounds": (55, 78),
            "error_scale": 0.9,
            "hesitation_scale": 1.5,
            "overshoot_scale": 0.9,
            "focus_slip_scale": 2.4,
            "reading_multiplier_bounds": (1.1, 1.9),
            "style_override": "erratic_jittery"
        }
    ]

    @classmethod
    def generate(cls) -> Dict[str, Any]:
        """
        Main entrypoint. Generates a fully populated, randomized but biological hybrid persona.
        """
        # 1. Circadian Factor calculation based on hour of local time
        now_hour = datetime.datetime.now().hour
        # Alertness peaks around 10:00-12:00 and 15:00-17:00; drops sharply at night (01:00-05:00)
        circadian_alertness = 1.0
        if 0 <= now_hour < 6:
            # Sleepy/fatigued skew
            circadian_alertness = random.uniform(0.45, 0.65)
        elif 6 <= now_hour < 9:
            circadian_alertness = random.uniform(0.75, 0.85)
        elif 9 <= now_hour < 13:
            circadian_alertness = random.uniform(1.05, 1.20)
        elif 13 <= now_hour < 16:
            circadian_alertness = random.uniform(0.85, 0.98) # post-lunch dip
        elif 16 <= now_hour < 20:
            circadian_alertness = random.uniform(1.00, 1.15)
        else: # 20:00 - 24:00
            circadian_alertness = random.uniform(0.70, 0.85)

        # 2. Select basic identity & device details
        first_name = random.choice(cls.FIRST_NAMES)
        last_name = random.choice(cls.LAST_NAMES)
        profession = random.choice(cls.PROFESSIONS)
        device = random.choice(cls.DEVICE_TYPES)
        
        # Scale baseline selection using local hour alertness
        if circadian_alertness < 0.70:
            # Higher probability of assigning "sleepy_fatigued" temperament late at night
            temperaments_pool = cls.COGNITIVE_TEMPERAMENTS + [cls.COGNITIVE_TEMPERAMENTS[2]] * 2
        else:
            temperaments_pool = cls.COGNITIVE_TEMPERAMENTS
        temp = random.choice(temperaments_pool)

        # 3. Dynamic Backstory Synthesis
        backstory = cls._synthesize_backstory(first_name, last_name, profession, temp["label"], device["type"], now_hour)

        # 4. Statistical parameters mapping via mathematical distributions
        # WPM: Skewed Beta distribution mapped to temperament bounds, scaled by circadian alertness
        wpm_low, wpm_high = temp["wpm_bounds"]
        wpm_beta = random.betavariate(2.5, 2.5) # symmetrical shape centered around 0.5
        base_wpm = wpm_low + (wpm_high - wpm_low) * wpm_beta
        wpm = int(base_wpm * (0.85 + 0.15 * circadian_alertness))
        wpm = max(25, min(120, wpm)) # keep within reasonable physical boundaries

        # Hesitation Factor: Log-Normal distribution skewed towards short pauses with occasional large outliers
        base_hes = random.lognormvariate(-2.7, 0.55) # yields mostly 0.04-0.12 range
        hesitation = base_hes * temp["hesitation_scale"] * (1.5 - 0.5 * circadian_alertness)
        hesitation = round(max(0.01, min(0.35, hesitation)), 4)

        # Mouse Curve Offset (px)
        offset_base = random.gauss(100.0, 30.0) # Normal distribution centered on 100px
        curve_offset = int(offset_base * device["offset_scale"] * (1.3 if temp["label"] == "distracted_casual" else 1.0))
        curve_offset = max(20, min(300, curve_offset))

        # Scroll Aggressiveness
        scroll_beta = random.betavariate(2.0, 2.0)
        scroll_aggressiveness = 0.1 + 0.85 * scroll_beta
        if temp["label"] == "impatient_rushed":
            scroll_aggressiveness *= 1.25
        elif temp["label"] == "sleepy_fatigued":
            scroll_aggressiveness *= 0.65
        scroll_aggressiveness = round(max(0.05, min(0.98, scroll_aggressiveness)), 3)

        # Overshoot Probability
        overshoot_prob = device["overshoot_base"] * temp["overshoot_scale"] * random.uniform(0.8, 1.2)
        overshoot_probability = round(max(0.01, min(0.50, overshoot_prob)), 3)

        # Typing Mistake Rate
        mistake_log = random.lognormvariate(-3.2, 0.6) # mostly 0.02 - 0.06
        mistake_rate = mistake_log * temp["error_scale"] * (1.4 - 0.4 * circadian_alertness)
        mistake_rate = round(max(0.005, min(0.18, mistake_rate)), 4)

        # Focus Slips Probability
        focus_slip_prob = random.uniform(0.01, 0.06) * temp["focus_slip_scale"]
        focus_slips = round(max(0.002, min(0.20, focus_slip_prob)), 4)

        # Reading Delay Multiplier (Pacing factor)
        rm_low, rm_high = temp["reading_multiplier_bounds"]
        reading_delay_multiplier = round(random.uniform(rm_low, rm_high) * (1.4 - 0.4 * circadian_alertness), 2)

        # 5. Keystroke Dynamics metrics (in milliseconds)
        # Dwell time distribution (Hold down duration, usually 50-140ms for humans)
        dwell_base = random.lognormvariate(4.45, 0.25) # center is around e^4.45 ~ 85ms
        dwell_min = int(dwell_base * 0.7)
        dwell_max = int(dwell_base * 1.4)

        # Flight time (Interval between keys)
        target_char_interval = 60000.0 / (wpm * 5.0)
        flight_base = target_char_interval - ((dwell_min + dwell_max) / 2.0)
        flight_base = max(40.0, flight_base)
        
        # Flight variations
        flight_min = int(flight_base * random.uniform(0.6, 0.8))
        flight_max = int(flight_base * random.uniform(1.2, 1.6))

        # Error correction delay: Pause before correcting a mistake
        error_correction_delay = int(random.uniform(320.0, 780.0) * (1.3 - 0.3 * circadian_alertness))

        # 6. Mouse Dynamics and Movement Kinematics
        # Jerk minimization factor: higher values mean more calculated trajectory Easing
        jerk_minimization_factor = round(random.uniform(0.5, 0.95), 3)

        # Human biological micro-tremor amplitude (sub-pixel mouse jitter)
        micro_tremor_amplitude = round(random.uniform(device["jitter_min"], device["jitter_max"]), 2)

        # Submovement count: ballistic phase + guided corrective pulses
        submovement_count = 1
        if curve_offset > 120 or temp["label"] == "precise_meticulous":
            submovement_count = random.randint(2, 3)
        elif temp["label"] == "impatient_rushed":
            submovement_count = 1

        # 7. Cognitive Latency Envelopes (in seconds)
        # Focus to type delay: Time to react after focusing input
        focus_to_type_delay = round(random.uniform(0.18, 0.75) * temp["hesitation_scale"] * (1.3 - 0.3 * circadian_alertness), 3)

        # Post completion pause: Pause before submitting
        post_completion_pause = round(random.uniform(0.40, 1.60) * temp["hesitation_scale"] * (1.4 - 0.4 * circadian_alertness), 3)

        # Select mouse style
        mouse_style = temp.get("style_override", device["style"])

        return {
            "type": temp["label"],
            "name": f"{first_name} {last_name}",
            "backstory": backstory,
            "wpm": wpm,
            "hesitation": hesitation,
            "curve_offset": curve_offset,
            "scroll_aggressiveness": scroll_aggressiveness,
            "overshoot_probability": overshoot_probability,
            "mistake_rate": mistake_rate,
            "focus_slips": focus_slips,
            "reading_delay_multiplier": reading_delay_multiplier,
            "mouse_style": mouse_style,
            "keystroke_dynamics": {
                "dwell_time_range": (dwell_min, dwell_max),
                "flight_time_range": (flight_min, flight_max),
                "error_correction_delay": error_correction_delay
            },
            "mouse_dynamics": {
                "jerk_minimization_factor": jerk_minimization_factor,
                "micro_tremor_amplitude": micro_tremor_amplitude,
                "submovement_count": submovement_count
            },
            "cognitive_latencies": {
                "focus_to_type_delay": focus_to_type_delay,
                "post_completion_pause": post_completion_pause
            }
        }

    @classmethod
    def _synthesize_backstory(cls, first_name: str, last_name: str, profession: str, temperament: str, device: str, hour: int) -> str:
        """Helper to generate a realistic natural text backstory representing the human user."""
        time_desc = "late at night" if (22 <= hour or hour < 5) else "during early morning hours" if (5 <= hour < 9) else "in the middle of the workday"
        
        device_context = ""
        if "Trackpad" in device:
            device_context = "using a sensitive laptop trackpad while sitting on a couch"
        elif "Precision" in device:
            device_context = "operating on a clean desktop setup with a high-resolution optical gaming sensor"
        elif "Vertical" in device:
            device_context = "using an ergonomic mouse to prevent wrist fatigue"
        else:
            device_context = "using a standard optical desk mouse"

        temp_desc = ""
        if temperament == "impatient_rushed":
            temp_desc = "is in a major rush, typing quickly, ignoring minor interface feedback, and trying to breeze through steps as fast as possible"
        elif temperament == "precise_meticulous":
            temp_desc = "is extremely deliberate, double-checks every input value, moves the cursor carefully, and shows highly disciplined coordination"
        elif temperament == "sleepy_fatigued":
            temp_desc = "is visibly tired, showing slower reaction times, dragging the cursor with heavy acceleration, and pausing frequently between inputs"
        else:
            temp_desc = "is casually browsing with moderate concentration, occasionally getting distracted or pausing to read unrelated page sections"

        return f"{first_name} {last_name} ({profession}) is working {time_desc}, {device_context}. {first_name} {temp_desc}."
