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

    pub fn from_json(value: &Value) -> Option<Self> {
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

    pub fn from_json(value: &Value) -> BrowserResult<Self> {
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

    pub fn from_json(value: &Value) -> BrowserResult<Self> {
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
    bridge_expression_with_payload(command, &json!({ "force": force }), timeout_ms)
}

/// [`bridge_expression`] with extra fields merged into the posted message.
///
/// Keys the bridge owns (`source`, `type`, `command`, `requestId`) are dropped
/// from `extra`, so a caller cannot overwrite the envelope it is posting into.
pub fn bridge_expression_with_payload(command: &str, extra: &Value, timeout_ms: u64) -> String {
    let command = serde_json::to_string(command).unwrap_or_else(|_| "\"\"".to_string());
    let mut fields: Vec<String> = Vec::new();
    if let Value::Object(map) = extra {
        for (key, value) in map {
            if matches!(key.as_str(), "source" | "type" | "command" | "requestId") {
                continue;
            }
            let encoded_key = if key.chars().enumerate().all(|(index, ch)| {
                if index == 0 {
                    ch.is_ascii_alphabetic() || ch == '_' || ch == '$'
                } else {
                    ch.is_ascii_alphanumeric() || ch == '_' || ch == '$'
                }
            }) && !key.is_empty()
            {
                key.clone()
            } else {
                serde_json::to_string(key).unwrap_or_default()
            };
            fields.push(format!("{encoded_key}: {value}"));
        }
    }
    fields.sort();
    let extra = if fields.is_empty() {
        String::new()
    } else {
        format!(", {}", fields.join(", "))
    };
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
  window.postMessage({{ source: "uc-validator", type: "REA_UC_COMMAND", command: {command}, requestId{extra} }}, "*");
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
    run_command_with_payload(
        cdp,
        command,
        &json!({ "force": force }),
        timeout_ms,
        attempts,
    )
    .await
}

/// [`run_command`] with extra fields merged into the posted message.
async fn run_command_with_payload(
    cdp: &mut CdpSession,
    command: &str,
    extra: &Value,
    timeout_ms: u64,
    attempts: u32,
) -> BrowserResult<Value> {
    let expression = bridge_expression_with_payload(command, extra, timeout_ms);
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

    pub fn from_json(value: &Value) -> Option<Self> {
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

    pub fn from_json(value: &Value) -> BrowserResult<Self> {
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

/// The page's own HTML, bounded by the extension and digested here.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReaHtmlCapture {
    /// `documentElement.innerHTML`, clipped to the requested cap.
    pub inner_html: String,
    /// `documentElement.outerHTML`, clipped to the requested cap.
    pub outer_html: String,
    /// True length of the inner HTML before clipping.
    pub inner_html_length: u64,
    /// True length of the outer HTML before clipping.
    pub outer_html_length: u64,
    /// Whether either string was clipped.
    pub truncated: bool,
    /// SHA-256 of the returned outer HTML, hex encoded.
    pub sha256: String,
}

impl ReaHtmlCapture {
    /// True when the returned HTML is the whole document.
    pub fn is_complete(&self) -> bool {
        !self.truncated
    }

    fn from_json(value: &Value) -> Self {
        ReaHtmlCapture {
            inner_html: string_field(value, "innerHTML").unwrap_or_default(),
            outer_html: string_field(value, "outerHTML").unwrap_or_default(),
            inner_html_length: value
                .get("innerHTMLLength")
                .and_then(Value::as_u64)
                .unwrap_or_default(),
            outer_html_length: value
                .get("outerHTMLLength")
                .and_then(Value::as_u64)
                .unwrap_or_default(),
            truncated: value
                .get("truncated")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            sha256: string_field(value, "sha256").unwrap_or_default(),
        }
    }
}

/// The page's visible text, bounded by the extension.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReaPageText {
    /// `body.innerText`, clipped to the requested cap.
    pub inner_text: String,
    /// True length of `innerText` before clipping.
    pub inner_text_length: u64,
    /// Length of `body.textContent`.
    pub text_content_length: u64,
    /// Whether the returned text was clipped.
    pub truncated: bool,
}

impl ReaPageText {
    fn from_json(value: &Value) -> Self {
        ReaPageText {
            inner_text: string_field(value, "innerText").unwrap_or_default(),
            inner_text_length: value
                .get("innerTextLength")
                .and_then(Value::as_u64)
                .unwrap_or_default(),
            text_content_length: value
                .get("textContentLength")
                .and_then(Value::as_u64)
                .unwrap_or_default(),
            truncated: value
                .get("truncated")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        }
    }
}

/// One field inside a form. Values are never read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReaFormField {
    /// Element tag name.
    pub tag: String,
    /// `type` attribute, when present.
    pub input_type: Option<String>,
    /// `name` attribute, when present.
    pub name: Option<String>,
    /// `autocomplete` attribute, when present.
    pub autocomplete: Option<String>,
    /// Whether the field is required.
    pub required: bool,
    /// Whether the field is disabled.
    pub disabled: bool,
    /// Selector for this field.
    pub selector: String,
}

impl ReaFormField {
    pub fn from_json(value: &Value) -> Option<Self> {
        Some(ReaFormField {
            tag: string_field(value, "tag")?,
            input_type: string_field(value, "type"),
            name: string_field(value, "name"),
            autocomplete: string_field(value, "autocomplete"),
            required: value
                .get("required")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            disabled: value
                .get("disabled")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            selector: string_field(value, "selector").unwrap_or_default(),
        })
    }
}

/// One form on the page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReaFormSummary {
    /// Selector for the form element.
    pub selector: String,
    /// `id` attribute, when present.
    pub id: Option<String>,
    /// `action` attribute, empty when absent.
    pub action: String,
    /// `method` attribute, lowercased, `get` when absent.
    pub method: String,
    /// Number of controls the form holds, including any beyond `fields`.
    pub field_count: u64,
    /// The controls, bounded by the requested list cap.
    pub fields: Vec<ReaFormField>,
}

impl ReaFormSummary {
    pub fn from_json(value: &Value) -> Option<Self> {
        Some(ReaFormSummary {
            selector: string_field(value, "selector")?,
            id: string_field(value, "id"),
            action: string_field(value, "action").unwrap_or_default(),
            method: string_field(value, "method").unwrap_or_else(|| "get".to_string()),
            field_count: value
                .get("fieldCount")
                .and_then(Value::as_u64)
                .unwrap_or_default(),
            fields: value
                .get("fields")
                .and_then(Value::as_array)
                .map(|items| items.iter().filter_map(ReaFormField::from_json).collect())
                .unwrap_or_default(),
        })
    }
}

/// What the page says about itself.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReaPageMeta {
    /// `meta[name=description]`.
    pub description: Option<String>,
    /// `link[rel=canonical]`.
    pub canonical: Option<String>,
    /// `meta[name=generator]`.
    pub generator: Option<String>,
    /// `meta[property="og:title"]`.
    pub og_title: Option<String>,
    /// `meta[property="og:type"]`.
    pub og_type: Option<String>,
    /// `meta[name=viewport]`.
    pub viewport: Option<String>,
    /// Names of CSRF-bearing meta tags and hidden inputs. Never their values.
    pub csrf_field_names: Vec<String>,
}

impl ReaPageMeta {
    fn from_json(value: &Value) -> Self {
        ReaPageMeta {
            description: string_field(value, "description"),
            canonical: string_field(value, "canonical"),
            generator: string_field(value, "generator"),
            og_title: string_field(value, "ogTitle"),
            og_type: string_field(value, "ogType"),
            viewport: string_field(value, "viewport"),
            csrf_field_names: string_list(value, "csrfFieldNames"),
        }
    }
}

/// Outbound links on the page.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReaLinkSummary {
    /// Every anchor with an `href`.
    pub total: u64,
    /// Anchors pointing at another host.
    pub external: u64,
    /// A bounded sample of the external hrefs.
    pub sample: Vec<String>,
}

/// Scripts the page loads.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReaScriptSummary {
    /// Every `script[src]`.
    pub total: u64,
    /// Distinct hosts the scripts come from.
    pub external_hosts: Vec<String>,
}

/// Frames the page embeds.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReaFrameSummary {
    /// Every `iframe`, including ones without a `src`.
    pub total: u64,
    /// The `src` of each frame that has one.
    pub srcs: Vec<String>,
}

/// Storage key names and sizes. Values are never read.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReaStorageSummary {
    /// `localStorage` key names.
    pub local_keys: Vec<String>,
    /// `sessionStorage` key names.
    pub session_keys: Vec<String>,
    /// Total `localStorage` characters, keys and values.
    pub local_bytes: u64,
    /// Total `sessionStorage` characters, keys and values.
    pub session_bytes: u64,
    /// False when the page denies storage access.
    pub available: bool,
}

/// One tag and how often it appears.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReaTagCount {
    /// Lowercased tag name.
    pub tag: String,
    /// Number of elements with that tag.
    pub count: u64,
}

/// Shape of the document.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReaDomSummary {
    /// Every element in the document.
    pub element_count: u64,
    /// Deepest element nesting.
    pub max_depth: u64,
    /// Elements carrying an open shadow root.
    pub shadow_roots: u64,
    /// The most common tags, most frequent first.
    pub top_tags: Vec<ReaTagCount>,
}

/// A coarse read on whether the session looks authenticated.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReaPostLoginVerdict {
    /// True when a positive signal fired and no password field is present.
    pub authenticated: bool,
    /// Which signals fired.
    pub signals: Vec<String>,
    /// Whether a password field is still on the page.
    pub has_password_field: bool,
}

/// Everything one page snapshot reports.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReaPageSnapshot {
    /// Page URL when captured.
    pub url: String,
    /// Page title when captured.
    pub title: String,
    /// `document.readyState` when captured.
    pub ready_state: String,
    /// When the extension took the snapshot, in epoch milliseconds.
    pub captured_at: u64,
    /// Whether the page was inside the scope UC wrote.
    pub in_scope: bool,
    /// The page's HTML.
    pub html: ReaHtmlCapture,
    /// The page's visible text.
    pub text: ReaPageText,
    /// Every form on the page.
    pub forms: Vec<ReaFormSummary>,
    /// What the page says about itself.
    pub meta: ReaPageMeta,
    /// Outbound links.
    pub links: ReaLinkSummary,
    /// Loaded scripts.
    pub scripts: ReaScriptSummary,
    /// Embedded frames.
    pub frames: ReaFrameSummary,
    /// Storage key names and sizes.
    pub storage: ReaStorageSummary,
    /// Cookie names. Never values.
    pub cookie_names: Vec<String>,
    /// Shape of the document.
    pub dom: ReaDomSummary,
    /// Hosts the page fetched resources from.
    pub resource_hosts: Vec<String>,
    /// Whether the session looks authenticated.
    pub post_login: ReaPostLoginVerdict,
}

impl ReaPageSnapshot {
    /// Serialise for a tool result.
    pub fn to_json(&self) -> Value {
        json!({
            "url": self.url,
            "title": self.title,
            "ready_state": self.ready_state,
            "captured_at": self.captured_at,
            "in_scope": self.in_scope,
            "html": self.html,
            "text": self.text,
            "forms": self.forms,
            "meta": self.meta,
            "links": self.links,
            "scripts": self.scripts,
            "frames": self.frames,
            "storage": self.storage,
            "cookie_names": self.cookie_names,
            "dom": self.dom,
            "resource_hosts": self.resource_hosts,
            "post_login": self.post_login,
        })
    }

    pub fn from_json(value: &Value) -> BrowserResult<Self> {
        let url = value
            .get("url")
            .and_then(Value::as_str)
            .ok_or_else(|| BrowserError::Cdp {
                method: "REA.PAGE_SNAPSHOT".to_string(),
                message: "the snapshot carried no url".to_string(),
            })?;
        let scope = value.get("scope").cloned().unwrap_or(Value::Null);
        Ok(ReaPageSnapshot {
            url: url.to_string(),
            title: string_field(value, "title").unwrap_or_default(),
            ready_state: string_field(value, "readyState").unwrap_or_default(),
            captured_at: value
                .get("capturedAt")
                .and_then(Value::as_u64)
                .unwrap_or_default(),
            in_scope: scope
                .get("inScope")
                .and_then(Value::as_bool)
                .unwrap_or(true),
            html: ReaHtmlCapture::from_json(value.get("html").unwrap_or(&Value::Null)),
            text: ReaPageText::from_json(value.get("text").unwrap_or(&Value::Null)),
            forms: value
                .get("forms")
                .and_then(Value::as_array)
                .map(|items| items.iter().filter_map(ReaFormSummary::from_json).collect())
                .unwrap_or_default(),
            meta: ReaPageMeta::from_json(value.get("meta").unwrap_or(&Value::Null)),
            links: ReaLinkSummary {
                total: value
                    .get("links")
                    .and_then(|links| links.get("total"))
                    .and_then(Value::as_u64)
                    .unwrap_or_default(),
                external: value
                    .get("links")
                    .and_then(|links| links.get("external"))
                    .and_then(Value::as_u64)
                    .unwrap_or_default(),
                sample: value
                    .get("links")
                    .map(|links| string_list(links, "sample"))
                    .unwrap_or_default(),
            },
            scripts: ReaScriptSummary {
                total: value
                    .get("scripts")
                    .and_then(|scripts| scripts.get("total"))
                    .and_then(Value::as_u64)
                    .unwrap_or_default(),
                external_hosts: value
                    .get("scripts")
                    .map(|scripts| string_list(scripts, "externalHosts"))
                    .unwrap_or_default(),
            },
            frames: ReaFrameSummary {
                total: value
                    .get("frames")
                    .and_then(|frames| frames.get("total"))
                    .and_then(Value::as_u64)
                    .unwrap_or_default(),
                srcs: value
                    .get("frames")
                    .map(|frames| string_list(frames, "srcs"))
                    .unwrap_or_default(),
            },
            storage: ReaStorageSummary {
                local_keys: value
                    .get("storage")
                    .map(|storage| string_list(storage, "localKeys"))
                    .unwrap_or_default(),
                session_keys: value
                    .get("storage")
                    .map(|storage| string_list(storage, "sessionKeys"))
                    .unwrap_or_default(),
                local_bytes: value
                    .get("storage")
                    .and_then(|storage| storage.get("localBytes"))
                    .and_then(Value::as_u64)
                    .unwrap_or_default(),
                session_bytes: value
                    .get("storage")
                    .and_then(|storage| storage.get("sessionBytes"))
                    .and_then(Value::as_u64)
                    .unwrap_or_default(),
                available: value
                    .get("storage")
                    .and_then(|storage| storage.get("available"))
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
            },
            cookie_names: string_list(value, "cookieNames"),
            dom: ReaDomSummary {
                element_count: value
                    .get("dom")
                    .and_then(|dom| dom.get("elementCount"))
                    .and_then(Value::as_u64)
                    .unwrap_or_default(),
                max_depth: value
                    .get("dom")
                    .and_then(|dom| dom.get("maxDepth"))
                    .and_then(Value::as_u64)
                    .unwrap_or_default(),
                shadow_roots: value
                    .get("dom")
                    .and_then(|dom| dom.get("shadowRoots"))
                    .and_then(Value::as_u64)
                    .unwrap_or_default(),
                top_tags: value
                    .get("dom")
                    .and_then(|dom| dom.get("topTags"))
                    .and_then(Value::as_array)
                    .map(|items| {
                        items
                            .iter()
                            .filter_map(|item| {
                                Some(ReaTagCount {
                                    tag: string_field(item, "tag")?,
                                    count: item.get("count").and_then(Value::as_u64).unwrap_or(0),
                                })
                            })
                            .collect()
                    })
                    .unwrap_or_default(),
            },
            resource_hosts: string_list(value, "resourceHosts"),
            post_login: ReaPostLoginVerdict {
                authenticated: value
                    .get("postLogin")
                    .and_then(|verdict| verdict.get("authenticated"))
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                signals: value
                    .get("postLogin")
                    .map(|verdict| string_list(verdict, "signals"))
                    .unwrap_or_default(),
                has_password_field: value
                    .get("postLogin")
                    .and_then(|verdict| verdict.get("hasPasswordField"))
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
            },
        })
    }
}

/// What a caller may ask a snapshot for. Every field has a safe default.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReaPageSnapshotOptions {
    /// Return the page's HTML. Defaults to true.
    pub include_html: bool,
    /// Return the page's visible text. Defaults to true.
    pub include_text: bool,
    /// Cap on each returned HTML string, in characters.
    pub max_html_bytes: u64,
    /// Cap on the returned visible text, in characters.
    pub max_text_chars: u64,
    /// Cap on every list in the snapshot.
    pub max_list_items: u64,
}

impl Default for ReaPageSnapshotOptions {
    fn default() -> Self {
        ReaPageSnapshotOptions {
            include_html: true,
            include_text: true,
            max_html_bytes: 512_000,
            max_text_chars: 64_000,
            max_list_items: 50,
        }
    }
}

impl ReaPageSnapshotOptions {
    /// The fields the bridge posts for this request.
    pub fn to_payload(self) -> Value {
        json!({
            "includeHtml": self.include_html,
            "includeText": self.include_text,
            "maxHtmlBytes": self.max_html_bytes,
            "maxTextChars": self.max_text_chars,
            "maxListItems": self.max_list_items,
        })
    }
}

/// Capture the page as it stands, including its HTML and visible text.
///
/// This is the post-login view: the login-form capture says what to type into,
/// this says what is on the page once the session is through.
pub async fn page_snapshot(cdp: &mut CdpSession) -> BrowserResult<ReaPageSnapshot> {
    page_snapshot_with(
        cdp,
        ReaPageSnapshotOptions::default(),
        DEFAULT_BRIDGE_TIMEOUT_MS,
        DEFAULT_BRIDGE_ATTEMPTS,
    )
    .await
}

/// [`page_snapshot`] with explicit options, deadline, and attempt budget.
pub async fn page_snapshot_with(
    cdp: &mut CdpSession,
    options: ReaPageSnapshotOptions,
    timeout_ms: u64,
    attempts: u32,
) -> BrowserResult<ReaPageSnapshot> {
    let payload = run_command_with_payload(
        cdp,
        "PAGE_SNAPSHOT",
        &options.to_payload(),
        timeout_ms,
        attempts,
    )
    .await?;
    let snapshot = payload.get("snapshot").cloned().unwrap_or(Value::Null);
    ReaPageSnapshot::from_json(&snapshot)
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

    #[test]
    fn a_page_snapshot_parses_every_section() {
        let snapshot = ReaPageSnapshot::from_json(&json!({
            "url": "https://app.example.edu/dashboard",
            "title": "Dashboard",
            "readyState": "complete",
            "capturedAt": 1_700_000_000_000u64,
            "scope": { "host": "app.example.edu", "inScope": true },
            "html": {
                "innerHTML": "<body>x</body>",
                "outerHTML": "<html><body>x</body></html>",
                "innerHTMLLength": 14,
                "outerHTMLLength": 27,
                "truncated": false,
                "sha256": "abc123"
            },
            "text": {
                "innerText": "hello",
                "innerTextLength": 5,
                "textContentLength": 5,
                "truncated": false
            },
            "forms": [{
                "selector": "#login",
                "id": "login",
                "action": "/session",
                "method": "post",
                "fieldCount": 2,
                "fields": [{
                    "tag": "input",
                    "type": "password",
                    "name": "secret",
                    "autocomplete": "current-password",
                    "required": true,
                    "disabled": false,
                    "selector": "#secret"
                }]
            }],
            "meta": {
                "description": "portal",
                "csrfFieldNames": ["_csrf"]
            },
            "links": { "total": 4, "external": 1, "sample": ["https://other.example/"] },
            "scripts": { "total": 2, "externalHosts": ["cdn.example"] },
            "frames": { "total": 1, "srcs": ["https://embed.example/"] },
            "storage": {
                "localKeys": ["token"],
                "sessionKeys": ["tab"],
                "localBytes": 12,
                "sessionBytes": 3,
                "available": true
            },
            "cookieNames": ["sid"],
            "dom": {
                "elementCount": 42,
                "maxDepth": 7,
                "shadowRoots": 1,
                "topTags": [{ "tag": "div", "count": 9 }]
            },
            "resourceHosts": ["cdn.example"],
            "postLogin": {
                "authenticated": true,
                "signals": ["logout_control", "session_cookie"],
                "hasPasswordField": false
            }
        }))
        .expect("snapshot");

        assert_eq!(snapshot.url, "https://app.example.edu/dashboard");
        assert_eq!(snapshot.ready_state, "complete");
        assert!(snapshot.in_scope);
        assert_eq!(snapshot.html.sha256, "abc123");
        assert!(snapshot.html.is_complete());
        assert_eq!(snapshot.html.outer_html_length, 27);
        assert_eq!(snapshot.text.inner_text, "hello");
        assert_eq!(snapshot.forms.len(), 1);
        assert_eq!(snapshot.forms[0].method, "post");
        assert_eq!(snapshot.forms[0].fields[0].name.as_deref(), Some("secret"));
        assert!(snapshot.forms[0].fields[0].required);
        assert_eq!(snapshot.meta.csrf_field_names, vec!["_csrf".to_string()]);
        assert_eq!(snapshot.links.external, 1);
        assert_eq!(
            snapshot.scripts.external_hosts,
            vec!["cdn.example".to_string()]
        );
        assert_eq!(
            snapshot.frames.srcs,
            vec!["https://embed.example/".to_string()]
        );
        assert_eq!(snapshot.storage.local_keys, vec!["token".to_string()]);
        assert!(snapshot.storage.available);
        assert_eq!(snapshot.cookie_names, vec!["sid".to_string()]);
        assert_eq!(snapshot.dom.top_tags[0].tag, "div");
        assert_eq!(snapshot.resource_hosts, vec!["cdn.example".to_string()]);
        assert!(snapshot.post_login.authenticated);
        assert_eq!(snapshot.post_login.signals.len(), 2);
        assert!(!snapshot.post_login.has_password_field);
    }

    #[test]
    fn a_snapshot_without_a_url_is_an_error() {
        let error = ReaPageSnapshot::from_json(&json!({ "title": "x" })).unwrap_err();
        assert!(error.to_string().contains("no url"));
    }

    #[test]
    fn a_truncated_snapshot_says_so() {
        let snapshot = ReaPageSnapshot::from_json(&json!({
            "url": "https://app.example.edu/",
            "html": {
                "innerHTML": "abc",
                "outerHTML": "abcdef",
                "innerHTMLLength": 900,
                "outerHTMLLength": 900,
                "truncated": true,
                "sha256": "deadbeef"
            }
        }))
        .expect("snapshot");
        assert!(snapshot.html.truncated);
        assert!(!snapshot.html.is_complete());
        assert_eq!(snapshot.html.inner_html_length, 900);
        assert!(snapshot.forms.is_empty());
        assert!(!snapshot.post_login.authenticated);
    }

    #[test]
    fn snapshot_options_default_to_a_bounded_capture() {
        let options = ReaPageSnapshotOptions::default();
        assert!(options.include_html);
        assert!(options.include_text);
        assert_eq!(options.max_html_bytes, 512_000);
        assert_eq!(options.max_text_chars, 64_000);
        assert_eq!(options.max_list_items, 50);

        let payload = options.to_payload();
        assert_eq!(payload["includeHtml"], json!(true));
        assert_eq!(payload["maxHtmlBytes"], json!(512_000));
    }

    #[test]
    fn the_snapshot_expression_carries_its_options() {
        let expression = bridge_expression_with_payload(
            "PAGE_SNAPSHOT",
            &ReaPageSnapshotOptions {
                include_html: false,
                include_text: true,
                max_html_bytes: 1024,
                max_text_chars: 2048,
                max_list_items: 5,
            }
            .to_payload(),
            9000,
        );
        assert!(expression.contains("\"PAGE_SNAPSHOT\""));
        assert!(expression.contains("includeHtml: false"));
        assert!(expression.contains("maxHtmlBytes: 1024"));
        assert!(expression.contains("maxListItems: 5"));
        assert!(expression.contains("9000"));
    }

    #[test]
    fn the_expression_cannot_be_talked_out_of_its_envelope() {
        let expression = bridge_expression_with_payload(
            "PAGE_SNAPSHOT",
            &json!({
                "requestId": "hijack",
                "type": "OTHER",
                "command": "OTHER",
                "source": "x",
                "force": true
            }),
            1000,
        );
        assert!(!expression.contains("hijack"));
        assert!(!expression.contains("\"OTHER\""));
        assert!(expression.contains("force: true"));
    }
}
