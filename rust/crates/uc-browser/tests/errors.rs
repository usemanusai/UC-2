//! Message contract for [`BrowserError`].
//!
//! These strings reach the operator through the CLI and the report, so the
//! wording and the source chain are asserted here.

use std::error::Error;

use uc_browser::BrowserError;

#[test]
fn every_variant_renders_its_documented_message() {
    let cases = [
        (
            BrowserError::DevTools("no target".into()),
            "devtools error: no target",
        ),
        (
            BrowserError::Timeout {
                port: 9222,
                seconds: 30,
            },
            "chrome debugging port 9222 did not open within 30s",
        ),
        (
            BrowserError::Launch("binary missing".into()),
            "chrome launch failed: binary missing",
        ),
        (
            BrowserError::Cdp {
                method: "Page.navigate".into(),
                message: "net::ERR_NAME_NOT_RESOLVED".into(),
            },
            "cdp error in Page.navigate: net::ERR_NAME_NOT_RESOLVED",
        ),
        (
            BrowserError::Identity("fingerprint drift".into()),
            "identity check failed: fingerprint drift",
        ),
    ];

    for (error, expected) in cases {
        assert_eq!(error.to_string(), expected);
    }
}

#[test]
fn io_wraps_the_path_and_keeps_the_source() {
    let source = std::io::Error::new(std::io::ErrorKind::NotFound, "no such file");
    let error = BrowserError::io("C:/profiles/one", source);

    assert_eq!(
        error.to_string(),
        "io error at C:/profiles/one: no such file"
    );
    let source = error.source().expect("io errors expose their source");
    assert_eq!(
        source.downcast_ref::<std::io::Error>().map(|io| io.kind()),
        Some(std::io::ErrorKind::NotFound)
    );
}

#[test]
fn json_errors_convert_and_keep_their_source() {
    let source = serde_json::from_str::<serde_json::Value>("{").expect_err("invalid json");
    let error = BrowserError::from(source);

    assert!(error.to_string().starts_with("json error: "));
    assert!(
        error.source().is_some(),
        "the serde error stays reachable as the source"
    );
}

#[tokio::test]
async fn transport_errors_convert_and_keep_their_source() {
    let source = reqwest::Client::new()
        .get("http://127.0.0.1:1/")
        .send()
        .await
        .expect_err("nothing listens on port 1");
    let error = BrowserError::from(source);

    assert!(error.to_string().starts_with("devtools transport error: "));
    assert!(error.source().is_some());
}

#[test]
fn errors_are_send_and_sync() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<BrowserError>();
}
