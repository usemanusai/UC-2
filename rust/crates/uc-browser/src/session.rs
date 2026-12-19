//! Isolated browser sessions: port allocation, profile directories, and a
//! SQLite registry with vector-clock causality.
//!
//! Port of `SessionIsolationManager` (`session_isolation.py`, lines 26–183 and
//! the stale-purge path). Each session owns `temp_sessions/session_<id>`, a
//! high port recorded in `state_registry`, and a logical clock entry that is
//! incremented on every allocation. The directory and clock fields are stored
//! encrypted with the hardware-bound key, exactly like the Python manager.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use rusqlite::{params, Connection, OptionalExtension};
use serde_json::Value;

use uc_math::crypto::{decrypt_string, encrypt_string, verify_identity_integrity};

use crate::error::{BrowserError, BrowserResult};

/// One allocated session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionAllocation {
    /// Caller-supplied session identifier.
    pub session_id: String,
    /// Debug port reserved for this session.
    pub port: u16,
    /// Profile directory owned by the session.
    pub data_dir: PathBuf,
}

/// Coordinates isolated sessions through a WAL SQLite registry.
pub struct SessionIsolationManager {
    base_temp_dir: PathBuf,
    db_path: PathBuf,
    node_id: String,
}

impl SessionIsolationManager {
    /// Create a manager rooted at `base_temp_dir`, creating the registry table.
    pub fn new(base_temp_dir: impl Into<PathBuf>) -> BrowserResult<Self> {
        let base_temp_dir = base_temp_dir.into();
        std::fs::create_dir_all(&base_temp_dir)
            .map_err(|source| BrowserError::io(base_temp_dir.display(), source))?;
        let db_path = base_temp_dir.join("sessions_registry.db");
        let manager = SessionIsolationManager {
            base_temp_dir,
            db_path,
            node_id: node_identifier(),
        };
        manager.initialize_schema()?;
        Ok(manager)
    }

    /// Root directory holding session profiles.
    pub fn base_temp_dir(&self) -> &Path {
        &self.base_temp_dir
    }

    /// Registry database path.
    pub fn db_path(&self) -> &Path {
        &self.db_path
    }

    /// Node identifier (`node_<hostname>_<pid>`).
    pub fn node_id(&self) -> &str {
        &self.node_id
    }

    fn connection(&self) -> BrowserResult<Connection> {
        let connection = Connection::open(&self.db_path)
            .map_err(|error| BrowserError::DevTools(format!("session registry: {error}")))?;
        connection
            .execute_batch("PRAGMA journal_mode=WAL; PRAGMA busy_timeout=5000;")
            .map_err(|error| BrowserError::DevTools(format!("session registry pragmas: {error}")))?;
        Ok(connection)
    }

    fn initialize_schema(&self) -> BrowserResult<()> {
        let connection = self.connection()?;
        connection
            .execute(
                "CREATE TABLE IF NOT EXISTS state_registry (\
                 key TEXT PRIMARY KEY, port INTEGER, data_dir TEXT, clock_json TEXT, \
                 last_node TEXT, updated_at REAL)",
                [],
            )
            .map_err(|error| BrowserError::DevTools(format!("session registry schema: {error}")))?;
        Ok(())
    }

    /// Reserve a port and profile directory for `session_id`.
    ///
    /// Any Chrome processes bound to the old directory are terminated and the
    /// directory is recreated, then the registry row is written with an
    /// incremented vector clock.
    pub fn create_session(&self, session_id: &str) -> BrowserResult<SessionAllocation> {
        self.require_identity("session creation")?;

        let data_dir = self.base_temp_dir.join(format!("session_{session_id}"));
        crate::process::kill_chrome_processes_for_profile(&data_dir);
        if data_dir.exists() {
            let _ = std::fs::remove_dir_all(&data_dir);
        }
        std::fs::create_dir_all(&data_dir)
            .map_err(|source| BrowserError::io(data_dir.display(), source))?;

        let mut connection = self.connection()?;
        let transaction = connection
            .transaction()
            .map_err(|error| BrowserError::DevTools(format!("session registry tx: {error}")))?;

        let mut occupied: HashSet<u16> = HashSet::new();
        {
            let mut statement = transaction
                .prepare("SELECT port FROM state_registry")
                .map_err(|error| BrowserError::DevTools(format!("registry query: {error}")))?;
            let rows = statement
                .query_map([], |row| row.get::<_, Option<i64>>(0))
                .map_err(|error| BrowserError::DevTools(format!("registry query: {error}")))?;
            for port in rows.flatten().flatten() {
                if let Ok(port) = u16::try_from(port) {
                    occupied.insert(port);
                }
            }
        }

        let port = find_free_port(&occupied);

        let clock_json: Option<String> = transaction
            .query_row(
                "SELECT clock_json FROM state_registry WHERE key = ?1",
                params![session_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(|error| BrowserError::DevTools(format!("registry clock: {error}")))?;
        let mut clock: BTreeMap<String, u64> = clock_json
            .and_then(|raw| decrypt_string(&raw).ok())
            .and_then(|plain| serde_json::from_str(&plain).ok())
            .unwrap_or_default();
        *clock.entry(self.node_id.clone()).or_insert(0) += 1;

        let encrypted_dir = encrypt_string(&data_dir.to_string_lossy())
            .unwrap_or_else(|_| data_dir.to_string_lossy().into_owned());
        let encrypted_clock = encrypt_string(&serde_json::to_string(&clock).unwrap_or_default())
            .unwrap_or_else(|_| serde_json::to_string(&clock).unwrap_or_default());
        let updated_at = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map(|duration| duration.as_secs_f64())
            .unwrap_or(0.0);

        transaction
            .execute(
                "INSERT OR REPLACE INTO state_registry \
                 (key, port, data_dir, clock_json, last_node, updated_at) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    session_id,
                    i64::from(port),
                    encrypted_dir,
                    encrypted_clock,
                    self.node_id,
                    updated_at
                ],
            )
            .map_err(|error| BrowserError::DevTools(format!("registry insert: {error}")))?;
        transaction
            .commit()
            .map_err(|error| BrowserError::DevTools(format!("registry commit: {error}")))?;

        tracing::info!(
            "[Isolation] Registered session {session_id} on port {port} at {}",
            data_dir.display()
        );
        Ok(SessionAllocation {
            session_id: session_id.to_string(),
            port,
            data_dir,
        })
    }

    /// Look up a registered session without modifying it.
    pub fn allocation(&self, session_id: &str) -> BrowserResult<Option<SessionAllocation>> {
        let connection = self.connection()?;
        let row: Option<(i64, String)> = connection
            .query_row(
                "SELECT port, data_dir FROM state_registry WHERE key = ?1",
                params![session_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .map_err(|error| BrowserError::DevTools(format!("registry lookup: {error}")))?;
        Ok(row.map(|(port, encrypted_dir)| {
            let data_dir = decrypt_string(&encrypted_dir)
                .map(PathBuf::from)
                .unwrap_or_else(|_| self.base_temp_dir.join(format!("session_{session_id}")));
            SessionAllocation {
                session_id: session_id.to_string(),
                port: port as u16,
                data_dir,
            }
        }))
    }

    /// Deregister `session_id` and remove its profile directory.
    pub fn cleanup_session(&self, session_id: &str) -> BrowserResult<()> {
        self.require_identity("session cleanup")?;
        let data_dir = self.base_temp_dir.join(format!("session_{session_id}"));

        if let Ok(connection) = self.connection() {
            if let Err(error) = connection.execute(
                "DELETE FROM state_registry WHERE key = ?1",
                params![session_id],
            ) {
                tracing::warn!("[Isolation] Failed to deregister session {session_id}: {error}");
            }
        }

        if data_dir.exists() {
            let _ = std::fs::remove_dir_all(&data_dir);
            tracing::info!("[Isolation] Cleaned up session {session_id}");
        }
        Ok(())
    }

    /// Remove every session directory and clear the registry.
    pub fn purge_all(&self) -> BrowserResult<usize> {
        self.require_identity("session purge")?;
        if let Ok(connection) = self.connection() {
            if let Err(error) = connection.execute("DELETE FROM state_registry", []) {
                tracing::warn!("[Isolation] Failed to purge database registry: {error}");
            }
        }

        let mut removed = 0usize;
        let Ok(entries) = std::fs::read_dir(&self.base_temp_dir) else {
            return Ok(0);
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name == "sessions_registry.db" || name.starts_with("sessions_registry.db-") {
                continue;
            }
            let path = entry.path();
            if path.is_dir() {
                if std::fs::remove_dir_all(&path).is_ok() {
                    removed += 1;
                }
            } else if std::fs::remove_file(&path).is_ok() {
                removed += 1;
            }
        }
        tracing::info!("[Isolation] All sessions purged.");
        Ok(removed)
    }

    /// Remove session directories whose modification time is older than
    /// `max_age`, deregistering each.
    pub fn purge_stale_sessions(&self, max_age: Duration) -> BrowserResult<usize> {
        let now = SystemTime::now();
        let mut purged = 0usize;
        let Ok(entries) = std::fs::read_dir(&self.base_temp_dir) else {
            return Ok(0);
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let name = entry.file_name();
            let name = name.to_string_lossy();
            let Some(session_id) = name.strip_prefix("session_") else {
                continue;
            };
            let modified = entry
                .metadata()
                .and_then(|metadata| metadata.modified())
                .unwrap_or(SystemTime::UNIX_EPOCH);
            let age = now.duration_since(modified).unwrap_or_default();
            if age <= max_age {
                continue;
            }
            if let Ok(connection) = self.connection() {
                let _ = connection.execute(
                    "DELETE FROM state_registry WHERE key = ?1",
                    params![session_id],
                );
            }
            if std::fs::remove_dir_all(&path).is_ok() {
                purged += 1;
            }
        }
        if purged > 0 {
            tracing::info!("[Isolation] Purged {purged} stale session(s).");
        }
        Ok(purged)
    }

    /// Encrypted registry snapshot for diagnostics.
    pub fn registry_rows(&self) -> BrowserResult<Vec<Value>> {
        let connection = self.connection()?;
        let mut statement = connection
            .prepare("SELECT key, port, last_node, updated_at FROM state_registry ORDER BY key")
            .map_err(|error| BrowserError::DevTools(format!("registry rows: {error}")))?;
        let rows = statement
            .query_map([], |row| {
                Ok(serde_json::json!({
                    "key": row.get::<_, String>(0)?,
                    "port": row.get::<_, Option<i64>>(1)?,
                    "last_node": row.get::<_, Option<String>>(2)?,
                    "updated_at": row.get::<_, Option<f64>>(3)?,
                }))
            })
            .map_err(|error| BrowserError::DevTools(format!("registry rows: {error}")))?;
        Ok(rows.flatten().collect())
    }

    fn require_identity(&self, operation: &str) -> BrowserResult<()> {
        if verify_identity_integrity() {
            Ok(())
        } else {
            Err(BrowserError::Identity(format!(
                "hardware fingerprint mismatch; aborted {operation}"
            )))
        }
    }
}

fn node_identifier() -> String {
    let host = std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .unwrap_or_else(|_| "unknown".to_string());
    format!("node_{host}_{}", std::process::id())
}

/// Pick a port in 15000..=25000 that is neither registered nor bindable.
pub fn find_free_port(occupied: &HashSet<u16>) -> u16 {
    use rand::Rng;
    let mut rng = rand::rng();
    for _ in 0..100 {
        let port: u16 = rng.random_range(15_000..=25_000);
        if occupied.contains(&port) {
            continue;
        }
        if std::net::TcpListener::bind(("127.0.0.1", port)).is_ok() {
            return port;
        }
    }
    9222
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allocates_distinct_ports_and_directories() {
        let dir = tempfile::tempdir().expect("tempdir");
        let manager = SessionIsolationManager::new(dir.path()).expect("manager");
        let first = manager.create_session("alpha").expect("alpha");
        let second = manager.create_session("beta").expect("beta");

        assert_ne!(first.port, second.port);
        assert!(first.data_dir.is_dir());
        assert!(second.data_dir.is_dir());
        assert!(first.data_dir.ends_with("session_alpha"));

        let lookup = manager.allocation("alpha").expect("lookup").expect("row");
        assert_eq!(lookup.port, first.port);
        assert_eq!(lookup.data_dir, first.data_dir);

        assert_eq!(manager.registry_rows().expect("rows").len(), 2);

        manager.cleanup_session("alpha").expect("cleanup");
        assert!(!first.data_dir.exists());
        assert!(manager.allocation("alpha").expect("lookup").is_none());
        assert_eq!(manager.registry_rows().expect("rows").len(), 1);
    }

    #[test]
    fn reallocating_a_session_increments_its_clock() {
        let dir = tempfile::tempdir().expect("tempdir");
        let manager = SessionIsolationManager::new(dir.path()).expect("manager");
        let first = manager.create_session("repeat").expect("first");
        let second = manager.create_session("repeat").expect("second");
        assert_eq!(first.data_dir, second.data_dir);

        let connection = manager.connection().expect("connection");
        let encrypted: String = connection
            .query_row(
                "SELECT clock_json FROM state_registry WHERE key = 'repeat'",
                [],
                |row| row.get(0),
            )
            .expect("clock");
        let clock: BTreeMap<String, u64> =
            serde_json::from_str(&decrypt_string(&encrypted).expect("decrypt")).expect("json");
        assert_eq!(clock.get(manager.node_id()), Some(&2));
    }

    #[test]
    fn purge_stale_removes_old_sessions() {
        let dir = tempfile::tempdir().expect("tempdir");
        let manager = SessionIsolationManager::new(dir.path()).expect("manager");
        let allocation = manager.create_session("stale").expect("create");
        let purged = manager
            .purge_stale_sessions(Duration::from_secs(0))
            .expect("purge");
        assert_eq!(purged, 1);
        assert!(!allocation.data_dir.exists());
        assert!(manager.allocation("stale").expect("lookup").is_none());
    }

    #[test]
    fn purge_all_clears_registry_and_directories() {
        let dir = tempfile::tempdir().expect("tempdir");
        let manager = SessionIsolationManager::new(dir.path()).expect("manager");
        manager.create_session("one").expect("one");
        manager.create_session("two").expect("two");
        let removed = manager.purge_all().expect("purge");
        assert!(removed >= 2);
        assert!(manager.registry_rows().expect("rows").is_empty());
        assert!(manager.db_path().exists());
    }

    #[test]
    fn port_allocator_respects_occupied_ports() {
        let mut occupied = HashSet::new();
        for _ in 0..200 {
            occupied.insert(find_free_port(&HashSet::new()));
        }
        let port = find_free_port(&occupied);
        assert!((15_000..=25_000).contains(&port) || port == 9222);
        assert!(!occupied.contains(&port) || port == 9222);
    }
}
