//! CSV export benchmark over a 10 000-row table.
//!
//! Phase 11 asks for a benchmark on the export path the dashboard's export
//! buttons drove. The table is built in a temporary SQLite file with the shape
//! `uc ingest import` produces:
//!
//! ```text
//! cargo run --release --example csv_bench -p uc-reporting -- 10000
//! ```

use std::time::Instant;

use rusqlite::Connection;
use uc_reporting::{export_table_to_csv, read_table_rows};

fn main() {
    let rows: usize = std::env::args()
        .nth(1)
        .and_then(|arg| arg.parse().ok())
        .unwrap_or(10_000);

    let dir = tempfile::tempdir().expect("tempdir");
    let db_path = dir.path().join("accounts.db");
    {
        let conn = Connection::open(&db_path).expect("open");
        conn.execute_batch(
            "CREATE TABLE accounts (email TEXT NOT NULL, password TEXT NOT NULL,\
             checked INTEGER NOT NULL DEFAULT 0, cookie_path TEXT DEFAULT NULL,\
             credential_token TEXT DEFAULT NULL);",
        )
        .expect("schema");
        let transaction = conn.unchecked_transaction().expect("transaction");
        for index in 0..rows {
            transaction
                .execute(
                    "INSERT INTO accounts VALUES (?1, ?2, ?3, ?4, ?5)",
                    rusqlite::params![
                        format!("user{index}@example.test"),
                        format!("pw-{index}-secret"),
                        0i64,
                        Option::<String>::None,
                        format!("{index:064x}"),
                    ],
                )
                .expect("row");
        }
        transaction.commit().expect("commit");
    }

    let csv_path = dir.path().join("accounts.csv");
    let start = Instant::now();
    let written = export_table_to_csv(&db_path, "accounts", &csv_path).expect("csv");
    let csv_elapsed = start.elapsed();
    assert!(written, "the fixture always has rows");

    let start = Instant::now();
    let read = read_table_rows(&db_path, "accounts").expect("rows");
    let json_elapsed = start.elapsed();
    assert_eq!(read.len(), rows);

    let csv_bytes = std::fs::metadata(&csv_path)
        .map(|meta| meta.len())
        .unwrap_or(0);

    println!("rows        : {rows}");
    println!(
        "csv         : {:.4}s ({csv_bytes} bytes)",
        csv_elapsed.as_secs_f64()
    );
    println!("json        : {:.4}s", json_elapsed.as_secs_f64());
    if rows > 0 {
        println!(
            "csv per row : {:.1} us",
            csv_elapsed.as_secs_f64() * 1e6 / rows as f64
        );
        println!(
            "json per row: {:.1} us",
            json_elapsed.as_secs_f64() * 1e6 / rows as f64
        );
    }
}
