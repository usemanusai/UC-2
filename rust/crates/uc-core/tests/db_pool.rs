//! Integration coverage for `uc_core::db`.
//!
//! The pool, the row rendering, and the synchronous singleton shim are all
//! exercised against real SQLite files in a temporary directory. The singleton
//! cases share one process-global slot, so they are serialised by a mutex.

use std::path::PathBuf;
use std::sync::Mutex as StdMutex;

use serde_json::json;
use uc_core::db::{
    close_pool, default_pragmas, get_pool, init_pool, is_pool_ready, DatabasePool, DbRow, SqlParam,
};
use uc_core::error::UcError;

/// The synchronous shim is process-global, so those cases run one at a time.
static SYNC_LOCK: StdMutex<()> = StdMutex::new(());

fn temp_db(name: &str) -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join(name);
    (dir, path)
}

// ── Pragma contract ────────────────────────────────────────────────────────

#[test]
fn default_pragmas_match_the_python_pool() {
    assert_eq!(
        default_pragmas(),
        vec![
            ("journal_mode".to_string(), "WAL".to_string()),
            ("foreign_keys".to_string(), "ON".to_string()),
            ("synchronous".to_string(), "NORMAL".to_string()),
            ("busy_timeout".to_string(), "5000".to_string()),
        ]
    );
}

// ── SqlParam conversions ───────────────────────────────────────────────────

#[test]
fn params_convert_from_every_scalar_shape() {
    assert_eq!(SqlParam::from("text"), SqlParam::Text("text".into()));
    assert_eq!(
        SqlParam::from("owned".to_string()),
        SqlParam::Text("owned".into())
    );
    assert_eq!(SqlParam::from(7_i64), SqlParam::Integer(7));
    assert_eq!(SqlParam::from(1.5_f64), SqlParam::Real(1.5));
    assert_eq!(SqlParam::from(true), SqlParam::Integer(1));
    assert_eq!(SqlParam::from(false), SqlParam::Integer(0));
    assert_eq!(SqlParam::from(None::<String>), SqlParam::Null);
    assert_eq!(
        SqlParam::from(Some("value".to_string())),
        SqlParam::Text("value".into())
    );
}

// ── DbRow construction ─────────────────────────────────────────────────────

#[test]
fn an_empty_row_renders_nothing() {
    let row = DbRow::default();

    assert_eq!(row.column_names().count(), 0);
    assert_eq!(row.get("anything"), None);
    assert_eq!(row.get_str("anything"), None);
    assert!(row.to_map().is_empty());
}

// ── Async pool ─────────────────────────────────────────────────────────────

#[tokio::test]
async fn initialize_creates_the_file_and_applies_pragmas() {
    let (_dir, path) = temp_db("nested/pool.db");
    let pool = DatabasePool::new(&path, 2);

    assert_eq!(pool.db_path(), path.as_path());
    pool.initialize().expect("initialize");
    assert!(path.exists());

    let rows = pool
        .execute("PRAGMA journal_mode", &[])
        .await
        .expect("pragma query");
    assert_eq!(rows[0].get_str("journal_mode").as_deref(), Some("wal"));

    let rows = pool
        .execute("PRAGMA foreign_keys", &[])
        .await
        .expect("pragma query");
    assert_eq!(rows[0].get_str("foreign_keys").as_deref(), Some("1"));

    pool.close();
}

#[tokio::test]
async fn initialize_is_idempotent() {
    let (_dir, path) = temp_db("idempotent.db");
    let pool = DatabasePool::new(&path, 1);

    pool.initialize().expect("first");
    pool.initialize().expect("second");

    pool.close();
}

#[tokio::test]
async fn with_pragmas_overrides_and_extends() {
    let (_dir, path) = temp_db("pragmas.db");
    let base = DatabasePool::new(&path, 1);
    let pool = DatabasePool::with_pragmas(
        &base,
        [
            ("synchronous".to_string(), "FULL".to_string()),
            ("cache_size".to_string(), "-2000".to_string()),
        ],
    );

    pool.initialize().expect("initialize");
    let rows = pool
        .execute("PRAGMA synchronous", &[])
        .await
        .expect("pragma");
    assert_eq!(rows[0].get_str("synchronous").as_deref(), Some("2"));

    let rows = pool
        .execute("PRAGMA journal_mode", &[])
        .await
        .expect("pragma");
    assert_eq!(rows[0].get_str("journal_mode").as_deref(), Some("wal"));

    pool.close();
}

#[tokio::test]
async fn a_zero_pool_size_is_clamped_to_one() {
    let (_dir, path) = temp_db("clamped.db");
    let pool = DatabasePool::new(&path, 0);
    pool.initialize().expect("initialize");

    let rows = pool.execute("SELECT 1 AS one", &[]).await.expect("select");
    assert_eq!(rows[0].get_str("one").as_deref(), Some("1"));

    pool.close();
}

#[tokio::test]
async fn execute_binds_every_parameter_type() {
    let (_dir, path) = temp_db("params.db");
    let pool = DatabasePool::new(&path, 1);
    pool.execute(
        "CREATE TABLE t (i INTEGER, r REAL, s TEXT, b BLOB, n TEXT)",
        &[],
    )
    .await
    .expect("create");

    pool.execute(
        "INSERT INTO t VALUES (?, ?, ?, ?, ?)",
        &[
            SqlParam::Integer(42),
            SqlParam::Real(2.5),
            SqlParam::Text("text".into()),
            SqlParam::Blob(vec![0xde, 0xad]),
            SqlParam::Null,
        ],
    )
    .await
    .expect("insert");

    let rows = pool
        .execute("SELECT i, r, s, b, n FROM t", &[])
        .await
        .expect("select");
    assert_eq!(rows[0].get("i"), Some(&json!(42)));
    assert_eq!(rows[0].get("r"), Some(&json!(2.5)));
    assert_eq!(rows[0].get("s"), Some(&json!("text")));
    // Blobs are hex encoded so a JSON document can carry them.
    assert_eq!(rows[0].get("b"), Some(&json!("dead")));
    assert_eq!(rows[0].get("n"), Some(&json!(null)));

    pool.close();
}

#[tokio::test]
async fn row_helpers_render_scalars() {
    let (_dir, path) = temp_db("rows.db");
    let pool = DatabasePool::new(&path, 1);
    pool.execute("CREATE TABLE t (id INTEGER, label TEXT, note TEXT)", &[])
        .await
        .expect("create");
    pool.execute("INSERT INTO t VALUES (1, 'alpha', NULL)", &[])
        .await
        .expect("insert");

    let rows = pool
        .execute("SELECT id, label, note FROM t", &[])
        .await
        .expect("select");
    let row = &rows[0];

    assert_eq!(
        row.column_names().collect::<Vec<_>>(),
        vec!["id", "label", "note"]
    );
    assert_eq!(row.get_str("id").as_deref(), Some("1"));
    assert_eq!(row.get_str("label").as_deref(), Some("alpha"));
    assert_eq!(row.get_str("note").as_deref(), Some(""));
    assert_eq!(row.get_str("absent"), None);

    let map = row.to_map();
    assert_eq!(map.get("label"), Some(&json!("alpha")));
    assert_eq!(map.len(), 3);

    pool.close();
}

#[tokio::test]
async fn executemany_commits_the_whole_batch() {
    let (_dir, path) = temp_db("batch.db");
    let pool = DatabasePool::new(&path, 1);
    pool.execute("CREATE TABLE t (value INTEGER)", &[])
        .await
        .expect("create");

    pool.executemany(
        "INSERT INTO t VALUES (?)",
        &[
            vec![SqlParam::Integer(1)],
            vec![SqlParam::Integer(2)],
            vec![SqlParam::Integer(3)],
        ],
    )
    .await
    .expect("batch");

    let rows = pool
        .execute("SELECT COUNT(*) AS total FROM t", &[])
        .await
        .expect("count");
    assert_eq!(rows[0].get_str("total").as_deref(), Some("3"));

    pool.close();
}

#[tokio::test]
async fn executemany_on_an_empty_batch_is_a_noop() {
    let (_dir, path) = temp_db("empty-batch.db");
    let pool = DatabasePool::new(&path, 1);
    pool.execute("CREATE TABLE t (value INTEGER)", &[])
        .await
        .expect("create");

    pool.executemany("INSERT INTO t VALUES (?)", &[])
        .await
        .expect("empty batch");

    pool.close();
}

#[tokio::test]
async fn query_errors_surface_as_database_errors() {
    let (_dir, path) = temp_db("errors.db");
    let pool = DatabasePool::new(&path, 1);
    pool.initialize().expect("initialize");

    let error = pool
        .execute("SELECT * FROM missing_table", &[])
        .await
        .expect_err("missing table");
    assert!(matches!(error, UcError::Database(_)));

    pool.close();
}

#[tokio::test]
async fn pooled_connections_are_returned_after_use() {
    let (_dir, path) = temp_db("checkout.db");
    let pool = DatabasePool::new(&path, 1);
    pool.initialize().expect("initialize");

    for _ in 0..5 {
        let mut guard = pool.acquire().await.expect("checkout");
        let rows = guard.query("SELECT 1 AS one", &[]).expect("query");
        assert_eq!(rows[0].get_str("one").as_deref(), Some("1"));
    }

    pool.close();
}

#[tokio::test]
async fn connection_commit_and_rollback_control_durability() {
    let (_dir, path) = temp_db("changes.db");
    let pool = DatabasePool::new(&path, 1);
    pool.execute("CREATE TABLE t (value INTEGER)", &[])
        .await
        .expect("create");

    let mut guard = pool.acquire().await.expect("checkout");
    let inserted = guard
        .execute("INSERT INTO t VALUES (?)", &[SqlParam::Integer(9)])
        .expect("insert");
    assert_eq!(inserted, 1);
    // Single statements autocommit, so `commit` here is the documented no-op.
    guard.commit().expect("commit");

    let rows = guard.query("SELECT value FROM t", &[]).expect("select");
    assert_eq!(rows[0].get_str("value").as_deref(), Some("9"));

    // An explicit transaction is abandoned by `rollback`.
    guard.execute("BEGIN;", &[]).expect("begin");
    guard
        .execute("INSERT INTO t VALUES (?)", &[SqlParam::Integer(10)])
        .expect("insert");
    guard.rollback();
    let rows = guard
        .query("SELECT COUNT(*) AS total FROM t", &[])
        .expect("count");
    assert_eq!(rows[0].get_str("total").as_deref(), Some("1"));

    // Rolling back an idle connection must not disturb it.
    guard.rollback();
    let rows = guard.query("SELECT 1 AS one", &[]).expect("still usable");
    assert_eq!(rows[0].get_str("one").as_deref(), Some("1"));
}

#[tokio::test]
async fn dropping_a_guard_returns_the_permit() {
    let (_dir, path) = temp_db("drop.db");
    let pool = DatabasePool::new(&path, 1);
    pool.initialize().expect("initialize");

    {
        let _guard = pool.acquire().await.expect("first");
    }
    let _guard = pool.acquire().await.expect("second after drop");

    pool.close();
}

#[tokio::test]
async fn close_then_reopen_works() {
    let (_dir, path) = temp_db("reopen.db");
    let pool = DatabasePool::new(&path, 1);
    pool.initialize().expect("initialize");
    pool.close();

    pool.initialize().expect("reinitialize");
    let rows = pool.execute("SELECT 1 AS one", &[]).await.expect("select");
    assert_eq!(rows[0].get_str("one").as_deref(), Some("1"));

    pool.close();
}

// ── Synchronous shim ───────────────────────────────────────────────────────

#[test]
fn sync_shim_initialises_and_serves_queries() {
    let _lock = SYNC_LOCK.lock().expect("test lock");
    let (_dir, path) = temp_db("sync/nested/checked.db");
    close_pool();

    assert!(!is_pool_ready());
    init_pool(&path).expect("init");

    assert!(is_pool_ready());
    let pool = get_pool().expect("pool");
    assert_eq!(pool.db_path(), path.as_path());

    pool.query("CREATE TABLE verdicts (email TEXT)", &[])
        .expect("ddl");
    let rows = pool
        .query(
            "SELECT email FROM verdicts WHERE email = ?",
            &[SqlParam::Text("a@example.com".into())],
        )
        .expect("select");
    assert!(rows.is_empty());

    close_pool();
    assert!(!is_pool_ready());
}

#[test]
fn sync_shim_reports_missing_initialisation() {
    let _lock = SYNC_LOCK.lock().expect("test lock");
    close_pool();

    let error = get_pool().err().expect("no pool");
    assert!(matches!(error, UcError::PoolNotInitialised));

    close_pool();
}

#[test]
fn sync_shim_query_after_close_reports_a_closed_connection() {
    let _lock = SYNC_LOCK.lock().expect("test lock");
    let (_dir, path) = temp_db("sync-closed.db");
    init_pool(&path).expect("init");

    let pool = get_pool().expect("pool");
    // `close_pool` takes the singleton out of its slot and closes the
    // connection; the held handle then reports a closed connection.
    close_pool();

    let error = pool.query("SELECT 1", &[]).expect_err("closed connection");
    assert!(matches!(error, UcError::Database(_)));

    close_pool();
}

#[test]
fn sync_shim_reinitialisation_replaces_the_singleton() {
    let _lock = SYNC_LOCK.lock().expect("test lock");
    let (_dir, first) = temp_db("sync-first.db");
    let (_dir2, second) = temp_db("sync-second.db");

    init_pool(&first).expect("first");
    init_pool(&second).expect("second");

    assert_eq!(get_pool().expect("pool").db_path(), second.as_path());

    close_pool();
}
