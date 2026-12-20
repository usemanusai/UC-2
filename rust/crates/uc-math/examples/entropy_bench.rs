//! Structural-entropy scan benchmark.
//!
//! Phase 11 asks for a benchmark on the scan that `run_entropy_check.py` drove
//! over a whole project. Point it at any Python tree:
//!
//! ```text
//! cargo run --release --example entropy_bench -p uc-math -- ../..
//! ```

use std::time::Instant;

use uc_math::entropy::StructuralEntropyMonitor;

fn main() {
    let root = std::env::args().nth(1).unwrap_or_else(|| ".".to_string());
    let root = std::path::PathBuf::from(root);
    if !root.exists() {
        eprintln!("{} does not exist", root.display());
        std::process::exit(1);
    }

    // A first pass warms the file cache so the measurement is the scan itself.
    let warm = StructuralEntropyMonitor::new(&root).scan_project();
    let first = Instant::now();
    let scan = StructuralEntropyMonitor::new(&root).scan_project();
    let elapsed = first.elapsed();

    assert_eq!(
        scan.files_count, warm.files_count,
        "a rescan must see the same files"
    );
    assert_eq!(
        scan.cbo_scores.len(),
        warm.cbo_scores.len(),
        "a rescan must score the same files"
    );

    println!("root        : {}", root.display());
    println!("files       : {}", scan.files_count);
    println!("scored      : {}", scan.cbo_scores.len());
    println!("mean AICC   : {:.6}", scan.mean_aicc);
    println!("mean CDE    : {:.6}", scan.mean_cde);
    println!("alerts      : {}", scan.refactoring_alerts.len());
    println!("total       : {:.4}s", elapsed.as_secs_f64());
    if scan.files_count > 0 {
        println!(
            "per file    : {:.3} ms",
            elapsed.as_secs_f64() * 1e3 / scan.files_count as f64
        );
    }
}
