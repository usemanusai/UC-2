//! Coverage for `uc_math::organic`.
//!
//! The probes run against a real local HTTP server and against a closed port, so
//! both the telemetry path and the Dirichlet fallback are exercised end to end.

use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::thread;

use uc_math::organic::{
    build_distribution, build_organic_distributions, probe_endpoint, probe_summary, N_BINS,
    PROBE_ENDPOINTS, REQUEST_TIMEOUT_SECONDS,
};

/// Start a one-shot HTTP server that answers every request with `body`.
fn serve_once(body: &'static str, content_type: &'static str) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let address = listener.local_addr().expect("addr");
    thread::spawn(move || {
        if let Ok((stream, _)) = listener.accept() {
            handle(stream, body, content_type);
        }
    });
    format!("http://{address}/probe")
}

fn handle(mut stream: TcpStream, body: &str, content_type: &str) {
    let mut reader = BufReader::new(stream.try_clone().expect("clone"));
    let mut line = String::new();
    // Consume the request line and headers before replying.
    while reader.read_line(&mut line).is_ok() && line != "\r\n" && !line.is_empty() {
        line.clear();
    }
    let response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nX-Probe: 1\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(response.as_bytes());
    let _ = stream.flush();
}

fn assert_distribution(values: &[f64], bins: usize) {
    assert_eq!(values.len(), bins);
    assert!(values.iter().all(|value| *value >= 0.0));
    let total: f64 = values.iter().sum();
    assert!((total - 1.0).abs() < 1e-9, "distribution sums to {total}");
}

fn occupied(values: &[f64]) -> usize {
    values.iter().filter(|value| **value > 0.0).count()
}

// ── Constants ──────────────────────────────────────────────────────────────

#[test]
fn probe_endpoints_are_public_https_targets() {
    assert!(!PROBE_ENDPOINTS.is_empty());
    for url in PROBE_ENDPOINTS {
        assert!(url.starts_with("https://"), "{url}");
        assert!(!url.contains("localhost"));
        assert!(!url.contains("127.0.0.1"));
    }
    assert_eq!(REQUEST_TIMEOUT_SECONDS, 8);
    assert_eq!(N_BINS, 50);
}

// ── Distribution shaping ───────────────────────────────────────────────────

#[test]
fn empty_input_yields_a_uniform_distribution() {
    let vector = build_distribution(&[], 10);

    assert_distribution(&vector, 10);
    assert!(vector.iter().all(|value| (value - 0.1).abs() < 1e-12));
}

#[test]
fn zero_bin_count_is_clamped_to_one() {
    let vector = build_distribution(&[1.0, 2.0], 0);

    assert_distribution(&vector, 1);
    assert_eq!(vector, vec![1.0]);
}

#[test]
fn distinct_magnitudes_occupy_distinct_bins() {
    let vector = build_distribution(&[25.0, 50.0, 100.0], 50);

    assert_distribution(&vector, 50);
    assert_eq!(occupied(&vector), 3);
}

#[test]
fn identical_magnitudes_collapse_into_one_bin() {
    let vector = build_distribution(&[7.0, 7.0, 7.0], 20);

    assert_distribution(&vector, 20);
    assert_eq!(occupied(&vector), 1);
    assert_eq!(vector[19], 1.0);
}

#[test]
fn integer_magnitudes_above_one_bin_do_not_alias_into_bin_zero() {
    // The old modulo projection put every integer in bin 0.
    let vector = build_distribution(&[1234.0, 9999.0], 50);

    assert_distribution(&vector, 50);
    assert_eq!(occupied(&vector), 2);
    assert_eq!(vector[0], 0.0);
}

#[test]
fn negative_values_use_their_magnitude() {
    let negative = build_distribution(&[-5.0], 10);
    let positive = build_distribution(&[5.0], 10);

    assert_eq!(negative, positive);
}

#[test]
fn non_finite_values_are_ignored() {
    let finite = build_distribution(&[3.0], 10);
    let with_noise = build_distribution(&[3.0, f64::NAN, f64::INFINITY], 10);

    assert_distribution(&with_noise, 10);
    assert_eq!(finite, with_noise);
}

#[test]
fn all_zero_input_falls_back_to_uniform() {
    let vector = build_distribution(&[0.0, 0.0], 8);

    assert_distribution(&vector, 8);
    assert!(vector.iter().all(|value| (value - 0.125).abs() < 1e-12));
}

// ── Live probes ────────────────────────────────────────────────────────────

#[test]
fn probe_records_real_telemetry() {
    let url = serve_once("0123456789", "application/json");
    let observation = probe_endpoint(&url);

    assert_eq!(observation.status_code, 200);
    assert!(observation.latency_ms >= 0.0);
    assert!(!observation.is_https);
    assert_eq!(observation.body_size_bytes, 10);
    assert!(observation.header_count >= 2);
    assert_ne!(observation.content_type_hash, 0);
}

#[test]
fn failed_probe_returns_a_zeroed_observation() {
    let observation = probe_endpoint("http://127.0.0.1:1/probe");

    assert_eq!(observation.status_code, 0);
    assert_eq!(observation.latency_ms, 0.0);
    assert_eq!(observation.header_count, 0);
    assert_eq!(observation.content_type_hash, 0);
    assert_eq!(observation.body_size_bytes, 0);
}

#[test]
fn https_urls_are_flagged_even_without_a_server() {
    let observation = probe_endpoint("https://127.0.0.1:1/probe");

    assert!(observation.is_https);
    assert_eq!(observation.status_code, 0);
}

#[test]
fn distributions_are_built_from_live_probes() {
    let first = serve_once("a", "text/plain");
    let second = serve_once("bb", "text/html");
    let endpoints = [first.as_str(), second.as_str()];

    let references = build_organic_distributions(Some(&endpoints), 16).expect("distributions");

    for vector in [
        &references.d1,
        &references.d2,
        &references.d3,
        &references.d4,
    ] {
        assert_distribution(vector, 16);
    }
    // No probe used HTTPS, so D2 mirrors D1.
    assert_eq!(references.d2, references.d1);
    // D4 is a rotated copy of D1.
    let mut rotated = references.d1.clone();
    let shift = (16 / 5).min(rotated.len());
    rotated.rotate_right(shift);
    uc_math::probability::normalise(&mut rotated);
    for (left, right) in references.d4.iter().zip(rotated.iter()) {
        assert!((left - right).abs() < 1e-9);
    }
}

#[test]
fn distinct_content_types_spread_across_the_header_distribution() {
    let json = serve_once("{}", "application/json");
    let html = serve_once("<>", "text/html");
    let png = serve_once("x", "image/png");
    let endpoints = [json.as_str(), html.as_str(), png.as_str()];

    let references = build_organic_distributions(Some(&endpoints), 32).expect("distributions");

    assert_eq!(occupied(&references.d3), 3);
}

#[test]
fn every_probe_failing_falls_back_to_dirichlet_priors() {
    let endpoints = ["http://127.0.0.1:1/a", "http://127.0.0.1:1/b"];

    let references = build_organic_distributions(Some(&endpoints), 24).expect("fallback");

    for vector in [
        &references.d1,
        &references.d2,
        &references.d3,
        &references.d4,
    ] {
        assert_distribution(vector, 24);
    }
    // The fallback is seeded, so it is reproducible.
    let again = build_organic_distributions(Some(&endpoints), 24).expect("fallback");
    for (left, right) in references.d1.iter().zip(again.d1.iter()) {
        assert!((left - right).abs() < 1e-12);
    }
}

// ── Probe summary ──────────────────────────────────────────────────────────

#[test]
fn probe_summary_reports_one_object_per_endpoint() {
    let url = serve_once("body", "text/plain");
    let endpoints = [url.as_str(), "http://127.0.0.1:1/dead"];

    let summary = probe_summary(Some(&endpoints));

    let array = summary.as_array().expect("array");
    assert_eq!(array.len(), 2);
    assert_eq!(array[0]["status_code"], 200);
    assert_eq!(array[0]["url"], url.as_str());
    assert_eq!(array[1]["status_code"], 0);
    for entry in array {
        for key in [
            "url",
            "latency_ms",
            "status_code",
            "is_https",
            "header_count",
            "content_type_hash",
            "body_size_bytes",
        ] {
            assert!(entry.get(key).is_some(), "missing {key}");
        }
    }
}
