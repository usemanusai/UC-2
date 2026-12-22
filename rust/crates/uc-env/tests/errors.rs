//! Message contract for [`EnvError`].

use std::error::Error;

use uc_env::EnvError;

#[test]
fn every_variant_renders_its_documented_message() {
    let cases = [
        (
            EnvError::Manifest("no matching build".into()),
            "driver manifest error: no matching build",
        ),
        (
            EnvError::Command {
                command: "taskkill /IM chrome.exe".into(),
                message: "access denied".into(),
            },
            "command 'taskkill /IM chrome.exe' failed: access denied",
        ),
    ];

    for (error, expected) in cases {
        assert_eq!(error.to_string(), expected);
    }
}

#[test]
fn io_wraps_the_path_and_keeps_the_source() {
    let source = std::io::Error::new(std::io::ErrorKind::AlreadyExists, "exists");
    let error = EnvError::io("C:/profiles/one", source);

    assert_eq!(error.to_string(), "io error at C:/profiles/one: exists");
    let source = error.source().expect("io errors expose their source");
    assert_eq!(
        source.downcast_ref::<std::io::Error>().map(|io| io.kind()),
        Some(std::io::ErrorKind::AlreadyExists)
    );
}

#[test]
fn json_errors_convert_and_keep_their_source() {
    let source = serde_json::from_str::<serde_json::Value>("{").expect_err("invalid json");
    let error = EnvError::from(source);

    assert!(error.to_string().starts_with("json error: "));
    assert!(error.source().is_some());
}

#[test]
fn archive_errors_convert_and_keep_their_source() {
    let error = EnvError::from(zip::result::ZipError::FileNotFound);

    assert_eq!(
        error.to_string(),
        "archive error: specified file not found in archive"
    );
    assert!(error.source().is_some());
}

#[test]
fn errors_are_send_and_sync() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<EnvError>();
}
