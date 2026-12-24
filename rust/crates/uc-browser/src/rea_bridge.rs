//! Driver for the REA capture extension's UC bridge.
//!
//! The REA extension (`rea-extractor` in the solver catalogue) exposes two page
//! questions over `window.postMessage`: the login form's resilient selectors and
//! the passive anti-bot verdict. This module asks them over CDP and parses the
//! answers into typed records, so the validator never has to guess a selector or
//! re-derive a challenge verdict from a screenshot.
//!
//! The extension answers from its own engines (`CssSelectorCaptureEngine`,
//! `PassiveAntiBotDetector`); this side only relays. Nothing here fills a field:
//! UC types credentials itself through `Input.insertText`, and a verdict is
//! reported exactly as the extension measured it.

use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::cdp::CdpSession;
use crate::error::{BrowserError, BrowserResult};

/// Default deadline for one bridge round trip.
pub const DEFAULT_BRIDGE_TIMEOUT_MS: u64 = 15_000;

/// Attempts made before a bridge call is reported as failed.
pub const DEFAULT_BRIDGE_ATTEMPTS: u32 = 2;

/// Which login field a captured element is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReaFieldRole {
    /// Account identifier field.
    Username,
    /// Secret field.
    Password,
    /// Submit control.
    Submit,
    /// Any other visible form control.
    Other,
}

impl ReaFieldRole {
    /// Parse the extension's role token.
    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "username" => ReaFieldRole::Username,
            "password" => ReaFieldRole::Password,
            "submit" => ReaFieldRole::Submit,
            _ => ReaFieldRole::Other,
        }
    }

    /// Stable token used in reports.
    pub fn as_str(self) -> &'static str {
        match self {
            ReaFieldRole::Username => "username",
            ReaFieldRole::Password => "password",
            ReaFieldRole::Submit => "submit",
            ReaFieldRole::Other => "other",
        }
    }
}

/// One login field with every selector strategy the extension produced.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReaLoginField {
    /// Field role.
    pub role: ReaFieldRole,
    /// Element tag name.
    pub tag: String,
    /// `type` attribute, when present.
    pub input_type: Option<String>,
    /// `name` attribute, when present.
    pub name: Option<String>,
    /// `autocomplete` attribute, when present.
    pub autocomplete: Option<String>,
    /// Canonical CSS selector, uniqueness-verified by the extension.
    pub canonical_css: String,
    /// WAI-ARIA role+name selector.
    pub aria_selector: String,
    /// Absolute XPath.
    pub xpath: String,
    /// Playwright locator expression.
    pub playwright_locator: String,
    /// Text selector, when the element has stable text.
    pub text_selector: Option<String>,
    /// Shadow host chain, outermost first.
    pub shadow_host_chain: Vec<String>,
    /// Whether the canonical selector matched exactly one element.
    pub is_unique_match: bool,
    /// Whether the element was visible when captured.
    pub visible: bool,
}

impl ReaLoginField {
    /// The selector to type into or click, preferring a unique canonical match.
    pub fn best_selector(&self) -> &str {
        if self.is_unique_match && !self.canonical_css.is_empty() {
            &self.canonical_css
        } else if !self.aria_selector.is_empty() {
            &self.aria_selector
        } else {
            &self.canonical_css
        }
    }

    fn from_json(value: &Value) -> Option<Self> {
        let canonical_css = value.get("canonicalCss")?.as_str()?.to_string();
        Some(ReaLoginField {
            role: ReaFieldRole::parse(value.get("role").and_then(Value::as_str).unwrap_or("")),
            tag: value
                .get("tag")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            input_type: string_field(value, "inputType"),
            name: string_field(value, "name"),
            autocomplete: string_field(value, "autocomplete"),
            canonical_css,
            aria_selector: value
                .get("ariaSelector")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            xpath: value
                .get("xpath")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            playwright_locator: value
                .get("playwrightLocator")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            text_selector: string_field(value, "textSelector"),
            shadow_host_chain: value
                .get("shadowHostChain")
                .and_then(Value::as_array)
                .map(|chain| {
                    chain
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default(),
            is_unique_match: value
                .get("isUniqueMatch")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            visible: value
                .get("visible")
                .and_then(Value::as_bool)
                .unwrap_or(true),
        })
    }
}

/// Answer to a `LOGIN_FORM` command.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReaLoginFormCapture {
    /// Page URL the capture ran on.
    pub url: String,
    /// Page title.
    pub title: String,
    /// Every visible form control, classified.
    pub fields: Vec<ReaLoginField>,
    /// Canonical selector for the account field.
    pub username: Option<String>,
    /// Canonical selector for the secret field.
    pub password: Option<String>,
    /// Canonical selector for the submit control.
    pub submit: Option<String>,
    /// Extension-side capture timestamp (epoch milliseconds).
    pub captured_at: u64,
}

impl ReaLoginFormCapture {
    /// First field with `role`.
    pub fn field(&self, role: ReaFieldRole) -> Option<&ReaLoginField> {
        self.fields.iter().find(|field| field.role == role)
    }

    /// True when both credential fields were found.
    pub fn has_credentials(&self) -> bool {
        self.username.is_some() && self.password.is_some()
    }

    fn from_json(value: &Value) -> BrowserResult<Self> {
        let fields = value
            .get("fields")
            .and_then(Value::as_array)
            .map(|items| items.iter().filter_map(ReaLoginField::from_json).collect())
            .unwrap_or_default();
        Ok(ReaLoginFormCapture {
            url: value
                .get("url")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            title: value
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            fields,
            username: string_field(value, "username"),
            password: string_field(value, "password"),
            submit: string_field(value, "submit"),
            captured_at: value
                .get("capturedAt")
                .and_then(Value::as_u64)
                .unwrap_or_default(),
        })
    }
}

/// Answer to a `CHALLENGE_VERDICT` command.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReaChallengeVerdict {
    /// Page URL that was scanned.
    pub url: String,
    /// Whether any challenge signal was present.
    pub challenge_present: bool,
    /// Whether a blocking challenge was present.
    pub has_blocking_challenge: bool,
    /// Whether the page needs a human.
    pub requires_human_intervention: bool,
    /// Challenge categories the extension classified.
    pub categories: Vec<String>,
    /// Vendors behind the signals.
    pub vendors: Vec<String>,
    /// Response token fields already populated.
    pub token_populated_count: u64,
    /// Extension-side summary line.
    pub summary: String,
    /// Extension-side scan timestamp (epoch milliseconds).
    pub scanned_at: u64,
}

impl ReaChallengeVerdict {
    /// True when the page is clear of every challenge signal.
    pub fn is_clear(&self) -> bool {
        !self.challenge_present && !self.has_blocking_challenge
    }

    fn from_json(value: &Value) -> BrowserResult<Self> {
        Ok(ReaChallengeVerdict {
            url: value
                .get("url")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            challenge_present: value
                .get("challengePresent")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            has_blocking_challenge: value
                .get("hasBlockingChallenge")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            requires_human_intervention: value
                .get("requiresHumanIntervention")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            categories: string_list(value, "categories"),
            vendors: string_list(value, "vendors"),
            token_populated_count: value
                .get("tokenPopulatedCount")
                .and_then(Value::as_u64)
                .unwrap_or_default(),
            summary: value
                .get("summary")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            scanned_at: value
                .get("scannedAt")
                .and_then(Value::as_u64)
                .unwrap_or_default(),
        })
    }
}

fn string_field(value: &Value, key: &str) -> Option<String> {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_string)
}

fn string_list(value: &Value, key: &str) -> Vec<String> {
    value
        .get(key)
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// Expression that posts one bridge command and resolves with its answer.
///
/// The promise settles on the matching `requestId`, so a stale answer from an
/// earlier call can never be mistaken for this one. A timeout resolves with an
/// explicit error instead of hanging the CDP call.
pub fn bridge_expression(command: &str, timeout_ms: u64) -> String {
    bridge_expression_with(command, false, timeout_ms)
}

/// [`bridge_expression`] with the `force` flag the live feed understands.
pub fn bridge_expression_with(command: &str, force: bool, timeout_ms: u64) -> String {
    let command = serde_json::to_string(command).unwrap_or_else(|_| "\"\"".to_string());
    let force = if force { "true" } else { "false" };
    format!(
        r#"new Promise((resolve) => {{
  const requestId = "uc_" + Date.now() + "_" + Math.random().toString(36).slice(2);
  const timer = setTimeout(() => {{
    window.removeEventListener("message", onMessage);
    resolve({{ ok: false, error: "rea bridge timed out after {timeout_ms}ms" }});
  }}, {timeout_ms});
  function onMessage(event) {{
    if (event.source !== window) return;
    const data = event.data;
    if (!data || data.source !== "rea-extension" || data.type !== "REA_UC_RESULT") return;
    if (data.requestId !== requestId) return;
    clearTimeout(timer);
    window.removeEventListener("message", onMessage);
    resolve({{ ok: data.success !== false, error: data.error || null, payload: data }});
  }}
  window.addEventListener("message", onMessage);
  window.postMessage({{ source: "uc-validator", type: "REA_UC_COMMAND", command: {command}, requestId, force: {force} }}, "*");
}})"#
    )
}

/// Run one bridge command, retrying transient failures.
async fn run_command(
    cdp: &mut CdpSession,
    command: &str,
    timeout_ms: u64,
    attempts: u32,
) -> BrowserResult<Value> {
    run_command_with(cdp, command, false, timeout_ms, attempts).await
}

/// [`run_command`] with the `force` flag the live feed understands.
async fn run_command_with(
    cdp: &mut CdpSession,
    command: &str,
    force: bool,
    timeout_ms: u64,
    attempts: u32,
) -> BrowserResult<Value> {
    let expression = bridge_expression_with(command, force, timeout_ms);
    let mut last_error = String::from("bridge did not run");
    for attempt in 1..=attempts.max(1) {
        match cdp.evaluate(&expression, true).await {
            Ok(value) => {
                let ok = value.get("ok").and_then(Value::as_bool).unwrap_or(false);
                if ok {
                    if let Some(payload) = value.get("payload") {
                        return Ok(payload.clone());
                    }
                    last_error = "bridge answered without a payload".to_string();
                } else {
                    last_error = value
                        .get("error")
                        .and_then(Value::as_str)
                        .unwrap_or("bridge reported failure")
                        .to_string();
                }
            }
            Err(error) => last_error = error.to_string(),
        }
        if attempt < attempts.max(1) {
            tokio::time::sleep(Duration::from_millis(250 * u64::from(attempt))).await;
        }
    }
    Err(BrowserError::Cdp {
        method: format!("REA.{command}"),
        message: format!("{last_error} (is the rea-extractor extension loaded in this browser?)"),
    })
}

/// Capture the login form on the current page.
pub async fn capture_login_form(cdp: &mut CdpSession) -> BrowserResult<ReaLoginFormCapture> {
    capture_login_form_with(cdp, DEFAULT_BRIDGE_TIMEOUT_MS, DEFAULT_BRIDGE_ATTEMPTS).await
}

/// [`capture_login_form`] with an explicit deadline and attempt budget.
pub async fn capture_login_form_with(
    cdp: &mut CdpSession,
    timeout_ms: u64,
    attempts: u32,
) -> BrowserResult<ReaLoginFormCapture> {
    let payload = run_command(cdp, "LOGIN_FORM", timeout_ms, attempts).await?;
    let capture = payload.get("capture").cloned().unwrap_or(Value::Null);
    ReaLoginFormCapture::from_json(&capture)
}

/// Ask the extension whether the current page is behind a challenge.
pub async fn challenge_verdict(cdp: &mut CdpSession) -> BrowserResult<ReaChallengeVerdict> {
    challenge_verdict_with(cdp, DEFAULT_BRIDGE_TIMEOUT_MS, DEFAULT_BRIDGE_ATTEMPTS).await
}

/// [`challenge_verdict`] with an explicit deadline and attempt budget.
pub async fn challenge_verdict_with(
    cdp: &mut CdpSession,
    timeout_ms: u64,
    attempts: u32,
) -> BrowserResult<ReaChallengeVerdict> {
    let payload = run_command(cdp, "CHALLENGE_VERDICT", timeout_ms, attempts).await?;
    let verdict = payload.get("verdict").cloned().unwrap_or(Value::Null);
    ReaChallengeVerdict::from_json(&verdict)
}

/// One element in the extension's live selector map.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReaSelectorRecord {
    /// Field role the extension classified.
    pub role: ReaFieldRole,
    /// Element tag name.
    pub tag: String,
    /// `type` attribute, when present.
    pub input_type: Option<String>,
    /// `name` attribute, when present.
    pub name: Option<String>,
    /// Accessible name the extension derived.
    pub accessible_name: Option<String>,
    /// Canonical CSS selector, uniqueness-verified.
    pub canonical_css: String,
    /// WAI-ARIA role+name selector.
    pub aria_selector: String,
    /// Absolute XPath.
    pub xpath: String,
    /// Playwright locator expression.
    pub playwright_locator: String,
    /// Text selector, when the element has stable text.
    pub text_selector: Option<String>,
    /// Whether the canonical selector matched exactly one element.
    pub is_unique_match: bool,
    /// Whether the element was visible when captured.
    pub visible: bool,
}

impl ReaSelectorRecord {
    /// The selector to use, preferring a unique canonical match.
    pub fn best_selector(&self) -> &str {
        if self.is_unique_match && !self.canonical_css.is_empty() {
            &self.canonical_css
        } else if !self.aria_selector.is_empty() {
            &self.aria_selector
        } else {
            &self.canonical_css
        }
    }

    fn from_json(value: &Value) -> Option<Self> {
        let canonical_css = value.get("canonicalCss")?.as_str()?.to_string();
        Some(ReaSelectorRecord {
            role: ReaFieldRole::parse(value.get("role").and_then(Value::as_str).unwrap_or("")),
            tag: value
                .get("tag")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            input_type: string_field(value, "inputType"),
            name: string_field(value, "name"),
            accessible_name: string_field(value, "accessibleName"),
            canonical_css,
            aria_selector: value
                .get("ariaSelector")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            xpath: value
                .get("xpath")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            playwright_locator: value
                .get("playwrightLocator")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            text_selector: string_field(value, "textSelector"),
            is_unique_match: value
                .get("isUniqueMatch")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            visible: value
                .get("visible")
                .and_then(Value::as_bool)
                .unwrap_or(true),
        })
    }
}

/// The extension's live selector map for one tab.
///
/// The feed keeps this warm in the background, so `age_ms` is the honest
/// freshness of the answer and `stale` says whether it outlived the feed's
/// window. A stale map is still returned: a slightly old selector beats no
/// selector, and the caller can decide to force a refresh.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReaLiveSelectorSnapshot {
    /// Tab the map belongs to.
    pub tab_id: u64,
    /// Page URL the map was captured on.
    pub url: String,
    /// Page title.
    pub title: String,
    /// Capture timestamp (epoch milliseconds).
    pub captured_at: u64,
    /// Age of the capture at read time, in milliseconds.
    pub age_ms: u64,
    /// Whether the capture outlived the feed's freshness window.
    pub stale: bool,
    /// Elements the capture indexed.
    pub total_elements: u64,
    /// Selectors the extension verified as unique.
    pub unique_selectors: u64,
    /// Open shadow roots the capture pierced.
    pub shadow_roots_pierced: u64,
    /// Same-origin iframes the capture pierced.
    pub iframes_pierced: u64,
    /// The selector map itself.
    pub selectors: Vec<ReaSelectorRecord>,
}

impl ReaLiveSelectorSnapshot {
    /// First visible record with `role`.
    pub fn field(&self, role: ReaFieldRole) -> Option<&ReaSelectorRecord> {
        self.selectors
            .iter()
            .find(|record| record.role == role && record.visible)
    }

    /// Every visible record with `role`.
    pub fn fields(&self, role: ReaFieldRole) -> Vec<&ReaSelectorRecord> {
        self.selectors
            .iter()
            .filter(|record| record.role == role && record.visible)
            .collect()
    }

    fn from_json(value: &Value) -> BrowserResult<Self> {
        let selectors = value
            .get("selectors")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(ReaSelectorRecord::from_json)
                    .collect()
            })
            .unwrap_or_default();
        Ok(ReaLiveSelectorSnapshot {
            tab_id: value
                .get("tabId")
                .and_then(Value::as_u64)
                .unwrap_or_default(),
            url: value
                .get("url")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            title: value
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            captured_at: value
                .get("capturedAt")
                .and_then(Value::as_u64)
                .unwrap_or_default(),
            age_ms: value
                .get("ageMs")
                .and_then(Value::as_u64)
                .unwrap_or_default(),
            stale: value.get("stale").and_then(Value::as_bool).unwrap_or(true),
            total_elements: value
                .get("totalElements")
                .and_then(Value::as_u64)
                .unwrap_or_default(),
            unique_selectors: value
                .get("uniqueSelectors")
                .and_then(Value::as_u64)
                .unwrap_or_default(),
            shadow_roots_pierced: value
                .get("shadowRootsPierced")
                .and_then(Value::as_u64)
                .unwrap_or_default(),
            iframes_pierced: value
                .get("iframesPierced")
                .and_then(Value::as_u64)
                .unwrap_or_default(),
            selectors,
        })
    }
}

/// Read the extension's live selector map for the current tab.
///
/// `force` bypasses the feed's debounce and captures the page again; without it
/// a map inside the refresh interval is returned as-is.
pub async fn live_selectors(
    cdp: &mut CdpSession,
    force: bool,
) -> BrowserResult<ReaLiveSelectorSnapshot> {
    live_selectors_with(
        cdp,
        force,
        DEFAULT_BRIDGE_TIMEOUT_MS,
        DEFAULT_BRIDGE_ATTEMPTS,
    )
    .await
}

/// [`live_selectors`] with an explicit deadline and attempt budget.
pub async fn live_selectors_with(
    cdp: &mut CdpSession,
    force: bool,
    timeout_ms: u64,
    attempts: u32,
) -> BrowserResult<ReaLiveSelectorSnapshot> {
    let payload = run_command_with(cdp, "LIVE_SELECTORS", force, timeout_ms, attempts).await?;
    let snapshot = payload.get("snapshot").cloned().unwrap_or(Value::Null);
    ReaLiveSelectorSnapshot::from_json(&snapshot)
}

/// Both answers for one page, as the validator's evidence record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReaPageEvidence {
    /// Login form capture.
    pub login_form: ReaLoginFormCapture,
    /// Challenge verdict.
    pub challenge: ReaChallengeVerdict,
}

impl ReaPageEvidence {
    /// Serialise for a tool result.
    pub fn to_json(&self) -> Value {
        json!({
            "login_form": self.login_form,
            "challenge": self.challenge,
            "has_credentials": self.login_form.has_credentials(),
            "challenge_clear": self.challenge.is_clear(),
        })
    }
}

/// Capture the login form and the challenge verdict in one pass.
pub async fn capture_page_evidence(cdp: &mut CdpSession) -> BrowserResult<ReaPageEvidence> {
    let login_form = capture_login_form(cdp).await?;
    let challenge = challenge_verdict(cdp).await?;
    Ok(ReaPageEvidence {
        login_form,
        challenge,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roles_round_trip() {
        for role in [
            ReaFieldRole::Username,
            ReaFieldRole::Password,
            ReaFieldRole::Submit,
            ReaFieldRole::Other,
        ] {
            assert_eq!(ReaFieldRole::parse(role.as_str()), role);
        }
        assert_eq!(ReaFieldRole::parse("USERNAME"), ReaFieldRole::Username);
        assert_eq!(ReaFieldRole::parse("nonsense"), ReaFieldRole::Other);
    }

    #[test]
    fn bridge_expression_carries_the_command_and_deadline() {
        let expression = bridge_expression("LOGIN_FORM", 5000);
        assert!(expression.contains("\"LOGIN_FORM\""));
        assert!(expression.contains("5000"));
        assert!(expression.contains("REA_UC_COMMAND"));
        assert!(expression.contains("REA_UC_RESULT"));
        assert!(expression.contains("uc-validator"));
        assert!(expression.contains("requestId"));
    }

    #[test]
    fn bridge_expression_escapes_the_command() {
        let expression = bridge_expression("A\"B", 1000);
        assert!(expression.contains("\"A\\\"B\""));
    }

    #[test]
    fn a_field_prefers_a_unique_canonical_selector() {
        let field = ReaLoginField {
            role: ReaFieldRole::Username,
            tag: "input".to_string(),
            input_type: Some("email".to_string()),
            name: Some("user".to_string()),
            autocomplete: None,
            canonical_css: "#user".to_string(),
            aria_selector: "role=textbox[name=\"User\"]".to_string(),
            xpath: "/html/body/input".to_string(),
            playwright_locator: "page.locator('#user')".to_string(),
            text_selector: None,
            shadow_host_chain: Vec::new(),
            is_unique_match: true,
            visible: true,
        };
        assert_eq!(field.best_selector(), "#user");

        let ambiguous = ReaLoginField {
            is_unique_match: false,
            ..field
        };
        assert_eq!(ambiguous.best_selector(), "role=textbox[name=\"User\"]");
    }

    #[test]
    fn a_capture_parses_the_extension_payload() {
        let payload = json!({
            "url": "https://login.example.edu/signin",
            "title": "Sign in",
            "username": "#user",
            "password": "#pass",
            "submit": "button[type=submit]",
            "capturedAt": 1_700_000_000_000u64,
            "fields": [
                {
                    "role": "username",
                    "tag": "input",
                    "inputType": "email",
                    "name": "user",
                    "canonicalCss": "#user",
                    "ariaSelector": "role=textbox",
                    "xpath": "/html/body/form/input[1]",
                    "playwrightLocator": "page.locator('#user')",
                    "shadowHostChain": [],
                    "isUniqueMatch": true,
                    "visible": true
                },
                {
                    "role": "password",
                    "tag": "input",
                    "inputType": "password",
                    "canonicalCss": "#pass",
                    "ariaSelector": "role=textbox",
                    "xpath": "/html/body/form/input[2]",
                    "playwrightLocator": "page.locator('#pass')",
                    "shadowHostChain": ["#host"],
                    "isUniqueMatch": true,
                    "visible": true
                }
            ]
        });
        let capture = ReaLoginFormCapture::from_json(&payload).expect("capture");
        assert_eq!(capture.fields.len(), 2);
        assert!(capture.has_credentials());
        assert_eq!(
            capture.field(ReaFieldRole::Password).unwrap().canonical_css,
            "#pass"
        );
        assert_eq!(
            capture
                .field(ReaFieldRole::Password)
                .unwrap()
                .shadow_host_chain,
            vec!["#host".to_string()]
        );
        assert_eq!(capture.captured_at, 1_700_000_000_000);
    }

    #[test]
    fn a_verdict_parses_the_extension_payload() {
        let payload = json!({
            "url": "https://login.example.edu/signin",
            "challengePresent": true,
            "hasBlockingChallenge": true,
            "requiresHumanIntervention": true,
            "categories": ["cloudflare_managed_interstitial"],
            "vendors": ["Cloudflare Managed Challenge"],
            "tokenPopulatedCount": 0,
            "summary": "Cloudflare managed challenge present",
            "scannedAt": 1_700_000_000_500u64
        });
        let verdict = ReaChallengeVerdict::from_json(&payload).expect("verdict");
        assert!(verdict.challenge_present);
        assert!(verdict.has_blocking_challenge);
        assert!(verdict.requires_human_intervention);
        assert!(!verdict.is_clear());
        assert_eq!(
            verdict.vendors,
            vec!["Cloudflare Managed Challenge".to_string()]
        );
    }

    #[test]
    fn a_clear_verdict_reports_clear() {
        let verdict = ReaChallengeVerdict::from_json(&json!({
            "url": "https://login.example.edu/signin",
            "challengePresent": false,
            "hasBlockingChallenge": false
        }))
        .expect("verdict");
        assert!(verdict.is_clear());
    }

    #[test]
    fn the_force_flag_reaches_the_page() {
        assert!(bridge_expression_with("LIVE_SELECTORS", true, 1000).contains("force: true"));
        assert!(bridge_expression_with("LIVE_SELECTORS", false, 1000).contains("force: false"));
        assert!(bridge_expression("LIVE_SELECTORS", 1000).contains("force: false"));
    }

    #[test]
    fn a_live_snapshot_parses_the_extension_map() {
        let payload = json!({
            "tabId": 7,
            "url": "https://login.example.edu/signin",
            "title": "Sign in",
            "capturedAt": 1_700_000_000_000u64,
            "ageMs": 1200,
            "stale": false,
            "totalElements": 42,
            "uniqueSelectors": 31,
            "shadowRootsPierced": 2,
            "iframesPierced": 1,
            "selectors": [
                {
                    "role": "username",
                    "tag": "input",
                    "inputType": "email",
                    "name": "user",
                    "accessibleName": "Email",
                    "canonicalCss": "#user",
                    "ariaSelector": "role=textbox",
                    "xpath": "/html/body/form/input[1]",
                    "playwrightLocator": "page.locator('#user')",
                    "isUniqueMatch": true,
                    "visible": true
                },
                {
                    "role": "password",
                    "tag": "input",
                    "inputType": "password",
                    "canonicalCss": "#pass",
                    "ariaSelector": "role=textbox",
                    "xpath": "/html/body/form/input[2]",
                    "playwrightLocator": "page.locator('#pass')",
                    "isUniqueMatch": true,
                    "visible": false
                }
            ]
        });
        let snapshot = ReaLiveSelectorSnapshot::from_json(&payload).expect("snapshot");
        assert_eq!(snapshot.tab_id, 7);
        assert_eq!(snapshot.total_elements, 42);
        assert_eq!(snapshot.shadow_roots_pierced, 2);
        assert!(!snapshot.stale);
        assert_eq!(snapshot.selectors.len(), 2);

        // A hidden field is never offered as the answer.
        assert_eq!(
            snapshot
                .field(ReaFieldRole::Username)
                .unwrap()
                .canonical_css,
            "#user"
        );
        assert!(snapshot.field(ReaFieldRole::Password).is_none());
        assert_eq!(snapshot.fields(ReaFieldRole::Password).len(), 0);
        assert_eq!(snapshot.selectors[0].best_selector(), "#user");
    }

    #[test]
    fn an_empty_live_snapshot_is_reported_as_stale() {
        let snapshot = ReaLiveSelectorSnapshot::from_json(&json!({})).expect("snapshot");
        assert!(snapshot.stale);
        assert!(snapshot.selectors.is_empty());
        assert!(snapshot.field(ReaFieldRole::Username).is_none());
    }
}
