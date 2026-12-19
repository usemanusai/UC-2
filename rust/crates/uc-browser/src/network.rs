//! Network fingerprint shaping primitives.
//!
//! Port of the data-driven half of `network_stealth.py`:
//!
//! * the JA4/HTTP2 constants Chrome presents (`HTTP2_SETTINGS`,
//!   `HTTP2_WINDOW_UPDATE_DELTA`),
//! * `get_spoofed_network_parameters` — the Gaussian-copula fingerprint from
//!   `uc-math::entropy`,
//! * `create_ja4_ssl_context`'s cipher ordering (the Rust TLS stack is rustls,
//!   so the ordered suite list is exposed as data rather than a context),
//! * `inject_cookies_cdp` — cookie warm-up over CDP.
//!
//! The socket monkeypatch, h2 settings patch, proxy IP extraction, and GeoLite2
//! residential-ASN checks remain Python-only; they are tracked in PORT_PLAN.

use serde_json::{json, Value};
use uc_math::entropy::synthesize_behavioral_fingerprint;

use crate::cdp::CdpSession;
use crate::error::{BrowserError, BrowserResult};

/// HTTP/2 `WINDOW_UPDATE` increment Chrome uses.
pub const HTTP2_WINDOW_UPDATE_DELTA: i64 = 15_663_105;

/// Chrome JA4 cipher suites, in the order the Python helper installs them.
pub const CHROME_JA4_CIPHERS: [&str; 8] = [
    "ECDHE-ECDSA-AES128-GCM-SHA256",
    "ECDHE-RSA-AES128-GCM-SHA256",
    "ECDHE-ECDSA-AES256-GCM-SHA384",
    "ECDHE-RSA-AES256-GCM-SHA384",
    "ECDHE-ECDSA-CHACHA20-POLY1305",
    "ECDHE-RSA-CHACHA20-POLY1305",
    "AES128-GCM-SHA256",
    "AES256-GCM-SHA384",
];

/// HTTP/2 settings frame values presented by the client.
pub fn http2_settings() -> Value {
    json!({
        "HEADER_TABLE_SIZE": 65_536,
        "INITIAL_WINDOW_SIZE": 6_291_456,
        "MAX_CONCURRENT_STREAMS": 1_000,
        "MAX_FRAME_SIZE": 16_384,
        "MAX_HEADER_LIST_SIZE": 262_144,
    })
}

/// Cipher order derived from the fingerprint's extension count.
///
/// Python reverses the Chrome list when the extension count is even, which is
/// the entropy-driven JA4 variation; the same rule applies here.
pub fn ja4_cipher_suites(extension_count: i64) -> Vec<&'static str> {
    if extension_count % 2 == 0 {
        CHROME_JA4_CIPHERS.iter().rev().copied().collect()
    } else {
        CHROME_JA4_CIPHERS.to_vec()
    }
}

/// Dynamic network parameters from the Gaussian-copula fingerprint.
pub fn spoofed_network_parameters(seed: Option<u64>) -> Value {
    let fingerprint = synthesize_behavioral_fingerprint(None, seed);
    serde_json::to_value(fingerprint).unwrap_or_else(|_| {
        json!({
            "tls_extension_count": 12,
            "tcp_window_size": 64_240,
            "http2_max_frame_size": 16_384,
            "js_timing_latency_ms": 1.2,
        })
    })
}

/// Inject cookies through `Network.setCookie`, returning how many were accepted.
///
/// Malformed cookies are logged and skipped, matching the Python helper's
/// tolerance; a malformed document is a typed error.
pub async fn inject_cookies(session: &mut CdpSession, cookies: &[Value]) -> BrowserResult<usize> {
    let mut injected = 0usize;
    for cookie in cookies {
        match session.call("Network.setCookie", cookie.clone()).await {
            Ok(result) => {
                if result.get("success").and_then(Value::as_bool) == Some(false) {
                    tracing::warn!("[Network] Chrome rejected cookie {:?}", cookie.get("name"));
                } else {
                    injected += 1;
                }
            }
            Err(error) => {
                tracing::warn!(
                    "[Network] Cookie injection failed for {:?}: {error}",
                    cookie.get("name")
                );
            }
        }
    }
    tracing::info!("[Network] Injected {injected} historical cookies.");
    Ok(injected)
}

/// Parse a cookie JSON array and inject it.
pub async fn inject_cookies_json(session: &mut CdpSession, raw: &str) -> BrowserResult<usize> {
    let cookies: Vec<Value> = serde_json::from_str(raw).map_err(|error| {
        BrowserError::DevTools(format!("cookie document is not a JSON array: {error}"))
    })?;
    inject_cookies(session, &cookies).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::launch::LaunchOptions;
    use crate::process::launch;
    use std::time::Duration;

    #[test]
    fn http2_settings_match_python() {
        let settings = http2_settings();
        assert_eq!(settings["HEADER_TABLE_SIZE"], 65_536);
        assert_eq!(settings["INITIAL_WINDOW_SIZE"], 6_291_456);
        assert_eq!(settings["MAX_CONCURRENT_STREAMS"], 1_000);
        assert_eq!(settings["MAX_FRAME_SIZE"], 16_384);
        assert_eq!(settings["MAX_HEADER_LIST_SIZE"], 262_144);
        assert_eq!(HTTP2_WINDOW_UPDATE_DELTA, 15_663_105);
    }

    #[test]
    fn cipher_order_follows_extension_parity() {
        let even = ja4_cipher_suites(12);
        assert_eq!(even.len(), 8);
        assert_eq!(even[0], "AES256-GCM-SHA384");
        assert_eq!(even[7], "ECDHE-ECDSA-AES128-GCM-SHA256");

        let odd = ja4_cipher_suites(11);
        assert_eq!(odd[0], "ECDHE-ECDSA-AES128-GCM-SHA256");
        assert_eq!(odd[7], "AES256-GCM-SHA384");
    }

    #[test]
    fn fingerprint_parameters_are_seeded_and_bounded() {
        let first = spoofed_network_parameters(Some(42));
        let second = spoofed_network_parameters(Some(42));
        assert_eq!(first, second);
        for key in [
            "tls_extension_count",
            "tcp_window_size",
            "http2_max_frame_size",
            "js_timing_latency_ms",
        ] {
            assert!(first.get(key).is_some(), "missing {key}");
        }
        let extensions = first["tls_extension_count"].as_i64().unwrap_or(0);
        assert!((8..=16).contains(&extensions));
        let frame = first["http2_max_frame_size"].as_i64().unwrap_or(0);
        assert!((16_384..=65_536).contains(&frame));
        assert!(first["tcp_window_size"].as_i64().unwrap_or(0) > 0);
        assert!(first["js_timing_latency_ms"].as_f64().unwrap_or(0.0) > 0.0);
    }

    #[tokio::test]
    async fn injects_cookies_into_a_real_browser() {
        let _browser_guard = crate::test_support::chrome_test_lock();
        let Some(binary) = uc_env::find_chrome_binary() else {
            eprintln!("Chrome not installed; skipping cookie smoke test.");
            return;
        };
        let dir = tempfile::tempdir().expect("tempdir");
        let options = LaunchOptions::new(binary, dir.path().join("profile"))
            .with_headless(true)
            .with_start_url("about:blank")
            .with_timeout(Duration::from_secs(60));
        let mut browser = launch(&options).await.expect("launch");
        browser.prune_tabs(None, None).await.expect("prune");
        let mut session = CdpSession::attach(&browser, None).await.expect("attach");

        let injected = inject_cookies(
            &mut session,
            &[json!({"name": "uc", "value": "1", "url": "https://example.com"})],
        )
        .await
        .expect("inject");
        assert_eq!(injected, 1);

        let error = inject_cookies_json(&mut session, "{\"not\": \"an array\"}")
            .await
            .expect_err("document shape");
        assert!(matches!(error, BrowserError::DevTools(_)));

        browser.kill();
    }
}
