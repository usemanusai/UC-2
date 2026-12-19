//! Human behavioural persona synthesis.
//!
//! Port of `engine/personas/persona_generator.py`. Every persona couples a
//! plausible identity and backstory to biomechanical parameters drawn from
//! circadian alertness, a temperament pool, and the selected pointing device:
//! words-per-minute, hesitation, curve offset, scroll aggressiveness,
//! overshoot probability, mistake rate, focus slips, reading pace, keystroke
//! dwell/flight envelopes, mouse tremor, submovement counts, and cognitive
//! latencies.
//!
//! Sampling mirrors the Python distributions: `random.betavariate` for typing
//! speed and scrolling, `random.lognormvariate` for hesitation, mistakes, and
//! dwell time, `random.gauss` for the curve offset, and `random.uniform`
//! everywhere else.

pub mod generator;

pub use generator::{synthesize_backstory, Persona, StealthPersonaGenerator};
