//! Table export as JSON rows.
//!
//! The reference only exports CSV (`engine/reporting/csv_exporter.py`); the
//! command line replacing the dashboard needs machine-readable output as well,
//! so this exposes the same rows with the same value rendering as
//! [`crate::csv_export::export_table_to_csv_strict`].

use std::path::Path;

use rusqlite::Connection;
use serde_json::{Map, Value};

use crate::csv_export::{render_value, validate_table_name};
use crate::error::{ReportingError, ReportingResult};

/// One exported row, keyed by column name.
pub type ExportedRow = Map<String, Value>;

/// Read every row of `table` as JSON values.
///
/// Values render exactly as the CSV export renders them — `NULL` becomes
/// `null`, integers and finite reals become numbers, text becomes a string,
/// blobs become Python's `b'...'` repr — so a CSV and a JSON export of the same
/// table agree field by field. Non-finite reals have no JSON number, so they
/// keep Python's `repr` text.
pub fn read_table_rows(
    db_path: impl AsRef<Path>,
    table: &str,
) -> ReportingResult<Vec<ExportedRow>> {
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

    let mut rows: Vec<ExportedRow> = Vec::new();
    while let Some(row) = rows_iter.next()? {
        let mut rendered = ExportedRow::new();
        for (index, column) in column_names.iter().enumerate() {
            let value = row.get_ref(index)?;
            let json = match value {
                rusqlite::types::ValueRef::Null => Value::Null,
                rusqlite::types::ValueRef::Integer(number) => Value::from(number),
                rusqlite::types::ValueRef::Real(number) => serde_json::Number::from_f64(number)
                    .map(Value::Number)
                    .unwrap_or_else(|| Value::String(render_value(value))),
                _ => Value::String(render_value(value)),
            };
            rendered.insert(column.clone(), json);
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
    }
    Ok(rows)
}

/// Render rows as a JSON array.
pub fn rows_to_json(rows: &[ExportedRow]) -> Value {
    Value::Array(rows.iter().cloned().map(Value::Object).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;

    fn fixture(dir: &Path) -> std::path::PathBuf {
        let db_path = dir.join("rows.sqlite");
        let conn = Connection::open(&db_path).expect("open");
        conn.execute_batch(
            "CREATE TABLE accounts (email TEXT, password TEXT, checked INTEGER, score REAL, note TEXT);\
             CREATE TABLE empty_table (id INTEGER);",
        )
        .expect("schema");
        conn.execute(
            "INSERT INTO accounts VALUES (?1, ?2, ?3, ?4, ?5)",
            rusqlite::params![
                "a@example.com",
                "secret",
                1i64,
                0.5f64,
                Option::<String>::None
            ],
        )
        .expect("row");
        db_path
    }

    #[test]
    fn rows_carry_column_names_and_json_types() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db_path = fixture(dir.path());
        let rows = read_table_rows(&db_path, "accounts").expect("rows");
        assert_eq!(rows.len(), 1);
        let row = &rows[0];
        assert_eq!(row["email"], Value::String("a@example.com".to_string()));
        assert_eq!(row["checked"], Value::from(1));
        assert_eq!(row["score"], serde_json::json!(0.5));
        assert_eq!(row["note"], Value::Null);

        let document = rows_to_json(&rows);
        assert_eq!(document.as_array().map(Vec::len), Some(1));
        assert_eq!(document[0]["email"], "a@example.com");
    }

    #[test]
    fn an_empty_table_reads_as_no_rows() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db_path = fixture(dir.path());
        assert!(read_table_rows(&db_path, "empty_table")
            .expect("rows")
            .is_empty());
        assert_eq!(rows_to_json(&[]), Value::Array(Vec::new()));
    }

    #[test]
    fn unsafe_table_names_are_rejected() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db_path = fixture(dir.path());
        let error = read_table_rows(&db_path, "accounts; DROP TABLE accounts").expect_err("guard");
        assert!(matches!(error, ReportingError::InvalidTableName(_)));
    }

    #[test]
    fn a_missing_table_is_an_error_here() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db_path = fixture(dir.path());
        assert!(read_table_rows(&db_path, "absent").is_err());
    }
}
