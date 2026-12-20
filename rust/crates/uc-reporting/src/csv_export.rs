//! SQLite table export to CSV.
//!
//! Port of `engine/reporting/csv_exporter.py`. The Python helper validates the
//! table name against `^[A-Za-z_][A-Za-z0-9_]*$` (SQL-injection guard), streams
//! every row of `SELECT * FROM <table>` through `csv.DictWriter`, and returns
//! `False` when the table is empty or the export fails. Column order and value
//! formatting follow the CPython `sqlite3` + `csv` behaviour: `None` becomes an
//! empty field, floats use `repr`, blobs use the `b'...'` bytes repr, and rows
//! are terminated with CRLF.

use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::Path;

use rusqlite::types::ValueRef;
use rusqlite::Connection;

use crate::error::{ReportingError, ReportingResult};

/// Return `true` when `name` is a safe SQL identifier.
///
/// Mirrors the Python `_SAFE_TABLE_RE` guard: an ASCII letter or underscore
/// followed by ASCII letters, digits, or underscores.
pub fn validate_table_name(name: &str) -> bool {
    let mut chars = name.chars();
    match chars.next() {
        Some(first) if first.is_ascii_alphabetic() || first == '_' => {}
        _ => return false,
    }
    chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Export `table` from the SQLite database at `db_path` into `output_csv_path`.
///
/// Returns `Ok(true)` when rows were written, `Ok(false)` when the table held
/// no rows or the export failed (the Python contract), and
/// [`ReportingError::InvalidTableName`] when the guard rejects the name.
pub fn export_table_to_csv(
    db_path: impl AsRef<Path>,
    table: &str,
    output_csv_path: impl AsRef<Path>,
) -> ReportingResult<bool> {
    match export_table_to_csv_strict(db_path, table, output_csv_path) {
        Ok(written) => Ok(written),
        Err(ReportingError::InvalidTableName(name)) => Err(ReportingError::InvalidTableName(name)),
        Err(error) => {
            tracing::error!("Failed to export CSV: {error}");
            Ok(false)
        }
    }
}

/// Strict variant of [`export_table_to_csv`] that surfaces database and I/O
/// failures instead of collapsing them into `false`.
pub fn export_table_to_csv_strict(
    db_path: impl AsRef<Path>,
    table: &str,
    output_csv_path: impl AsRef<Path>,
) -> ReportingResult<bool> {
    if !validate_table_name(table) {
        return Err(ReportingError::InvalidTableName(table.to_string()));
    }

    let db_path = db_path.as_ref();
    let conn = Connection::open(db_path)?;
    let mut stmt = conn.prepare(&format!("SELECT * FROM \"{table}\""))?;

    let column_names: Vec<String> = stmt
        .column_names()
        .into_iter()
        .map(str::to_string)
        .collect();
    let mut rows_iter = stmt.query([])?;

    let mut rows: Vec<Vec<String>> = Vec::new();
    while let Some(row) = rows_iter.next()? {
        let mut rendered = Vec::with_capacity(column_names.len());
        for index in 0..column_names.len() {
            let value = row.get_ref(index)?;
            rendered.push(render_value(value));
        }
        rows.push(rendered);
    }
    drop(rows_iter);
    drop(stmt);

    if rows.is_empty() {
        tracing::warn!(
            "No data found in table '{}' in '{}'.",
            table,
            db_path.display()
        );
        return Ok(false);
    }

    let output_csv_path = output_csv_path.as_ref();
    let file = File::create(output_csv_path)
        .map_err(|source| ReportingError::io(output_csv_path.display(), source))?;
    let mut writer = BufWriter::new(file);

    write_csv_row(&mut writer, &column_names)
        .map_err(|source| ReportingError::io(output_csv_path.display(), source))?;
    for row in &rows {
        write_csv_row(&mut writer, row)
            .map_err(|source| ReportingError::io(output_csv_path.display(), source))?;
    }
    writer
        .flush()
        .map_err(|source| ReportingError::io(output_csv_path.display(), source))?;

    tracing::info!(
        "Successfully exported {} rows to {}",
        rows.len(),
        output_csv_path.display()
    );
    Ok(true)
}

fn write_csv_row<W: Write>(writer: &mut W, fields: &[String]) -> std::io::Result<()> {
    for (index, field) in fields.iter().enumerate() {
        if index > 0 {
            writer.write_all(b",")?;
        }
        writer.write_all(quote_field(field).as_bytes())?;
    }
    writer.write_all(b"\r\n")
}

/// Apply the `csv` module's minimal quoting rules.
fn quote_field(field: &str) -> String {
    let needs_quotes = field.chars().any(|c| matches!(c, ',' | '"' | '\r' | '\n'));
    if !needs_quotes {
        return field.to_string();
    }
    let mut quoted = String::with_capacity(field.len() + 2);
    quoted.push('"');
    for c in field.chars() {
        if c == '"' {
            quoted.push('"');
        }
        quoted.push(c);
    }
    quoted.push('"');
    quoted
}

pub(crate) fn render_value(value: ValueRef<'_>) -> String {
    match value {
        ValueRef::Null => String::new(),
        ValueRef::Integer(number) => number.to_string(),
        ValueRef::Real(number) => python_float_repr(number),
        ValueRef::Text(bytes) => String::from_utf8_lossy(bytes).into_owned(),
        ValueRef::Blob(bytes) => python_bytes_repr(bytes),
    }
}

/// `repr()` of a Python `float`, including its short-repr exponent rules.
fn python_float_repr(value: f64) -> String {
    if value.is_nan() {
        return "nan".to_string();
    }
    if value.is_infinite() {
        return if value.is_sign_positive() {
            "inf"
        } else {
            "-inf"
        }
        .to_string();
    }
    if value == 0.0 {
        return if value.is_sign_negative() {
            "-0.0"
        } else {
            "0.0"
        }
        .to_string();
    }

    let magnitude = value.abs();
    let exponent = magnitude.log10().floor() as i32;
    if !(-4..16).contains(&exponent) {
        return normalize_exponent(format!("{value:e}"));
    }

    let mut rendered = format!("{value}");
    if !rendered.contains('.') {
        rendered.push_str(".0");
    }
    rendered
}

/// Convert Rust's `1e20` / `1.5e-5` exponent form to Python's `1e+20` / `1.5e-05`.
fn normalize_exponent(rendered: String) -> String {
    let Some((mantissa, exponent)) = rendered.split_once('e') else {
        return rendered;
    };
    let (sign, digits) = match exponent.strip_prefix('-') {
        Some(rest) => ('-', rest),
        None => ('+', exponent.strip_prefix('+').unwrap_or(exponent)),
    };
    let digits = if digits.len() < 2 {
        format!("{digits:0>2}")
    } else {
        digits.to_string()
    };
    format!("{mantissa}e{sign}{digits}")
}

/// `repr()` of a Python `bytes` object.
fn python_bytes_repr(bytes: &[u8]) -> String {
    let mut rendered = String::from("b'");
    for &byte in bytes {
        match byte {
            b'\\' => rendered.push_str("\\\\"),
            b'\'' => rendered.push_str("\\'"),
            b'\t' => rendered.push_str("\\t"),
            b'\n' => rendered.push_str("\\n"),
            b'\r' => rendered.push_str("\\r"),
            0x20..=0x7e => rendered.push(byte as char),
            _ => rendered.push_str(&format!("\\x{byte:02x}")),
        }
    }
    rendered.push('\'');
    rendered
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture_db(dir: &Path) -> std::path::PathBuf {
        let db_path = dir.join("results.sqlite");
        let conn = Connection::open(&db_path).expect("open fixture db");
        conn.execute_batch(
            "CREATE TABLE hits (email TEXT, password TEXT, score REAL, note TEXT);\
             CREATE TABLE empty_table (id INTEGER);",
        )
        .expect("schema");
        conn.execute(
            "INSERT INTO hits VALUES (?1, ?2, ?3, ?4)",
            rusqlite::params!["a@example.com", "p,w\"d", 1.0, Option::<String>::None],
        )
        .expect("row one");
        conn.execute(
            "INSERT INTO hits VALUES (?1, ?2, ?3, ?4)",
            rusqlite::params!["b@example.com", "line\nbreak", 0.25, "plain"],
        )
        .expect("row two");
        db_path
    }

    #[test]
    fn validates_table_names() {
        assert!(validate_table_name("hits"));
        assert!(validate_table_name("_internal_2"));
        assert!(!validate_table_name(""));
        assert!(!validate_table_name("2hits"));
        assert!(!validate_table_name("hits; DROP TABLE x"));
        assert!(!validate_table_name("hits table"));
    }

    #[test]
    fn exports_rows_with_python_csv_semantics() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db_path = fixture_db(dir.path());
        let csv_path = dir.path().join("hits.csv");

        let exported = export_table_to_csv(&db_path, "hits", &csv_path).expect("export");
        assert!(exported);

        let contents = std::fs::read_to_string(&csv_path).expect("csv contents");
        assert_eq!(
            contents,
            "email,password,score,note\r\n\
             a@example.com,\"p,w\"\"d\",1.0,\r\n\
             b@example.com,\"line\nbreak\",0.25,plain\r\n"
        );
    }

    #[test]
    fn empty_table_returns_false_and_writes_nothing() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db_path = fixture_db(dir.path());
        let csv_path = dir.path().join("empty.csv");

        let exported = export_table_to_csv(&db_path, "empty_table", &csv_path).expect("export");
        assert!(!exported);
        assert!(!csv_path.exists());
    }

    #[test]
    fn rejects_unsafe_table_names() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db_path = fixture_db(dir.path());
        let error =
            export_table_to_csv(&db_path, "hits; DROP TABLE hits", dir.path().join("x.csv"))
                .expect_err("guard");
        assert!(matches!(error, ReportingError::InvalidTableName(_)));
    }

    #[test]
    fn missing_table_matches_python_false_contract() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db_path = fixture_db(dir.path());
        let csv_path = dir.path().join("missing.csv");
        let exported = export_table_to_csv(&db_path, "absent", &csv_path).expect("export");
        assert!(!exported);
        assert!(!csv_path.exists());
    }

    #[test]
    fn formats_floats_like_python_repr() {
        assert_eq!(python_float_repr(1.0), "1.0");
        assert_eq!(python_float_repr(-0.0), "-0.0");
        assert_eq!(python_float_repr(0.25), "0.25");
        assert_eq!(python_float_repr(1e20), "1e+20");
        assert_eq!(python_float_repr(1.5e20), "1.5e+20");
        assert_eq!(python_float_repr(1.5e-5), "1.5e-05");
        assert_eq!(python_float_repr(1234567890123456.0), "1234567890123456.0");
    }

    #[test]
    fn formats_blobs_like_python_repr() {
        assert_eq!(python_bytes_repr(b"ab'c\\n"), "b'ab\\'c\\\\n'");
        assert_eq!(python_bytes_repr(&[0x00, 0xff]), "b'\\x00\\xff'");
    }
}
