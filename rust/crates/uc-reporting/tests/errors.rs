//! Message contract for [`ReportingError`].

use std::error::Error;

use uc_reporting::ReportingError;

#[test]
fn every_variant_renders_its_documented_message() {
    assert_eq!(
        ReportingError::InvalidTableName("users; DROP TABLE x".into()).to_string(),
        "invalid table name \"users; DROP TABLE x\"; table names must match [A-Za-z_][A-Za-z0-9_]*"
    );
}

#[test]
fn io_wraps_the_path_and_keeps_the_source() {
    let source = std::io::Error::new(std::io::ErrorKind::PermissionDenied, "denied");
    let error = ReportingError::io("C:/reports/export.csv", source);

    assert_eq!(
        error.to_string(),
        "io error at C:/reports/export.csv: denied"
    );
    let source = error.source().expect("io errors expose their source");
    assert_eq!(
        source.downcast_ref::<std::io::Error>().map(|io| io.kind()),
        Some(std::io::ErrorKind::PermissionDenied)
    );
}

#[test]
fn database_errors_convert_and_keep_their_source() {
    let error = ReportingError::from(rusqlite::Error::QueryReturnedNoRows);

    assert_eq!(error.to_string(), "database error: Query returned no rows");
    assert!(error.source().is_some());
}

#[test]
fn json_errors_convert_and_keep_their_source() {
    let source = serde_json::from_str::<serde_json::Value>("{").expect_err("invalid json");
    let error = ReportingError::from(source);

    assert!(error.to_string().starts_with("json error: "));
    assert!(error.source().is_some());
}

#[test]
fn errors_are_send_and_sync() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<ReportingError>();
}
