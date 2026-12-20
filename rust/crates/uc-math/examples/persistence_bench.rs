//! Vietoris–Rips persistence benchmark.
//!
//! Phase 11 asks for a benchmark on the homology that `uc tda` computes. The
//! point cloud is generated deterministically so runs are comparable:
//!
//! ```text
//! cargo run --release --example persistence_bench -p uc-math -- 200
//! ```

use std::time::Instant;

use uc_math::tda::compute_persistence_homology;

/// Deterministic pseudo-random cloud on a circle with radial jitter.
fn cloud(count: usize) -> Vec<Vec<f64>> {
    let mut state: u64 = 0x2545_f491_4f6c_dd1d;
    let mut next = || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state >> 11) as f64 / (1u64 << 53) as f64
    };
    (0..count)
        .map(|index| {
            let angle = std::f64::consts::TAU * index as f64 / count as f64;
            let radius = 1.0 + 0.05 * next();
            vec![radius * angle.cos(), radius * angle.sin()]
        })
        .collect()
}

fn main() {
    let count: usize = std::env::args()
        .nth(1)
        .and_then(|arg| arg.parse().ok())
        .unwrap_or(200);
    let points = cloud(count);

    let start = Instant::now();
    let pairs = compute_persistence_homology(&points, 2.0).expect("persistence");
    let elapsed = start.elapsed();

    let mut finite: Vec<f64> = pairs
        .iter()
        .filter(|(_, (_, death))| death.is_finite())
        .map(|(_, (birth, death))| death - birth)
        .collect();
    finite.sort_by(|left, right| right.total_cmp(left));

    println!("points        : {count}");
    println!("pairs         : {}", pairs.len());
    println!("finite pairs  : {}", finite.len());
    if let Some(longest) = finite.first() {
        println!("longest bar   : {longest:.6}");
    }
    println!("total         : {:.4}s", elapsed.as_secs_f64());
    if count > 0 {
        println!(
            "per point     : {:.3} ms",
            elapsed.as_secs_f64() * 1e3 / count as f64
        );
    }
}
