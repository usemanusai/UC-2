//! SQLite cache for validated discovery results.
//!
//! Port of the cache half of `discovery_bridge.py`: `_get_cache_db_path`,
//! `_ensure_cache_table`, `_load_from_cache`, and `_save_to_cache`. Entries live
//! in `discovery_cache(url PRIMARY KEY, result_json, created_at)`; a read older
//! than seven days is deleted and treated as a miss.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{params, Connection};
use uc_core::discovery::{parse_result, DiscoveryResult};

use crate::error::{IntegrationError, IntegrationResult};

/// Entries older than this many seconds are treated as stale.
pub const CACHE_MAX_AGE_SECONDS: f64 = 7.0 * 86_400.0;

/// Default cache database under `<project_root>/engine/registry`.
pub fn default_cache_path(project_root: impl AsRef<Path>) -> PathBuf {
    project_root
        .as_ref()
        .join("engine")
        .join("registry")
        .join("discovery_results.db")
}

/// Result cache backed by a SQLite database.
#[derive(Debug, Clone)]
pub struct DiscoveryCache {
    path: PathBuf,
}

impl DiscoveryCache {
    /// Cache stored at `path`; the parent directory is created on first write.
    pub fn new(path: impl Into<PathBuf>) -> Self {
        DiscoveryCache { path: path.into() }
    }

    /// Cache at the Python default location for `project_root`.
    pub fn for_project(project_root: impl AsRef<Path>) -> Self {
        DiscoveryCache::new(default_cache_path(project_root))
    }

    /// Database path.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Load a validated result, pruning entries older than seven days.
    ///
    /// Every failure degrades to a miss, matching the Python `except: return
    /// None`.
    pub fn load(&self, target_url: &str) -> Option<DiscoveryResult> {
        if !self.path.is_file() {
            return None;
        }
        let connection = self.connection().ok()?;
        self.ensure_table(&connection).ok()?;
        let row: Option<(String, f64)> = connection
            .query_row(
                "SELECT result_json, created_at FROM discovery_cache WHERE url = ?1",
                params![target_url],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .ok();
        let (result_json, created_at) = row?;

        if (now_seconds() - created_at) / 86_400.0 > 7.0 {
            let _ = connection.execute(
                "DELETE FROM discovery_cache WHERE url = ?1",
                params![target_url],
            );
            return None;
        }

        let raw = serde_json::from_str(&result_json).ok()?;
        parse_result(raw).ok()
    }

    /// Store one result, replacing any previous entry for `target_url`.
    pub fn save(&self, target_url: &str, result: &DiscoveryResult) -> IntegrationResult<()> {
        self.save_many(&[(target_url.to_string(), result.clone())])
    }

    /// Store several results in one transaction.
    pub fn save_many(
        &self,
        results: &[(String, DiscoveryResult)],
    ) -> IntegrationResult<()> {
        if results.is_empty() {
            return Ok(());
        }
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent).map_err(|error| {
                IntegrationError::Cache(format!("creating {}: {error}", parent.display()))
            })?;
        }
        let mut connection = self.connection()?;
        self.ensure_table(&connection)?;
        let transaction = connection
            .transaction()
            .map_err(|error| IntegrationError::Cache(error.to_string()))?;
        let now = now_seconds();
        {
            let mut statement = transaction
                .prepare(
                    "INSERT OR REPLACE INTO discovery_cache (url, result_json, created_at) \
                     VALUES (?1, ?2, ?3)",
                )
                .map_err(|error| IntegrationError::Cache(error.to_string()))?;
            for (target_url, result) in results {
                let document = serde_json::to_string(&result.to_gui_dict())
                    .map_err(|error| IntegrationError::Cache(error.to_string()))?;
                statement
                    .execute(params![target_url, document, now])
                    .map_err(|error| IntegrationError::Cache(error.to_string()))?;
            }
        }
        transaction
            .commit()
            .map_err(|error| IntegrationError::Cache(error.to_string()))
    }

    fn connection(&self) -> IntegrationResult<Connection> {
        let connection = Connection::open(&self.path)
            .map_err(|error| IntegrationError::Cache(error.to_string()))?;
        connection
            .busy_timeout(std::time::Duration::from_secs(5))
            .map_err(|error| IntegrationError::Cache(error.to_string()))?;
        Ok(connection)
    }

    fn ensure_table(&self, connection: &Connection) -> IntegrationResult<()> {
        connection
            .execute(
                "CREATE TABLE IF NOT EXISTS discovery_cache (\
                 url TEXT PRIMARY KEY, result_json TEXT NOT NULL, created_at REAL NOT NULL)",
                [],
            )
            .map_err(|error| IntegrationError::Cache(error.to_string()))?;
        Ok(())
    }
}

fn now_seconds() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs_f64())
        .unwrap_or(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> DiscoveryResult {
        DiscoveryResult {
            auth_pattern: Some(1),
            login_url: Some("https://example.test/login".to_string()),
            email_field: Some("#email".to_string()),
            password_field: Some("input[name='password']".to_string()),
            submit_button: Some("#go".to_string()),
            ..DiscoveryResult::default()
        }
    }

    #[test]
    fn round_trips_a_validated_result() {
        let dir = tempfile::tempdir().expect("tempdir");
        let cache = DiscoveryCache::new(dir.path().join("discovery_results.db"));
        assert!(cache.load("https://example.test/login").is_none());

        cache
            .save("https://example.test/login", &sample())
            .expect("save");
        let loaded = cache.load("https://example.test/login").expect("cached");
        assert_eq!(loaded.email_field.as_deref(), Some("#email"));
        assert_eq!(loaded.submit_button.as_deref(), Some("#go"));
        assert_eq!(loaded.auth_pattern, Some(1));
        assert!(cache.load("https://other.test/").is_none());
    }

    #[test]
    fn entries_older_than_seven_days_are_deleted_and_missed() {
        let dir = tempfile::tempdir().expect("tempdir");
        let cache = DiscoveryCache::new(dir.path().join("discovery_results.db"));
        cache.save("https://old.test/", &sample()).expect("save");

        let connection = Connection::open(cache.path()).expect("open");
        connection
            .execute(
                "UPDATE discovery_cache SET created_at = ?1",
                params![now_seconds() - 8.0 * 86_400.0],
            )
            .expect("age row");
        drop(connection);

        assert!(cache.load("https://old.test/").is_none());
        let connection = Connection::open(cache.path()).expect("open");
        let remaining: i64 = connection
            .query_row("SELECT COUNT(*) FROM discovery_cache", [], |row| row.get(0))
            .expect("count");
        assert_eq!(remaining, 0);
    }

    #[test]
    fn save_many_writes_every_entry() {
        let dir = tempfile::tempdir().expect("tempdir");
        let cache = DiscoveryCache::new(dir.path().join("nested").join("cache.db"));
        cache
            .save_many(&[
                ("https://one.test/".to_string(), sample()),
                ("https://two.test/".to_string(), sample()),
            ])
            .expect("save many");
        assert!(cache.load("https://one.test/").is_some());
        assert!(cache.load("https://two.test/").is_some());
        assert!(cache.path().is_file());
    }

    #[test]
    fn corrupt_documents_are_ignored() {
        let dir = tempfile::tempdir().expect("tempdir");
        let cache = DiscoveryCache::new(dir.path().join("cache.db"));
        cache.save("https://example.test/", &sample()).expect("save");
        let connection = Connection::open(cache.path()).expect("open");
        connection
            .execute(
                "UPDATE discovery_cache SET result_json = 'not json'",
                [],
            )
            .expect("corrupt");
        drop(connection);
        assert!(cache.load("https://example.test/").is_none());
    }

    #[test]
    fn default_path_matches_the_python_registry_layout() {
        let path = default_cache_path("C:/project");
        assert!(
            path.ends_with(Path::new("engine/registry/discovery_results.db")),
            "{}",
            path.display()
        );
    }
}
