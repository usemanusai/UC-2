//! Post-launch extension configuration over CDP.
//!
//! Port of `extension_configurator.py` (`configure_extensions_post_launch`).
//! The pre-launch half — extension discovery, IDs, and `Preferences` seeding —
//! lives in `uc-env::extensions`; this module handles the settings that only
//! exist once Chrome runs.
//!
//! Each rule matches a canonical name fragment against an extension's manifest
//! name or description. Chrome lists a loaded extension's service worker
//! targets only while they are awake, so the configurator retries the browser's
//! target list until the deadline, opens the extension's `popup.html` in a
//! temporary background target, evaluates `chrome.storage.local.set` in that
//! extension context, and closes the target again. The Python version receives
//! a Selenium driver and reconnects a raw WebSocket per command; here the caller
//! passes Chrome's debugging port and every command runs on a
//! [`CdpSession`] with request/response correlation.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::time::Duration;

use serde_json::{json, Value};
use tokio::time::{sleep, Instant};

use uc_env::solvers::{self, ActivationContext, SolverSecrets, StorageArea};

use crate::cdp::CdpSession;
use crate::error::{BrowserError, BrowserResult};

/// Default timeout the Python configurator waits for extension targets.
pub const DEFAULT_CONFIGURE_TIMEOUT: Duration = Duration::from_secs(20);

/// Chrome's built-in extensions, excluded from rule matching.
pub const KNOWN_DEFAULT_IDS: [&str; 6] = [
    "nkeimhogjdpnpccoofpliimaahmaaome",
    "ghbmnnjooekpmoececmjdhcglbbiedgo",
    "kmendcjcdodibsnmapjdcljacifnldbh",
    "mhjfbmdgcfveolhkjoiocececjoanbpx",
    "pkedcjkdefgpdelpbcmbmeomcjbeemog",
    "neomcjblgonhookdggmefgniidhaiapc",
];

/// A `chrome.storage` document keyed by a solver identity.
#[derive(Debug, Clone, PartialEq)]
pub struct ExtensionRule {
    /// Stable solver slug, or `rektcaptcha` for the legacy auto-solver.
    pub slug: &'static str,
    /// Case-insensitive fragment matched against manifest name and description.
    pub fragment: &'static str,
    /// Chrome Web Store ID, when the extension is published there.
    pub ext_id: Option<&'static str>,
    /// Area the document is written to.
    pub area: StorageArea,
    /// Storage document written into the extension context.
    pub storage: Value,
}

/// The rule registry: rektCaptcha plus every replacement solver with a
/// self-contained local-storage document.
///
/// Solvers that need operator secrets (the LLM solver) are configured by the
/// runtime switchboard with the real values; a rule without credentials would
/// write an empty configuration, so they are omitted here.
pub fn extension_rules() -> Vec<ExtensionRule> {
    extension_rules_with(&SolverSecrets::default())
}

/// Rule registry with secrets supplied, so a keyed solver can be configured
/// post-launch when the operator provided a key.
pub fn extension_rules_with(secrets: &SolverSecrets) -> Vec<ExtensionRule> {
    let mut rules = vec![ExtensionRule {
        slug: "rektcaptcha",
        fragment: "rektcaptcha",
        ext_id: None,
        area: StorageArea::Local,
        storage: json!({
            "recaptcha_auto_open": true,
            "recaptcha_auto_solve": true,
        }),
    }];
    let context = ActivationContext::default();
    for solver in solvers::solvers() {
        for document in solver.storage_documents(secrets, &context) {
            if document.area != StorageArea::Local {
                continue;
            }
            rules.push(ExtensionRule {
                slug: solver.slug,
                fragment: solver.slug,
                ext_id: Some(solver.id),
                area: document.area,
                storage: document.values,
            });
        }
    }
    rules
}

/// Outcome of one post-launch configuration pass.
#[derive(Debug, Clone, PartialEq)]
pub struct ConfigurationReport {
    /// Debugging port the configurator talked to.
    pub debug_port: u16,
    /// Extension IDs that received their storage document.
    pub configured: Vec<String>,
    /// Number of rules that must be configured for a pass to count as success.
    pub expected: usize,
    /// Reason the pass could not run, when Chrome's DevTools endpoint was
    /// unreachable.
    pub error: Option<String>,
}

impl ConfigurationReport {
    /// Every rule observed and configured.
    pub fn success(&self) -> bool {
        self.error.is_none() && self.configured.len() >= self.expected
    }

    fn failed(debug_port: u16, expected: usize, error: impl Into<String>) -> Self {
        ConfigurationReport {
            debug_port,
            configured: Vec::new(),
            expected,
            error: Some(error.into()),
        }
    }
}

/// Custom (non-default) extension IDs present in a target list.
///
/// Accepts both `/json` targets (`id`) and `Target.getTargets` target infos
/// (`targetId`), matching the Python helper that merges both shapes.
pub fn custom_extension_ids(targets: &[Value]) -> Vec<String> {
    let mut ids: BTreeSet<String> = BTreeSet::new();
    for target in targets {
        let Some(url) = target.get("url").and_then(Value::as_str) else {
            continue;
        };
        let Some(rest) = url.split("chrome-extension://").nth(1) else {
            continue;
        };
        let Some(id) = rest.split('/').next().filter(|id| !id.is_empty()) else {
            continue;
        };
        if !KNOWN_DEFAULT_IDS.contains(&id) {
            ids.insert(id.to_string());
        }
    }
    ids.into_iter().collect()
}

/// Index of the first rule whose fragment appears in `name`.
pub fn rule_index_for_name(name: &str) -> Option<usize> {
    rule_index_for_manifest(name, "")
}

/// Index of the rule for a solver slug.
pub fn rule_index_for_slug(slug: &str) -> Option<usize> {
    extension_rules().iter().position(|rule| rule.slug == slug)
}

/// Index of the rule whose Chrome Web Store ID matches `id`.
pub fn rule_index_for_extension_id(id: &str) -> Option<usize> {
    let id = id.trim().to_ascii_lowercase();
    extension_rules()
        .iter()
        .position(|rule| rule.ext_id.is_some_and(|candidate| candidate == id))
}

/// Index of the first rule whose fragment appears in the manifest name or
/// description.
///
/// Rules built from the catalogue are matched through the catalogue's own
/// manifest classifier, so localized manifests (`__MSG_extName__` in the raw
/// file, resolved by Chrome at run time) match on either spelling.
pub fn rule_index_for_manifest(name: &str, description: &str) -> Option<usize> {
    let lowered_name = name.to_lowercase();
    let lowered_description = description.to_lowercase();
    let rules = extension_rules();
    if let Some(index) = rules.iter().position(|rule| {
        let fragment = rule.fragment.to_lowercase();
        lowered_name.contains(&fragment) || lowered_description.contains(&fragment)
    }) {
        return Some(index);
    }
    let solver = solvers::solver_for_manifest(name, description)?;
    rules.iter().position(|rule| rule.slug == solver.slug)
}

/// Index for a target known by ID and manifest text, preferring the ID.
pub fn rule_index_for_reference(id: Option<&str>, name: &str, description: &str) -> Option<usize> {
    id.and_then(rule_index_for_extension_id)
        .or_else(|| rule_index_for_manifest(name, description))
}

/// Connection budget for one CDP handshake or command, bounded by `cap` and the
/// configuration deadline. The Python configurator used five-second WebSocket
/// operations (eight for the extension target); a pass may not outlive its own
/// deadline either.
fn budget(deadline: Instant, cap: Duration) -> Duration {
    deadline.saturating_duration_since(Instant::now()).min(cap)
}

/// What happened to one inspected extension target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TargetOutcome {
    /// The rule for this extension was written.
    Configured,
    /// The extension matches no rule; it is tolerated and never blocks a pass.
    Unmatched,
    /// The rule matched but the write failed.
    Failed,
}

/// `chrome.storage.local.set` promise script for `storage`.
pub fn storage_script(storage: &Value) -> String {
    storage_script_for(StorageArea::Local, storage)
}

/// `chrome.storage.<area>.set` promise script for `storage`.
pub fn storage_script_for(area: StorageArea, storage: &Value) -> String {
    let storage_json = serde_json::to_string(storage).unwrap_or_else(|_| "{}".to_string());
    let area = area.chrome_area();
    format!(
        "new Promise((resolve) => {{ chrome.storage.{area}.set({storage_json}, () => {{ resolve('OK'); }}); }})"
    )
}

/// Talks to a running Chrome instance to configure extension storage.
pub struct ExtensionConfigurator {
    port: u16,
    base_url: String,
    browser_ws_url: String,
    client: reqwest::Client,
}

impl ExtensionConfigurator {
    /// Resolve the browser-level WebSocket from `/json/version`.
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
                BrowserError::DevTools(format!("extension config /json/version: {error}"))
            })?;
        if !response.status().is_success() {
            return Err(BrowserError::DevTools(format!(
                "extension config /json/version returned HTTP {}",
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
        Ok(ExtensionConfigurator {
            port,
            base_url,
            browser_ws_url,
            client,
        })
    }

    /// Debugging port this configurator is bound to.
    pub fn debug_port(&self) -> u16 {
        self.port
    }

    /// Browser-level WebSocket URL.
    pub fn browser_ws_url(&self) -> &str {
        &self.browser_ws_url
    }

    /// Configure every rule match within `timeout`.
    pub async fn configure(
        &self,
        ext_dirs: &[PathBuf],
        timeout: Duration,
    ) -> BrowserResult<ConfigurationReport> {
        let rules = extension_rules();
        let pre_mapped = self.pre_mapped_rules(ext_dirs);
        let expected = self.expected_rules(ext_dirs, &pre_mapped);
        let mut configured: BTreeSet<String> = BTreeSet::new();
        let mut inspected: BTreeSet<String> = BTreeSet::new();
        if expected == 0 {
            tracing::info!(
                "[ExtConfig] No configurable extension is loaded for this pass (debug port={}).",
                self.port
            );
            return Ok(ConfigurationReport {
                debug_port: self.port,
                configured: Vec::new(),
                expected: 0,
                error: None,
            });
        }
        let deadline = Instant::now() + timeout;
        let mut browser = CdpSession::connect_bounded(
            &self.browser_ws_url,
            None,
            budget(deadline, Duration::from_secs(5)),
        )
        .await?;

        while Instant::now() < deadline && configured.len() < expected {
            browser.set_command_timeout(budget(deadline, Duration::from_secs(5)));
            let targets = match browser.call("Target.getTargets", json!({})).await {
                Ok(result) => result
                    .get("targetInfos")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default(),
                Err(error) => {
                    tracing::debug!(
                        "[ExtConfig] Failed to read targets over the browser WebSocket: {error}"
                    );
                    sleep(Duration::from_secs(2)).await;
                    continue;
                }
            };

            let custom_ids = custom_extension_ids(&targets);
            if custom_ids.is_empty() {
                tracing::debug!("[ExtConfig] No custom extensions discovered yet, waiting...");
                sleep(Duration::from_secs(2)).await;
                continue;
            }

            for ext_id in custom_ids {
                if Instant::now() >= deadline {
                    break;
                }
                if configured.contains(&ext_id) || inspected.contains(&ext_id) {
                    continue;
                }
                inspected.insert(ext_id.clone());
                let popup_url = format!("chrome-extension://{ext_id}/popup.html");
                tracing::info!(
                    "[ExtConfig] Discovered custom extension: {ext_id}. Opening background context..."
                );
                browser.set_command_timeout(budget(deadline, Duration::from_secs(5)));
                let target_id = match browser
                    .call("Target.createTarget", json!({"url": popup_url}))
                    .await
                {
                    Ok(result) => result
                        .get("targetId")
                        .and_then(Value::as_str)
                        .map(str::to_string),
                    Err(error) => {
                        tracing::debug!(
                            "[ExtConfig] Failed to create target for {popup_url}: {error}"
                        );
                        continue;
                    }
                };
                let Some(target_id) = target_id else {
                    continue;
                };

                sleep(Duration::from_millis(1_500)).await;
                let target_ws_url = self.target_websocket_url(&target_id).await;
                let outcome = match self
                    .inject_into_target(&target_ws_url, &ext_id, &pre_mapped, &rules, deadline)
                    .await
                {
                    Ok(outcome) => outcome,
                    Err(error) => {
                        // A transport failure leaves the target uninspected so a
                        // later pass retries it.
                        inspected.remove(&ext_id);
                        tracing::warn!(
                            "[ExtConfig] Failed to inject settings for target {target_id}: {error}"
                        );
                        TargetOutcome::Failed
                    }
                };

                browser.set_command_timeout(budget(deadline, Duration::from_secs(5)));
                if let Err(error) = browser
                    .call("Target.closeTarget", json!({"targetId": target_id}))
                    .await
                {
                    tracing::debug!("[ExtConfig] Failed to close target {target_id}: {error}");
                }

                if outcome == TargetOutcome::Configured {
                    configured.insert(ext_id);
                }
            }

            if Instant::now() < deadline && configured.len() < expected {
                // Retry for targets that may still be waking up, but do not
                // re-inspect the same extension forever.
                sleep(Duration::from_secs(2)).await;
            }
        }

        if configured.is_empty() {
            tracing::warn!(
                "[ExtConfig] No extensions configured within {}s (debug port={}). \
                 The loaded solver will use its bundled defaults; rektCaptcha stays at Auto-Open=OFF, Auto-Solve=OFF.",
                timeout.as_secs(),
                self.port
            );
        } else {
            tracing::info!(
                "[ExtConfig] Done — configured {} extension(s): {:?}",
                configured.len(),
                configured
            );
        }

        Ok(ConfigurationReport {
            debug_port: self.port,
            configured: configured.into_iter().collect(),
            expected,
            error: None,
        })
    }

    /// Configure extensions after Chrome attaches, never failing the caller.
    ///
    /// Mirrors `configure_extensions_post_launch`'s tolerance: an unreachable
    /// DevTools endpoint produces a report with the reason and no configured
    /// extensions instead of an error.
    pub async fn configure_or_report(
        &self,
        ext_dirs: &[PathBuf],
        timeout: Duration,
    ) -> ConfigurationReport {
        match self.configure(ext_dirs, timeout).await {
            Ok(report) => report,
            Err(error) => {
                tracing::warn!("[ExtConfig] Post-launch extension configuration failed: {error}");
                ConfigurationReport::failed(self.port, extension_rules().len(), error.to_string())
            }
        }
    }

    fn pre_mapped_rules(&self, ext_dirs: &[PathBuf]) -> BTreeMap<String, usize> {
        if ext_dirs.is_empty() {
            return BTreeMap::new();
        }
        let mut mapped = BTreeMap::new();
        for dir in ext_dirs {
            let directory_name = dir
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            let index = match solvers::solver_for_dir(dir) {
                Some(solver) => rule_index_for_slug(solver.slug),
                None => rule_index_for_name(&directory_name),
            };
            let Some(index) = index else {
                continue;
            };
            for (id, _) in uc_env::collect_extension_ids(std::slice::from_ref(dir)) {
                mapped.insert(id, index);
            }
        }
        if !mapped.is_empty() {
            tracing::info!(
                "[ExtConfig] Pre-mapped extension IDs from directories: {:?}",
                mapped
            );
        }
        mapped
    }

    /// Number of rules this pass must satisfy.
    ///
    /// Only extensions actually present for this launch count: with the
    /// one-solver-at-a-time rotation exactly one solver (plus rektCaptcha) is
    /// loaded, so requiring every catalogue rule would make every pass fail.
    fn expected_rules(&self, ext_dirs: &[PathBuf], pre_mapped: &BTreeMap<String, usize>) -> usize {
        if ext_dirs.is_empty() {
            return 0;
        }
        let mut slugs: BTreeSet<&'static str> = BTreeSet::new();
        for dir in ext_dirs {
            if let Some(solver) = solvers::solver_for_dir(dir) {
                slugs.insert(solver.slug);
            } else if dir
                .file_name()
                .map(|name| {
                    name.to_string_lossy()
                        .to_ascii_lowercase()
                        .contains("rektcaptcha")
                })
                .unwrap_or(false)
            {
                slugs.insert("rektcaptcha");
            }
        }
        if !slugs.is_empty() {
            // Only solvers that carry a storage rule can be configured here;
            // a solver that needs no document (NoneCap hCaptcha, the detector)
            // must not make the pass look failed.
            return slugs
                .iter()
                .filter(|slug| rule_index_for_slug(slug).is_some())
                .count();
        }
        let mut rules: BTreeSet<usize> = BTreeSet::new();
        rules.extend(pre_mapped.values().copied());
        rules.len()
    }

    async fn target_websocket_url(&self, target_id: &str) -> String {
        let url = format!("{}/json/{target_id}", self.base_url);
        if let Ok(response) = self.client.get(&url).send().await {
            if let Ok(payload) = response.json::<Value>().await {
                if let Some(ws) = payload
                    .get("webSocketDebuggerUrl")
                    .and_then(Value::as_str)
                    .filter(|ws| !ws.is_empty())
                {
                    return ws.to_string();
                }
            }
        }
        format!("ws://127.0.0.1:{}/devtools/page/{target_id}", self.port)
    }

    async fn inject_into_target(
        &self,
        target_ws_url: &str,
        ext_id: &str,
        pre_mapped: &BTreeMap<String, usize>,
        rules: &[ExtensionRule],
        deadline: Instant,
    ) -> BrowserResult<TargetOutcome> {
        let origin = format!("http://127.0.0.1:{}", self.port);
        let mut session = CdpSession::connect_bounded(
            target_ws_url,
            Some(&origin),
            budget(deadline, Duration::from_secs(8)),
        )
        .await?;
        session.set_command_timeout(budget(deadline, Duration::from_secs(8)));
        session.call("Runtime.enable", json!({})).await?;

        let matched = match pre_mapped.get(ext_id) {
            Some(index) => Some(*index),
            None => {
                // A transport failure while reading the manifest is not an
                // unmatched extension: Python propagates it and leaves the
                // attempt unsuccessful so the loop retries. Only the
                // description read is tolerated (Python wraps it separately).
                // Every wait is narrowed to the remaining deadline before it
                // starts, so one stalled read cannot push the next past it.
                session.set_command_timeout(budget(deadline, Duration::from_secs(8)));
                let name = session
                    .evaluate_string("chrome.runtime.getManifest().name")
                    .await?
                    .to_lowercase();
                session.set_command_timeout(budget(deadline, Duration::from_secs(8)));
                let description = session
                    .evaluate_string("chrome.runtime.getManifest().description")
                    .await
                    .unwrap_or_default()
                    .to_lowercase();
                rule_index_for_reference(Some(ext_id), &name, &description)
            }
        };

        let Some(index) = matched else {
            // The Python loop treats an extension with no matching rule as
            // configured (lines 555-558), so a pass can end on the first custom
            // extension Chrome happens to expose.
            tracing::debug!(
                "[ExtConfig] Extension target '{ext_id}' did not match any config rule"
            );
            return Ok(TargetOutcome::Unmatched);
        };

        let rule = &rules[index];
        tracing::info!("[ExtConfig] Injecting settings for '{}'...", rule.fragment);
        session.set_command_timeout(budget(deadline, Duration::from_secs(8)));
        match session
            .evaluate(&storage_script_for(rule.area, &rule.storage), true)
            .await
        {
            Ok(_) => {
                tracing::info!(
                    "[ExtConfig] [OK] {} configured successfully!",
                    rule.fragment
                );
                Ok(TargetOutcome::Configured)
            }
            Err(error) => {
                tracing::warn!(
                    "[ExtConfig] Inject exception for {}: {error}",
                    rule.fragment
                );
                Ok(TargetOutcome::Failed)
            }
        }
    }
}

/// Configure a running Chrome's extensions, never failing the caller.
pub async fn configure_extensions_post_launch(
    port: u16,
    ext_dirs: &[PathBuf],
    timeout: Option<Duration>,
) -> ConfigurationReport {
    let timeout = timeout.unwrap_or(DEFAULT_CONFIGURE_TIMEOUT);
    match ExtensionConfigurator::connect(port).await {
        Ok(configurator) => configurator.configure_or_report(ext_dirs, timeout).await,
        Err(error) => {
            tracing::warn!("[ExtConfig] Extension config disabled: {error}");
            ConfigurationReport::failed(port, extension_rules().len(), error.to_string())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::launch::LaunchOptions;
    use crate::process::launch;

    #[test]
    fn rules_match_rektcaptcha_and_enable_both_flags() {
        let rules = extension_rules();
        assert_eq!(rules[0].fragment, "rektcaptcha");
        assert_eq!(rules[0].slug, "rektcaptcha");
        assert_eq!(rules[0].storage["recaptcha_auto_open"], true);
        assert_eq!(rules[0].storage["recaptcha_auto_solve"], true);

        assert_eq!(rule_index_for_name("Reviews-rektCaptcha-Solver"), Some(0));
        assert_eq!(rule_index_for_name("REKTCAPTCHA"), Some(0));
        assert_eq!(rule_index_for_name("Solver"), None);
        assert_eq!(
            rule_index_for_manifest("Solver", "Bypasses rektCaptcha automatically"),
            Some(0)
        );
        assert_eq!(rule_index_for_manifest("", ""), None);
    }

    #[test]
    fn every_replacement_solver_with_local_defaults_has_a_rule() {
        let rules = extension_rules();
        let slugs: Vec<&str> = rules.iter().map(|rule| rule.slug).collect();
        assert!(slugs.contains(&"raptor-turnstile"));
        assert!(slugs.contains(&"captcha-helper"));
        assert!(slugs.contains(&"captchax"));
        assert!(slugs.contains(&"blazcaptcha"));
        // Secret-dependent and detection-only solvers are configured by the
        // switchboard, not by a credential-free rule.
        assert!(!slugs.contains(&"auto-captcha-llm"));
        assert!(!slugs.contains(&"rea-extractor"));
        assert!(!slugs.contains(&"universal-captcha-detector"));
        assert!(slugs.contains(&"raptor-recaptcha"));
        assert!(!slugs.contains(&"nonecap-hcaptcha"));
        let mut unique = slugs.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), slugs.len());

        let helper = rules
            .iter()
            .find(|rule| rule.slug == "captcha-helper")
            .expect("helper rule");
        assert_eq!(helper.ext_id, Some("jdpjgicecfidnfbpfdnihpjhpjcahada"));
        assert_eq!(helper.area, StorageArea::Local);
        assert_eq!(helper.storage["captcha-settings"]["autoFill"], true);
        assert_eq!(
            rules
                .iter()
                .find(|rule| rule.slug == "raptor-turnstile")
                .expect("turnstile")
                .storage["settings"]["turnstile_auto_solve"],
            true
        );

        assert_eq!(
            rule_index_for_extension_id("ijmhjekchmipnifjiahkapifokdffffo"),
            rules
                .iter()
                .position(|rule| rule.slug == "raptor-turnstile")
        );
        assert_eq!(rule_index_for_extension_id("unknown"), None);
        assert_eq!(
            rule_index_for_reference(
                Some("jdpjgicecfidnfbpfdnihpjhpjcahada"),
                "__MSG_extensionName__",
                ""
            ),
            Some(rule_index_for_slug("captcha-helper").expect("helper index"))
        );
        assert_eq!(
            rule_index_for_manifest("CaptchaX - Auto CAPTCHA Recognition", "")
                .map(|index| rules[index].slug),
            Some("captchax")
        );
        assert!(rules
            .iter()
            .find(|rule| rule.slug == "raptor-turnstile")
            .expect("turnstile")
            .ext_id
            .is_some());
    }

    #[test]
    fn rules_with_a_gemini_key_include_the_llm_solver_locally() {
        let secrets = SolverSecrets {
            gemini_api_key: Some("key".to_string()),
            ..SolverSecrets::default()
        };
        let rules = extension_rules_with(&secrets);
        let llm = rules
            .iter()
            .find(|rule| rule.slug == "auto-captcha-llm")
            .expect("llm rule");
        assert_eq!(llm.storage["geminiApiKey"], "key");
        assert!(!extension_rules()
            .iter()
            .any(|rule| rule.slug == "auto-captcha-llm"));
    }

    #[test]
    fn sync_documents_use_the_sync_area() {
        let script = storage_script_for(StorageArea::Sync, &json!({"captchaId": "x"}));
        assert!(script.starts_with("new Promise((resolve) => { chrome.storage.sync.set("));
        let local = storage_script_for(StorageArea::Local, &json!({"a": 1}));
        assert!(local.starts_with("new Promise((resolve) => { chrome.storage.local.set("));
    }

    #[test]
    fn custom_ids_skip_defaults_and_merge_target_shapes() {
        let targets = vec![
            json!({"id": "customaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                   "url": "chrome-extension://customaaaaaaaaaaaaaaaaaaaaaaaaaaa/popup.html"}),
            json!({"targetId": "custombbbbbbbbbbbbbbbbbbbbbbbbbbb",
                   "url": "chrome-extension://custombbbbbbbbbbbbbbbbbbbbbbbbbbb/sw.js"}),
            json!({"id": "nkeimhogjdpnpccoofpliimaahmaaome",
                   "url": "chrome-extension://nkeimhogjdpnpccoofpliimaahmaaome/a.html"}),
            json!({"id": "page", "url": "https://example.com"}),
            json!({"id": "weird", "url": "chrome-extension://"}),
        ];
        assert_eq!(
            custom_extension_ids(&targets),
            vec![
                "customaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_string(),
                "custombbbbbbbbbbbbbbbbbbbbbbbbbbb".to_string()
            ]
        );
    }

    #[test]
    fn storage_script_embeds_the_document_and_resolves() {
        let script = storage_script(&json!({"a": 1, "b": true}));
        assert!(script.starts_with("new Promise((resolve) => { chrome.storage.local.set("));
        assert!(script.contains("\"a\":1"));
        assert!(script.contains("resolve('OK')"));
        assert!(script.ends_with("}); })"));
    }

    #[test]
    fn failed_report_is_never_successful() {
        let report = ConfigurationReport::failed(9333, 1, "no port");
        assert!(!report.success());
        assert_eq!(report.debug_port, 9333);
        assert_eq!(report.expected, 1);
        assert_eq!(report.error.as_deref(), Some("no port"));
    }

    #[tokio::test]
    async fn configures_against_a_live_browser_without_extensions() {
        let _browser_guard = crate::test_support::chrome_test_lock().await;
        let Some(binary) = uc_env::find_chrome_binary() else {
            eprintln!("Chrome not installed; skipping extension config smoke test.");
            return;
        };
        let dir = tempfile::tempdir().expect("tempdir");
        let options = LaunchOptions::new(binary, dir.path().join("profile"))
            .with_headless(true)
            .with_start_url("data:text/html,<title>extconfig</title>")
            .with_timeout(Duration::from_secs(60));
        let mut browser = launch(&options).await.expect("launch");

        let report =
            configure_extensions_post_launch(browser.port(), &[], Some(Duration::from_secs(2)))
                .await;
        assert_eq!(report.debug_port, browser.port());
        // No solver directory was supplied, so there is nothing this pass must
        // configure: a launch without extensions is a success, not a failure.
        assert_eq!(report.expected, 0);
        assert!(report.error.is_none(), "{:?}", report.error);
        assert!(report.success());
        // Chrome ships component extensions whose targets pass the custom-ID
        // filter; unmatched extensions never create a configurable rule.
        assert!(report.configured.iter().all(|id| !id.is_empty()));

        browser.kill();
    }
}
