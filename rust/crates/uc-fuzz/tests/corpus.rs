//! Runs the mutation harness on stable Rust so `cargo test --workspace` proves
//! the parsers survive a few thousand mutated inputs, not only the seeds.
//!
//! libFuzzer explores far more of the space (`rust/fuzz/README.md`), but it
//! needs a nightly toolchain and only runs on demand; this test is the part that
//! runs on every push, so the round count is tuned to keep the four suites in
//! the low tens of seconds.

use uc_fuzz::{
    exercise_config, exercise_discovery, exercise_html, exercise_selector, mutate, Rng,
    CONFIG_SEEDS, DISCOVERY_SEEDS, HTML_SEEDS, SELECTOR_SEEDS,
};

/// Mutations derived from each seed, per parser.
const ROUNDS: usize = 96;

/// The LoliScript/SilverBullet parsers regex over the whole document, so their
/// mutations cost more than the other three parsers put together.
const CONFIG_ROUNDS: usize = 16;

fn run(exercise: fn(&str), seeds: &[&str], salt: u64, rounds: usize) {
    for (index, seed) in seeds.iter().enumerate() {
        exercise(seed);
        let mut rng = Rng::new(salt ^ (index as u64 + 1));
        for round in 0..rounds {
            let mutated = mutate(seed, seeds, &mut rng);
            exercise(&mutated);
            // Every few rounds, feed the previous mutation back in so the corpus
            // walks away from its seeds instead of orbiting them.
            if round % 16 == 15 {
                let twice = mutate(&mutated, seeds, &mut rng);
                exercise(&twice);
            }
        }
    }
}

#[test]
fn selectors_survive_mutated_input() {
    run(exercise_selector, SELECTOR_SEEDS, 0x5E1EC7, ROUNDS);
}

#[test]
fn configs_survive_mutated_input() {
    run(exercise_config, CONFIG_SEEDS, 0xC0F1, CONFIG_ROUNDS);
}

#[test]
fn discovery_documents_survive_mutated_input() {
    run(exercise_discovery, DISCOVERY_SEEDS, 0xD15C, ROUNDS);
}

#[test]
fn html_survives_mutated_input() {
    run(exercise_html, HTML_SEEDS, 0x47B, ROUNDS);
}

#[test]
fn deeply_nested_html_does_not_overflow_the_stack() {
    let depth = uc_browser::locators::MAX_DOM_DEPTH * 8;
    let html = "<div>".repeat(depth);
    exercise_html(&html);
    let closed = format!("{html}{}", "</div>".repeat(depth));
    exercise_html(&closed);
}
