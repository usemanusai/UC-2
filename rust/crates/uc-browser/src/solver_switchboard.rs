//! Runtime activation of exactly one CAPTCHA solver extension.
//!
//! The rotation engine decides *which* solver a page should get; this module
//! makes Chrome agree at run time. It speaks the browser-level CDP
//! [`Extensions`](https://chromedevtools.github.io/devtools-protocol/tot/Extensions/)
//! domain:
//!
//! * `Extensions.getExtensions` — what is loaded, with name/path/version.
//! * `Extensions.loadUnpacked` — load the selected solver from disk.
//! * `Extensions.uninstall` — remove the other solver extensions, which is what
//!   guarantees "one solver at a time" without relaunching Chrome.
//! * `Extensions.setStorageItems` — write the solver's settings document and
//!   read it back to verify the write.
//!
//! The domain is gated behind `--enable-unsafe-extension-debugging`
//! ([`EXTENSION_DEBUGGING_ARGUMENT`]); without the flag Chrome answers
//! "method wasn't found". [`SolverSwitchboard::describe_unavailable`] turns that
//! into an actionable message instead of a raw protocol error, and the
//! launch-time planner in `uc-env` remains the fallback path that needs no flag.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use uc_env::solvers::{
    self, ActivationContext, SolverExtension, SolverSecrets, SolverStorage, StorageArea,
};

use crate::cdp::CdpSession;
use crate::error::{BrowserError, BrowserResult};

/// Launch flag that unlocks the CDP `Extensions` domain.
pub const EXTENSION_DEBUGGING_ARGUMENT: &str = "--enable-unsafe-extension-debugging";

/// Default timeout for one `Extensions` command.
pub const SWITCHBOARD_COMMAND_TIMEOUT: Duration = Duration::from_secs(15);

/// Launch arguments required for runtime switching.
pub fn switchboard_arguments() -> Vec<String> {
    vec![EXTENSION_DEBUGGING_ARGUMENT.to_string()]
}

/// One extension Chrome reports as loaded.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoadedExtension {
    /// Extension ID Chrome assigned.
    pub id: String,
    /// Manifest name, localized.
    pub name: String,
    /// Filesystem path the extension was loaded from.
    pub path: String,
    /// Manifest version.
    pub version: String,
    /// Whether Chrome has the extension enabled.
    pub enabled: bool,
}

impl LoadedExtension {
    /// Catalogue entry this extension corresponds to, when it is one of the
    /// replacement solvers.
    pub fn solver(&self) -> Option<&'static SolverExtension> {
        solvers::solver_for_manifest(&self.name, "").or_else(|| {
            let path = Path::new(&self.path);
            if path.as_os_str().is_empty() {
                None
            } else {
                solvers::solver_for_dir(path)
            }
        })
    }
}

/// Result of one activation attempt.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActivationReport {
    /// Solver slug the caller asked for.
    pub solver: String,
    /// Extension ID Chrome reports for the solver after activation.
    pub extension_id: Option<String>,
    /// True when the solver was already loaded or loaded successfully.
    pub loaded: bool,
    /// Competitor extension IDs that were uninstalled.
    pub uninstalled: Vec<String>,
    /// Storage areas written.
    pub storage_areas: Vec<String>,
    /// True when the written documents read back identical.
    pub verified: bool,
    /// First failure encountered, when the activation did not fully succeed.
    pub error: Option<String>,
}

impl ActivationReport {
    /// True when the solver is loaded, every document verified, and no error
    /// was recorded.
    pub fn success(&self) -> bool {
        self.error.is_none() && self.loaded && self.verified
    }
}

/// Browser-level client for the `Extensions` domain.
pub struct SolverSwitchboard {
    port: u16,
    base_url: String,
    browser_ws_url: String,
    session: CdpSession,
    client: reqwest::Client,
    command_timeout: Duration,
}

impl SolverSwitchboard {
    /// Connect to a running Chrome on `port`.
    pub async fn connect(port: u16) -> BrowserResult<Self> {
        let base_url = format!("http://127.0.0.1:{port}");
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(4))
            .build()?;
        let response = client
            .get(format!("{base_url}/json/version"))
            .send()
            .await
            .map_err(|error| {
                BrowserError::DevTools(format!("switchboard /json/version: {error}"))
            })?;
        if !response.status().is_success() {
            return Err(BrowserError::DevTools(format!(
                "switchboard /json/version returned HTTP {}",
                response.status()
            )));
        }
        let payload: Value = response.json().await?;
        let browser_ws_url = payload
            .get("webSocketDebuggerUrl")
            .and_then(Value::as_str)
            .filter(|url| !url.is_empty())
            .ok_or_else(|| {
                BrowserError::DevTools(format!(
                    "Chrome on port {port} exposed no browser WebSocket"
                ))
            })?
            .to_string();
        let session =
            CdpSession::connect_bounded(&browser_ws_url, None, Duration::from_secs(5)).await?;
        Ok(SolverSwitchboard {
            port,
            base_url,
            browser_ws_url,
            session,
            client,
            command_timeout: SWITCHBOARD_COMMAND_TIMEOUT,
        })
    }

    /// Debugging port this switchboard is bound to.
    pub fn port(&self) -> u16 {
        self.port
    }

    /// Browser-level WebSocket URL.
    pub fn browser_ws_url(&self) -> &str {
        &self.browser_ws_url
    }

    /// Override the per-command timeout.
    pub fn with_command_timeout(mut self, timeout: Duration) -> Self {
        self.command_timeout = timeout;
        self
    }

    /// Extensions Chrome currently has loaded.
    pub async fn list(&mut self) -> BrowserResult<Vec<LoadedExtension>> {
        let result = self.call("Extensions.getExtensions", json!({})).await?;
        let extensions = result
            .get("extensions")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        Ok(extensions
            .into_iter()
            .filter_map(|extension| {
                let id = extension.get("id").and_then(Value::as_str)?.to_string();
                Some(LoadedExtension {
                    id,
                    name: extension
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string(),
                    path: extension
                        .get("path")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string(),
                    version: extension
                        .get("version")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string(),
                    enabled: extension
                        .get("enabled")
                        .and_then(Value::as_bool)
                        .unwrap_or(true),
                })
            })
            .collect())
    }

    /// Load an unpacked extension and return its ID.
    pub async fn load_unpacked(
        &mut self,
        path: impl AsRef<Path>,
        enable_in_incognito: bool,
    ) -> BrowserResult<String> {
        let path = path.as_ref();
        if !path.is_dir() {
            return Err(BrowserError::DevTools(format!(
                "solver directory {} does not exist",
                path.display()
            )));
        }
        let result = self
            .call(
                "Extensions.loadUnpacked",
                json!({
                    "path": path.display().to_string(),
                    "enableInIncognito": enable_in_incognito
                }),
            )
            .await
            .map_err(|error| self.domain_error(error))?;
        result
            .get("id")
            .and_then(Value::as_str)
            .map(str::to_string)
            .filter(|id| !id.is_empty())
            .ok_or_else(|| {
                BrowserError::DevTools(format!(
                    "Extensions.loadUnpacked returned no id for {}",
                    path.display()
                ))
            })
    }

    /// Uninstall an unpacked extension.
    pub async fn uninstall(&mut self, id: &str) -> BrowserResult<()> {
        self.call("Extensions.uninstall", json!({ "id": id }))
            .await
            .map(|_| ())
    }

    /// Write one storage document.
    ///
    /// A freshly loaded extension can answer "No associated browser context"
    /// until Chrome has initialized its storage area, so the write is retried
    /// briefly before the failure is reported.
    pub async fn set_storage(&mut self, id: &str, document: &SolverStorage) -> BrowserResult<()> {
        let mut last_error = None;
        for attempt in 0..8u32 {
            match self
                .call(
                    "Extensions.setStorageItems",
                    json!({
                        "id": id,
                        "storageArea": document.area.chrome_area(),
                        "values": document.values
                    }),
                )
                .await
            {
                Ok(_) => return Ok(()),
                Err(error) => {
                    let message = error.to_string();
                    if !message.contains("No associated browser context") {
                        return Err(error);
                    }
                    last_error = Some(error);
                    tracing::debug!(
                        "[SolverSwitchboard] Storage for {id} not ready (attempt {}): {message}",
                        attempt + 1
                    );
                    tokio::time::sleep(Duration::from_millis(250)).await;
                }
            }
        }
        Err(last_error.unwrap_or_else(|| {
            BrowserError::DevTools(format!("Extensions.setStorageItems failed for {id}"))
        }))
    }

    /// Read selected keys from an extension's storage area.
    pub async fn get_storage(
        &mut self,
        id: &str,
        area: StorageArea,
        keys: &[String],
    ) -> BrowserResult<Value> {
        let result = self
            .call(
                "Extensions.getStorageItems",
                json!({
                    "id": id,
                    "storageArea": area.chrome_area(),
                    "keys": keys
                }),
            )
            .await?;
        Ok(result.get("data").cloned().unwrap_or(Value::Null))
    }

    /// Write a storage document, falling back to the extension's own context.
    ///
    /// `Extensions.setStorageItems` answers "No associated browser context" for
    /// some freshly loaded extensions. Opening the extension's popup and running
    /// the same write through `chrome.storage` is the path the Python
    /// configurator already relies on, so it is the fallback here.
    pub async fn apply_storage(
        &mut self,
        extension_id: &str,
        directory: impl AsRef<Path>,
        document: &SolverStorage,
    ) -> BrowserResult<()> {
        match self.set_storage(extension_id, document).await {
            Ok(()) => Ok(()),
            Err(error) if is_missing_context(&error) => {
                tracing::debug!(
                    "[SolverSwitchboard] Falling back to the extension context for {extension_id}: {error}"
                );
                let script = context_storage_set_script(document);
                self.extension_context(extension_id, directory.as_ref(), &script)
                    .await
                    .map(|_| ())
            }
            Err(error) => Err(error),
        }
    }

    /// Read keys, falling back to the extension's own context.
    pub async fn read_storage(
        &mut self,
        extension_id: &str,
        directory: impl AsRef<Path>,
        area: StorageArea,
        keys: &[String],
    ) -> BrowserResult<Value> {
        match self.get_storage(extension_id, area, keys).await {
            Ok(value) => Ok(value),
            Err(error) if is_missing_context(&error) => {
                let script = context_storage_get_script(area, keys);
                let value = self
                    .extension_context(extension_id, directory.as_ref(), &script)
                    .await?;
                match value {
                    Value::String(text) => Ok(serde_json::from_str(&text).unwrap_or(Value::Null)),
                    other => Ok(other),
                }
            }
            Err(error) => Err(error),
        }
    }

    /// Evaluate `script` inside the extension's own page context and close it.
    async fn extension_context(
        &mut self,
        extension_id: &str,
        directory: &Path,
        script: &str,
    ) -> BrowserResult<Value> {
        let popup = popup_entry(directory).unwrap_or_else(|| "popup.html".to_string());
        let url = format!("chrome-extension://{extension_id}/{popup}");
        let created = self
            .call("Target.createTarget", json!({ "url": url }))
            .await?;
        let target_id = created
            .get("targetId")
            .and_then(Value::as_str)
            .map(str::to_string)
            .ok_or_else(|| {
                BrowserError::DevTools(format!(
                    "could not open an extension context for {extension_id}"
                ))
            })?;
        let result = async {
            tokio::time::sleep(Duration::from_millis(600)).await;
            let websocket = self.target_websocket_url(&target_id).await;
            let origin = format!("http://127.0.0.1:{}", self.port);
            let mut session =
                CdpSession::connect_bounded(&websocket, Some(&origin), Duration::from_secs(8))
                    .await?;
            session.set_command_timeout(Duration::from_secs(8));
            session.call("Runtime.enable", json!({})).await?;
            session.evaluate(script, true).await
        }
        .await;
        let _ = self
            .call("Target.closeTarget", json!({ "targetId": target_id }))
            .await;
        result
    }

    async fn target_websocket_url(&self, target_id: &str) -> String {
        let url = format!("{}/json/{target_id}", self.base_url);
        if let Ok(response) = self.client.get(&url).send().await {
            if let Ok(payload) = response.json::<Value>().await {
                if let Some(websocket) = payload
                    .get("webSocketDebuggerUrl")
                    .and_then(Value::as_str)
                    .filter(|websocket| !websocket.is_empty())
                {
                    return websocket.to_string();
                }
            }
        }
        format!("ws://127.0.0.1:{}/devtools/page/{target_id}", self.port)
    }

    /// Solver currently loaded, when one is.
    pub async fn active_solver(&mut self) -> BrowserResult<Option<LoadedExtension>> {
        Ok(self
            .list()
            .await?
            .into_iter()
            .find(|ext| ext.solver().is_some()))
    }

    /// Uninstall every loaded replacement solver.
    pub async fn deactivate_solvers(&mut self) -> BrowserResult<Vec<String>> {
        let mut removed = Vec::new();
        for extension in self.list().await? {
            if extension.solver().is_none() {
                continue;
            }
            match self.uninstall(&extension.id).await {
                Ok(()) => {
                    tracing::info!(
                        "[SolverSwitchboard] Uninstalled solver extension {} ({})",
                        extension.name,
                        extension.id
                    );
                    removed.push(extension.id);
                }
                Err(error) => {
                    tracing::warn!(
                        "[SolverSwitchboard] Could not uninstall {}: {error}",
                        extension.id
                    );
                }
            }
        }
        Ok(removed)
    }

    /// Activate `solver` alone: uninstall competitor solvers, load the target,
    /// write its documents, and verify the write.
    pub async fn activate(
        &mut self,
        solver: &'static SolverExtension,
        directory: impl AsRef<Path>,
        secrets: &SolverSecrets,
        context: &ActivationContext,
    ) -> BrowserResult<ActivationReport> {
        let directory = directory.as_ref();
        let mut report = ActivationReport {
            solver: solver.slug.to_string(),
            ..ActivationReport::default()
        };
        if !solver.secrets_satisfied(secrets) {
            report.error = Some(format!(
                "{} needs {}",
                solver.slug,
                solver.missing_secrets(secrets).join(", ")
            ));
            return Ok(report);
        }
        let documents = solver.storage_documents(secrets, context);
        if solver.requires_credentials() && documents.is_empty() {
            report.error = Some(format!(
                "{} produced no storage document; check its credentials",
                solver.slug
            ));
            return Ok(report);
        }

        let loaded = self.list().await?;
        for extension in &loaded {
            let Some(competitor) = extension.solver() else {
                continue;
            };
            if competitor.slug == solver.slug {
                continue;
            }
            match self.uninstall(&extension.id).await {
                Ok(()) => {
                    tracing::info!(
                        "[SolverSwitchboard] Removed competitor {} ({}) before activating {}",
                        competitor.slug,
                        extension.id,
                        solver.slug
                    );
                    report.uninstalled.push(extension.id.clone());
                }
                Err(error) => {
                    report.error = Some(format!(
                        "could not uninstall competitor {}: {error}",
                        competitor.slug
                    ));
                    return Ok(report);
                }
            }
        }

        let existing = loaded
            .iter()
            .find(|extension| extension.solver().map(|entry| entry.slug) == Some(solver.slug));
        let extension_id = match existing {
            Some(extension) => extension.id.clone(),
            None => match self.load_unpacked(directory, false).await {
                Ok(id) => id,
                Err(error) => {
                    report.error = Some(error.to_string());
                    return Ok(report);
                }
            },
        };
        report.extension_id = Some(extension_id.clone());
        report.loaded = true;

        for document in &documents {
            if let Err(error) = self.apply_storage(&extension_id, directory, document).await {
                report.error = Some(format!(
                    "writing {} storage failed: {error}",
                    document.area.chrome_area()
                ));
                return Ok(report);
            }
            report
                .storage_areas
                .push(document.area.chrome_area().to_string());
        }

        report.verified = true;
        for document in &documents {
            let keys = document.keys();
            if keys.is_empty() {
                continue;
            }
            match self
                .read_storage(&extension_id, directory, document.area, &keys)
                .await
            {
                Ok(stored) => {
                    for key in &keys {
                        let expected = document.values.get(key).cloned().unwrap_or(Value::Null);
                        let observed = stored.get(key).cloned().unwrap_or(Value::Null);
                        if expected != observed {
                            report.verified = false;
                            report.error = Some(format!(
                                "{} storage key '{key}' did not read back as written",
                                document.area.chrome_area()
                            ));
                            break;
                        }
                    }
                }
                Err(error) => {
                    report.verified = false;
                    report.error = Some(format!(
                        "reading {} storage failed: {error}",
                        document.area.chrome_area()
                    ));
                }
            }
            if !report.verified {
                break;
            }
        }

        if report.success() {
            tracing::info!(
                "[SolverSwitchboard] Activated {} ({}) with verified storage on port {}",
                solver.slug,
                extension_id,
                self.port
            );
        } else {
            tracing::warn!(
                "[SolverSwitchboard] Activation of {} incomplete: {:?}",
                solver.slug,
                report.error
            );
        }
        Ok(report)
    }

    /// Load a solver without touching competitors (used when the caller already
    /// reconciled). Verifies the documents like [`Self::activate`].
    pub async fn configure_loaded(
        &mut self,
        solver: &'static SolverExtension,
        extension_id: &str,
        directory: impl AsRef<Path>,
        secrets: &SolverSecrets,
        context: &ActivationContext,
    ) -> BrowserResult<ActivationReport> {
        let directory = directory.as_ref();
        let mut report = ActivationReport {
            solver: solver.slug.to_string(),
            extension_id: Some(extension_id.to_string()),
            loaded: true,
            ..ActivationReport::default()
        };
        if !solver.secrets_satisfied(secrets) {
            report.error = Some(format!(
                "{} needs {}",
                solver.slug,
                solver.missing_secrets(secrets).join(", ")
            ));
            return Ok(report);
        }
        let documents = solver.storage_documents(secrets, context);
        for document in &documents {
            self.apply_storage(extension_id, directory, document)
                .await?;
            report
                .storage_areas
                .push(document.area.chrome_area().to_string());
        }
        report.verified = self.verify(extension_id, directory, &documents).await?;
        Ok(report)
    }

    async fn verify(
        &mut self,
        extension_id: &str,
        directory: &Path,
        documents: &[SolverStorage],
    ) -> BrowserResult<bool> {
        for document in documents {
            let keys = document.keys();
            if keys.is_empty() {
                continue;
            }
            let stored = self
                .read_storage(extension_id, directory, document.area, &keys)
                .await?;
            for key in &keys {
                let expected = document.values.get(key).cloned().unwrap_or(Value::Null);
                let observed = stored.get(key).cloned().unwrap_or(Value::Null);
                if expected != observed {
                    return Ok(false);
                }
            }
        }
        Ok(true)
    }

    /// Human explanation for an `Extensions` protocol failure.
    pub fn describe_unavailable(&mut self) -> String {
        format!(
            "Chrome on port {} does not expose the CDP Extensions domain. Relaunch Chrome with {EXTENSION_DEBUGGING_ARGUMENT}, or let the launch-time planner load a single solver.",
            self.port
        )
    }

    async fn call(&mut self, method: &str, params: Value) -> BrowserResult<Value> {
        self.session.set_command_timeout(self.command_timeout);
        self.session.call(method, params).await
    }

    fn domain_error(&self, error: BrowserError) -> BrowserError {
        let message = error.to_string();
        if message.contains("wasn't found") || message.contains("not found") {
            BrowserError::DevTools(format!(
                "CDP {message}. Start Chrome with {EXTENSION_DEBUGGING_ARGUMENT} to enable runtime solver switching."
            ))
        } else {
            error
        }
    }
}

/// True when a CDP failure is Chrome's "storage not attached yet" answer.
fn is_missing_context(error: &BrowserError) -> bool {
    error.to_string().contains("No associated browser context")
}

/// `action.default_popup` (or the MV2 equivalent) from an unpacked manifest.
fn popup_entry(directory: &Path) -> Option<String> {
    let manifest = uc_env::extensions::read_manifest(directory)?;
    let popup = manifest
        .get("action")
        .and_then(|action| action.get("default_popup"))
        .or_else(|| {
            manifest
                .get("browser_action")
                .and_then(|action| action.get("default_popup"))
        })
        .and_then(Value::as_str)?;
    let popup = popup.trim_start_matches('/');
    (!popup.is_empty()).then(|| popup.to_string())
}

/// Promise expression that writes a document through `chrome.storage`.
fn context_storage_set_script(document: &SolverStorage) -> String {
    let area = document.area.chrome_area();
    let payload = serde_json::to_string(&document.values).unwrap_or_else(|_| "{}".to_string());
    format!(
        "new Promise((resolve, reject) => {{ chrome.storage.{area}.set({payload}, () => {{ const error = chrome.runtime.lastError; error ? reject(new Error(error.message)) : resolve('OK'); }}); }})"
    )
}

/// Promise expression that reads keys through `chrome.storage` as JSON text.
fn context_storage_get_script(area: StorageArea, keys: &[String]) -> String {
    let area = area.chrome_area();
    let keys = serde_json::to_string(keys).unwrap_or_else(|_| "[]".to_string());
    format!(
        "new Promise((resolve) => {{ chrome.storage.{area}.get({keys}, (data) => resolve(JSON.stringify(data || {{}}))); }})"
    )
}

/// Solver directory for a slug inside `project_root`, matching either the CRX
/// download name or an unpacked store directory.
pub fn solver_directory(project_root: impl AsRef<Path>, slug: &str) -> Option<PathBuf> {
    let project_root = project_root.as_ref();
    uc_env::discover_extension_dirs(project_root)
        .into_iter()
        .find(|dir| solvers::solver_for_dir(dir).map(|solver| solver.slug) == Some(slug))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn report_success_requires_every_step() {
        let success = ActivationReport {
            solver: "captchax".to_string(),
            extension_id: Some("abc".to_string()),
            loaded: true,
            verified: true,
            ..ActivationReport::default()
        };
        assert!(success.success());
        assert!(!ActivationReport {
            verified: false,
            ..success.clone()
        }
        .success());
        assert!(!ActivationReport {
            error: Some("nope".to_string()),
            ..success
        }
        .success());
    }

    #[test]
    fn loaded_extensions_classify_by_name_or_path() {
        let by_name = LoadedExtension {
            id: "one".to_string(),
            name: "Captcha Helper".to_string(),
            ..LoadedExtension::default()
        };
        assert_eq!(
            by_name.solver().map(|solver| solver.slug),
            Some("captcha-helper")
        );

        let by_path = LoadedExtension {
            id: "two".to_string(),
            name: "__MSG_extensionName__".to_string(),
            path: "/tmp/uc-solver-blazcaptcha-gkmfeoalfalpfokmllngkdolbahpjjba".to_string(),
            ..LoadedExtension::default()
        };
        assert_eq!(
            by_path.solver().map(|solver| solver.slug),
            Some("blazcaptcha")
        );

        let other = LoadedExtension {
            id: "three".to_string(),
            name: "Reviews-rektCaptcha-reCaptcha-Solver".to_string(),
            path: String::new(),
            ..LoadedExtension::default()
        };
        assert!(other.solver().is_none());
    }

    #[test]
    fn switchboard_arguments_name_the_flag() {
        assert_eq!(
            switchboard_arguments(),
            vec!["--enable-unsafe-extension-debugging".to_string()]
        );
        assert_eq!(
            EXTENSION_DEBUGGING_ARGUMENT,
            "--enable-unsafe-extension-debugging"
        );
    }

    #[tokio::test]
    async fn live_switchboard_swaps_solvers_one_at_a_time() {
        let _guard = crate::test_support::chrome_test_lock().await;
        let Some(binary) = uc_env::find_chrome_binary() else {
            eprintln!("Chrome not installed; skipping switchboard integration test.");
            return;
        };
        let dir = tempfile::tempdir().expect("tempdir");
        let rekt = dir
            .path()
            .join("captcha-extensions")
            .join("Reviews-rektCaptcha-Solver");
        std::fs::create_dir_all(&rekt).expect("rekt dir");
        std::fs::write(
            rekt.join("manifest.json"),
            serde_json::to_vec(&json!({
                "manifest_version": 3,
                "name": "Reviews-rektCaptcha-Solver",
                "version": "1.0",
                "background": {"service_worker": "background.js"}
            }))
            .expect("manifest"),
        )
        .expect("manifest write");
        std::fs::write(
            rekt.join("background.js"),
            "chrome.storage.local.set({ready: true});",
        )
        .expect("background");

        let helper = dir.path().join("captcha-extensions").join("Captcha-Helper");
        std::fs::create_dir_all(&helper).expect("helper dir");
        std::fs::write(
            helper.join("manifest.json"),
            serde_json::to_vec(&json!({
                "manifest_version": 3,
                "name": "Captcha Helper",
                "version": "1.4.1",
                "permissions": ["storage"],
                "background": {"service_worker": "background.js"}
            }))
            .expect("manifest"),
        )
        .expect("manifest write");
        std::fs::write(helper.join("background.js"), "/* fixture */").expect("background");
        std::fs::write(
            helper.join("popup.html"),
            "<!doctype html><title>helper</title>",
        )
        .expect("popup");

        let blaz = dir.path().join("captcha-extensions").join("BlazCaptcha");
        std::fs::create_dir_all(&blaz).expect("blaz dir");
        std::fs::write(
            blaz.join("manifest.json"),
            serde_json::to_vec(&json!({
                "manifest_version": 3,
                "name": "BlazCaptcha: Free and Lightweight Image Captcha Solver",
                "version": "1.2.0",
                "permissions": ["storage"],
                "background": {"service_worker": "background.js"}
            }))
            .expect("manifest"),
        )
        .expect("manifest write");
        std::fs::write(blaz.join("background.js"), "/* fixture */").expect("background");
        std::fs::write(
            blaz.join("popup.html"),
            "<!doctype html><title>blaz</title>",
        )
        .expect("popup");

        // Branded desktop Chrome 137+ no longer honours `--load-extension`, so
        // the runtime path loads the solvers through the Extensions domain
        // exactly as the production switchboard does.
        let options = crate::launch::LaunchOptions::new(binary, dir.path().join("profile"))
            .with_headless(true)
            .with_extra_arguments(switchboard_arguments())
            .with_timeout(Duration::from_secs(60));
        let mut browser = crate::process::launch(&options).await.expect("launch");

        let mut switchboard = SolverSwitchboard::connect(browser.port())
            .await
            .expect("switchboard");
        switchboard
            .load_unpacked(&helper, false)
            .await
            .expect("load helper");
        switchboard
            .load_unpacked(&blaz, false)
            .await
            .expect("load blaz");
        switchboard
            .load_unpacked(&rekt, false)
            .await
            .expect("load rekt");
        let loaded = switchboard.list().await.expect("list");
        let solvers_loaded: Vec<String> = loaded
            .iter()
            .filter_map(|extension| extension.solver().map(|solver| solver.slug.to_string()))
            .collect();
        assert_eq!(solvers_loaded.len(), 2, "{solvers_loaded:?}");
        assert!(solvers_loaded.contains(&"captcha-helper".to_string()));
        assert!(solvers_loaded.contains(&"blazcaptcha".to_string()));
        assert!(
            loaded
                .iter()
                .any(|extension| extension.name.contains("rektCaptcha")),
            "non-solver extensions must stay loaded: {loaded:?}"
        );

        let helper_solver = solvers::solver_by_slug("captcha-helper").expect("helper");
        let report = switchboard
            .activate(
                helper_solver,
                &helper,
                &SolverSecrets::default(),
                &ActivationContext::default(),
            )
            .await
            .expect("activate");
        assert!(report.success(), "{report:?}");
        assert_eq!(report.uninstalled.len(), 1);
        assert_eq!(
            switchboard
                .active_solver()
                .await
                .expect("active")
                .map(|extension| extension.solver().map(|solver| solver.slug)),
            Some(Some("captcha-helper"))
        );

        let blaz_solver = solvers::solver_by_slug("blazcaptcha").expect("blaz");
        let report = switchboard
            .activate(
                blaz_solver,
                &blaz,
                &SolverSecrets::default(),
                &ActivationContext::default(),
            )
            .await
            .expect("activate blaz");
        assert!(report.success(), "{report:?}");
        assert_eq!(
            switchboard
                .active_solver()
                .await
                .expect("active")
                .map(|extension| extension.solver().map(|solver| solver.slug)),
            Some(Some("blazcaptcha"))
        );

        let removed = switchboard.deactivate_solvers().await.expect("deactivate");
        assert_eq!(removed.len(), 1);
        assert!(switchboard.active_solver().await.expect("active").is_none());

        browser.kill();
    }
}
