//! Bounded SQLite access for the UC engine.
//!
//! Ports two Python modules that share one responsibility:
//!
//! * `engine/core/db_pool.py` — an async connection pool with WAL pragmas and
//!   a synchronous singleton shim used by the GUI bootstrap.
//! * `engine/kernel/math_engine/state.py::LockFreeStateDB` — WAL initialisation
//!   plus `BEGIN CONCURRENT` retry semantics (see [`uc-math`]).
//!
//! `rusqlite` connections are blocking, so every async convenience method runs
//! its work on Tokio's blocking pool while the pool itself stays non-blocking.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use rusqlite::{types::ValueRef, Connection, OpenFlags, Row as SqliteRow};
use serde_json::Value as JsonValue;
use tokio::sync::Semaphore;
use tracing::info;

use crate::error::{UcError, UcResult};

/// Default pragmas applied to every connection, matching `_DEFAULT_PRAGMAS`.
pub fn default_pragmas() -> Vec<(String, String)> {
    vec![
        ("journal_mode".into(), "WAL".into()),
        ("foreign_keys".into(), "ON".into()),
        ("synchronous".into(), "NORMAL".into()),
        ("busy_timeout".into(), "5000".into()),
    ]
}

/// One value that can be bound into a prepared statement.
#[derive(Debug, Clone, PartialEq)]
pub enum SqlParam {
    Null,
    Integer(i64),
    Real(f64),
    Text(String),
    Blob(Vec<u8>),
}

impl From<&str> for SqlParam {
    fn from(value: &str) -> Self {
        SqlParam::Text(value.to_string())
    }
}

impl From<String> for SqlParam {
    fn from(value: String) -> Self {
        SqlParam::Text(value)
    }
}

impl From<i64> for SqlParam {
    fn from(value: i64) -> Self {
        SqlParam::Integer(value)
    }
}

impl From<f64> for SqlParam {
    fn from(value: f64) -> Self {
        SqlParam::Real(value)
    }
}

impl From<bool> for SqlParam {
    fn from(value: bool) -> Self {
        SqlParam::Integer(i64::from(value))
    }
}

impl From<Option<String>> for SqlParam {
    fn from(value: Option<String>) -> Self {
        match value {
            Some(text) => SqlParam::Text(text),
            None => SqlParam::Null,
        }
    }
}

impl SqlParam {
    fn bind(&self) -> Box<dyn rusqlite::ToSql> {
        match self {
            SqlParam::Null => Box::new(rusqlite::types::Null),
            SqlParam::Integer(v) => Box::new(*v),
            SqlParam::Real(v) => Box::new(*v),
            SqlParam::Text(v) => Box::new(v.clone()),
            SqlParam::Blob(v) => Box::new(v.clone()),
        }
    }
}

/// A database row rendered as an order-preserving column map.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DbRow {
    columns: Vec<(String, JsonValue)>,
}

impl DbRow {
    /// Column names in result order.
    pub fn column_names(&self) -> impl Iterator<Item = &str> {
        self.columns.iter().map(|(name, _)| name.as_str())
    }

    /// Typed JSON value for `column`, if present.
    pub fn get(&self, column: &str) -> Option<&JsonValue> {
        self.columns
            .iter()
            .find(|(name, _)| name == column)
            .map(|(_, value)| value)
    }

    /// String rendering of `column` (numbers are stringified, blobs base64ed).
    pub fn get_str(&self, column: &str) -> Option<String> {
        self.get(column).map(render_json_scalar)
    }

    /// Convert the row into a map, mirroring Python's `dict(row)`.
    pub fn to_map(&self) -> HashMap<String, JsonValue> {
        self.columns.iter().cloned().collect()
    }

    fn from_sqlite(row: &SqliteRow<'_>) -> Self {
        let names = row.as_ref().column_names();
        let mut columns = Vec::with_capacity(names.len());
        for (index, name) in names.iter().enumerate() {
            let value = match row.get_ref(index) {
                Ok(ValueRef::Null) => JsonValue::Null,
                Ok(ValueRef::Integer(v)) => JsonValue::from(v),
                Ok(ValueRef::Real(v)) => JsonValue::from(v),
                Ok(ValueRef::Text(bytes)) => {
                    JsonValue::String(String::from_utf8_lossy(bytes).into())
                }
                Ok(ValueRef::Blob(bytes)) => JsonValue::String(hex_encode(bytes)),
                Err(_) => JsonValue::Null,
            };
            columns.push((name.to_string(), value));
        }
        Self { columns }
    }
}

fn render_json_scalar(value: &JsonValue) -> String {
    match value {
        JsonValue::Null => String::new(),
        JsonValue::String(s) => s.clone(),
        other => other.to_string(),
    }
}

fn hex_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

/// Bounded async SQLite connection pool.
pub struct DatabasePool {
    db_path: PathBuf,
    pool_size: usize,
    pragmas: Vec<(String, String)>,
    available: Mutex<Vec<Connection>>,
    permits: Arc<Semaphore>,
    initialised: AtomicBool,
}

/// A checked-out connection that returns itself to the pool on drop.
pub struct PooledConnection {
    conn: Option<Connection>,
    pool: Arc<DatabasePool>,
    permit: Option<tokio::sync::OwnedSemaphorePermit>,
}

impl PooledConnection {
    /// Borrow the underlying connection.
    pub fn connection(&mut self) -> UcResult<&mut Connection> {
        self.conn
            .as_mut()
            .ok_or_else(|| UcError::Database("pooled connection already released".to_string()))
    }

    /// Execute one statement and return every row.
    pub fn query(&mut self, sql: &str, params: &[SqlParam]) -> UcResult<Vec<DbRow>> {
        let conn = self.connection()?;
        let bound: Vec<Box<dyn rusqlite::ToSql>> = params.iter().map(SqlParam::bind).collect();
        let refs: Vec<&dyn rusqlite::ToSql> = bound.iter().map(|b| b.as_ref()).collect();
        let mut statement = conn
            .prepare(sql)
            .map_err(|e| UcError::Database(e.to_string()))?;
        let mut rows = statement
            .query(refs.as_slice())
            .map_err(|e| UcError::Database(e.to_string()))?;
        let mut collected = Vec::new();
        while let Some(row) = rows.next().map_err(|e| UcError::Database(e.to_string()))? {
            collected.push(DbRow::from_sqlite(row));
        }
        Ok(collected)
    }

    /// Execute a statement that returns no rows.
    pub fn execute(&mut self, sql: &str, params: &[SqlParam]) -> UcResult<usize> {
        let conn = self.connection()?;
        let bound: Vec<Box<dyn rusqlite::ToSql>> = params.iter().map(SqlParam::bind).collect();
        let refs: Vec<&dyn rusqlite::ToSql> = bound.iter().map(|b| b.as_ref()).collect();
        conn.execute(sql, refs.as_slice())
            .map_err(|e| UcError::Database(e.to_string()))
    }

    /// Commit the open transaction (rusqlite autocommits single statements,
    /// this is required after explicit `BEGIN`).
    ///
    /// With no transaction pending this is a no-op rather than an error:
    /// `sqlite3.Connection.commit()` behaves that way, and callers ported from
    /// the Python pool call `commit()` unconditionally after `execute()`.
    pub fn commit(&mut self) -> UcResult<()> {
        let conn = self.connection()?;
        if conn.is_autocommit() {
            return Ok(());
        }
        conn.execute_batch("COMMIT;")
            .map_err(|e| UcError::Database(e.to_string()))
    }

    /// Roll back any pending transaction, used by the error path of `acquire`.
    pub fn rollback(&mut self) {
        if let Some(conn) = self.conn.as_mut() {
            let _ = conn.execute_batch("ROLLBACK;");
        }
    }
}

impl Drop for PooledConnection {
    fn drop(&mut self) {
        if let Some(conn) = self.conn.take() {
            let _ = conn.execute_batch("ROLLBACK;");
            let mut list = self.pool.available.lock().expect("db pool mutex poisoned");
            list.push(conn);
        }
        if let Some(permit) = self.permit.take() {
            drop(permit);
        }
    }
}

impl DatabasePool {
    /// Build a pool handle. Connections are created by [`initialize`].
    pub fn new(db_path: impl Into<PathBuf>, pool_size: usize) -> Arc<Self> {
        let size = pool_size.max(1);
        Arc::new(Self {
            db_path: db_path.into(),
            pool_size: size,
            pragmas: default_pragmas(),
            available: Mutex::new(Vec::new()),
            permits: Arc::new(Semaphore::new(size)),
            initialised: AtomicBool::new(false),
        })
    }

    /// Path of the SQLite file backing this pool.
    pub fn db_path(&self) -> &Path {
        &self.db_path
    }

    /// Override or extend the pragma set before initialisation.
    pub fn with_pragmas(
        pool: &Arc<Self>,
        pragmas: impl IntoIterator<Item = (String, String)>,
    ) -> Arc<Self> {
        let mut merged = default_pragmas();
        for (key, value) in pragmas {
            if let Some(existing) = merged.iter_mut().find(|(k, _)| k == &key) {
                existing.1 = value;
            } else {
                merged.push((key, value));
            }
        }
        Arc::new(Self {
            db_path: pool.db_path.clone(),
            pool_size: pool.pool_size,
            pragmas: merged,
            available: Mutex::new(Vec::new()),
            permits: Arc::new(Semaphore::new(pool.pool_size)),
            initialised: AtomicBool::new(false),
        })
    }

    /// Create every connection and fill the pool.
    pub fn initialize(&self) -> UcResult<()> {
        if self.initialised.load(Ordering::Acquire) {
            return Ok(());
        }
        if let Some(parent) = self.db_path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent).map_err(|e| UcError::io(parent.display(), e))?;
            }
        }
        let mut created = Vec::with_capacity(self.pool_size);
        for index in 0..self.pool_size {
            let conn = self.open_connection()?;
            created.push(conn);
            info!(
                "[DBPool] connection {} of {} opened for {}",
                index + 1,
                self.pool_size,
                self.db_path.display()
            );
        }
        let mut list = self.available.lock().expect("db pool mutex poisoned");
        list.extend(created);
        self.initialised.store(true, Ordering::Release);
        Ok(())
    }

    fn open_connection(&self) -> UcResult<Connection> {
        let conn = Connection::open_with_flags(
            &self.db_path,
            OpenFlags::SQLITE_OPEN_READ_WRITE
                | OpenFlags::SQLITE_OPEN_CREATE
                | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .map_err(|e| UcError::Database(e.to_string()))?;
        for (pragma, value) in &self.pragmas {
            conn.execute_batch(&format!("PRAGMA {pragma} = {value}"))
                .map_err(|e| UcError::Database(e.to_string()))?;
        }
        Ok(conn)
    }

    /// Check out a connection, waiting at most 30 seconds like the Python pool.
    pub async fn acquire(self: &Arc<Self>) -> UcResult<PooledConnection> {
        if !self.initialised.load(Ordering::Acquire) {
            self.initialize()?;
        }
        let permit = tokio::time::timeout(
            std::time::Duration::from_secs(30),
            self.permits.clone().acquire_owned(),
        )
        .await
        .map_err(|_| UcError::Database("timed out waiting for a pooled connection".to_string()))?
        .map_err(|_| UcError::PoolNotInitialised)?;

        let conn = {
            let mut list = self.available.lock().expect("db pool mutex poisoned");
            list.pop()
        };
        match conn {
            Some(conn) => Ok(PooledConnection {
                conn: Some(conn),
                pool: Arc::clone(self),
                permit: Some(permit),
            }),
            None => {
                // The semaphore bounds concurrency, so a missing connection
                // means the pool was closed while a permit was outstanding.
                drop(permit);
                Err(UcError::PoolNotInitialised)
            }
        }
    }

    /// Execute one statement and collect every row.
    pub async fn execute(self: &Arc<Self>, sql: &str, params: &[SqlParam]) -> UcResult<Vec<DbRow>> {
        let mut guard = self.acquire().await?;
        let rows = guard.query(sql, params)?;
        Ok(rows)
    }

    /// Execute one statement for each parameter set inside one transaction.
    pub async fn executemany(
        self: &Arc<Self>,
        sql: &str,
        parameter_sets: &[Vec<SqlParam>],
    ) -> UcResult<()> {
        let mut guard = self.acquire().await?;
        let conn = guard.connection()?;
        conn.execute_batch("BEGIN;")
            .map_err(|e| UcError::Database(e.to_string()))?;
        for params in parameter_sets {
            let bound: Vec<Box<dyn rusqlite::ToSql>> = params.iter().map(SqlParam::bind).collect();
            let refs: Vec<&dyn rusqlite::ToSql> = bound.iter().map(|b| b.as_ref()).collect();
            conn.execute(sql, refs.as_slice())
                .map_err(|e| UcError::Database(e.to_string()))?;
        }
        conn.execute_batch("COMMIT;")
            .map_err(|e| UcError::Database(e.to_string()))?;
        Ok(())
    }

    /// Close every idle connection. Outstanding permits drain on drop.
    pub fn close(&self) {
        let mut list = self.available.lock().expect("db pool mutex poisoned");
        for conn in list.drain(..) {
            let _ = conn.close();
        }
        self.initialised.store(false, Ordering::Release);
        info!("[DBPool] all connections closed");
    }
}

// ── Synchronous singleton shim ──────────────────────────────────────────────

/// Synchronous singleton mirroring `init_pool` / `get_pool` / `is_pool_ready`.
pub struct SyncPool {
    conn: Mutex<Option<Connection>>,
    db_path: PathBuf,
}

impl SyncPool {
    /// Borrow the connection guard for a sequence of statements.
    pub fn connection(&self) -> std::sync::MutexGuard<'_, Option<Connection>> {
        self.conn.lock().expect("sync pool mutex poisoned")
    }

    /// Path backing the shim.
    pub fn db_path(&self) -> &Path {
        &self.db_path
    }

    /// Execute one statement and return every row.
    pub fn query(&self, sql: &str, params: &[SqlParam]) -> UcResult<Vec<DbRow>> {
        let guard = self.connection();
        let conn = guard
            .as_ref()
            .ok_or_else(|| UcError::Database("sync pool connection already closed".to_string()))?;
        let bound: Vec<Box<dyn rusqlite::ToSql>> = params.iter().map(SqlParam::bind).collect();
        let refs: Vec<&dyn rusqlite::ToSql> = bound.iter().map(|b| b.as_ref()).collect();
        let mut statement = conn
            .prepare(sql)
            .map_err(|e| UcError::Database(e.to_string()))?;
        let mut rows = statement
            .query(refs.as_slice())
            .map_err(|e| UcError::Database(e.to_string()))?;
        let mut collected = Vec::new();
        while let Some(row) = rows.next().map_err(|e| UcError::Database(e.to_string()))? {
            collected.push(DbRow::from_sqlite(row));
        }
        Ok(collected)
    }

    fn close(&self) {
        if let Ok(mut slot) = self.conn.lock() {
            if let Some(conn) = slot.take() {
                let _ = conn.close();
            }
        }
    }
}

static SYNC_POOL: OnceLock<Mutex<Option<Arc<SyncPool>>>> = OnceLock::new();

fn sync_slot() -> &'static Mutex<Option<Arc<SyncPool>>> {
    SYNC_POOL.get_or_init(|| Mutex::new(None))
}

/// Initialise the module-level synchronous pool singleton.
pub fn init_pool(db_path: impl AsRef<Path>) -> UcResult<()> {
    let path = db_path.as_ref();
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|e| UcError::io(parent.display(), e))?;
        }
    }
    let conn = Connection::open(path).map_err(|e| UcError::Database(e.to_string()))?;
    for (pragma, value) in default_pragmas() {
        conn.execute_batch(&format!("PRAGMA {pragma} = {value}"))
            .map_err(|e| UcError::Database(e.to_string()))?;
    }
    let pool = Arc::new(SyncPool {
        conn: Mutex::new(Some(conn)),
        db_path: path.to_path_buf(),
    });
    *sync_slot().lock().expect("sync pool slot poisoned") = Some(pool);
    info!("[DBPool] sync shim initialised for {}", path.display());
    Ok(())
}

/// True once [`init_pool`] succeeded.
pub fn is_pool_ready() -> bool {
    sync_slot()
        .lock()
        .map(|slot| slot.is_some())
        .unwrap_or(false)
}

/// Return the active synchronous pool.
pub fn get_pool() -> UcResult<Arc<SyncPool>> {
    sync_slot()
        .lock()
        .map_err(|_| UcError::PoolNotInitialised)?
        .clone()
        .ok_or(UcError::PoolNotInitialised)
}

/// Close and forget the synchronous pool singleton.
pub fn close_pool() {
    if let Ok(mut slot) = sync_slot().lock() {
        if let Some(pool) = slot.take() {
            pool.close();
        }
    }
}
