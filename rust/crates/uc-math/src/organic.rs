//! Organic baseline scraper — threat-mimicry calibration option B.
//!
//! Port of `engine/kernel/math_engine/organic_baseline_scraper.py`. Probes a
//! fixed set of standard, non-adversarial public endpoints and derives D1–D4
//! from the observed network behaviour, so the reference distribution never
//! depends on imported cookie datasets. Air-gapped environments fall back to
//! deterministic Dirichlet priors.

use std::time::Duration;

use rand::rngs::StdRng;
use rand::SeedableRng;
use reqwest::blocking::Client;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use tracing::{info, warn};

use crate::entropy::TelemetryReferences;
use crate::probability::dirichlet_sample;

/// Default probe endpoints.
pub const PROBE_ENDPOINTS: &[&str] = &[
    "https://httpbin.org/get",
    "https://api.ipify.org?format=json",
    "https://www.cloudflare.com/cdn-cgi/trace",
    "https://httpbin.org/headers",
    "https://httpbin.org/user-agent",
];

/// Request timeout in seconds.
pub const REQUEST_TIMEOUT_SECONDS: u64 = 8;

/// Default number of distribution bins.
pub const N_BINS: usize = 50;

/// One probe observation.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ProbeObservation {
    pub latency_ms: f64,
    pub status_code: u16,
    pub is_https: bool,
    pub header_count: usize,
    pub content_type_hash: u64,
    pub body_size_bytes: usize,
}

/// Probe one endpoint.
pub fn probe_endpoint(url: &str) -> ProbeObservation {
    let mut observation = ProbeObservation {
        is_https: url.starts_with("https"),
        ..ProbeObservation::default()
    };
    let client = match Client::builder()
        .timeout(Duration::from_secs(REQUEST_TIMEOUT_SECONDS))
        .build()
    {
        Ok(client) => client,
        Err(err) => {
            tracing::debug!("[OrganicBaseline] probe failed for {url}: {err}");
            return observation;
        }
    };
    let started = std::time::Instant::now();
    let response = client
        .get(url)
        .header(reqwest::header::ACCEPT, "*/*")
        .header(reqwest::header::CONNECTION, "close")
        .send();
    match response {
        Ok(response) => {
            observation.latency_ms = started.elapsed().as_secs_f64() * 1000.0;
            observation.status_code = response.status().as_u16();
            observation.header_count = response.headers().len();
            let content_type = response
                .headers()
                .get(reqwest::header::CONTENT_TYPE)
                .and_then(|value| value.to_str().ok())
                .unwrap_or("");
            observation.content_type_hash = content_type_prefix_hash(content_type);
            observation.body_size_bytes = response.bytes().map(|bytes| bytes.len()).unwrap_or(0);
        }
        Err(err) => {
            tracing::debug!("[OrganicBaseline] probe failed for {url}: {err}");
        }
    }
    observation
}

/// First eight base-16 digits of SHA-256(content-type), as an integer.
fn content_type_prefix_hash(content_type: &str) -> u64 {
    let digest = Sha256::digest(content_type.as_bytes());
    let mut value = 0u64;
    for byte in digest.iter().take(4) {
        value = (value << 8) | u64::from(*byte);
    }
    value
}

/// Discretise positive values into a normalised distribution.
///
/// Each observation lands in the bin its magnitude occupies relative to the
/// largest observation. A modulo projection would fold every value wider than
/// one bin into bin 0 — integer inputs such as the content-type hash land there
/// for every sample — which destroys the distribution instead of describing it.
/// This mirrors `engine.kernel.math_engine.organic_baseline_scraper`.
pub fn build_distribution(values: &[f64], n_bins: usize) -> Vec<f64> {
    let bins = n_bins.max(1);
    let uniform = vec![1.0 / bins as f64; bins];
    if values.is_empty() {
        return uniform;
    }
    let magnitudes: Vec<f64> = values
        .iter()
        .map(|value| value.abs())
        .filter(|value| value.is_finite())
        .collect();
    if magnitudes.is_empty() {
        return uniform;
    }
    let peak = magnitudes.iter().copied().fold(0.0_f64, f64::max);
    if peak <= 0.0 {
        return uniform;
    }
    let span = (bins - 1) as f64;
    let mut counts = vec![0.0; bins];
    for magnitude in magnitudes {
        let index = ((magnitude / peak) * span) as usize;
        counts[index.min(bins - 1)] += 1.0;
    }
    let total: f64 = counts.iter().sum();
    if total == 0.0 {
        return uniform;
    }
    counts.iter().map(|count| count / total).collect()
}

/// Probe the endpoints and return the four reference distributions.
pub fn build_organic_distributions(
    endpoints: Option<&[&str]>,
    n_bins: usize,
) -> Result<TelemetryReferences, crate::MathError> {
    let urls = endpoints.unwrap_or(PROBE_ENDPOINTS);
    let mut telemetry: Vec<ProbeObservation> = Vec::new();
    for url in urls {
        let observation = probe_endpoint(url);
        if observation.status_code != 0 {
            telemetry.push(observation);
        } else {
            warn!("[OrganicBaseline] skipping failed probe: {url}");
        }
    }

    if telemetry.is_empty() {
        warn!("[OrganicBaseline] all probes failed — falling back to Dirichlet priors");
        let mut rng = StdRng::seed_from_u64(0);
        let d1 = dirichlet_sample(&mut rng, n_bins);
        let d2 = dirichlet_sample(&mut rng, n_bins);
        let d3 = dirichlet_sample(&mut rng, n_bins);
        let mut d4 = d1.clone();
        let shift = (n_bins / 5).min(d4.len().max(1));
        d4.rotate_right(shift);
        crate::probability::normalise(&mut d4);
        return Ok(TelemetryReferences { d1, d2, d3, d4 });
    }

    let latencies: Vec<f64> = telemetry.iter().map(|t| t.latency_ms).collect();
    let d1 = build_distribution(&latencies, n_bins);

    let https_latencies: Vec<f64> = telemetry
        .iter()
        .filter(|t| t.is_https)
        .map(|t| t.latency_ms)
        .collect();
    let d2 = if https_latencies.is_empty() {
        d1.clone()
    } else {
        build_distribution(&https_latencies, n_bins)
    };

    let content_values: Vec<f64> = telemetry
        .iter()
        .map(|t| (t.content_type_hash % 10_000) as f64 + t.header_count as f64 * 100.0)
        .collect();
    let d3 = build_distribution(&content_values, n_bins);

    let mut d4 = d1.clone();
    let shift = (n_bins / 5).min(d4.len().max(1));
    d4.rotate_right(shift);
    crate::probability::normalise(&mut d4);

    info!(
        "[OrganicBaseline] built distributions from {} successful probes (D1 max={:.4})",
        telemetry.len(),
        d1.iter().copied().fold(f64::MIN, f64::max)
    );
    Ok(TelemetryReferences { d1, d2, d3, d4 })
}

/// Result shape of `api.ipify.org?format=json`, used by the health probe.
#[derive(Debug, Clone, Deserialize)]
pub struct IpifyResponse {
    pub ip: String,
}

/// Render a probe summary as JSON for the CLI's `entropy --organic` output.
pub fn probe_summary(endpoints: Option<&[&str]>) -> serde_json::Value {
    let urls = endpoints.unwrap_or(PROBE_ENDPOINTS);
    let observations = urls.iter().map(|url| {
        let observation = probe_endpoint(url);
        serde_json::json!({
            "url": url,
            "latency_ms": observation.latency_ms,
            "status_code": observation.status_code,
            "is_https": observation.is_https,
            "header_count": observation.header_count,
            "content_type_hash": observation.content_type_hash,
            "body_size_bytes": observation.body_size_bytes,
        })
    });
    serde_json::Value::Array(observations.collect())
}
