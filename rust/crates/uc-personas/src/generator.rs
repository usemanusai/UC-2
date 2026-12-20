//! Persona generation with circadian and biomechanical modelling.

use chrono::{Local, Timelike};
use rand::rngs::StdRng;
use rand::{Rng, SeedableRng};
use rand_distr::{Distribution, LogNormal, Normal};
use serde::{Deserialize, Serialize};

/// Keystroke envelope emitted with every persona, in milliseconds.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KeystrokeDynamics {
    /// Inclusive dwell-time range `[min, max]`.
    pub dwell_time_range: (i64, i64),
    /// Inclusive inter-key flight-time range `[min, max]`.
    pub flight_time_range: (i64, i64),
    /// Pause before correcting a mistake.
    pub error_correction_delay: i64,
}

/// Mouse movement dynamics emitted with every persona.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MouseDynamics {
    /// Easing strength; higher values produce more calculated trajectories.
    pub jerk_minimization_factor: f64,
    /// Sub-pixel micro-tremor amplitude.
    pub micro_tremor_amplitude: f64,
    /// Ballistic phase plus corrective pulses.
    pub submovement_count: i64,
}

/// Cognitive latency envelopes emitted with every persona, in seconds.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CognitiveLatencies {
    /// Delay between focusing an input and the first keystroke.
    pub focus_to_type_delay: f64,
    /// Pause between finishing input and submitting.
    pub post_completion_pause: f64,
}

/// A fully populated behavioural persona.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Persona {
    /// Temperament label (`impatient_rushed`, `precise_meticulous`, ...).
    #[serde(rename = "type")]
    pub temperament: String,
    /// Display name.
    pub name: String,
    /// Natural-language backstory.
    pub backstory: String,
    /// Words per minute, clamped to 25..=120.
    pub wpm: i64,
    /// Pause factor between 0.01 and 0.35.
    pub hesitation: f64,
    /// Maximum cursor curve offset in pixels, 20..=300.
    pub curve_offset: i64,
    /// Scroll aggressiveness between 0.05 and 0.98.
    pub scroll_aggressiveness: f64,
    /// Overshoot probability between 0.01 and 0.50.
    pub overshoot_probability: f64,
    /// Typing mistake rate between 0.005 and 0.18.
    pub mistake_rate: f64,
    /// Focus-slip probability between 0.002 and 0.20.
    pub focus_slips: f64,
    /// Reading pace multiplier.
    pub reading_delay_multiplier: f64,
    /// Mouse trajectory style.
    pub mouse_style: String,
    /// Keystroke timings.
    pub keystroke_dynamics: KeystrokeDynamics,
    /// Mouse kinematics.
    pub mouse_dynamics: MouseDynamics,
    /// Reaction latencies.
    pub cognitive_latencies: CognitiveLatencies,
}

/// Pointing device profiles, each with its own jitter and overshoot budget.
#[derive(Debug, Clone, Copy)]
pub struct DeviceType {
    /// Human-readable device name embedded in the backstory.
    pub device_type: &'static str,
    /// Minimum micro-tremor amplitude.
    pub jitter_min: f64,
    /// Maximum micro-tremor amplitude.
    pub jitter_max: f64,
    /// Baseline overshoot probability.
    pub overshoot_base: f64,
    /// Multiplier applied to the sampled curve offset.
    pub offset_scale: f64,
    /// Default trajectory style for this device.
    pub style: &'static str,
}

/// Typing/attention temperament.
#[derive(Debug, Clone, Copy)]
pub struct Temperament {
    /// Label used as the persona `type`.
    pub label: &'static str,
    /// Inclusive WPM bounds.
    pub wpm_bounds: (i64, i64),
    /// Typing mistake multiplier.
    pub error_scale: f64,
    /// Pause multiplier.
    pub hesitation_scale: f64,
    /// Overshoot multiplier.
    pub overshoot_scale: f64,
    /// Focus-slip multiplier.
    pub focus_slip_scale: f64,
    /// Inclusive reading multiplier bounds.
    pub reading_multiplier_bounds: (f64, f64),
    /// Trajectory style applied for this temperament.
    pub style_override: &'static str,
}

/// Persona generator entry points.
pub struct StealthPersonaGenerator;

impl StealthPersonaGenerator {
    /// First names used for identity selection.
    pub const FIRST_NAMES: [&'static str; 47] = [
        "James",
        "Mary",
        "John",
        "Patricia",
        "Robert",
        "Jennifer",
        "Michael",
        "Elizabeth",
        "William",
        "Linda",
        "David",
        "Richard",
        "Barbara",
        "Joseph",
        "Susan",
        "Thomas",
        "Jessica",
        "Charles",
        "Sarah",
        "Christopher",
        "Karen",
        "Daniel",
        "Nancy",
        "Matthew",
        "Lisa",
        "Anthony",
        "Betty",
        "Mark",
        "Margaret",
        "Donald",
        "Sandra",
        "Steven",
        "Ashley",
        "Paul",
        "Kimberly",
        "Andrew",
        "Emily",
        "Joshua",
        "Donna",
        "Kenneth",
        "Michelle",
        "Kevin",
        "Carol",
        "Brian",
        "Amanda",
        "George",
        "Dorothy",
    ];

    /// Last names used for identity selection.
    pub const LAST_NAMES: [&'static str; 40] = [
        "Smith",
        "Johnson",
        "Williams",
        "Brown",
        "Jones",
        "Garcia",
        "Miller",
        "Davis",
        "Rodriguez",
        "Martinez",
        "Hernandez",
        "Lopez",
        "Gonzalez",
        "Wilson",
        "Anderson",
        "Thomas",
        "Taylor",
        "Moore",
        "Jackson",
        "Martin",
        "Lee",
        "Perez",
        "Thompson",
        "White",
        "Harris",
        "Sanchez",
        "Clark",
        "Ramirez",
        "Lewis",
        "Robinson",
        "Walker",
        "Young",
        "Allen",
        "King",
        "Wright",
        "Scott",
        "Torres",
        "Nguyen",
        "Hill",
        "Flores",
    ];

    /// Professions used for identity selection.
    pub const PROFESSIONS: [&'static str; 15] = [
        "Accountant",
        "Software Engineer",
        "Retired School Teacher",
        "University Student",
        "Office Assistant",
        "Data Entry Operator",
        "Sales Associate",
        "Customer Support Rep",
        "Graphic Designer",
        "Freelance Writer",
        "Financial Analyst",
        "Cybersecurity Auditor",
        "Logistics Coordinator",
        "Research Analyst",
        "Administrative Partner",
    ];

    /// Pointing-device profiles.
    pub const DEVICE_TYPES: [DeviceType; 4] = [
        DeviceType {
            device_type: "Optical Mouse",
            jitter_min: 0.5,
            jitter_max: 1.2,
            overshoot_base: 0.08,
            offset_scale: 1.0,
            style: "linear_hasty",
        },
        DeviceType {
            device_type: "Laptop Trackpad",
            jitter_min: 1.2,
            jitter_max: 3.0,
            overshoot_base: 0.22,
            offset_scale: 1.8,
            style: "parabolic_careful",
        },
        DeviceType {
            device_type: "Precision Gaming Mouse",
            jitter_min: 0.2,
            jitter_max: 0.7,
            overshoot_base: 0.04,
            offset_scale: 0.8,
            style: "linear_hasty",
        },
        DeviceType {
            device_type: "Ergonomic Vertical Mouse",
            jitter_min: 0.8,
            jitter_max: 1.8,
            overshoot_base: 0.15,
            offset_scale: 1.3,
            style: "trembling_slow",
        },
    ];

    /// Cognitive temperaments.
    pub const COGNITIVE_TEMPERAMENTS: [Temperament; 4] = [
        Temperament {
            label: "impatient_rushed",
            wpm_bounds: (85, 115),
            error_scale: 1.6,
            hesitation_scale: 0.5,
            overshoot_scale: 1.5,
            focus_slip_scale: 0.4,
            reading_multiplier_bounds: (0.4, 0.75),
            style_override: "linear_hasty",
        },
        Temperament {
            label: "precise_meticulous",
            wpm_bounds: (45, 65),
            error_scale: 0.2,
            hesitation_scale: 1.3,
            overshoot_scale: 0.4,
            focus_slip_scale: 0.2,
            reading_multiplier_bounds: (1.4, 2.2),
            style_override: "parabolic_careful",
        },
        Temperament {
            label: "sleepy_fatigued",
            wpm_bounds: (30, 48),
            error_scale: 2.2,
            hesitation_scale: 2.1,
            overshoot_scale: 1.2,
            focus_slip_scale: 1.8,
            reading_multiplier_bounds: (1.6, 2.8),
            style_override: "trembling_slow",
        },
        Temperament {
            label: "distracted_casual",
            wpm_bounds: (55, 78),
            error_scale: 0.9,
            hesitation_scale: 1.5,
            overshoot_scale: 0.9,
            focus_slip_scale: 2.4,
            reading_multiplier_bounds: (1.1, 1.9),
            style_override: "erratic_jittery",
        },
    ];

    /// Generate a persona for the current local hour of the machine clock.
    pub fn generate() -> Persona {
        let hour = Local::now().hour();
        let mut rng = rand::rng();
        Self::generate_at(hour, &mut rng)
    }

    /// Generate a reproducible persona from `seed` using the current local hour.
    pub fn generate_seeded_now(seed: u64) -> Persona {
        Self::generate_seeded(seed, Local::now().hour())
    }

    /// Generate a persona for an explicit local `hour` with fresh entropy.
    pub fn generate_for_hour(hour: u32) -> Persona {
        let mut rng = rand::rng();
        Self::generate_at(hour, &mut rng)
    }

    /// Generate a reproducible persona from `seed`, fixed at `hour`.
    pub fn generate_seeded(seed: u64, hour: u32) -> Persona {
        let mut rng = StdRng::seed_from_u64(seed);
        Self::generate_at(hour, &mut rng)
    }

    /// Generate a persona for an explicit local `hour` (0..=23).
    pub fn generate_at<R: Rng + ?Sized>(hour: u32, rng: &mut R) -> Persona {
        let now_hour = hour % 24;
        let circadian_alertness = circadian_alertness(now_hour, rng);

        let first_name = pick(&Self::FIRST_NAMES, rng);
        let last_name = pick(&Self::LAST_NAMES, rng);
        let profession = pick(&Self::PROFESSIONS, rng);
        let device = pick(&Self::DEVICE_TYPES, rng);

        let temperament_index = if circadian_alertness < 0.70 {
            // Late-night runs skew towards the "sleepy_fatigued" temperament.
            let index = rng.random_range(0..6);
            if index >= 4 {
                2
            } else {
                index
            }
        } else {
            rng.random_range(0..Self::COGNITIVE_TEMPERAMENTS.len())
        };
        let temperament = &Self::COGNITIVE_TEMPERAMENTS[temperament_index];

        let backstory = synthesize_backstory(
            first_name,
            last_name,
            profession,
            temperament.label,
            device.device_type,
            now_hour,
        );

        let (wpm_low, wpm_high) = temperament.wpm_bounds;
        let wpm_beta = beta_variate(2.5, 2.5, rng);
        let base_wpm = wpm_low as f64 + (wpm_high - wpm_low) as f64 * wpm_beta;
        let wpm = ((base_wpm * (0.85 + 0.15 * circadian_alertness)) as i64).clamp(25, 120);

        let base_hesitation = lognormal(-2.7, 0.55, rng);
        let hesitation = round_to(
            (base_hesitation * temperament.hesitation_scale * (1.5 - 0.5 * circadian_alertness))
                .clamp(0.01, 0.35),
            4,
        );

        let offset_base = gauss(100.0, 30.0, rng);
        let curve_multiplier = if temperament.label == "distracted_casual" {
            1.3
        } else {
            1.0
        };
        let curve_offset =
            ((offset_base * device.offset_scale * curve_multiplier) as i64).clamp(20, 300);

        let scroll_beta = beta_variate(2.0, 2.0, rng);
        let mut scroll_aggressiveness = 0.1 + 0.85 * scroll_beta;
        if temperament.label == "impatient_rushed" {
            scroll_aggressiveness *= 1.25;
        } else if temperament.label == "sleepy_fatigued" {
            scroll_aggressiveness *= 0.65;
        }
        let scroll_aggressiveness = round_to(scroll_aggressiveness.clamp(0.05, 0.98), 3);

        let overshoot_prob =
            device.overshoot_base * temperament.overshoot_scale * uniform(0.8, 1.2, rng);
        let overshoot_probability = round_to(overshoot_prob.clamp(0.01, 0.50), 3);

        let mistake_log = lognormal(-3.2, 0.6, rng);
        let mistake_rate =
            mistake_log * temperament.error_scale * (1.4 - 0.4 * circadian_alertness);
        let mistake_rate = round_to(mistake_rate.clamp(0.005, 0.18), 4);

        let focus_slip_prob = uniform(0.01, 0.06, rng) * temperament.focus_slip_scale;
        let focus_slips = round_to(focus_slip_prob.clamp(0.002, 0.20), 4);

        let (reading_low, reading_high) = temperament.reading_multiplier_bounds;
        let reading_delay_multiplier = round_to(
            uniform(reading_low, reading_high, rng) * (1.4 - 0.4 * circadian_alertness),
            2,
        );

        let dwell_base = lognormal(4.45, 0.25, rng);
        let dwell_min = (dwell_base * 0.7) as i64;
        let dwell_max = (dwell_base * 1.4) as i64;

        let target_char_interval = 60000.0 / (wpm as f64 * 5.0);
        let flight_base = (target_char_interval - ((dwell_min + dwell_max) as f64 / 2.0)).max(40.0);
        let flight_min = (flight_base * uniform(0.6, 0.8, rng)) as i64;
        let flight_max = (flight_base * uniform(1.2, 1.6, rng)) as i64;

        let error_correction_delay =
            (uniform(320.0, 780.0, rng) * (1.3 - 0.3 * circadian_alertness)) as i64;

        let jerk_minimization_factor = round_to(uniform(0.5, 0.95, rng), 3);
        let micro_tremor_amplitude =
            round_to(uniform(device.jitter_min, device.jitter_max, rng), 2);

        let submovement_count = if curve_offset > 120 || temperament.label == "precise_meticulous" {
            rng.random_range(2..=3)
        } else {
            1
        };

        let focus_to_type_delay = round_to(
            uniform(0.18, 0.75, rng)
                * temperament.hesitation_scale
                * (1.3 - 0.3 * circadian_alertness),
            3,
        );
        let post_completion_pause = round_to(
            uniform(0.40, 1.60, rng)
                * temperament.hesitation_scale
                * (1.4 - 0.4 * circadian_alertness),
            3,
        );

        Persona {
            temperament: temperament.label.to_string(),
            name: format!("{first_name} {last_name}"),
            backstory,
            wpm,
            hesitation,
            curve_offset,
            scroll_aggressiveness,
            overshoot_probability,
            mistake_rate,
            focus_slips,
            reading_delay_multiplier,
            mouse_style: temperament.style_override.to_string(),
            keystroke_dynamics: KeystrokeDynamics {
                dwell_time_range: (dwell_min, dwell_max),
                flight_time_range: (flight_min, flight_max),
                error_correction_delay,
            },
            mouse_dynamics: MouseDynamics {
                jerk_minimization_factor,
                micro_tremor_amplitude,
                submovement_count,
            },
            cognitive_latencies: CognitiveLatencies {
                focus_to_type_delay,
                post_completion_pause,
            },
        }
    }
}

/// Compose the natural-language backstory for a persona.
pub fn synthesize_backstory(
    first_name: &str,
    last_name: &str,
    profession: &str,
    temperament: &str,
    device: &str,
    hour: u32,
) -> String {
    let time_desc = if !(5..22).contains(&hour) {
        "late at night"
    } else if (5..9).contains(&hour) {
        "during early morning hours"
    } else {
        "in the middle of the workday"
    };

    let device_context = if device.contains("Trackpad") {
        "using a sensitive laptop trackpad while sitting on a couch"
    } else if device.contains("Precision") {
        "operating on a clean desktop setup with a high-resolution optical gaming sensor"
    } else if device.contains("Vertical") {
        "using an ergonomic mouse to prevent wrist fatigue"
    } else {
        "using a standard optical desk mouse"
    };

    let temp_desc = match temperament {
        "impatient_rushed" => "is in a major rush, typing quickly, ignoring minor interface feedback, and trying to breeze through steps as fast as possible",
        "precise_meticulous" => "is extremely deliberate, double-checks every input value, moves the cursor carefully, and shows highly disciplined coordination",
        "sleepy_fatigued" => "is visibly tired, showing slower reaction times, dragging the cursor with heavy acceleration, and pausing frequently between inputs",
        _ => "is casually browsing with moderate concentration, occasionally getting distracted or pausing to read unrelated page sections",
    };

    format!(
        "{first_name} {last_name} ({profession}) is working {time_desc}, {device_context}. {first_name} {temp_desc}."
    )
}

/// Circadian alertness for a local hour, sampled in the same bands as Python.
fn circadian_alertness<R: Rng + ?Sized>(hour: u32, rng: &mut R) -> f64 {
    match hour {
        0..=5 => uniform(0.45, 0.65, rng),
        6..=8 => uniform(0.75, 0.85, rng),
        9..=12 => uniform(1.05, 1.20, rng),
        13..=15 => uniform(0.85, 0.98, rng),
        16..=19 => uniform(1.00, 1.15, rng),
        _ => uniform(0.70, 0.85, rng),
    }
}

fn pick<T: Copy, R: Rng + ?Sized>(items: &[T], rng: &mut R) -> T {
    items[rng.random_range(0..items.len())]
}

fn uniform<R: Rng + ?Sized>(low: f64, high: f64, rng: &mut R) -> f64 {
    low + (high - low) * rng.random::<f64>()
}

fn gauss<R: Rng + ?Sized>(mean: f64, std_dev: f64, rng: &mut R) -> f64 {
    Normal::new(mean, std_dev)
        .expect("normal distribution parameters are constants")
        .sample(rng)
}

fn lognormal<R: Rng + ?Sized>(mean: f64, sigma: f64, rng: &mut R) -> f64 {
    LogNormal::new(mean, sigma)
        .expect("log-normal distribution parameters are constants")
        .sample(rng)
}

/// Beta variate sampled as `X / (X + Y)` with `X, Y ~ Gamma(shape, 1)`.
///
/// Equivalent to CPython's `random.betavariate`, which uses the same ratio of
/// gamma variates.
fn beta_variate<R: Rng + ?Sized>(alpha: f64, beta: f64, rng: &mut R) -> f64 {
    let x = gamma_variate(alpha, rng);
    let y = gamma_variate(beta, rng);
    if x + y == 0.0 {
        0.5
    } else {
        x / (x + y)
    }
}

/// Gamma variate via the Marsaglia–Tsang squeeze, valid for shape >= 1.
///
/// Shapes below 1 use the standard boost `Gamma(a) = Gamma(a + 1) * U^(1/a)`.
fn gamma_variate<R: Rng + ?Sized>(shape: f64, rng: &mut R) -> f64 {
    if shape < 1.0 {
        let u = rng.random::<f64>().max(f64::MIN_POSITIVE);
        return gamma_variate(shape + 1.0, rng) * u.powf(1.0 / shape);
    }
    let d = shape - 1.0 / 3.0;
    let c = 1.0 / (9.0 * d).sqrt();
    loop {
        let x = gauss(0.0, 1.0, rng);
        let v = (1.0 + c * x).powi(3);
        if v <= 0.0 {
            continue;
        }
        let u: f64 = rng.random();
        if u < 1.0 - 0.0331 * x.powi(4) {
            return d * v;
        }
        if u.ln() < 0.5 * x * x + d * (1.0 - v + v.ln()) {
            return d * v;
        }
    }
}

fn round_to(value: f64, digits: u32) -> f64 {
    let factor = 10f64.powi(digits as i32);
    (value * factor).round_ties_even() / factor
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seeded_personas_are_reproducible() {
        let first = StealthPersonaGenerator::generate_seeded(42, 23);
        let second = StealthPersonaGenerator::generate_seeded(42, 23);
        assert_eq!(first, second);
    }

    #[test]
    fn different_seeds_produce_different_personas() {
        let first = StealthPersonaGenerator::generate_seeded(1, 10);
        let second = StealthPersonaGenerator::generate_seeded(2, 10);
        assert_ne!(first, second);
    }

    #[test]
    fn values_stay_inside_python_clamps() {
        for seed in 0..500 {
            let persona = StealthPersonaGenerator::generate_seeded(seed, (seed % 24) as u32);
            assert!((25..=120).contains(&persona.wpm), "wpm {}", persona.wpm);
            assert!(
                (0.01..=0.35).contains(&persona.hesitation),
                "hesitation {}",
                persona.hesitation
            );
            assert!(
                (20..=300).contains(&persona.curve_offset),
                "offset {}",
                persona.curve_offset
            );
            assert!(
                (0.05..=0.98).contains(&persona.scroll_aggressiveness),
                "scroll {}",
                persona.scroll_aggressiveness
            );
            assert!(
                (0.01..=0.50).contains(&persona.overshoot_probability),
                "overshoot {}",
                persona.overshoot_probability
            );
            assert!((0.005..=0.18).contains(&persona.mistake_rate));
            assert!((0.002..=0.20).contains(&persona.focus_slips));
            assert!(persona.reading_delay_multiplier >= 0.36);
            assert!((1..=3).contains(&persona.mouse_dynamics.submovement_count));
            assert!(persona.keystroke_dynamics.dwell_time_range.0 > 0);
            assert!(
                persona.keystroke_dynamics.dwell_time_range.0
                    <= persona.keystroke_dynamics.dwell_time_range.1
            );
            assert!(
                persona.keystroke_dynamics.flight_time_range.0
                    <= persona.keystroke_dynamics.flight_time_range.1
            );
            assert!(persona.keystroke_dynamics.flight_time_range.0 >= 24);
            assert!(!persona.backstory.is_empty());
            assert!(persona.name.split(' ').count() >= 2);
        }
    }

    #[test]
    fn serializes_with_python_key_names_and_tuple_arrays() {
        let persona = StealthPersonaGenerator::generate_seeded(7, 12);
        let value = serde_json::to_value(&persona).expect("serialize");
        assert!(value.get("type").is_some());
        assert!(value.get("temperament").is_none());
        let dwell = value["keystroke_dynamics"]["dwell_time_range"]
            .as_array()
            .expect("tuple serialized as array");
        assert_eq!(dwell.len(), 2);
        assert!(value["mouse_dynamics"]["submovement_count"].is_number());
        assert!(value["cognitive_latencies"]["focus_to_type_delay"].is_number());
    }

    #[test]
    fn backstory_uses_hour_and_device_cues() {
        let night = synthesize_backstory(
            "Alex",
            "Kim",
            "Software Engineer",
            "sleepy_fatigued",
            "Laptop Trackpad",
            23,
        );
        assert!(night.starts_with("Alex Kim (Software Engineer) is working late at night,"));
        assert!(night.contains("sensitive laptop trackpad"));
        assert!(night.contains("visibly tired"));

        let morning = synthesize_backstory(
            "Dana",
            "Lee",
            "Accountant",
            "precise_meticulous",
            "Ergonomic Vertical Mouse",
            7,
        );
        assert!(morning.contains("during early morning hours"));
        assert!(morning.contains("ergonomic mouse"));
        assert!(morning.contains("extremely deliberate"));

        let workday = synthesize_backstory(
            "Sam",
            "Pop",
            "Sales Associate",
            "distracted_casual",
            "Optical Mouse",
            14,
        );
        assert!(workday.contains("in the middle of the workday"));
        assert!(workday.contains("standard optical desk mouse"));
        assert!(workday.contains("casually browsing"));
    }

    #[test]
    fn late_night_hours_skew_alertness_low() {
        let mut rng = StdRng::seed_from_u64(99);
        for _ in 0..200 {
            let alertness = circadian_alertness(3, &mut rng);
            assert!((0.45..=0.65).contains(&alertness));
        }
        for _ in 0..200 {
            let alertness = circadian_alertness(10, &mut rng);
            assert!((1.05..=1.20).contains(&alertness));
        }
    }

    #[test]
    fn beta_variate_stays_in_unit_interval() {
        let mut rng = StdRng::seed_from_u64(11);
        for _ in 0..2000 {
            let sample = beta_variate(2.5, 2.5, &mut rng);
            assert!((0.0..=1.0).contains(&sample));
        }
    }
}
