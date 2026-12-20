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

/// An isolated session ready for launch, including extension loading state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IsolatedSession {
    /// Session key derived from the account identifier.
    pub session_id: String,
    /// Debug port reserved for this session.
    pub port: u16,
    /// Profile directory owned by the session.
    pub data_dir: PathBuf,
    /// `--load-extension` argument, when extensions were discovered.
    pub extension_arg: Option<String>,
    /// Preferences seeding outcome, when extension loading was requested.
    pub seeded: Option<uc_env::SeedReport>,
    /// Solver kept in the load argument for this session.
    pub solver: Option<String>,
    /// Solver directories held back so only one runs at a time.
    pub excluded: Vec<PathBuf>,
}

/// Coordinates isolated sessions through a WAL SQLite registry.
pub struct SessionIsolationManager {
    base_temp_dir: PathBuf,
    db_path: PathBuf,
    node_id: String,
    active_solver: Option<String>,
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
            active_solver: None,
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

    /// Select the single solver extension every new session may load.
    ///
    /// Ignored when the directory is absent; the planner then falls back to the
    /// highest-priority solver that is present on disk.
    pub fn with_active_solver(mut self, slug: impl Into<String>) -> Self {
        let slug = slug.into();
        let slug = slug.trim();
        self.active_solver = (!slug.is_empty()).then(|| slug.to_ascii_lowercase());
        self
    }

    /// The solver this manager pins, when one was configured.
    pub fn active_solver(&self) -> Option<&str> {
        self.active_solver.as_deref()
    }

    fn connection(&self) -> BrowserResult<Connection> {
        let connection = Connection::open(&self.db_path)
            .map_err(|error| BrowserError::DevTools(format!("session registry: {error}")))?;
        connection
            .execute_batch("PRAGMA journal_mode=WAL; PRAGMA busy_timeout=5000;")
            .map_err(|error| {
                BrowserError::DevTools(format!("session registry pragmas: {error}"))
            })?;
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

    /// Allocate the session for `account_identifier` and optionally seed its
    /// profile with the project's unpacked extensions.
    ///
    /// Port of `get_isolated_session`: the account identifier is hashed with
    /// MD5 to a 12-hex-character session key, so one account keeps one profile
    /// directory across runs. When `load_extensions` is set the profile's
    /// `Preferences` are seeded before Chrome starts and the returned
    /// `--load-extension` argument lists every discovered extension.
    pub fn get_isolated_session(
        &self,
        account_identifier: &str,
        load_extensions: bool,
        profile_directory: &str,
        project_root: impl AsRef<Path>,
    ) -> BrowserResult<IsolatedSession> {
        let session_id = session_key(account_identifier);
        let allocation = self.create_session(&session_id)?;

        let mut extension_arg = None;
        let mut seeded = None;
        let mut solver = None;
        let mut excluded = Vec::new();
        if load_extensions {
            let discovered = uc_env::discover_extension_dirs(project_root);
            let plan = uc_env::plan_launch_dirs(&discovered, self.active_solver.as_deref());
            if plan.active.is_some() && !plan.excluded.is_empty() {
                tracing::info!(
                    "[Isolation] Loading solver {:?}; {} solver extension(s) held back for the next rotation step.",
                    plan.active,
                    plan.excluded.len()
                );
            }
            let report = uc_env::seed_profile_for_extensions(
                &allocation.data_dir,
                profile_directory,
                &plan.dirs,
            )
            .map_err(env_to_browser)?;
            extension_arg = plan.load_extension_arg();
            seeded = Some(report);
            solver = plan.active;
            excluded = plan.excluded;
        }

        Ok(IsolatedSession {
            session_id,
            port: allocation.port,
            data_dir: allocation.data_dir,
            extension_arg,
            seeded,
            solver,
            excluded,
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

/// Session key for an account: the first 12 hex characters of its MD5 digest.
///
/// Keeps one profile directory per account without exposing the identifier in
/// the filesystem, matching `get_isolated_session`'s `safe_id`.
pub fn session_key(account_identifier: &str) -> String {
    use md5::{Digest, Md5};
    Md5::digest(account_identifier.as_bytes())
        .iter()
        .take(6)
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn env_to_browser(error: uc_env::EnvError) -> BrowserError {
    match error {
        uc_env::EnvError::Io { path, source } => BrowserError::Io { path, source },
        uc_env::EnvError::Json(error) => BrowserError::Json(error),
        other => BrowserError::DevTools(format!("profile seeding: {other}")),
    }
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

    #[test]
    fn session_key_is_the_md5_prefix() {
        assert_eq!(session_key("abc"), "900150983cd2");
        assert_eq!(session_key("alice@example.com").len(), 12);
        assert_eq!(
            session_key("alice@example.com"),
            session_key("alice@example.com")
        );
        assert_ne!(
            session_key("alice@example.com"),
            session_key("bob@example.com")
        );
    }

    #[test]
    fn isolated_session_seeds_extensions_and_builds_load_arg() {
        let dir = tempfile::tempdir().expect("tempdir");
        let project = dir.path().join("project");
        let ext = project.join("_ext_unpacked").join("solver");
        std::fs::create_dir_all(&ext).expect("ext");
        std::fs::write(
            ext.join("manifest.json"),
            r#"{"name": "Solver", "version": "2.1"}"#,
        )
        .expect("manifest");
        let payload = serde_json::json!({"item_id": "abcdefghijklmnopabcdefghijklmnop"});
        let encoded = {
            use base64::Engine as _;
            base64::engine::general_purpose::URL_SAFE_NO_PAD
                .encode(serde_json::to_vec(&payload).expect("payload"))
        };
        let metadata = ext.join("_metadata");
        std::fs::create_dir_all(&metadata).expect("metadata");
        std::fs::write(
            metadata.join("verified_contents.json"),
            serde_json::to_string(&serde_json::json!([
                {"signed_content": {"payload": encoded}}
            ]))
            .expect("json"),
        )
        .expect("verified contents");

        let manager = SessionIsolationManager::new(dir.path().join("sessions")).expect("manager");
        let isolated = manager
            .get_isolated_session("alice@example.com", true, "Profile 1", &project)
            .expect("isolated");

        assert_eq!(isolated.session_id, session_key("alice@example.com"));
        assert!(isolated
            .data_dir
            .ends_with(format!("session_{}", isolated.session_id)));
        assert_eq!(
            isolated.extension_arg.as_deref(),
            Some(format!("--load-extension={}", ext.display()).as_str())
        );

        let seeded = isolated.seeded.as_ref().expect("seed report");
        assert!(seeded.prefs_written);
        assert_eq!(seeded.pinned, 1);
        assert_eq!(
            seeded.extension_ids,
            vec!["abcdefghijklmnopabcdefghijklmnop".to_string()]
        );

        let prefs: Value = serde_json::from_str(
            &std::fs::read_to_string(isolated.data_dir.join("Profile 1").join("Preferences"))
                .expect("prefs"),
        )
        .expect("json");
        assert_eq!(
            prefs["extensions"]["toolbar"],
            serde_json::json!(["abcdefghijklmnopabcdefghijklmnop"])
        );
    }

    #[test]
    fn isolated_session_loads_only_the_selected_solver() {
        let dir = tempfile::tempdir().expect("tempdir");
        let project = dir.path().join("project");
        let unpack = project.join("_ext_unpacked");
        for (folder, manifest_name) in [
            ("uc-solver-captcha-helper", "Captcha Helper"),
            ("uc-solver-blazcaptcha", "BlazCaptcha"),
        ] {
            let ext = unpack.join(folder);
            std::fs::create_dir_all(&ext).expect("mkdir");
            std::fs::write(
                ext.join("manifest.json"),
                serde_json::to_vec(&serde_json::json!({
                    "manifest_version": 3,
                    "name": manifest_name,
                    "version": "1.0",
                    "background": {"service_worker": "background.js"}
                }))
                .expect("manifest"),
            )
            .expect("manifest write");
            std::fs::write(ext.join("background.js"), "/* fixture */").expect("background");
        }

        let manager = SessionIsolationManager::new(dir.path().join("sessions")).expect("manager");
        let isolated = manager
            .with_active_solver("blazcaptcha")
            .get_isolated_session("carol@example.com", true, "Profile 1", &project)
            .expect("isolated");

        assert_eq!(isolated.solver.as_deref(), Some("blazcaptcha"));
        assert_eq!(isolated.excluded.len(), 1);
        assert!(isolated.excluded[0].ends_with("uc-solver-captcha-helper"));
        let argument = isolated.extension_arg.expect("load argument");
        assert!(argument.contains("uc-solver-blazcaptcha"));
        assert!(!argument.contains("uc-solver-captcha-helper"));
        let seeded = isolated.seeded.as_ref().expect("seed report");
        assert_eq!(seeded.extension_ids.len(), 1);
        assert_eq!(seeded.pinned, 1);
    }

    #[test]
    fn isolated_session_without_extensions_skips_seeding() {
        let dir = tempfile::tempdir().expect("tempdir");
        let manager = SessionIsolationManager::new(dir.path().join("sessions")).expect("manager");
        let isolated = manager
            .get_isolated_session("bob", false, "Profile 1", dir.path().join("project"))
            .expect("isolated");

        assert!(isolated.extension_arg.is_none());
        assert!(isolated.seeded.is_none());
        assert!(!isolated
            .data_dir
            .join("Profile 1")
            .join("Preferences")
            .exists());
    }
}
