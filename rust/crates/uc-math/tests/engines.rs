//! Numerical engine tests.

use std::collections::HashMap;

use rand::rngs::StdRng;
use rand::Rng;
use rand::SeedableRng;
use uc_math::entropy::{
    calculate_aicc, calculate_js_divergence, calculate_kl_divergence, calculate_renyi_entropy,
    calculate_tsallis_entropy, is_probability_distribution, vectorize_profile,
    verify_fingerprint_entropy,
};
use uc_math::langevin::{
    bubble_sort_swaps, compute_bubble_entropy, generate_fbm, FleMotorControl, PathParams,
};
use uc_math::probability::{dirichlet_sample, js_divergence, kl_divergence, normalise};
use uc_math::scheduler::DomainCircuitBreaker;
use uc_math::state::{ClockOrder, LockFreeStateDb, Mg1QueueMonitor, VectorClock};
use uc_math::tda::{
    compute_persistence_homology, compute_tmd, wasserstein_distance, zss_tree_edit_distance,
    DomNode, ElementBox, TreeNode,
};
use uc_math::verification::{ActionVerifier, UiAction};

#[test]
fn aicc_matches_shannon_normalisation() {
    let dir = tempfile_dir();
    let path = dir.join("sample.py");
    // Two equally frequent characters: H = 1 bit, len = 4.
    std::fs::write(&path, "aabb").unwrap();
    let value = calculate_aicc(&path);
    let expected = 1.0 / (5.0f64).log2();
    assert!((value - expected).abs() < 1e-12, "{value} != {expected}");
}

#[test]
fn aicc_of_empty_file_is_zero() {
    let dir = tempfile_dir();
    let path = dir.join("empty.py");
    std::fs::write(&path, "").unwrap();
    assert_eq!(calculate_aicc(&path), 0.0);
}

#[test]
fn divergences_behave_on_identical_distributions() {
    let p = vec![0.2, 0.3, 0.5];
    assert!(calculate_kl_divergence(&p, &p).abs() < 1e-9);
    assert!(calculate_js_divergence(&p, &p).abs() < 1e-9);
    let q = vec![0.5, 0.3, 0.2];
    assert!(calculate_js_divergence(&p, &q) > 0.0);
    assert!((js_divergence(&p, &q) - calculate_js_divergence(&p, &q)).abs() < 1e-12);
    assert!((kl_divergence(&p, &q) - calculate_kl_divergence(&p, &q)).abs() < 1e-12);
}

#[test]
fn tsallis_limit_is_shannon() {
    let p = vec![0.25, 0.25, 0.25, 0.25];
    let shannon = -(4.0 * 0.25 * 0.25f64.ln());
    assert!((calculate_tsallis_entropy(&p, 1.0) - shannon).abs() < 1e-12);
    let renyi = calculate_renyi_entropy(&p, 1.0);
    assert!((renyi - 2.0).abs() < 1e-12);
}

#[test]
fn vectorize_profile_is_normalised_and_stable() {
    let mut features: HashMap<String, serde_json::Value> = HashMap::new();
    features.insert("ua".into(), serde_json::Value::String("Mozilla/5.0".into()));
    features.insert("cpu".into(), serde_json::Value::from(8));
    let vector = vectorize_profile(&features, 50);
    assert_eq!(vector.len(), 50);
    assert!(is_probability_distribution(&vector));
    let again = vectorize_profile(&features, 50);
    assert_eq!(vector, again);
}

#[test]
fn fingerprint_entropy_threshold_is_respected() {
    let mut features: HashMap<String, serde_json::Value> = HashMap::new();
    features.insert("screen".into(), serde_json::Value::from("1920x1080"));
    features.insert("cores".into(), serde_json::Value::from(16));
    let (valid_same, divergence_same) = verify_fingerprint_entropy(&features, &features, 0.5);
    assert!(valid_same);
    assert!(divergence_same.abs() < 1e-9);

    let mut other: HashMap<String, serde_json::Value> = HashMap::new();
    other.insert("screen".into(), serde_json::Value::from("800x600"));
    other.insert("cores".into(), serde_json::Value::from(2));
    let (_, divergence_other) = verify_fingerprint_entropy(&features, &other, 0.5);
    assert!(divergence_other >= 0.0);
}

#[test]
fn dirichlet_samples_are_distributions() {
    let mut rng = StdRng::seed_from_u64(7);
    let sample = dirichlet_sample(&mut rng, 50);
    assert_eq!(sample.len(), 50);
    assert!(is_probability_distribution(&sample));
    let mut copy = sample.clone();
    normalise(&mut copy);
    assert!((copy.iter().sum::<f64>() - 1.0).abs() < 1e-12);
}

#[test]
fn bubble_sort_swaps_counts_inversions() {
    assert_eq!(bubble_sort_swaps(&[3.0, 2.0, 1.0]), 3);
    assert_eq!(bubble_sort_swaps(&[1.0, 2.0, 3.0]), 0);
    assert_eq!(bubble_sort_swaps(&[2.0, 1.0, 3.0]), 1);
}

#[test]
fn bubble_entropy_is_finite_for_noise() {
    let mut rng = StdRng::seed_from_u64(3);
    let series: Vec<f64> = (0..200).map(|_| rng.random::<f64>()).collect();
    let entropy = compute_bubble_entropy(&series, 2);
    assert!(entropy.is_finite());
    assert!(entropy.abs() < 10.0, "entropy {entropy}");
}

#[test]
fn fbm_starts_at_zero_and_has_requested_length() {
    let mut rng = StdRng::seed_from_u64(11);
    let path = generate_fbm(64, 0.6, 1.0, &mut rng).unwrap();
    assert_eq!(path.len(), 64);
    assert!((path[0]).abs() < 1e-9);
}

#[test]
fn motor_control_produces_trajectory_of_requested_length() {
    let controller = FleMotorControl::with_seed((0.35, 0.85), 5);
    let trajectory = controller
        .generate_path(&PathParams {
            start: (10.0, 10.0),
            target: (400.0, 300.0),
            steps: 80,
            ..PathParams::default()
        })
        .unwrap();
    assert_eq!(trajectory.len(), 80);
    assert_eq!(trajectory[0], (10.0, 10.0));
}

#[test]
fn vector_clock_ordering() {
    let mut a = VectorClock::new("a");
    a.increment();
    let mut b = VectorClock::new("b");
    b.update(&a.serialize());
    b.increment();
    assert_eq!(
        VectorClock::compare(&a.serialize(), &b.serialize()),
        ClockOrder::ABeforeB
    );
    assert_eq!(
        VectorClock::compare(&b.serialize(), &a.serialize()),
        ClockOrder::BBeforeA
    );
    assert_eq!(
        VectorClock::compare(&a.serialize(), &a.serialize()),
        ClockOrder::Equal
    );

    let mut c = VectorClock::new("c");
    c.increment();
    assert_eq!(
        VectorClock::compare(&a.serialize(), &c.serialize()),
        ClockOrder::Concurrent
    );
}

#[test]
fn mg1_monitor_throttles_under_load() {
    let mut monitor = Mg1QueueMonitor::new(0.8);
    for _ in 0..20 {
        monitor.record_arrival();
        monitor.record_service(std::time::Duration::from_millis(500));
    }
    let delay = monitor.calculate_throttle_delay();
    assert!(delay <= std::time::Duration::from_secs(2));
}

#[test]
fn concurrent_state_db_commits_and_reports_errors() {
    let dir = tempfile_dir();
    let path = dir.join("state.db");
    let mut db = LockFreeStateDb::new(&path).unwrap();
    db.run_concurrent_write(
        |conn| {
            conn.execute_batch(
                "CREATE TABLE IF NOT EXISTS probe (id INTEGER PRIMARY KEY, value TEXT);",
            )
            .map_err(|e| uc_math::MathError::Database(e.to_string()))?;
            conn.execute("INSERT INTO probe (value) VALUES ('ok')", [])
                .map_err(|e| uc_math::MathError::Database(e.to_string()))?;
            Ok(7)
        },
        3,
    )
    .unwrap();

    let count = db
        .run_concurrent_write(
            |conn| {
                let mut statement = conn
                    .prepare("SELECT COUNT(*) FROM probe")
                    .map_err(|e| uc_math::MathError::Database(e.to_string()))?;
                let value: i64 = statement
                    .query_row([], |row| row.get(0))
                    .map_err(|e| uc_math::MathError::Database(e.to_string()))?;
                Ok(value)
            },
            3,
        )
        .unwrap();
    assert_eq!(count, 1);

    let failure: Result<i64, uc_math::MathError> = db.run_concurrent_write(
        |_| {
            Err(uc_math::MathError::Database(
                "permanent failure".to_string(),
            ))
        },
        2,
    );
    assert!(failure.is_err());
}

#[test]
fn circuit_breaker_opens_and_half_opens() {
    let mut breaker = DomainCircuitBreaker::new(3, std::time::Duration::from_millis(10));
    assert!(breaker.can_execute());
    breaker.record_failure();
    breaker.record_failure();
    breaker.record_failure();
    assert!(!breaker.can_execute());
    std::thread::sleep(std::time::Duration::from_millis(20));
    assert!(breaker.can_execute());
}

#[test]
fn persistence_homology_splits_two_clusters() {
    let points = vec![
        vec![0.0, 0.0],
        vec![1.0, 0.0],
        vec![50.0, 50.0],
        vec![51.0, 50.0],
    ];
    let pairs = compute_persistence_homology(&points, 10.0).unwrap();
    let finite: Vec<_> = pairs
        .iter()
        .filter(|(_, (_, death))| death.is_finite())
        .collect();
    assert!(!finite.is_empty());
}

#[test]
fn wasserstein_distance_is_zero_for_identical_diagrams() {
    let diagram = vec![(0.0, 1.0), (0.5, 0.75)];
    let distance = wasserstein_distance(&diagram, &diagram).unwrap();
    assert!(distance.abs() < 1e-9);
    let other = vec![(0.0, 2.0)];
    assert!(wasserstein_distance(&diagram, &other).unwrap() > 0.0);
}

#[test]
fn tmd_barcode_for_chain_tree() {
    let tree = TreeNode {
        id: "root".into(),
        x: 0.0,
        y: 0.0,
        children: vec![TreeNode {
            id: "child".into(),
            x: 0.0,
            y: 0.0,
            children: vec![TreeNode {
                id: "leaf".into(),
                x: 0.0,
                y: 0.0,
                children: Vec::new(),
            }],
        }],
    };
    let barcodes = compute_tmd(&tree);
    assert_eq!(barcodes, vec![(2.0, 0.0)]);
}

#[test]
fn zss_distance_matches_simple_edits() {
    let left = DomNode::new("div", "", vec![DomNode::new("span", "hello", Vec::new())]);
    let right = DomNode::new("div", "", vec![DomNode::new("span", "world", Vec::new())]);
    let distance = zss_tree_edit_distance(&left, &right);
    assert!((distance - 0.5).abs() < 1e-9, "distance {distance}");
    assert_eq!(zss_tree_edit_distance(&left, &left), 0.0);
}

#[test]
fn screen_distance_and_element_boxes() {
    let left = ElementBox {
        x: 0.0,
        y: 0.0,
        width: 10.0,
        height: 10.0,
    };
    let right = ElementBox {
        x: 30.0,
        y: 40.0,
        width: 10.0,
        height: 10.0,
    };
    let distance = uc_math::tda::calculate_screen_distance(&left, &right);
    assert!((distance - 50.0).abs() < 1e-9);
}

#[test]
fn verification_accepts_valid_sequence() {
    let verifier = ActionVerifier::new(1920, 1080);
    let actions = vec![
        UiAction {
            action_type: "type".into(),
            x: 100,
            y: 200,
            width: 300,
            height: 40,
            timestamp: 0,
            text: Some("user@example.com".into()),
            tag: Some("input".into()),
            field: Some("email".into()),
        },
        UiAction {
            action_type: "type".into(),
            x: 100,
            y: 300,
            width: 300,
            height: 40,
            timestamp: 500,
            text: Some("hunter2".into()),
            tag: Some("input".into()),
            field: Some("password".into()),
        },
        UiAction {
            action_type: "submit".into(),
            x: -1,
            y: -1,
            width: 0,
            height: 0,
            timestamp: 1200,
            text: None,
            tag: None,
            field: Some("submit".into()),
        },
    ];
    let report = verifier.verify_sequence(&actions);
    assert!(report.is_valid, "{}", report.message);
}

#[test]
fn verification_rejects_bounds_and_order() {
    let verifier = ActionVerifier::new(1920, 1080);
    let actions = vec![
        UiAction {
            action_type: "type".into(),
            x: 100,
            y: 300,
            width: 300,
            height: 40,
            timestamp: 0,
            text: Some("hunter2".into()),
            tag: Some("input".into()),
            field: Some("password".into()),
        },
        UiAction {
            action_type: "type".into(),
            x: 1900,
            y: 10,
            width: 300,
            height: 40,
            timestamp: 50,
            text: Some("user@example.com".into()),
            tag: Some("input".into()),
            field: Some("email".into()),
        },
    ];
    let report = verifier.verify_sequence(&actions);
    assert!(!report.is_valid);
    assert!(report.failed_steps.contains(&1));
    assert!(report
        .unsat_core
        .iter()
        .any(|entry| entry.contains("right_bound")));
    assert!(report
        .unsat_core
        .iter()
        .any(|entry| entry.contains("email_before_password")));
}

#[test]
fn persistence_keeps_positive_dimensional_features() {
    let points = vec![
        vec![0.0, 0.0],
        vec![1.0, 0.0],
        vec![1.0, 1.0],
        vec![0.0, 1.0],
    ];
    let pairs = compute_persistence_homology(&points, 2.0).expect("homology");

    let h1: Vec<_> = pairs
        .iter()
        .filter(|(dimension, _)| *dimension == 1)
        .collect();
    assert_eq!(h1.len(), 1, "square should have one H1 class: {pairs:?}");
    let (birth, death) = h1[0].1;
    assert!((birth - 1.0).abs() < 1e-9, "birth {birth}");
    assert!((death - 2f64.sqrt()).abs() < 1e-9, "death {death}");

    let essential_h0 = pairs
        .iter()
        .filter(|(dimension, (_, death))| *dimension == 0 && death.is_infinite())
        .count();
    assert_eq!(essential_h0, 1);
    let finite_h0 = pairs
        .iter()
        .filter(|(dimension, (_, death))| *dimension == 0 && !death.is_infinite())
        .count();
    assert_eq!(finite_h0, 3, "three vertices merge: {pairs:?}");
    assert!(
        pairs.iter().all(|(dimension, _)| *dimension < 2),
        "the 2-skeleton must not report H2: {pairs:?}"
    );
}

#[test]
fn non_interactive_actions_ignore_supplied_coordinates() {
    let verifier = ActionVerifier::new(1920, 1080);
    let actions: Vec<UiAction> = serde_json::from_str(
        r#"[{"type":"wait","timestamp":0},{"type":"submit","timestamp":400}]"#,
    )
    .expect("actions");
    let report = verifier.verify_sequence(&actions);
    assert!(report.is_valid, "{}", report.message);
}

/// A fresh directory per call.
///
/// The temp root survives between runs, and process ids repeat, so a shared
/// name let a stale `state.db` from an earlier run satisfy `CREATE TABLE IF NOT
/// EXISTS` and turn the insert-count assertions into "2 != 1".
fn tempfile_dir() -> std::path::PathBuf {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let sequence = COUNTER.fetch_add(1, Ordering::Relaxed);
    let base =
        std::env::temp_dir().join(format!("uc-math-tests-{}-{sequence}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();
    base
}
