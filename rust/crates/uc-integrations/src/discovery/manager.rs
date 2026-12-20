//! High-level discovery orchestrator.
//!
//! Port of `engine/integrations/discovery_manager.py`. The manager sits between
//! the caller and [`run_and_validate_cached`]: it owns the provider settings,
//! the capture settings, the cache, and the persistent `discovery_results`
//! table, and it never raises — a failed run returns `None` after logging, which
//! is the Python contract.
//!
//! Proxy resolution and user-agent selection still belong to
//! `network_stealth`, so the capture options carry them already resolved.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{params, Connection};
use serde_json::Value;
use uc_core::discovery::DiscoveryResult;

use crate::discovery::agent_browser::{AgentBrowserRunner, CaptureOptions};
use crate::discovery::ask::AiSettings;
use crate::discovery::cache::DiscoveryCache;
use crate::discovery::pipeline::{run_and_validate_cached, PipelineRequest};

/// `discovery_results` schema used by the manager.
const RESULTS_TABLE: &str = "CREATE TABLE IF NOT EXISTS discovery_results (\
    id INTEGER PRIMARY KEY AUTOINCREMENT, \
    target_url TEXT NOT NULL, \
    result_json TEXT NOT NULL, \
    discovered_at REAL NOT NULL)";

/// Orchestrates the AI selector discovery pipeline.
#[derive(Debug, Clone)]
pub struct DiscoveryManager {
    ai: AiSettings,
    capture: Option<CaptureOptions>,
    runner: AgentBrowserRunner,
    cache: Option<DiscoveryCache>,
    database_path: PathBuf,
}

impl DiscoveryManager {
    /// Build a manager.
    pub fn new(
        ai: AiSettings,
        capture: Option<CaptureOptions>,
        runner: AgentBrowserRunner,
        cache: Option<DiscoveryCache>,
        database_path: impl Into<PathBuf>,
    ) -> Self {
        DiscoveryManager {
            ai,
            capture,
            runner,
            cache,
            database_path: database_path.into(),
        }
    }

    /// AI settings in use.
    pub fn ai(&self) -> &AiSettings {
        &self.ai
    }

    /// Capture settings in use, when the accessibility path is enabled.
    pub fn capture(&self) -> Option<&CaptureOptions> {
        self.capture.as_ref()
    }

    /// Cache in use, when reads and writes are enabled.
    pub fn cache(&self) -> Option<&DiscoveryCache> {
        self.cache.as_ref()
    }

    /// Persistent results database path.
    pub fn database_path(&self) -> &Path {
        &self.database_path
    }

    /// Run the pipeline for `target_url`, persist a success, and never fail.
    pub async fn run(&self, target_url: &str, log: &dyn Fn(&str)) -> Option<DiscoveryResult> {
        log(&format!(
            "[DiscoveryManager] Starting discovery for: {target_url}"
        ));

        let request = PipelineRequest {
            target_url,
            ai: &self.ai,
            capture: self.capture.as_ref(),
            runner: &self.runner,
        };
        let result = match run_and_validate_cached(&request, self.cache.as_ref(), log).await {
            Ok(result) => result,
            Err(error) => {
                log(&format!("[DiscoveryManager] Discovery failed: {error}"));
                tracing::error!("[DiscoveryManager] Discovery pipeline error: {error}");
                return None;
            }
        };

        if let Err(error) = self.persist_result(target_url, &result) {
            tracing::warn!("[DiscoveryManager] Failed to persist result: {error}");
        }
        log(&format!(
            "[DiscoveryManager] Discovery complete — confidence: {}",
            result
                .auth_pattern
                .map(|pattern| pattern.to_string())
                .unwrap_or_else(|| "N/A".to_string())
        ));
        Some(result)
    }

    /// Most recently persisted result for `target_url`, if any.
    pub fn get_cached_result(&self, target_url: &str) -> Option<Value> {
        if !self.database_path.is_file() {
            return None;
        }
        let connection = match self.connection() {
            Ok(connection) => connection,
            Err(error) => {
                tracing::warn!("[DiscoveryManager] Cache read failed: {error}");
                return None;
            }
        };
        if let Err(error) = self.ensure_table(&connection) {
            tracing::warn!("[DiscoveryManager] Cache read failed: {error}");
            return None;
        }
        let row: Option<String> = connection
            .query_row(
                "SELECT result_json FROM discovery_results \
                 WHERE target_url = ?1 ORDER BY discovered_at DESC LIMIT 1",
                params![target_url],
                |row| row.get(0),
            )
            .ok();
        let document = row?;
        match serde_json::from_str(&document) {
            Ok(value) => Some(value),
            Err(error) => {
                tracing::warn!("[DiscoveryManager] Cache read failed: {error}");
                None
            }
        }
    }

    fn persist_result(&self, target_url: &str, result: &DiscoveryResult) -> Result<(), String> {
        if let Some(parent) = self.database_path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|error| format!("creating {}: {error}", parent.display()))?;
        }
        let connection = self.connection().map_err(|error| error.to_string())?;
        self.ensure_table(&connection)
            .map_err(|error| error.to_string())?;
        let document =
            serde_json::to_string(&result.to_gui_dict()).map_err(|error| error.to_string())?;
        connection
            .execute(
                "INSERT INTO discovery_results (target_url, result_json, discovered_at) \
                 VALUES (?1, ?2, ?3)",
                params![target_url, document, now_seconds()],
            )
            .map_err(|error| error.to_string())?;
        Ok(())
    }

    fn connection(&self) -> rusqlite::Result<Connection> {
        let connection = Connection::open(&self.database_path)?;
        connection.busy_timeout(std::time::Duration::from_secs(5))?;
        Ok(connection)
    }

    fn ensure_table(&self, connection: &Connection) -> rusqlite::Result<()> {
        connection.execute(RESULTS_TABLE, [])?;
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
    use crate::test_support::{
        agent_reply, agent_runner, discovery_payload, npx_shim, MockHttpServer,
    };
    use serde_json::json;

    fn capture_for(target: &str) -> CaptureOptions {
        CaptureOptions {
            target_url: target.to_string(),
            proxy: None,
            user_agent: None,
            headless: true,
            extensions: Vec::new(),
            developer_mode: false,
            fields_sequence: Vec::new(),
        }
    }

    #[tokio::test]
    async fn run_persists_and_then_serves_the_cached_document() {
        let shim_dir = tempfile::tempdir().expect("shim dir");
        npx_shim(shim_dir.path());
        let ai_server = MockHttpServer::start(vec![(200, agent_reply(&discovery_payload()))]).await;
        let db_dir = tempfile::tempdir().expect("db dir");
        let database = db_dir.path().join("registry").join("discovery_results.db");

        let manager = DiscoveryManager::new(
            AiSettings {
                claude_proxy_url: ai_server.base_url(),
                claude_proxy_enabled: true,
                ..AiSettings::default()
            },
            Some(capture_for("https://login.test/")),
            agent_runner(shim_dir.path(), Some("@e1 textbox")),
            None,
            &database,
        );

        let messages = std::sync::Mutex::new(Vec::new());
        let log = |message: &str| messages.lock().expect("lock").push(message.to_string());
        let result = manager.run("https://login.test/", &log).await.expect("run");
        assert_eq!(result.email_field.as_deref(), Some("#email"));

        let document = manager
            .get_cached_result("https://login.test/")
            .expect("persisted");
        assert_eq!(document["email_field"], "#email");
        assert!(manager.get_cached_result("https://absent.test/").is_none());
        assert!(database.is_file());
        assert!(messages
            .lock()
            .expect("lock")
            .iter()
            .any(|message| message.contains("Discovery complete")));
    }

    #[tokio::test]
    async fn failures_return_none_without_persisting() {
        let shim_dir = tempfile::tempdir().expect("shim dir");
        npx_shim(shim_dir.path());
        // Model server rejects the call; the HTML fallback has no page either.
        let ai_server = MockHttpServer::start(vec![(500, "{}".to_string())]).await;
        let db_dir = tempfile::tempdir().expect("db dir");
        let manager = DiscoveryManager::new(
            AiSettings {
                claude_proxy_url: ai_server.base_url(),
                claude_proxy_enabled: true,
                ..AiSettings::default()
            },
            None,
            agent_runner(shim_dir.path(), None),
            None,
            db_dir.path().join("discovery_results.db"),
        );

        let messages = std::sync::Mutex::new(Vec::new());
        let log = |message: &str| messages.lock().expect("lock").push(message.to_string());
        assert!(manager.run("http://127.0.0.1:1/nope", &log).await.is_none());
        assert!(manager
            .get_cached_result("http://127.0.0.1:1/nope")
            .is_none());
        assert!(messages
            .lock()
            .expect("lock")
            .iter()
            .any(|message| message.contains("Discovery failed")));
    }

    #[test]
    fn missing_database_is_a_cache_miss() {
        let dir = tempfile::tempdir().expect("tempdir");
        let manager = DiscoveryManager::new(
            AiSettings::default(),
            None,
            crate::discovery::agent_browser::AgentBrowserRunner::native(),
            None,
            dir.path().join("absent.db"),
        );
        assert!(manager.get_cached_result("https://login.test/").is_none());
        assert!(manager.capture().is_none());
        assert!(manager.cache().is_none());
        assert_eq!(manager.ai().api_keys.len(), 0);
        assert!(manager.database_path().ends_with("absent.db"));
    }

    #[test]
    fn corrupt_rows_are_reported_as_misses() {
        let dir = tempfile::tempdir().expect("tempdir");
        let database = dir.path().join("discovery_results.db");
        {
            let connection = Connection::open(&database).expect("open");
            connection.execute(RESULTS_TABLE, []).expect("table");
            connection
                .execute(
                    "INSERT INTO discovery_results (target_url, result_json, discovered_at) \
                     VALUES ('https://login.test/', 'not json', 1.0)",
                    [],
                )
                .expect("row");
        }
        let manager = DiscoveryManager::new(
            AiSettings::default(),
            None,
            crate::discovery::agent_browser::AgentBrowserRunner::native(),
            None,
            &database,
        );
        assert!(manager.get_cached_result("https://login.test/").is_none());
        assert_eq!(json!({}), json!({}));
    }
}
