//! Structural entropy management system.
//!
//! Port of `engine/kernel/math_engine/entropy.py`. Provides:
//!
//! * AICC — average information content classification of raw text.
//! * CDE — class design entropy from method line-count distribution.
//! * Dependency-graph energy, Laplacian energy and 3-D CBO per file.
//! * Tsallis / Rényi / KL / JS divergences over probability vectors.
//! * Stratified telemetry reference loading and Bayesian weight updating.
//! * Two-sided divergence gating and Youden-J threshold calibration.
//! * A Gaussian-copula behavioural fingerprint synthesiser.
//!
//! Python source analysis uses tree-sitter's Python grammar, which is the
//! production equivalent of the `ast` module the original relied on.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use nalgebra::DMatrix;
use rand::rngs::StdRng;
use rand::{Rng, SeedableRng};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use statrs::distribution::{ContinuousCDF, LogNormal, Normal};
use tree_sitter::Parser;

use crate::probability::{dirichlet_sample, kl_divergence, renyi_entropy, tsallis_entropy};

/// Directory names skipped by the project scanner.
pub const IGNORED_DIRECTORIES: &[&str] =
    &[".git", ".venv", "node_modules", "__pycache__", "DELETED"];

/// Files smaller than this are still analysed; the constant documents the
/// Python behaviour of skipping only unreadable files.
pub const MIN_ANALYSED_BYTES: usize = 1;

// ── Raw text metrics ────────────────────────────────────────────────────────

/// Average information content classification.
///
/// `entropy(char frequencies) / log2(len + 1)`. Returns 0 for empty files and
/// unreadable paths, exactly like the Python implementation.
pub fn calculate_aicc(file_path: &Path) -> f64 {
    let content = match std::fs::read(file_path) {
        Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
        Err(_) => return 0.0,
    };
    if content.is_empty() {
        return 0.0;
    }
    let mut counts: HashMap<char, usize> = HashMap::new();
    for ch in content.chars() {
        *counts.entry(ch).or_insert(0) += 1;
    }
    let total = content.chars().count() as f64;
    let entropy = counts.values().fold(0.0, |acc, count| {
        let p = *count as f64 / total;
        acc - p * p.log2()
    });
    entropy / (total + 1.0).log2()
}

/// Method bodies in a Python file, as `(start_line, end_line)`.
fn python_function_spans(content: &str) -> Vec<(usize, usize)> {
    let mut parser = Parser::new();
    let language: tree_sitter::Language = tree_sitter_python::LANGUAGE.into();
    if parser.set_language(&language).is_err() {
        return Vec::new();
    }
    let tree = match parser.parse(content, None) {
        Some(tree) => tree,
        None => return Vec::new(),
    };
    let mut spans = Vec::new();
    let mut cursor = tree.walk();
    let mut stack = vec![tree.root_node()];
    while let Some(node) = stack.pop() {
        if node.kind() == "function_definition" {
            let start = node.start_position().row + 1;
            let end = node.end_position().row.max(node.start_position().row) + 1;
            spans.push((start, end));
        }
        for child in node.children(&mut cursor) {
            stack.push(child);
        }
    }
    spans.sort_unstable();
    spans
}

/// Class design entropy from the distribution of method body sizes.
pub fn calculate_cde(file_path: &Path) -> f64 {
    let content = match std::fs::read(file_path) {
        Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
        Err(_) => return 0.0,
    };
    let spans = python_function_spans(&content);
    if spans.is_empty() {
        return 0.0;
    }
    let lengths: Vec<f64> = spans
        .iter()
        .map(|(start, end)| (end.saturating_sub(*start) + 1) as f64)
        .collect();
    let total: f64 = lengths.iter().sum();
    if total == 0.0 {
        return 0.0;
    }
    lengths
        .iter()
        .map(|len| len / total)
        .filter(|p| *p > 0.0)
        .fold(0.0, |acc, p| acc - p * p.log2())
}

// ── Dependency graph ────────────────────────────────────────────────────────

/// Imports, method count, and call count extracted from one Python file.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct DependencyFacts {
    pub imports: Vec<String>,
    pub methods: usize,
    pub calls: usize,
}

/// Parse one Python file and collect dependency facts.
pub fn collect_dependency_facts(content: &str) -> DependencyFacts {
    let mut parser = Parser::new();
    let language: tree_sitter::Language = tree_sitter_python::LANGUAGE.into();
    if parser.set_language(&language).is_err() {
        return DependencyFacts::default();
    }
    let tree = match parser.parse(content, None) {
        Some(tree) => tree,
        None => return DependencyFacts::default(),
    };

    let mut facts = DependencyFacts::default();
    let mut stack = vec![tree.root_node()];
    let mut cursor = tree.walk();
    let source = content.as_bytes();
    while let Some(node) = stack.pop() {
        match node.kind() {
            "function_definition" => facts.methods += 1,
            "call" => facts.calls += 1,
            "import_statement" => {
                if let Some(name) = node.child_by_field_name("name") {
                    if let Ok(text) = name.utf8_text(source) {
                        facts.imports.push(text.to_string());
                    }
                }
            }
            "import_from_statement" => {
                if let Some(module) = node.child_by_field_name("module_name") {
                    if let Ok(text) = module.utf8_text(source) {
                        facts.imports.push(text.to_string());
                    }
                }
            }
            _ => {}
        }
        for child in node.children(&mut cursor) {
            stack.push(child);
        }
    }
    facts
}

/// Serialisable scan output mirroring the Python dictionary.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct StructuralScan {
    pub files_count: usize,
    pub graph_energy: f64,
    pub laplacian_energy: f64,
    pub mean_aicc: f64,
    pub mean_cde: f64,
    pub cbo_scores: HashMap<String, f64>,
    pub refactoring_alerts: Vec<RefactoringAlert>,
}

/// One high-coupling alert produced by the scanner.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RefactoringAlert {
    pub file: String,
    pub cbo: f64,
    pub rfc: usize,
    pub reason: String,
}

/// Project-wide structural entropy monitor.
#[derive(Debug, Clone)]
pub struct StructuralEntropyMonitor {
    root_dir: PathBuf,
}

impl StructuralEntropyMonitor {
    /// Build a monitor rooted at `root_dir` (resolved to an absolute path).
    pub fn new(root_dir: impl AsRef<Path>) -> Self {
        let path = root_dir.as_ref();
        let absolute = if path.is_absolute() {
            path.to_path_buf()
        } else {
            std::env::current_dir()
                .unwrap_or_else(|_| PathBuf::from("."))
                .join(path)
        };
        Self { root_dir: absolute }
    }

    /// Scan the project, returning the same metrics the Python module produced.
    pub fn scan_project(&self) -> StructuralScan {
        let files = self.collect_python_files();
        if files.is_empty() {
            return StructuralScan::default();
        }

        let index: HashMap<PathBuf, usize> = files
            .iter()
            .enumerate()
            .map(|(i, path)| (path.clone(), i))
            .collect();

        let mut dependencies: HashMap<PathBuf, Vec<PathBuf>> = HashMap::new();
        let mut rfc_scores: HashMap<PathBuf, usize> = HashMap::new();
        let mut cde_scores: HashMap<PathBuf, f64> = HashMap::new();
        let mut aicc_scores: HashMap<PathBuf, f64> = HashMap::new();

        for file in &files {
            aicc_scores.insert(file.clone(), calculate_aicc(file));
            cde_scores.insert(file.clone(), calculate_cde(file));

            let content = match std::fs::read(file) {
                Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
                Err(_) => {
                    rfc_scores.insert(file.clone(), 0);
                    continue;
                }
            };
            let facts = collect_dependency_facts(&content);
            rfc_scores.insert(file.clone(), facts.methods + facts.calls);

            let mut resolved: Vec<PathBuf> = Vec::new();
            for import in facts.imports {
                if let Some(path) = self.resolve_import(&import, &index) {
                    resolved.push(path);
                }
            }
            dependencies.insert(file.clone(), resolved);
        }

        let n = files.len();
        let mut adjacency = DMatrix::<f64>::zeros(n, n);
        for (file, deps) in &dependencies {
            let u = index[file];
            for dep in deps {
                let v = index[dep];
                adjacency[(u, v)] = 1.0;
            }
        }

        let symmetric = (&adjacency + adjacency.transpose()) * 0.5;
        let eigenvalues = symmetric.symmetric_eigenvalues();
        let graph_energy: f64 = eigenvalues.iter().map(|v| v.abs()).sum();

        let degrees = symmetric.row_sum();
        let laplacian = DMatrix::<f64>::from_diagonal(&degrees.transpose()) - symmetric;
        let laplacian_eigenvalues = laplacian.symmetric_eigenvalues();
        let n_edges: f64 = degrees.iter().sum::<f64>() / 2.0;
        let mean_degree = if n > 0 { 2.0 * n_edges / n as f64 } else { 0.0 };
        let laplacian_energy: f64 = laplacian_eigenvalues
            .iter()
            .map(|v| (v - mean_degree).abs())
            .sum();

        let mut cbo_scores: HashMap<String, f64> = HashMap::new();
        let mut alerts: Vec<RefactoringAlert> = Vec::new();

        for file in &files {
            let u = index[file];
            let mut strength = 0.0;
            for column in 0..n {
                strength += adjacency[(u, column)];
            }
            for row in 0..n {
                strength += adjacency[(row, u)];
            }

            let distances: Vec<f64> = dependencies
                .get(file)
                .map(|deps| {
                    deps.iter()
                        .map(|dep| {
                            let from: Vec<_> = relative_components(file, &self.root_dir);
                            let to: Vec<_> = relative_components(dep, &self.root_dir);
                            let common = from
                                .iter()
                                .zip(to.iter())
                                .take_while(|(a, b)| a == b)
                                .count();
                            ((from.len() - common) + (to.len() - common)) as f64
                        })
                        .collect()
                })
                .unwrap_or_default();
            let avg_distance = if distances.is_empty() {
                0.0
            } else {
                distances.iter().sum::<f64>() / distances.len() as f64
            };
            let volatility = 1.0;
            let cbo = strength * (1.0 + avg_distance) * volatility;
            let relative = relative_display(file, &self.root_dir);
            cbo_scores.insert(relative.clone(), cbo);

            let rfc = rfc_scores.get(file).copied().unwrap_or(0);
            if cbo > 10.0 && rfc > 20 {
                alerts.push(RefactoringAlert {
                    file: relative,
                    cbo,
                    rfc,
                    reason: "High coupling (CBO) and response (RFC) detected. High risk of spaghetti code decay.".to_string(),
                });
            }
        }
        alerts.sort_by(|a, b| b.cbo.total_cmp(&a.cbo));

        StructuralScan {
            files_count: n,
            graph_energy,
            laplacian_energy,
            mean_aicc: mean(aicc_scores.values()),
            mean_cde: mean(cde_scores.values()),
            cbo_scores,
            refactoring_alerts: alerts,
        }
    }

    fn collect_python_files(&self) -> Vec<PathBuf> {
        let mut files = Vec::new();
        let mut stack = vec![self.root_dir.clone()];
        while let Some(directory) = stack.pop() {
            let entries = match std::fs::read_dir(&directory) {
                Ok(entries) => entries,
                Err(_) => continue,
            };
            for entry in entries {
                let entry = match entry {
                    Ok(entry) => entry,
                    Err(_) => continue,
                };
                let path = entry.path();
                let name = entry.file_name().to_string_lossy().to_string();
                if path.is_dir() {
                    if IGNORED_DIRECTORIES.iter().any(|skip| name.contains(skip)) {
                        continue;
                    }
                    stack.push(path);
                    continue;
                }
                if path.extension().is_some_and(|ext| ext == "py") {
                    files.push(path);
                }
            }
        }
        files.sort();
        files
    }

    fn resolve_import(&self, module: &str, index: &HashMap<PathBuf, usize>) -> Option<PathBuf> {
        let parts: Vec<&str> = module.split('.').filter(|p| !p.is_empty()).collect();
        if parts.is_empty() {
            return None;
        }
        let mut direct = self.root_dir.clone();
        for part in &parts {
            direct.push(part);
        }
        let module_file = direct.with_extension("py");
        if index.contains_key(&module_file) {
            return Some(module_file);
        }
        let package_init = direct.join("__init__.py");
        if index.contains_key(&package_init) {
            return Some(package_init);
        }
        None
    }
}

fn relative_components(file: &Path, root: &Path) -> Vec<String> {
    file.strip_prefix(root)
        .map(|rel| {
            rel.components()
                .map(|c| c.as_os_str().to_string_lossy().to_string())
                .collect()
        })
        .unwrap_or_else(|_| vec![file.display().to_string()])
}

fn relative_display(file: &Path, root: &Path) -> String {
    file.strip_prefix(root)
        .map(|rel| {
            let parts: Vec<String> = rel
                .components()
                .map(|c| c.as_os_str().to_string_lossy().to_string())
                .collect();
            parts.join("/")
        })
        .unwrap_or_else(|_| file.display().to_string())
}

fn mean<'a>(values: impl Iterator<Item = &'a f64>) -> f64 {
    let mut sum = 0.0;
    let mut count = 0usize;
    for value in values {
        sum += *value;
        count += 1;
    }
    if count == 0 {
        0.0
    } else {
        sum / count as f64
    }
}

// ── Thermodynamic divergences ──────────────────────────────────────────────

/// Tsallis entropy `S_q = (1 - Σ p_i^q) / (q - 1)`.
pub fn calculate_tsallis_entropy(probabilities: &[f64], q: f64) -> f64 {
    tsallis_entropy(probabilities, q)
}

/// Rényi entropy `H_α = log2(Σ p_i^α) / (1 - α)`.
pub fn calculate_renyi_entropy(probabilities: &[f64], alpha: f64) -> f64 {
    renyi_entropy(probabilities, alpha)
}

/// Kullback-Leibler divergence with the Python epsilon smoothing.
pub fn calculate_kl_divergence(p: &[f64], q: &[f64]) -> f64 {
    kl_divergence(p, q)
}

/// Jensen-Shannon divergence through the mixture distribution.
pub fn calculate_js_divergence(p: &[f64], q: &[f64]) -> f64 {
    let p_norm = normalise(p);
    let q_norm = normalise(q);
    let len = p_norm.len().max(q_norm.len());
    let mut p_padded = vec![0.0; len];
    let mut q_padded = vec![0.0; len];
    p_padded[..p_norm.len()].copy_from_slice(&p_norm);
    q_padded[..q_norm.len()].copy_from_slice(&q_norm);
    let mixture: Vec<f64> = p_padded
        .iter()
        .zip(q_padded.iter())
        .map(|(a, b)| 0.5 * (a + b))
        .collect();
    0.5 * kl_divergence(&p_padded, &mixture) + 0.5 * kl_divergence(&q_padded, &mixture)
}

fn normalise(values: &[f64]) -> Vec<f64> {
    let sum: f64 = values.iter().sum();
    if sum <= 0.0 {
        return values.to_vec();
    }
    values.iter().map(|v| v / sum).collect()
}

// ── Fingerprint vectors and references ────────────────────────────────────

/// Convert a feature dictionary to a probability vector of length `n_bins`.
///
/// Values are hashed with SHA-256 and reduced modulo 100 plus one, then
/// padded or truncated and normalised, matching `vectorize_profile`.
pub fn vectorize_profile(features: &HashMap<String, serde_json::Value>, n_bins: usize) -> Vec<f64> {
    let bins = n_bins.max(1);
    let mut keys: Vec<&String> = features.keys().collect();
    keys.sort();
    let mut values: Vec<f64> = Vec::with_capacity(keys.len());
    for key in keys {
        let rendered = render_feature_value(&features[key]);
        let mut hasher = Sha256::new();
        hasher.update(format!("{key}:{rendered}").as_bytes());
        let digest = hasher.finalize();
        let mut accumulator: u128 = 0;
        for byte in digest.iter().take(16) {
            accumulator = (accumulator << 8) | u128::from(*byte);
        }
        values.push((accumulator % 100 + 1) as f64);
    }
    if values.is_empty() {
        return vec![1.0 / bins as f64; bins];
    }
    if values.len() < bins {
        values.extend(std::iter::repeat_n(1.0, bins - values.len()));
    } else {
        values.truncate(bins);
    }
    let sum: f64 = values.iter().sum();
    if sum <= 0.0 {
        return vec![1.0 / bins as f64; bins];
    }
    values.iter().map(|v| v / sum).collect()
}

fn render_feature_value(value: &serde_json::Value) -> String {
    match value {
        serde_json::Value::String(text) => text.clone(),
        serde_json::Value::Null => "None".to_string(),
        serde_json::Value::Bool(flag) => {
            if *flag {
                "True".to_string()
            } else {
                "False".to_string()
            }
        }
        other => other.to_string(),
    }
}

/// Validate a synthetic fingerprint against a reference distribution.
///
/// Returns `(is_valid, kl_divergence)`; invalid means the fingerprint must be
/// re-rotated because KL exceeded the threshold.
pub fn verify_fingerprint_entropy(
    features: &HashMap<String, serde_json::Value>,
    reference: &HashMap<String, serde_json::Value>,
    max_kl_threshold: f64,
) -> (bool, f64) {
    let p = vectorize_profile(features, 50);
    let q = vectorize_profile(reference, 50);
    let divergence = kl_divergence(&p, &q);
    (divergence <= max_kl_threshold, divergence)
}

/// Reference distributions D1–D4 used by stratified sampling.
#[derive(Debug, Clone, PartialEq)]
pub struct TelemetryReferences {
    pub d1: Vec<f64>,
    pub d2: Vec<f64>,
    pub d3: Vec<f64>,
    pub d4: Vec<f64>,
}

/// Calibration source selector.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CalibrationMode {
    /// Anchor to imported session cookies, then the registry snapshot, then
    /// Dirichlet priors.
    ThreatMimicry,
    /// Anchor exclusively to live organic HTTP probes.
    OrganicBaseline,
    /// 50/50 blend of the two.
    Hybrid,
}

/// Load D1–D4 according to `calibration_mode`.
pub fn load_telemetry_distributions(
    base_dir: &Path,
    calibration_mode: CalibrationMode,
    n_bins: usize,
) -> TelemetryReferences {
    let organic = if matches!(
        calibration_mode,
        CalibrationMode::OrganicBaseline | CalibrationMode::Hybrid
    ) {
        crate::organic::build_organic_distributions(None, n_bins).ok()
    } else {
        None
    };

    if calibration_mode == CalibrationMode::OrganicBaseline {
        if let Some(reference) = organic.clone() {
            return reference;
        }
    }

    let threat = load_threat_mimicry_references(base_dir, n_bins);

    match (calibration_mode, organic) {
        (CalibrationMode::Hybrid, Some(reference)) => TelemetryReferences {
            d1: blend(&threat.d1, &reference.d1),
            d2: blend(&threat.d2, &reference.d2),
            d3: blend(&threat.d3, &reference.d3),
            d4: blend(&threat.d4, &reference.d4),
        },
        _ => threat,
    }
}

fn blend(a: &[f64], b: &[f64]) -> Vec<f64> {
    let len = a.len().min(b.len());
    if len == 0 {
        return Vec::new();
    }
    let mut out = vec![0.0; len];
    let mut sum = 0.0;
    for index in 0..len {
        let value = 0.5 * a[index] + 0.5 * b[index];
        out[index] = value;
        sum += value;
    }
    if sum > 0.0 {
        for value in &mut out {
            *value /= sum;
        }
    }
    out
}

fn load_threat_mimicry_references(base_dir: &Path, n_bins: usize) -> TelemetryReferences {
    let db_path = base_dir.join("output").join("checked_accounts.db");
    let cookie_vectors = read_cookie_vectors(&db_path, n_bins);
    if cookie_vectors.len() >= 2 {
        let all: Vec<CookieProfile> = cookie_vectors.iter().flatten().cloned().collect();
        let d1 = profile_cookies(&all, n_bins);
        let d2 = profile_cookies(&cookie_vectors[0], n_bins);
        let d3 = profile_cookies(&cookie_vectors[cookie_vectors.len() - 1], n_bins);
        let mut d4 = d1.clone();
        rotate(&mut d4, 10);
        normalise_in_place(&mut d4);
        return TelemetryReferences { d1, d2, d3, d4 };
    }

    let registry_path = base_dir
        .join("engine")
        .join("registry")
        .join("telemetry_base.json");
    if let Ok(text) = std::fs::read_to_string(&registry_path) {
        if let Ok(parsed) = serde_json::from_str::<TelemetrySnapshot>(&text) {
            if parsed.is_complete() {
                return TelemetryReferences {
                    d1: parsed.d1,
                    d2: parsed.d2,
                    d3: parsed.d3,
                    d4: parsed.d4,
                };
            }
        }
    }

    let mut rng = StdRng::seed_from_u64(42);
    TelemetryReferences {
        d1: dirichlet_sample(&mut rng, n_bins),
        d2: dirichlet_sample(&mut rng, n_bins),
        d3: dirichlet_sample(&mut rng, n_bins),
        d4: dirichlet_sample(&mut rng, n_bins),
    }
}

/// Registry snapshot shape (`engine/registry/telemetry_base.json`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TelemetrySnapshot {
    #[serde(rename = "D1", default)]
    pub d1: Vec<f64>,
    #[serde(rename = "D2", default)]
    pub d2: Vec<f64>,
    #[serde(rename = "D3", default)]
    pub d3: Vec<f64>,
    #[serde(rename = "D4", default)]
    pub d4: Vec<f64>,
}

impl TelemetrySnapshot {
    fn is_complete(&self) -> bool {
        !self.d1.is_empty() && !self.d2.is_empty() && !self.d3.is_empty() && !self.d4.is_empty()
    }
}

#[derive(Debug, Clone, PartialEq)]
struct CookieProfile {
    domain: String,
    name: String,
    value_len: usize,
    secure: bool,
    http_only: bool,
}

fn read_cookie_vectors(db_path: &Path, n_bins: usize) -> Vec<Vec<CookieProfile>> {
    if !db_path.is_file() {
        return Vec::new();
    }
    let conn = rusqlite::Connection::open(db_path).ok();
    let Some(conn) = conn else { return Vec::new() };
    let mut statement = match conn.prepare(
        "SELECT cookie_path FROM accounts WHERE cookie_path IS NOT NULL AND cookie_path != ''",
    ) {
        Ok(statement) => statement,
        Err(_) => return Vec::new(),
    };
    let paths: Vec<String> = match statement.query_map([], |row| row.get::<_, String>(0)) {
        Ok(rows) => rows.filter_map(Result::ok).collect(),
        Err(_) => return Vec::new(),
    };
    let _ = n_bins;

    let mut vectors: Vec<Vec<CookieProfile>> = Vec::new();
    for path in paths {
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(_) => continue,
        };
        let parsed: serde_json::Value = match serde_json::from_str(&text) {
            Ok(value) => value,
            Err(_) => continue,
        };
        let items = match parsed {
            serde_json::Value::Array(items) => items,
            _ => continue,
        };
        let profiles: Vec<CookieProfile> = items
            .into_iter()
            .filter_map(|item| item.as_object().map(cookie_profile))
            .collect();
        vectors.push(profiles);
    }
    vectors
}

fn cookie_profile(object: &serde_json::Map<String, serde_json::Value>) -> CookieProfile {
    let domain = object
        .get("domain")
        .map(|v| match v {
            serde_json::Value::String(s) => s.clone(),
            other => other.to_string(),
        })
        .unwrap_or_default();
    let name = object
        .get("name")
        .map(|v| match v {
            serde_json::Value::String(s) => s.clone(),
            other => other.to_string(),
        })
        .unwrap_or_default();
    let value_len = object
        .get("value")
        .map(|v| match v {
            serde_json::Value::String(s) => s.len(),
            other => other.to_string().len(),
        })
        .unwrap_or(0);
    CookieProfile {
        domain,
        name,
        value_len,
        secure: object
            .get("secure")
            .map(|v| v.to_string().eq_ignore_ascii_case("true"))
            .unwrap_or(false),
        http_only: object
            .get("httpOnly")
            .map(|v| v.to_string().eq_ignore_ascii_case("true"))
            .unwrap_or(false),
    }
}

fn profile_cookies(cookies: &[CookieProfile], n_bins: usize) -> Vec<f64> {
    let bins = n_bins.max(1);
    let mut values: Vec<f64> = Vec::with_capacity(cookies.len());
    for cookie in cookies {
        let raw = format!(
            "{}:{}:{}:{}:{}",
            cookie.domain, cookie.name, cookie.value_len, cookie.secure, cookie.http_only
        );
        let mut hasher = Sha256::new();
        hasher.update(raw.as_bytes());
        let digest = hasher.finalize();
        let mut accumulator: u128 = 0;
        for byte in digest.iter().take(16) {
            accumulator = (accumulator << 8) | u128::from(*byte);
        }
        values.push((accumulator % 100 + 1) as f64);
    }
    if values.is_empty() {
        return vec![1.0 / bins as f64; bins];
    }
    if values.len() < bins {
        values.extend(std::iter::repeat_n(1.0, bins - values.len()));
    } else {
        values.truncate(bins);
    }
    let sum: f64 = values.iter().sum();
    if sum <= 0.0 {
        return vec![1.0 / bins as f64; bins];
    }
    values.iter().map(|v| v / sum).collect()
}

fn rotate(values: &mut [f64], offset: usize) {
    if values.is_empty() {
        return;
    }
    let effective = offset % values.len();
    values.rotate_right(effective);
}

fn normalise_in_place(values: &mut [f64]) {
    let sum: f64 = values.iter().sum();
    if sum > 0.0 {
        for value in values.iter_mut() {
            *value /= sum;
        }
    }
}

/// Dirichlet-prior Bayesian updater for stratified sampling weights.
#[derive(Debug, Clone, PartialEq)]
pub struct DirichletBayesianUpdater {
    alpha: Vec<f64>,
}

impl Default for DirichletBayesianUpdater {
    fn default() -> Self {
        Self {
            alpha: vec![1.0, 1.0, 1.0, 1.0],
        }
    }
}

impl DirichletBayesianUpdater {
    /// Build from an explicit prior.
    pub fn new(alpha_prior: Vec<f64>) -> Self {
        Self { alpha: alpha_prior }
    }

    /// Penalise blocked strata (−0.2, floor 0.01) and reward successes (+1.0).
    pub fn update_weights(
        &mut self,
        blocked_strata: &[usize],
        successful_strata: &[usize],
    ) -> Vec<f64> {
        for stratum in blocked_strata {
            if let Some(value) = self.alpha.get_mut(*stratum) {
                *value = (*value - 0.2).max(0.01);
            }
        }
        for stratum in successful_strata {
            if let Some(value) = self.alpha.get_mut(*stratum) {
                *value += 1.0;
            }
        }
        self.get_weights()
    }

    /// Normalised posterior weights, or a uniform fallback for a degenerate prior.
    pub fn get_weights(&self) -> Vec<f64> {
        let total: f64 = self.alpha.iter().sum();
        if total <= 0.0 {
            return vec![0.25, 0.25, 0.25, 0.25];
        }
        self.alpha.iter().map(|a| a / total).collect()
    }
}

/// Weighted stratified reference `R = Σ w_i D_i`, normalised.
pub fn generate_stratified_reference(
    weights: &[f64],
    references: &TelemetryReferences,
) -> Vec<f64> {
    let d1 = &references.d1;
    let d2 = &references.d2;
    let d3 = &references.d3;
    let d4 = &references.d4;
    let len = d1.len();
    if len == 0 || weights.len() < 4 {
        return Vec::new();
    }
    let mut combined = vec![0.0; len];
    for index in 0..len {
        combined[index] = weights[0] * d1[index]
            + weights[1] * d2.get(index).copied().unwrap_or(0.0)
            + weights[2] * d3.get(index).copied().unwrap_or(0.0)
            + weights[3] * d4.get(index).copied().unwrap_or(0.0);
    }
    normalise_in_place(&mut combined);
    combined
}

/// Two-sided divergence gate.
///
/// Valid when the synthetic profile is far from the compromised node
/// (`> theta_rejection`) yet close to the stratified target (`< epsilon`).
pub fn check_two_sided_divergence(
    synthetic: &[f64],
    d4: &[f64],
    stratified: &[f64],
    theta_rejection: f64,
    epsilon: f64,
) -> (bool, f64, f64) {
    let kl_d4 = kl_divergence(synthetic, d4);
    let kl_r = kl_divergence(synthetic, stratified);
    (kl_d4 > theta_rejection && kl_r < epsilon, kl_d4, kl_r)
}

// ── Threshold calibration ─────────────────────────────────────────────────

/// Youden-J threshold calibration with bootstrap confidence intervals.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ThresholdCalibration {
    /// Optimal threshold.
    pub threshold: f64,
    /// 2.5th percentile of the bootstrap distribution.
    pub ci_lower: f64,
    /// 97.5th percentile of the bootstrap distribution.
    pub ci_upper: f64,
}

impl ThresholdCalibration {
    /// Youden J = sensitivity − specificity at `threshold`.
    pub fn calculate_j_statistic(divergences: &[f64], labels: &[u8], threshold: f64) -> f64 {
        let mut tp = 0usize;
        let mut fn_ = 0usize;
        let mut fp = 0usize;
        let mut tn = 0usize;
        for (divergence, label) in divergences.iter().zip(labels.iter()) {
            let predicted = *divergence >= threshold;
            match (predicted, *label == 1) {
                (true, true) => tp += 1,
                (false, true) => fn_ += 1,
                (true, false) => fp += 1,
                (false, false) => tn += 1,
            }
        }
        let tpr = if tp + fn_ > 0 {
            tp as f64 / (tp + fn_) as f64
        } else {
            0.0
        };
        let fpr = if fp + tn > 0 {
            fp as f64 / (fp + tn) as f64
        } else {
            0.0
        };
        tpr - fpr
    }

    /// Gradient-descent logistic fit for one-dimensional divergence data.
    pub fn fit_logistic_regression(x: &[f64], y: &[u8]) -> (f64, f64) {
        let mut beta0 = 0.0;
        let mut beta1 = 0.0;
        let learning_rate = 0.1;
        let epochs = 200;
        let n = x.len().max(1);
        for _ in 0..epochs {
            let mut db0 = 0.0;
            let mut db1 = 0.0;
            for (xi, yi) in x.iter().zip(y.iter()) {
                let logit = (beta0 + beta1 * *xi).clamp(-20.0, 20.0);
                let probability = 1.0 / (1.0 + (-logit).exp());
                let error = probability - *yi as f64;
                db0 += error;
                db1 += error * *xi;
            }
            beta0 -= learning_rate * db0 / n as f64;
            beta1 -= learning_rate * db1 / n as f64;
        }
        (beta0, beta1)
    }

    /// Search the threshold maximising Youden J with bootstrap confidence.
    ///
    /// Mirrors the Python fallback: an interval wider than 0.2 returns the
    /// conservative 0.5 threshold together with the observed interval.
    pub fn optimize_threshold(
        divergences: &[f64],
        labels: &[u8],
        bootstrap_runs: usize,
        seed: u64,
    ) -> ThresholdCalibration {
        if divergences.is_empty() || divergences.len() != labels.len() {
            return ThresholdCalibration {
                threshold: 0.5,
                ci_lower: 0.4,
                ci_upper: 0.6,
            };
        }
        let minimum = divergences.iter().copied().fold(f64::INFINITY, f64::min);
        let maximum = divergences
            .iter()
            .copied()
            .fold(f64::NEG_INFINITY, f64::max);
        let mut candidates: Vec<f64> = Vec::with_capacity(50);
        for step in 0..50 {
            candidates.push(minimum + (maximum - minimum) * (step as f64 / 49.0));
        }

        let find_best = |sample_divergences: &[f64], sample_labels: &[u8]| -> f64 {
            let mut best_tau = 0.5;
            let mut best_j = -1.0;
            for tau in &candidates {
                let j = Self::calculate_j_statistic(sample_divergences, sample_labels, *tau);
                if j > best_j {
                    best_j = j;
                    best_tau = *tau;
                }
            }
            best_tau
        };

        let tau_star = find_best(divergences, labels);
        let mut rng = StdRng::seed_from_u64(seed);
        let n = divergences.len();
        let mut bootstrap: Vec<f64> = Vec::with_capacity(bootstrap_runs);
        for _ in 0..bootstrap_runs {
            let mut sample_divergences = Vec::with_capacity(n);
            let mut sample_labels = Vec::with_capacity(n);
            for _ in 0..n {
                let index = rng.random_range(0..n);
                sample_divergences.push(divergences[index]);
                sample_labels.push(labels[index]);
            }
            bootstrap.push(find_best(&sample_divergences, &sample_labels));
        }
        bootstrap.sort_by(f64::total_cmp);
        let lower = percentile(&bootstrap, 2.5);
        let upper = percentile(&bootstrap, 97.5);
        if (upper - lower) > 0.2 {
            ThresholdCalibration {
                threshold: 0.5,
                ci_lower: lower,
                ci_upper: upper,
            }
        } else {
            ThresholdCalibration {
                threshold: tau_star,
                ci_lower: lower,
                ci_upper: upper,
            }
        }
    }
}

fn percentile(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    if sorted.len() == 1 {
        return sorted[0];
    }
    let rank = (p / 100.0) * (sorted.len() as f64 - 1.0);
    let lower = rank.floor() as usize;
    let upper = rank.ceil() as usize;
    let fraction = rank - lower as f64;
    sorted[lower] * (1.0 - fraction) + sorted[upper.min(sorted.len() - 1)] * fraction
}

// ── Behavioural fingerprint synthesis ────────────────────────────────────

/// Default correlation matrix used by the Gaussian copula.
pub const DEFAULT_CORRELATION: [[f64; 4]; 4] = [
    [1.0, 0.4, 0.3, -0.2],
    [0.4, 1.0, 0.5, -0.1],
    [0.3, 0.5, 1.0, -0.15],
    [-0.2, -0.1, -0.15, 1.0],
];

/// Correlated behavioural fingerprint.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BehaviouralFingerprint {
    pub tls_extension_count: i64,
    pub tcp_window_size: i64,
    pub http2_max_frame_size: i64,
    pub js_timing_latency_ms: f64,
}

/// Synthesise a correlated fingerprint through a Gaussian copula.
///
/// The correlation matrix is regularised through eigen-decomposition when it is
/// not positive definite, exactly like the SciPy path.
pub fn synthesize_behavioral_fingerprint(
    correlation: Option<[[f64; 4]; 4]>,
    seed: Option<u64>,
) -> BehaviouralFingerprint {
    let matrix =
        DMatrix::from_row_slice(4, 4, &(correlation.unwrap_or(DEFAULT_CORRELATION)).concat());
    let factor = match matrix.clone().cholesky() {
        Some(cholesky) => cholesky.l(),
        None => {
            let eigen = matrix.symmetric_eigen();
            let regularised_values = eigen
                .eigenvalues
                .iter()
                .map(|v| v.max(1e-8))
                .collect::<Vec<f64>>();
            let regularised = &eigen.eigenvectors
                * DMatrix::from_diagonal(&nalgebra::DVector::from_vec(regularised_values))
                * eigen.eigenvectors.transpose();
            let diagonal = regularised.diagonal();
            let mut normalised = regularised;
            for row in 0..4 {
                for column in 0..4 {
                    normalised[(row, column)] /= (diagonal[row] * diagonal[column]).sqrt();
                }
            }
            normalised
                .cholesky()
                .map(|cholesky| cholesky.l())
                .unwrap_or(DMatrix::<f64>::identity(4, 4))
        }
    };

    let normal = Normal::new(0.0, 1.0).expect("standard normal parameters");
    let mut rng = match seed {
        Some(seed) => StdRng::seed_from_u64(seed),
        None => StdRng::from_os_rng(),
    };
    let raw = nalgebra::DVector::from_iterator(
        4,
        (0..4).map(|_| normal.inverse_cdf(rng.random::<f64>())),
    );
    let correlated = factor * raw;
    let uniforms: Vec<f64> = correlated
        .iter()
        .map(|z| normal.cdf(*z).clamp(1e-12, 1.0 - 1e-12))
        .collect();

    let lognormal_fine = LogNormal::new(0.0, 0.05).expect("log-normal parameters");
    let lognormal_latency = LogNormal::new(0.0, 0.4).expect("log-normal parameters");

    BehaviouralFingerprint {
        tls_extension_count: (uniforms[0] * 8.0).floor() as i64 + 8,
        tcp_window_size: (lognormal_fine.inverse_cdf(uniforms[1]) * 64240.0).floor() as i64,
        http2_max_frame_size: (uniforms[2] * (65536.0 - 16384.0)).floor() as i64 + 16384,
        js_timing_latency_ms: lognormal_latency.inverse_cdf(uniforms[3]) * 1.5,
    }
}

/// Sample D1–D4 from symmetric Dirichlet priors (used by the air-gapped path).
pub fn dirichlet_priors(seed: u64, n_bins: usize) -> TelemetryReferences {
    let mut rng = StdRng::seed_from_u64(seed);
    TelemetryReferences {
        d1: dirichlet_sample(&mut rng, n_bins),
        d2: dirichlet_sample(&mut rng, n_bins),
        d3: dirichlet_sample(&mut rng, n_bins),
        d4: dirichlet_sample(&mut rng, n_bins),
    }
}

/// Validate that a symmetric Dirichlet sample is a proper distribution.
pub fn is_probability_distribution(values: &[f64]) -> bool {
    !values.is_empty()
        && values.iter().all(|v| *v >= 0.0 && v.is_finite())
        && (values.iter().sum::<f64>() - 1.0).abs() < 1e-9
}
