"""Coverage for `engine.kernel.math_engine.entropy`.

The structural metrics run over real Python files written into a temp project
tree, and the statistical helpers run over real NumPy distributions with known
closed-form answers, so the assertions pin the mathematics rather than the code.
"""

from __future__ import annotations

import ast
import json
import math

import numpy as np
import pytest

from engine.kernel.math_engine import entropy as en


def _write(path, body):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(body, encoding="utf-8")
    return path


# ── DependencyGraphBuilder ────────────────────────────────────────────────


@pytest.mark.unit
def test_dependency_visitor_collects_imports_methods_and_calls():
    tree = ast.parse(
        "import os\n"
        "import sys, json\n"
        "from engine.core import bus\n"
        "from . import sibling\n"
        "from typing import Dict\n"
        "def one():\n"
        "    print('x')\n"
        "    os.getcwd()\n"
        "def two():\n"
        "    json.dumps({})\n"
    )
    visitor = en.DependencyGraphBuilder("f.py", ".")
    visitor.visit(tree)

    assert "os" in visitor.imports
    assert "sys" in visitor.imports
    assert "json" in visitor.imports
    assert "engine.core" in visitor.imports
    assert "typing" in visitor.imports
    assert visitor.methods == ["one", "two"]
    assert visitor.calls == 3


@pytest.mark.unit
def test_dependency_visitor_handles_relative_imports():
    tree = ast.parse("from . import sibling\n")
    visitor = en.DependencyGraphBuilder("f.py", ".")
    visitor.visit(tree)

    assert visitor.imports == []
    assert visitor.methods == []
    assert visitor.calls == 0


# ── calculate_cde ─────────────────────────────────────────────────────────


@pytest.mark.filesystem
def test_cde_of_a_single_method_is_zero(tmp_path):
    path = _write(tmp_path / "one.py", "def only():\n    return 1\n")

    assert en.calculate_cde(str(path)) == 0.0


@pytest.mark.filesystem
def test_cde_grows_with_the_spread_of_method_sizes(tmp_path):
    balanced = _write(
        tmp_path / "balanced.py",
        "def a():\n    return 1\n\ndef b():\n    return 2\n",
    )
    skewed = _write(
        tmp_path / "skewed.py",
        "def a():\n    return 1\n\ndef b():\n" + "".join(f"    x{i} = {i}\n" for i in range(30)),
    )

    # CDE is the Shannon entropy of the method-size distribution, so it peaks
    # when the sizes are equal and drops as one method dominates.
    assert en.calculate_cde(str(balanced)) == pytest.approx(1.0)
    assert en.calculate_cde(str(skewed)) < en.calculate_cde(str(balanced))


@pytest.mark.filesystem
def test_cde_without_methods_is_zero(tmp_path):
    path = _write(tmp_path / "module.py", "VALUE = 1\n")

    assert en.calculate_cde(str(path)) == 0.0


@pytest.mark.filesystem
def test_cde_of_an_unparseable_file_is_zero(tmp_path):
    path = _write(tmp_path / "broken.py", "def broken(:\n")

    assert en.calculate_cde(str(path)) == 0.0


@pytest.mark.unit
def test_cde_of_a_missing_file_is_zero(tmp_path):
    assert en.calculate_cde(str(tmp_path / "absent.py")) == 0.0


# ── calculate_aicc ────────────────────────────────────────────────────────


@pytest.mark.filesystem
def test_aicc_of_a_repetitive_file_is_low(tmp_path):
    repetitive = _write(tmp_path / "repeat.py", "a" * 400)
    varied = _write(tmp_path / "varied.py", "".join(chr(32 + (i % 90)) for i in range(400)))

    # A single repeated character carries no information at all.
    assert en.calculate_aicc(str(repetitive)) == 0.0
    assert 0.0 < en.calculate_aicc(str(varied)) <= 1.0


@pytest.mark.filesystem
def test_aicc_of_an_empty_file_is_zero(tmp_path):
    path = _write(tmp_path / "empty.py", "")

    assert en.calculate_aicc(str(path)) == 0.0


@pytest.mark.unit
def test_aicc_of_a_missing_file_is_zero(tmp_path):
    assert en.calculate_aicc(str(tmp_path / "absent.py")) == 0.0


# ── StructuralEntropyMonitor ──────────────────────────────────────────────


@pytest.mark.filesystem
def test_scan_project_reports_metrics_for_a_real_tree(tmp_path):
    _write(tmp_path / "pkg" / "__init__.py", "")
    _write(
        tmp_path / "pkg" / "core.py",
        "import os\n\ndef build():\n    return os.getcwd()\n",
    )
    _write(
        tmp_path / "pkg" / "app.py",
        "from pkg import core\n\nclass App:\n    def run(self):\n        return core.build()\n",
    )
    _write(tmp_path / "pkg" / "unparsable.py", "def broken(:\n")

    report = en.StructuralEntropyMonitor(str(tmp_path)).scan_project()

    assert report["files_count"] == 4
    assert report["graph_energy"] >= 0.0
    assert report["laplacian_energy"] >= 0.0
    assert 0.0 < report["mean_aicc"] <= 1.0
    assert report["mean_cde"] >= 0.0
    assert {key.replace("\\", "/") for key in report["cbo_scores"]} == {
        "pkg/__init__.py",
        "pkg/app.py",
        "pkg/core.py",
        "pkg/unparsable.py",
    }
    assert isinstance(report["refactoring_alerts"], list)


@pytest.mark.filesystem
def test_scan_project_counts_package_imports(tmp_path):
    _write(tmp_path / "pkg" / "__init__.py", "")
    _write(tmp_path / "pkg" / "leaf.py", "VALUE = 1\n")
    _write(tmp_path / "consumer.py", "import pkg\n")

    report = en.StructuralEntropyMonitor(str(tmp_path)).scan_project()

    assert report["cbo_scores"]["consumer.py"] >= 1.0


@pytest.mark.filesystem
def test_scan_project_ignores_excluded_directories(tmp_path):
    _write(tmp_path / "keep.py", "VALUE = 1\n")
    for excluded in (".git", ".venv", "node_modules", "__pycache__", "DELETED"):
        _write(tmp_path / excluded / "ignored.py", "VALUE = 2\n")

    report = en.StructuralEntropyMonitor(str(tmp_path)).scan_project()

    assert report["files_count"] == 1


@pytest.mark.filesystem
def test_scan_project_returns_empty_for_a_tree_without_python(tmp_path):
    (tmp_path / "notes.txt").write_text("nothing to scan", encoding="utf-8")

    assert en.StructuralEntropyMonitor(str(tmp_path)).scan_project() == {}


@pytest.mark.filesystem
def test_scan_project_flags_tightly_coupled_modules(tmp_path):
    methods = "".join(
        f"def m{i}():\n" + "".join(f"    x{j}()\n" for j in range(30)) for i in range(4)
    )
    for name in ("a", "b", "c", "d", "e"):
        _write(tmp_path / f"{name}.py", methods)
    links = "".join(f"import {name}\n" for name in ("a", "b", "c", "d", "e"))
    _write(tmp_path / "hub.py", links + methods)

    report = en.StructuralEntropyMonitor(str(tmp_path)).scan_project()

    flagged = {alert["file"] for alert in report["refactoring_alerts"]}
    assert "hub.py" in flagged
    assert all("spaghetti" in alert["reason"] for alert in report["refactoring_alerts"])


# ── Thermodynamic entropies ───────────────────────────────────────────────


@pytest.mark.unit
def test_tsallis_entropy_of_a_uniform_pair():
    probs = [0.5, 0.5]

    assert en.calculate_tsallis_entropy(probs, q=2.0) == pytest.approx(0.5)
    assert en.calculate_tsallis_entropy(probs, q=1.0) == pytest.approx(math.log(2.0))


@pytest.mark.unit
def test_tsallis_entropy_ignores_zero_probabilities_and_empty_input():
    assert en.calculate_tsallis_entropy([1.0, 0.0, 0.0]) == pytest.approx(0.0)
    assert en.calculate_tsallis_entropy([]) == 0.0


@pytest.mark.unit
def test_renyi_entropy_of_a_uniform_pair():
    probs = [0.5, 0.5]

    assert en.calculate_renyi_entropy(probs, alpha=2.0) == pytest.approx(1.0)
    assert en.calculate_renyi_entropy(probs, alpha=1.0) == pytest.approx(1.0)


@pytest.mark.unit
def test_renyi_entropy_of_a_point_mass_is_zero():
    assert en.calculate_renyi_entropy([1.0, 0.0]) == pytest.approx(0.0)
    assert en.calculate_renyi_entropy([]) == 0.0


@pytest.mark.unit
def test_kl_divergence_of_identical_distributions_is_zero():
    p = np.array([0.2, 0.3, 0.5])

    assert en.calculate_kl_divergence(p, p) == pytest.approx(0.0, abs=1e-9)


@pytest.mark.unit
def test_kl_divergence_is_asymmetric_and_positive():
    p = np.array([0.9, 0.1])
    q = np.array([0.5, 0.5])

    forward = en.calculate_kl_divergence(p, q)
    backward = en.calculate_kl_divergence(q, p)

    assert forward > 0 and backward > 0
    assert forward != pytest.approx(backward)


@pytest.mark.unit
def test_kl_divergence_of_all_zero_input_is_zero():
    assert en.calculate_kl_divergence([0.0, 0.0], [0.0, 0.0]) == pytest.approx(0.0)


@pytest.mark.unit
def test_js_divergence_is_symmetric_and_bounded():
    p = np.array([1.0, 0.0])
    q = np.array([0.0, 1.0])

    js = en.calculate_js_divergence(p, q)

    assert js == pytest.approx(en.calculate_js_divergence(q, p))
    assert js == pytest.approx(1.0)
    assert en.calculate_js_divergence(p, p) == pytest.approx(0.0, abs=1e-9)


@pytest.mark.unit
def test_js_divergence_handles_all_zero_input():
    assert en.calculate_js_divergence([0.0, 0.0], [0.0, 0.0]) == pytest.approx(0.0)


# ── Fingerprint verification & vectorisation ──────────────────────────────


@pytest.mark.unit
def test_vectorize_profile_is_a_normalised_distribution():
    vector = en.vectorize_profile({"a": 1, "b": "two", "c": 3.5})

    assert vector.shape == (50,)
    assert vector.sum() == pytest.approx(1.0)
    assert np.all(vector > 0)


@pytest.mark.unit
def test_vectorize_profile_is_deterministic_and_order_insensitive():
    first = en.vectorize_profile({"a": 1, "b": 2})
    second = en.vectorize_profile({"b": 2, "a": 1})

    assert np.allclose(first, second)


@pytest.mark.unit
def test_vectorize_profile_of_an_empty_profile_is_uniform():
    vector = en.vectorize_profile({}, n_bins=10)

    assert np.allclose(vector, np.ones(10) / 10)


@pytest.mark.unit
def test_vectorize_profile_truncates_wide_profiles():
    vector = en.vectorize_profile({f"k{i}": i for i in range(80)}, n_bins=8)

    assert vector.shape == (8,)
    assert vector.sum() == pytest.approx(1.0)


@pytest.mark.unit
def test_verify_fingerprint_entropy_accepts_a_matching_profile():
    features = {"gpu": "Intel Iris", "screen": "1920x1080", "tz": "Europe/Berlin"}

    is_valid, kl = en.verify_fingerprint_entropy(features, dict(features))

    assert is_valid is True
    assert kl == pytest.approx(0.0, abs=1e-9)


@pytest.mark.unit
def test_verify_fingerprint_entropy_rejects_a_distant_profile():
    features = {"gpu": "Intel Iris", "screen": "1920x1080", "tz": "Europe/Berlin"}
    reference = {"gpu": "RTX 4090", "screen": "3840x2160", "tz": "America/Chicago"}

    is_valid, kl = en.verify_fingerprint_entropy(features, reference, max_kl_threshold=0.01)

    assert kl > 0.01
    assert is_valid is False


# ── Reference distributions ───────────────────────────────────────────────


@pytest.mark.unit
def test_load_telemetry_distributions_returns_four_normalised_vectors():
    d1, d2, d3, d4 = en.load_telemetry_distributions()

    shapes = {distribution.shape for distribution in (d1, d2, d3, d4)}
    assert len(shapes) == 1
    assert len(next(iter(shapes))) == 1
    assert next(iter(shapes))[0] > 0


@pytest.mark.filesystem
def test_load_telemetry_distributions_uses_the_checked_accounts_database(tmp_path, monkeypatch):
    base = tmp_path / "project"
    (base / "engine" / "kernel" / "math_engine").mkdir(parents=True)
    (base / "output").mkdir()
    cookies_a = base / "cookies_a.json"
    cookies_b = base / "cookies_b.json"
    cookies_a.write_text(
        json.dumps(
            [
                {"domain": ".example.test", "name": "sid", "value": "abc", "secure": True},
                {"domain": ".example.test", "name": "csrf", "value": "xyz", "httpOnly": True},
            ]
        ),
        encoding="utf-8",
    )
    cookies_b.write_text(
        json.dumps([{"domain": ".other.test", "name": "sid", "value": "1234"}]),
        encoding="utf-8",
    )
    import sqlite3

    conn = sqlite3.connect(str(base / "output" / "checked_accounts.db"))
    conn.execute("CREATE TABLE accounts (cookie_path TEXT)")
    conn.executemany(
        "INSERT INTO accounts VALUES (?)", [(str(cookies_a),), (str(cookies_b),)]
    )
    conn.commit()
    conn.close()
    monkeypatch.setattr(en, "__file__", str(base / "engine" / "kernel" / "math_engine" / "entropy.py"))

    d1, d2, d3, d4 = en.load_telemetry_distributions()

    assert d1.sum() == pytest.approx(1.0)
    assert not np.allclose(d1, d2)
    assert not np.allclose(d1, d4)


@pytest.mark.filesystem
def test_load_telemetry_distributions_reads_the_telemetry_baseline(tmp_path, monkeypatch):
    base = tmp_path / "project"
    (base / "engine" / "kernel" / "math_engine").mkdir(parents=True)
    (base / "engine" / "registry").mkdir()
    payload = {
        "D1": [0.5] * 4,
        "D2": [0.25] * 4,
        "D3": [0.125] * 4,
        "D4": [1.0] * 4,
    }
    (base / "engine" / "registry" / "telemetry_base.json").write_text(
        json.dumps(payload), encoding="utf-8"
    )
    monkeypatch.setattr(en, "__file__", str(base / "engine" / "kernel" / "math_engine" / "entropy.py"))

    d1, d2, d3, d4 = en.load_telemetry_distributions()

    # The document is passed through unchanged; normalisation happens at the
    # blend/consumption sites.
    assert d1.shape == (4,)
    assert np.allclose(d1, np.array([0.5] * 4))
    assert np.allclose(d4, np.array([1.0] * 4))


@pytest.mark.filesystem
def test_load_telemetry_distributions_falls_back_to_dirichlet_priors(tmp_path, monkeypatch):
    base = tmp_path / "empty-project"
    (base / "engine" / "kernel" / "math_engine").mkdir(parents=True)
    monkeypatch.setattr(en, "__file__", str(base / "engine" / "kernel" / "math_engine" / "entropy.py"))

    first = en.load_telemetry_distributions()
    second = en.load_telemetry_distributions()

    assert first[0].shape == (50,)
    assert all(np.allclose(a, b) for a, b in zip(first, second))


@pytest.mark.network
def test_load_telemetry_distributions_supports_the_hybrid_mode():
    d1, d2, d3, d4 = en.load_telemetry_distributions("hybrid")

    for distribution in (d1, d2, d3, d4):
        assert distribution.shape == (50,)
        assert distribution.sum() == pytest.approx(1.0, abs=1e-6)


@pytest.mark.network
def test_load_telemetry_distributions_supports_the_organic_baseline():
    d1, d2, d3, d4 = en.load_telemetry_distributions("organic_baseline")

    assert d1.shape == (50,)
    assert d1.sum() == pytest.approx(1.0, abs=1e-6)


# ── Bayesian strata weights ───────────────────────────────────────────────


@pytest.mark.unit
def test_dirichlet_updater_starts_uniform():
    weights = en.DirichletBayesianUpdater().get_weights()

    assert np.allclose(weights, np.full(4, 0.25))


@pytest.mark.unit
def test_dirichlet_updater_penalises_blocked_and_rewards_successful_strata():
    updater = en.DirichletBayesianUpdater()

    weights = updater.update_weights(blocked_strata=[0, 1], successful_strata=[2, 3])

    assert weights[0] < 0.25 and weights[1] < 0.25
    assert weights[2] > 0.25 and weights[3] > 0.25
    assert weights.sum() == pytest.approx(1.0)


@pytest.mark.unit
def test_dirichlet_updater_never_penalises_below_the_floor():
    updater = en.DirichletBayesianUpdater(alpha_prior=[0.05, 1.0, 1.0, 1.0])

    weights = updater.update_weights(blocked_strata=[0], successful_strata=[])

    assert updater.alpha[0] == 0.01
    assert weights[0] > 0


@pytest.mark.unit
def test_dirichlet_updater_ignores_out_of_range_strata():
    updater = en.DirichletBayesianUpdater()

    weights = updater.update_weights(blocked_strata=[-1, 9], successful_strata=[7])

    assert np.allclose(weights, np.full(4, 0.25))


@pytest.mark.unit
def test_dirichlet_updater_returns_uniform_weights_for_a_degenerate_prior():
    updater = en.DirichletBayesianUpdater([0.0, 0.0, 0.0, 0.0])

    assert np.allclose(updater.get_weights(), np.full(4, 0.25))


@pytest.mark.unit
def test_stratified_reference_is_the_weighted_mixture(monkeypatch):
    d1, d2, d3, d4 = (np.array([0.4, 0.3, 0.2, 0.1]) for _ in range(4))
    monkeypatch.setattr(en, "load_telemetry_distributions", lambda mode="threat_mimicry": (d1, d2, d3, d4))

    reference = en.generate_stratified_reference(np.array([0.25, 0.25, 0.25, 0.25]))

    assert np.allclose(reference, d1)
    assert reference.sum() == pytest.approx(1.0)


@pytest.mark.unit
def test_two_sided_divergence_accepts_a_close_but_distanced_profile():
    p = np.array([0.7, 0.2, 0.1])
    d4 = np.array([0.1, 0.1, 0.8])
    reference = np.array([0.7, 0.2, 0.1])

    is_valid, kl_d4, kl_r = en.check_two_sided_divergence(p, d4, reference)

    assert kl_r == pytest.approx(0.0, abs=1e-6)
    assert kl_d4 > 0.5
    assert is_valid is True


@pytest.mark.unit
def test_two_sided_divergence_rejects_a_profile_that_resembles_the_compromised_set():
    p = np.array([0.1, 0.1, 0.8])
    d4 = np.array([0.1, 0.1, 0.8])
    reference = np.array([0.7, 0.2, 0.1])

    is_valid, kl_d4, kl_r = en.check_two_sided_divergence(p, d4, reference)

    assert kl_d4 == pytest.approx(0.0, abs=1e-6)
    assert is_valid is False


# ── Threshold calibration ─────────────────────────────────────────────────


@pytest.mark.unit
def test_j_statistic_is_perfect_for_a_separable_threshold():
    divergences = np.array([0.1, 0.2, 0.8, 0.9])
    labels = np.array([0, 0, 1, 1])

    assert en.ThresholdCalibration.calculate_j_statistic(divergences, labels, 0.5) == pytest.approx(1.0)
    assert en.ThresholdCalibration.calculate_j_statistic(divergences, labels, 2.0) == pytest.approx(0.0)


@pytest.mark.unit
def test_j_statistic_without_positives_or_negatives_is_zero():
    divergences = np.array([0.1, 0.2])

    assert en.ThresholdCalibration.calculate_j_statistic(divergences, np.array([0, 0]), 0.5) == 0.0
    assert en.ThresholdCalibration.calculate_j_statistic(divergences, np.array([1, 1]), 0.5) == 0.0


@pytest.mark.unit
def test_fit_logistic_regression_recovers_a_positive_slope():
    X = np.array([0.0, 0.1, 0.2, 0.8, 0.9, 1.0])
    y = np.array([0, 0, 0, 1, 1, 1])

    beta_0, beta_1 = en.ThresholdCalibration.fit_logistic_regression(X, y)

    assert beta_1 > 0
    assert isinstance(beta_0, float)


@pytest.mark.unit
def test_optimize_threshold_without_samples_returns_the_conservative_default():
    assert en.ThresholdCalibration.optimize_threshold([], []) == (0.5, (0.4, 0.6))


@pytest.mark.unit
def test_optimize_threshold_finds_a_separating_threshold():
    rng = np.random.default_rng(7)
    divergences = np.concatenate([rng.normal(0.2, 0.01, 20), rng.normal(0.8, 0.01, 20)])
    labels = np.array([0] * 20 + [1] * 20)

    tau, (low, high) = en.ThresholdCalibration.optimize_threshold(
        divergences.tolist(), labels.tolist(), bootstrap_runs=20
    )

    assert 0.2 < tau < 0.8
    assert low <= tau <= high


@pytest.mark.unit
def test_optimize_threshold_stays_conservative_for_noisy_data():
    rng = np.random.default_rng(11)
    divergences = rng.uniform(0, 1, 40)
    labels = rng.integers(0, 2, 40)

    tau, (low, high) = en.ThresholdCalibration.optimize_threshold(
        divergences.tolist(), labels.tolist(), bootstrap_runs=25
    )

    assert 0.0 <= low <= high <= 1.0
    if high - low > 0.2:
        assert tau == 0.5


# ── Gaussian copula fingerprint synthesis ─────────────────────────────────


@pytest.mark.unit
def test_synthesize_fingerprint_stays_inside_the_documented_ranges():
    for seed in range(20):
        np.random.seed(seed)
        fingerprint = en.synthesize_behavioral_fingerprint()

        assert 8 <= fingerprint["tls_extension_count"] <= 15
        assert fingerprint["tcp_window_size"] > 0
        assert 16384 <= fingerprint["http2_max_frame_size"] < 65536
        assert fingerprint["js_timing_latency_ms"] > 0


@pytest.mark.unit
def test_synthesize_fingerprint_repairs_a_non_positive_definite_matrix():
    matrix = np.array(
        [
            [1.0, 0.99, 0.99, -0.99],
            [0.99, 1.0, -0.99, 0.99],
            [0.99, -0.99, 1.0, 0.99],
            [-0.99, 0.99, 0.99, 1.0],
        ]
    )
    np.random.seed(3)

    fingerprint = en.synthesize_behavioral_fingerprint(matrix)

    assert set(fingerprint) == {
        "tls_extension_count",
        "tcp_window_size",
        "http2_max_frame_size",
        "js_timing_latency_ms",
    }


@pytest.mark.unit
def test_synthesize_fingerprint_is_seeded():
    np.random.seed(42)
    first = en.synthesize_behavioral_fingerprint()
    np.random.seed(42)
    second = en.synthesize_behavioral_fingerprint()

    assert first == second
