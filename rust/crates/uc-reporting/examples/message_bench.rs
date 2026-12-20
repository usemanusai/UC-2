//! Message-composition benchmark.
//!
//! Replaces `benchmark_message_concat.py`, which timed a 1000-key capture map
//! through both composition shapes to prove the join form wins. The Rust
//! composer already uses the joined form, so this measures the real function
//! over the same workload instead of comparing two local copies.
//!
//! The reference used `timeit`; this uses `std::time::Instant` so the workspace
//! gains no criterion dependency for a 38-line script. Run it with
//! `cargo run --release --example message_bench -p uc-reporting`.

use std::time::Instant;

use uc_reporting::compose_valid_account_message;

/// Capture-map size the Python benchmark used.
const CAPTURE_KEYS: usize = 1_000;

/// Iteration count the Python benchmark used.
const ITERATIONS: usize = 10_000;

fn main() {
    let captured: Vec<(String, String)> = (0..CAPTURE_KEYS)
        .map(|index| (format!("key_{index}"), format!("value_{index}")))
        .collect();
    let email = "test@example.com";
    let password = "password123";

    // One call first, so the measurement is not dominated by first-call costs.
    let expected = compose_valid_account_message(email, password, &captured);

    let start = Instant::now();
    let mut bytes = 0usize;
    for _ in 0..ITERATIONS {
        bytes += compose_valid_account_message(email, password, &captured).len();
    }
    let elapsed = start.elapsed();

    let per_iteration = bytes / ITERATIONS;
    assert_eq!(
        per_iteration,
        expected.len(),
        "composition must be deterministic"
    );

    println!("capture keys : {CAPTURE_KEYS}");
    println!("iterations   : {ITERATIONS}");
    println!("message bytes: {per_iteration}");
    println!("total        : {:.5}s", elapsed.as_secs_f64());
    println!(
        "per call     : {:.3} us",
        elapsed.as_secs_f64() * 1e6 / ITERATIONS as f64
    );
}
