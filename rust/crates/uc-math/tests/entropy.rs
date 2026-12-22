//! Coverage for `uc_math::entropy`.
//!
//! Every case builds its own fixture on disk (real Python sources parsed by
//! tree-sitter, real SQLite-free reference directories) so the scanner, the
//! divergence gates and the calibration helpers are exercised through their
//! public surface rather than through re-implemented arithmetic.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::json;
use uc_math::entropy::{
    calculate_aicc, calculate_cde, calculate_js_divergence, calculate_kl_divergence,
    calculate_renyi_entropy, calculate_tsallis_entropy, check_two_sided_divergence,
    collect_dependency_facts, dirichlet_priors, generate_stratified_reference,
    is_probability_distribution, synthesize_behavioral_fingerprint, vectorize_profile,
    verify_fingerprint_entropy, CalibrationMode, DirichletBayesianUpdater,
    StructuralEntropyMonitor, TelemetryReferences, ThresholdCalibration, DEFAULT_CORRELATION,
};

/// A scratch directory that removes itself when the test ends.
struct Scratch {
    path: PathBuf,
}

impl Scratch {
    fn new(label: &str) -> Self {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let path = std::env::temp_dir().join(format!("uc-math-entropy-{label}-{unique}"));
        fs::create_dir_all(&path).expect("create scratch");
        Self { path }
    }

    fn write(&self, relative: &str, contents: &str) -> PathBuf {
        let target = self.path.join(relative);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).expect("create parent");
        }
        fs::write(&target, contents).expect("write fixture");
        target
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn features(pairs: &[(&str, serde_json::Value)]) -> HashMap<String, serde_json::Value> {
    pairs
        .iter()
        .map(|(key, value)| ((*key).to_string(), value.clone()))
        .collect()
}

fn distribution(values: &[f64]) -> Vec<f64> {
    let total: f64 = values.iter().sum();
    values.iter().map(|value| value / total).collect()
}

// ── Raw text metrics ───────────────────────────────────────────────────────

#[test]
fn aicc_is_zero_for_missing_empty_and_uniform_files() {
    let scratch = Scratch::new("aicc");
    assert_eq!(calculate_aicc(&scratch.path().join("absent.py")), 0.0);

    let empty = scratch.write("empty.py", "");
    assert_eq!(calculate_aicc(&empty), 0.0);

    let uniform = scratch.write("uniform.py", "aaaaaaaa");
    assert_eq!(calculate_aicc(&uniform), 0.0);
}

#[test]
fn aicc_grows_with_character_variety() {
    let scratch = Scratch::new("aicc-variety");
    let narrow = scratch.write("narrow.py", "abababababababab");
    let wide = scratch.write("wide.py", "abcdefghijklmnopqrstuvwxyz0123456789");

    let narrow_score = calculate_aicc(&narrow);
    let wide_score = calculate_aicc(&wide);

    assert!(
        narrow_score > 0.0 && narrow_score <= 1.0,
        "narrow {narrow_score}"
    );
    assert!(
        wide_score > narrow_score,
        "{wide_score} should exceed {narrow_score}"
    );
    assert!(wide_score <= 1.0);
}

#[test]
fn cde_is_zero_without_functions_and_logarithmic_with_them() {
    let scratch = Scratch::new("cde");
    assert_eq!(calculate_cde(&scratch.path().join("absent.py")), 0.0);

    let script = scratch.write("script.py", "print('no functions here')\n");
    assert_eq!(calculate_cde(&script), 0.0);

    let two_equal = scratch.write(
        "two.py",
        "def alpha():\n    return 1\n\n\ndef beta():\n    return 2\n",
    );
    let score = calculate_cde(&two_equal);
    assert!(
        (score - 1.0).abs() < 1e-9,
        "two equal methods give one bit, got {score}"
    );

    let uneven = scratch.write(
        "uneven.py",
        "def short():\n    return 1\n\n\ndef long():\n    a = 1\n    b = 2\n    c = 3\n    return a + b + c\n",
    );
    let uneven_score = calculate_cde(&uneven);
    assert!(
        uneven_score > 0.0 && uneven_score < 1.0,
        "uneven {uneven_score}"
    );
}

// ── Dependency facts and project scanning ─────────────────────────────────

#[test]
fn dependency_facts_count_imports_methods_and_calls() {
    let source = "\
import os
from pathlib import Path


def first():
    os.getcwd()
    Path('.').exists()


def second():
    print('done')
";
    let facts = collect_dependency_facts(source);
    assert_eq!(facts.methods, 2);
    // `os.getcwd()`, `Path('.')`, `.exists()` and `print('done')`.
    assert_eq!(facts.calls, 4);
    assert!(
        facts.imports.contains(&"os".to_string()),
        "{:?}",
        facts.imports
    );
    assert!(
        facts.imports.contains(&"pathlib".to_string()),
        "{:?}",
        facts.imports
    );
}

#[test]
fn dependency_facts_are_empty_for_source_without_imports_or_calls() {
    let facts = collect_dependency_facts("value = 1\nother = value + 2\n");
    assert_eq!(facts.methods, 0);
    assert_eq!(facts.calls, 0);
    assert!(facts.imports.is_empty());
}

#[test]
fn dependency_facts_survive_malformed_source() {
    // tree-sitter recovers from syntax errors instead of failing the parse, so the
    // contract here is "no panic, no invented imports or calls".
    let facts = collect_dependency_facts("def broken(:\n    return\n");
    assert!(facts.methods <= 1, "{facts:?}");
    assert!(facts.imports.is_empty(), "{facts:?}");
}

#[test]
fn scan_project_reports_metrics_and_skips_ignored_directories() {
    let scratch = Scratch::new("scan");
    scratch.write(
        "main.py",
        "from helpers import work\n\n\ndef run():\n    work()\n    return 1\n\n\ndef stop():\n    a = 1\n    b = 2\n    return a + b\n",
    );
    scratch.write("helpers.py", "def work():\n    return 42\n");
    scratch.write("node_modules/vendored.py", "def ignored():\n    return 0\n");
    scratch.write(".git/hook.py", "def ignored():\n    return 0\n");

    let scan = StructuralEntropyMonitor::new(scratch.path()).scan_project();

    assert_eq!(
        scan.files_count, 2,
        "vendored and VCS files must be skipped"
    );
    assert_eq!(scan.cbo_scores.len(), 2);
    assert!(scan.mean_aicc > 0.0);
    assert!(
        scan.mean_cde > 0.0,
        "main.py has two methods of different size"
    );
    assert!(scan.graph_energy.is_finite());
    assert!(scan.laplacian_energy.is_finite());

    let main_score = scan
        .cbo_scores
        .get("main.py")
        .copied()
        .expect("main.py scored");
    let helper_score = scan
        .cbo_scores
        .get("helpers.py")
        .copied()
        .expect("helpers.py scored");
    assert!(main_score > 0.0, "resolved import must contribute coupling");
    assert!(
        helper_score > 0.0,
        "incoming dependency must contribute coupling"
    );
    assert!(
        scan.refactoring_alerts.is_empty(),
        "two files cannot trip the alert gate"
    );
}

#[test]
fn scan_project_returns_defaults_for_an_empty_tree() {
    let scratch = Scratch::new("scan-empty");
    let scan = StructuralEntropyMonitor::new(scratch.path()).scan_project();
    assert_eq!(scan.files_count, 0);
    assert!(scan.cbo_scores.is_empty());
    assert_eq!(scan.mean_aicc, 0.0);
    assert_eq!(scan.mean_cde, 0.0);
}

#[test]
fn scan_project_flags_a_highly_coupled_hub() {
    let scratch = Scratch::new("scan-alerts");
    let mut hub = String::new();
    for index in 0..25 {
        hub.push_str(&format!("def handler_{index}():\n    print({index})\n\n"));
    }
    scratch.write("hub.py", &hub);
    for index in 0..12 {
        scratch.write(
            &format!("client_{index}.py"),
            "import hub\n\n\ndef call():\n    hub.handler_0()\n",
        );
    }

    let scan = StructuralEntropyMonitor::new(scratch.path()).scan_project();
    assert_eq!(scan.files_count, 13);
    let alert = scan
        .refactoring_alerts
        .first()
        .expect("hub must be flagged");
    assert_eq!(alert.file, "hub.py");
    assert!(alert.cbo > 10.0, "cbo {}", alert.cbo);
    assert!(alert.rfc > 20, "rfc {}", alert.rfc);
    assert!(alert.reason.contains("High coupling"));
}

// ── Divergences ───────────────────────────────────────────────────────────

#[test]
fn tsallis_matches_shannon_at_the_limit_and_the_closed_form_elsewhere() {
    let half = [0.5, 0.5];
    let shannon = -(0.5 * 0.5f64.ln() + 0.5 * 0.5f64.ln());
    assert!((calculate_tsallis_entropy(&half, 1.0) - shannon).abs() < 1e-9);
    assert!((calculate_tsallis_entropy(&half, 2.0) - 0.5).abs() < 1e-9);
    assert_eq!(calculate_tsallis_entropy(&[], 2.0), 0.0);
    assert_eq!(calculate_tsallis_entropy(&[0.0, 0.0], 2.0), 0.0);
}

#[test]
fn renyi_matches_shannon_bits_at_the_limit_and_the_closed_form_elsewhere() {
    let half = [0.5, 0.5];
    assert!((calculate_renyi_entropy(&half, 1.0) - 1.0).abs() < 1e-9);
    assert!((calculate_renyi_entropy(&half, 2.0) - 1.0).abs() < 1e-9);
    let quarter = [0.25, 0.25, 0.25, 0.25];
    assert!((calculate_renyi_entropy(&quarter, 1.0) - 2.0).abs() < 1e-9);
    assert_eq!(calculate_renyi_entropy(&[], 2.0), 0.0);
}

#[test]
fn kl_divergence_is_zero_for_identical_inputs_and_positive_for_disjoint_ones() {
    let left = distribution(&[3.0, 2.0, 1.0]);
    assert!(calculate_kl_divergence(&left, &left).abs() < 1e-9);

    let right = distribution(&[1.0, 2.0, 3.0]);
    let divergence = calculate_kl_divergence(&left, &right);
    assert!(divergence > 0.0, "{divergence}");

    assert_eq!(calculate_kl_divergence(&[], &[]), 0.0);
    assert_eq!(calculate_kl_divergence(&[0.0, 0.0], &[0.0, 0.0]), 0.0);
}

#[test]
fn js_divergence_is_symmetric_and_bounded() {
    let left = distribution(&[4.0, 1.0, 1.0]);
    let right = distribution(&[1.0, 1.0, 4.0]);

    let forward = calculate_js_divergence(&left, &right);
    let backward = calculate_js_divergence(&right, &left);

    assert!(forward > 0.0);
    assert!((forward - backward).abs() < 1e-9, "{forward} vs {backward}");
    assert!(forward <= 1.0 + 1e-9, "{forward}");
    assert!(calculate_js_divergence(&left, &left).abs() < 1e-9);
    assert_eq!(calculate_js_divergence(&[], &[]), 0.0);
}

// ── Fingerprint vectors ───────────────────────────────────────────────────

#[test]
fn vectorize_profile_produces_a_normalised_deterministic_vector() {
    let profile = features(&[
        ("user_agent", json!("Mozilla/5.0")),
        ("screen", json!("1920x1080")),
        ("hardware_concurrency", json!(8)),
        ("webgl", json!(true)),
        ("missing", serde_json::Value::Null),
    ]);

    let first = vectorize_profile(&profile, 12);
    let second = vectorize_profile(&profile, 12);

    assert_eq!(first.len(), 12);
    assert_eq!(first, second, "hashing must be stable");
    assert!((first.iter().sum::<f64>() - 1.0).abs() < 1e-9);
    assert!(first.iter().all(|value| *value >= 0.0));
}

#[test]
fn vectorize_profile_falls_back_to_uniform_for_empty_features() {
    let empty: HashMap<String, serde_json::Value> = HashMap::new();
    let vector = vectorize_profile(&empty, 8);
    assert_eq!(vector.len(), 8);
    assert!(vector.iter().all(|value| (value - 0.125).abs() < 1e-12));

    let single = vectorize_profile(&empty, 0);
    assert_eq!(single, vec![1.0]);
}

#[test]
fn verify_fingerprint_entropy_accepts_matching_profiles_and_rejects_others() {
    let reference = features(&[
        (
            "user_agent",
            json!("Mozilla/5.0 (Windows NT 10.0; Win64; x64)"),
        ),
        ("screen", json!("1920x1080")),
        ("timezone", json!("Europe/Amsterdam")),
    ]);
    let same = reference.clone();
    let (valid, divergence) = verify_fingerprint_entropy(&same, &reference, 0.5);
    assert!(valid);
    assert!(divergence < 1e-9);

    let different = features(&[
        ("user_agent", json!("curl/8.4.0")),
        ("screen", json!("800x600")),
        ("timezone", json!("UTC")),
    ]);
    let (valid, divergence) = verify_fingerprint_entropy(&different, &reference, 1e-9);
    assert!(
        !valid,
        "divergence {divergence} should exceed the threshold"
    );
    assert!(divergence > 0.0);
}

// ── Stratified sampling helpers ───────────────────────────────────────────

#[test]
fn dirichlet_updater_penalises_blocked_strata_and_rewards_successes() {
    let mut updater = DirichletBayesianUpdater::default();
    let initial = updater.get_weights();
    assert_eq!(initial, vec![0.25, 0.25, 0.25, 0.25]);

    let after_block = updater.update_weights(&[0], &[]);
    assert!(after_block[0] < initial[0]);
    assert!((after_block.iter().sum::<f64>() - 1.0).abs() < 1e-9);

    let after_success = updater.update_weights(&[], &[1]);
    assert!(after_success[1] > after_block[1]);
    assert!((after_success.iter().sum::<f64>() - 1.0).abs() < 1e-9);
}

#[test]
fn dirichlet_updater_floors_penalties_and_handles_degenerate_priors() {
    let mut updater = DirichletBayesianUpdater::new(vec![0.05, 1.0, 1.0, 1.0]);
    let weights = updater.update_weights(&[0], &[]);
    assert!(weights[0] > 0.0, "penalty must not reach zero");

    let degenerate = DirichletBayesianUpdater::new(vec![0.0, 0.0, 0.0, 0.0]);
    assert_eq!(degenerate.get_weights(), vec![0.25, 0.25, 0.25, 0.25]);

    let mut out_of_range = DirichletBayesianUpdater::default();
    let unchanged = out_of_range.update_weights(&[9], &[9]);
    assert_eq!(unchanged, vec![0.25, 0.25, 0.25, 0.25]);
}

#[test]
fn stratified_reference_is_a_weighted_normalised_mixture() {
    let references = TelemetryReferences {
        d1: vec![0.5, 0.5],
        d2: vec![0.25, 0.75],
        d3: vec![0.75, 0.25],
        d4: vec![0.5, 0.5],
    };
    let combined = generate_stratified_reference(&[0.25, 0.25, 0.25, 0.25], &references);
    assert_eq!(combined.len(), 2);
    assert!((combined.iter().sum::<f64>() - 1.0).abs() < 1e-9);
    assert!((combined[0] - 0.5).abs() < 1e-9);

    assert!(generate_stratified_reference(&[1.0, 0.0, 0.0], &references).is_empty());
    let empty = TelemetryReferences {
        d1: Vec::new(),
        d2: Vec::new(),
        d3: Vec::new(),
        d4: Vec::new(),
    };
    assert!(generate_stratified_reference(&[0.25, 0.25, 0.25, 0.25], &empty).is_empty());
}

#[test]
fn two_sided_gate_requires_distance_from_d4_and_proximity_to_the_target() {
    let synthetic = distribution(&[1.0, 1.0, 1.0, 1.0]);
    let d4 = distribution(&[10.0, 1.0, 1.0, 1.0]);
    let stratified = synthetic.clone();

    let (valid, kl_d4, kl_r) = check_two_sided_divergence(&synthetic, &d4, &stratified, 0.01, 0.5);
    assert!(valid, "kl_d4 {kl_d4} kl_r {kl_r}");
    assert!(kl_d4 > 0.01);
    assert!(kl_r < 0.5);

    let (invalid, _, _) =
        check_two_sided_divergence(&synthetic, &synthetic, &stratified, 0.01, 0.5);
    assert!(!invalid, "identical to d4 must fail the gate");
}

#[test]
fn calibration_falls_back_to_the_conservative_threshold_without_data() {
    let calibration = ThresholdCalibration::optimize_threshold(&[], &[], 10, 7);
    assert_eq!(calibration.threshold, 0.5);
    assert_eq!(calibration.ci_lower, 0.4);
    assert_eq!(calibration.ci_upper, 0.6);

    let mismatched = ThresholdCalibration::optimize_threshold(&[0.1, 0.2], &[1], 10, 7);
    assert_eq!(mismatched.threshold, 0.5);
}

#[test]
fn youden_j_rewards_separation_and_is_neutral_at_the_extremes() {
    let divergences = [0.1, 0.2, 0.8, 0.9];
    let labels = [0u8, 0, 1, 1];
    assert!(
        (ThresholdCalibration::calculate_j_statistic(&divergences, &labels, 0.5) - 1.0).abs()
            < 1e-9
    );
    // Every sample predicted positive: sensitivity and false-positive rate are both 1.
    assert!(ThresholdCalibration::calculate_j_statistic(&divergences, &labels, 0.05).abs() < 1e-9);
    // Every sample predicted negative: both rates are 0.
    assert!(ThresholdCalibration::calculate_j_statistic(&divergences, &labels, 0.95).abs() < 1e-9);
    assert_eq!(
        ThresholdCalibration::calculate_j_statistic(&[], &[], 0.5),
        0.0
    );
}

#[test]
fn logistic_fit_learns_a_positive_slope_for_separable_data() {
    let x = [0.1, 0.2, 0.3, 0.8, 0.9, 1.0];
    let y = [0u8, 0, 0, 1, 1, 1];
    let (intercept, slope) = ThresholdCalibration::fit_logistic_regression(&x, &y);
    assert!(slope > 0.0, "slope {slope}");
    assert!(intercept.is_finite() && slope.is_finite());
}

#[test]
fn optimize_threshold_stays_inside_the_observed_range() {
    let divergences = [0.05, 0.1, 0.15, 0.7, 0.8, 0.9];
    let labels = [0u8, 0, 0, 1, 1, 1];
    let calibration = ThresholdCalibration::optimize_threshold(&divergences, &labels, 40, 11);
    assert!(calibration.ci_lower <= calibration.ci_upper);
    assert!(calibration.threshold >= 0.05 && calibration.threshold <= 0.9);
}

// ── Fingerprint synthesis ─────────────────────────────────────────────────

#[test]
fn behavioural_fingerprint_is_deterministic_for_a_seed_and_within_bounds() {
    let first = synthesize_behavioral_fingerprint(None, Some(42));
    let second = synthesize_behavioral_fingerprint(None, Some(42));
    assert_eq!(first, second);

    assert!((8..=16).contains(&first.tls_extension_count), "{first:?}");
    assert!(
        (16384..=65536).contains(&first.http2_max_frame_size),
        "{first:?}"
    );
    assert!(first.tcp_window_size >= 0, "{first:?}");
    assert!(first.js_timing_latency_ms > 0.0, "{first:?}");
}

#[test]
fn behavioural_fingerprint_regularises_a_singular_correlation_matrix() {
    let singular = [[1.0; 4]; 4];
    let fingerprint = synthesize_behavioral_fingerprint(Some(singular), Some(7));
    assert!((8..=16).contains(&fingerprint.tls_extension_count));
    assert!(fingerprint.js_timing_latency_ms.is_finite());
    assert!(fingerprint.js_timing_latency_ms > 0.0);
}

#[test]
fn default_correlation_matrix_is_symmetric_with_unit_diagonal() {
    for row in 0..4 {
        assert_eq!(DEFAULT_CORRELATION[row][row], 1.0);
        for column in 0..4 {
            assert_eq!(
                DEFAULT_CORRELATION[row][column],
                DEFAULT_CORRELATION[column][row]
            );
        }
    }
}

#[test]
fn dirichlet_priors_are_proper_distributions_and_seed_stable() {
    let first = dirichlet_priors(99, 16);
    let second = dirichlet_priors(99, 16);
    assert_eq!(first, second);

    for distribution in [&first.d1, &first.d2, &first.d3, &first.d4] {
        assert_eq!(distribution.len(), 16);
        assert!(
            is_probability_distribution(distribution),
            "{distribution:?}"
        );
    }
    assert!(!is_probability_distribution(&[]));
    assert!(!is_probability_distribution(&[0.5, 0.6]));
}

#[test]
fn calibration_modes_select_the_expected_reference_source() {
    let scratch = Scratch::new("calibration");
    let threat = uc_math::entropy::load_telemetry_distributions(
        scratch.path(),
        CalibrationMode::ThreatMimicry,
        8,
    );
    assert_eq!(threat.d1.len(), 8);
    assert!(is_probability_distribution(&threat.d1));
    assert!(is_probability_distribution(&threat.d4));

    let hybrid =
        uc_math::entropy::load_telemetry_distributions(scratch.path(), CalibrationMode::Hybrid, 8);
    assert_eq!(hybrid.d1.len(), 8);
    assert!(is_probability_distribution(&hybrid.d1));
}
