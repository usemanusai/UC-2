//! Exhaustive heuristic element discovery and error detection.
//!
//! Port of `_fast_heuristic_find_element` and `_fast_heuristic_detect_error`
//! from `validator_pro_v2.py` (Tier 2 of the three-tier locator). The browser
//! interaction is expressed through the [`Probe`] trait so the same logic runs
//! against Selenium, Playwright, CDP, or the CLI's text-mode probe.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::heuristics_data::{ERROR_CSS_SELECTORS, ERROR_TEXT_PATTERNS, HEURISTIC_SELECTORS};
use crate::KernelError;

/// Login field roles understood by the finder.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FieldKind {
    /// Email or username input.
    Email,
    /// Password input.
    Password,
    /// Primary submit button.
    Submit,
    /// "Next" button for multi-step forms.
    Next,
}

impl FieldKind {
    /// Corpus key for this field.
    pub fn key(&self) -> &'static str {
        match self {
            FieldKind::Email => "email",
            FieldKind::Password => "password",
            FieldKind::Submit => "submit",
            FieldKind::Next => "next",
        }
    }

    /// Parse a CLI or settings string.
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_lowercase().as_str() {
            "email" | "username" | "user" => Some(FieldKind::Email),
            "password" | "pass" => Some(FieldKind::Password),
            "submit" | "login" => Some(FieldKind::Submit),
            "next" => Some(FieldKind::Next),
            _ => None,
        }
    }

    /// GUI settings field updated when this selector is discovered.
    pub fn gui_key(&self) -> &'static str {
        self.key()
    }

    /// Whether the element must be enabled to be usable.
    fn requires_enabled(&self) -> bool {
        matches!(self, FieldKind::Email | FieldKind::Password)
    }
}

/// Error categories understood by the detector.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ErrorKind {
    /// Invalid credentials.
    InvalidCredentials,
    /// Captcha challenge failed.
    CaptchaError,
}

impl ErrorKind {
    /// Corpus key for this category.
    pub fn key(&self) -> &'static str {
        match self {
            ErrorKind::InvalidCredentials => "invalid_credentials",
            ErrorKind::CaptchaError => "captcha_error",
        }
    }

    /// Parse a CLI or settings string.
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_lowercase().replace('-', "_").as_str() {
            "invalid_credentials" | "invalid" | "credentials" => {
                Some(ErrorKind::InvalidCredentials)
            }
            "captcha_error" | "captcha" => Some(ErrorKind::CaptchaError),
            _ => None,
        }
    }
}

/// One element as observed by the active browser driver.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ProbedElement {
    /// CSS selector that located the element.
    #[serde(default)]
    pub selector: String,
    /// Whether layout reports the element visible.
    #[serde(default)]
    pub displayed: bool,
    /// Whether the element accepts interaction.
    #[serde(default)]
    pub enabled: bool,
    /// Rendered text (`element.text` or `innerText`).
    #[serde(default)]
    pub text: String,
    /// Tag name, uppercase.
    #[serde(default)]
    pub tag: String,
    /// Attributes relevant to validation (`type`, `name`, `id`).
    #[serde(default)]
    pub attributes: HashMap<String, String>,
    /// `outerHTML`, truncated by the detector before it is stored.
    #[serde(default)]
    pub outer_html: String,
}

impl ProbedElement {
    /// Read an attribute value.
    pub fn attribute(&self, name: &str) -> Option<&str> {
        self.attributes.get(name).map(String::as_str)
    }

    /// Whether this element is a password input.
    pub fn is_password_input(&self) -> bool {
        self.attribute("type")
            .map(|value| value.eq_ignore_ascii_case("password"))
            .unwrap_or(false)
    }
}

/// Browser interaction surface used by the heuristic layer.
///
/// Implementations return `Ok(None)` when the selector matches nothing in the
/// current document or any frame, and `Err` when the transport itself failed.
pub trait Probe {
    /// Resolve one CSS selector across the top document and all frames.
    fn query_css(&mut self, selector: &str) -> Result<Option<ProbedElement>, KernelError>;
}

/// A matched selector plus the element it resolved to.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SelectorCandidate {
    /// The selector string that matched.
    pub selector: String,
    /// The resolved element.
    pub element: ProbedElement,
}

/// GUI-facing settings mutated by discovery, mirroring the capture settings dict.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct HeuristicSettings {
    /// Whether invalid-credential detection is enabled.
    pub invalid_account_enabled: bool,
    /// Whether captcha-failure detection is enabled.
    pub captcha_wrong_enabled: bool,
    /// Discovered selector for invalid credentials.
    pub invalid_error_selector: Option<String>,
    /// Captured invalid-credential inner text (≤300 chars).
    pub invalid_inner_html: Option<String>,
    /// Captured invalid-credential outer HTML (≤500 chars).
    pub invalid_outer_html: Option<String>,
    /// Discovered selector for captcha errors.
    pub captcha_error_selector: Option<String>,
    /// Captured captcha-error inner text (≤300 chars).
    pub captcha_inner_html: Option<String>,
    /// Captured captcha-error outer HTML (≤500 chars).
    pub captcha_outer_html: Option<String>,
    /// Discovered email field selector.
    pub email: Option<String>,
    /// Discovered password field selector.
    pub password: Option<String>,
    /// Discovered submit selector.
    pub submit: Option<String>,
    /// Discovered next-button selector.
    pub next: Option<String>,
}

impl HeuristicSettings {
    /// Record a discovered login selector under its GUI key.
    pub fn set_field(&mut self, field: FieldKind, selector: &str) {
        match field {
            FieldKind::Email => self.email = Some(selector.to_string()),
            FieldKind::Password => self.password = Some(selector.to_string()),
            FieldKind::Submit => self.submit = Some(selector.to_string()),
            FieldKind::Next => self.next = Some(selector.to_string()),
        }
    }

    /// Read a discovered login selector.
    pub fn field(&self, field: FieldKind) -> Option<&str> {
        match field {
            FieldKind::Email => self.email.as_deref(),
            FieldKind::Password => self.password.as_deref(),
            FieldKind::Submit => self.submit.as_deref(),
            FieldKind::Next => self.next.as_deref(),
        }
    }
}

/// Captured error evidence.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ErrorSignal {
    /// Category detected.
    pub kind: ErrorKind,
    /// Selector that resolved the error container.
    pub selector: String,
    /// Full error text (untruncated).
    pub text: String,
    /// Error text truncated to the GUI limit.
    pub inner_html: String,
    /// `outerHTML` truncated to the GUI limit.
    pub outer_html: String,
    /// Text pattern that matched.
    pub matched_pattern: String,
}

/// Maximum characters stored for error inner text.
pub const INNER_HTML_LIMIT: usize = 300;

/// Maximum characters stored for error outer HTML.
pub const OUTER_HTML_LIMIT: usize = 500;

/// Maximum characters printed in the log line.
pub const LOG_TEXT_LIMIT: usize = 200;

/// Maximum characters stored for a selector log line.
pub const LOG_SELECTOR_LIMIT: usize = 60;

/// Selector corpus for a field role.
pub fn selectors_for(field: FieldKind) -> &'static [&'static str] {
    HEURISTIC_SELECTORS
        .iter()
        .find(|(key, _)| *key == field.key())
        .map(|(_, values)| *values)
        .unwrap_or(&[])
}

/// Error container selectors for a category.
pub fn error_selectors_for(kind: ErrorKind) -> &'static [&'static str] {
    ERROR_CSS_SELECTORS
        .iter()
        .find(|(key, _)| *key == kind.key())
        .map(|(_, values)| *values)
        .unwrap_or(&[])
}

/// Multi-language error text patterns for a category.
pub fn error_patterns_for(kind: ErrorKind) -> &'static [&'static str] {
    ERROR_TEXT_PATTERNS
        .iter()
        .find(|(key, _)| *key == kind.key())
        .map(|(_, values)| *values)
        .unwrap_or(&[])
}

/// Count of every selector and pattern in the corpus.
pub fn corpus_counts() -> serde_json::Value {
    let selector_total: usize = HEURISTIC_SELECTORS
        .iter()
        .map(|(_, values)| values.len())
        .sum();
    let pattern_total: usize = ERROR_TEXT_PATTERNS
        .iter()
        .map(|(_, values)| values.len())
        .sum();
    let container_total: usize = ERROR_CSS_SELECTORS
        .iter()
        .map(|(_, values)| values.len())
        .sum();
    serde_json::json!({
        "field_groups": HEURISTIC_SELECTORS.len(),
        "field_selectors": selector_total,
        "error_text_groups": ERROR_TEXT_PATTERNS.len(),
        "error_text_patterns": pattern_total,
        "error_selector_groups": ERROR_CSS_SELECTORS.len(),
        "error_selectors": container_total,
    })
}

/// Tier-2 heuristic finder.
#[derive(Debug, Clone, Default)]
pub struct HeuristicFinder {
    settings: HeuristicSettings,
}

impl HeuristicFinder {
    /// Build a finder with empty discovery state.
    pub fn new() -> Self {
        Self::default()
    }

    /// Build a finder over existing settings (live GUI reload).
    pub fn with_settings(settings: HeuristicSettings) -> Self {
        Self { settings }
    }

    /// Discovery state accumulated so far.
    pub fn settings(&self) -> &HeuristicSettings {
        &self.settings
    }

    /// Try the selector corpus for `field` and return the first usable match.
    ///
    /// Validation mirrors the Python path exactly: the element must be
    /// displayed; email/password fields must be enabled; a password match must
    /// actually carry `type="password"`. Attribute or visibility read failures
    /// keep the candidate usable ("if we can't check, still try using it").
    pub fn find_element(
        &mut self,
        probe: &mut impl Probe,
        field: FieldKind,
    ) -> Result<Option<SelectorCandidate>, KernelError> {
        let selectors = selectors_for(field);
        if selectors.is_empty() {
            return Ok(None);
        }

        for selector in selectors {
            let element = match probe.query_css(selector) {
                Ok(Some(element)) => element,
                Ok(None) => continue,
                Err(err) => {
                    // Transport errors on one selector must not abort the sweep.
                    tracing::debug!("[Heuristic] probe failed for {selector}: {err}");
                    continue;
                }
            };

            if !element.displayed {
                continue;
            }
            if field.requires_enabled() && !element.enabled {
                continue;
            }
            if field == FieldKind::Password && !element.is_password_input() {
                continue;
            }

            self.settings.set_field(field, selector);
            tracing::info!(
                "[Heuristic] found '{}' using selector: {selector}",
                field.key()
            );
            return Ok(Some(SelectorCandidate {
                selector: selector.to_string(),
                element,
            }));
        }

        tracing::warn!(
            "[Heuristic] no common selector matched for '{}' ({} candidates)",
            field.key(),
            selectors.len()
        );
        Ok(None)
    }

    /// Scan every frame for an error container whose text matches the corpus.
    ///
    /// Empty containers are skipped; `outerHTML` is truncated to 500 characters
    /// only when present; the GUI settings and the two enable flags are updated
    /// exactly as in the Python detector.
    pub fn detect_error(
        &mut self,
        probe: &mut impl Probe,
        kind: ErrorKind,
    ) -> Result<Option<ErrorSignal>, KernelError> {
        let containers = error_selectors_for(kind);
        let patterns = error_patterns_for(kind);
        if containers.is_empty() && patterns.is_empty() {
            return Ok(None);
        }

        for selector in containers {
            let element = match probe.query_css(selector) {
                Ok(Some(element)) => element,
                Ok(None) => continue,
                Err(err) => {
                    tracing::debug!("[Heuristic] probe failed for {selector}: {err}");
                    continue;
                }
            };
            if !element.displayed {
                continue;
            }
            let text = match element.text.trim() {
                "" => element
                    .attribute("innerText")
                    .unwrap_or("")
                    .trim()
                    .to_string(),
                other => other.to_string(),
            };
            if text.is_empty() {
                continue;
            }

            let lowered = text.to_lowercase();
            let Some(pattern) = patterns
                .iter()
                .find(|candidate| lowered.contains(candidate.to_lowercase().as_str()))
            else {
                continue;
            };

            let outer = if element.outer_html.trim().is_empty() {
                String::new()
            } else {
                truncate(&element.outer_html, OUTER_HTML_LIMIT)
            };
            let inner = truncate(&text, INNER_HTML_LIMIT);
            let signal = ErrorSignal {
                kind,
                selector: selector.to_string(),
                text: text.clone(),
                inner_html: inner.clone(),
                outer_html: outer.clone(),
                matched_pattern: (*pattern).to_string(),
            };

            tracing::info!(
                "[Heuristic] detected '{}' error\n  selector: {}\n  text: {}",
                kind.key(),
                selector,
                truncate(&text, LOG_TEXT_LIMIT)
            );

            match kind {
                ErrorKind::InvalidCredentials => {
                    self.settings.invalid_account_enabled = true;
                    self.settings.invalid_error_selector = Some(selector.to_string());
                    self.settings.invalid_inner_html = Some(inner);
                    if !outer.is_empty() {
                        self.settings.invalid_outer_html = Some(outer);
                    }
                }
                ErrorKind::CaptchaError => {
                    self.settings.captcha_wrong_enabled = true;
                    self.settings.captcha_error_selector = Some(selector.to_string());
                    self.settings.captcha_inner_html = Some(inner);
                    if !outer.is_empty() {
                        self.settings.captcha_outer_html = Some(outer);
                    }
                }
            }
            return Ok(Some(signal));
        }
        Ok(None)
    }

    /// Text-only detection used when the caller already extracted candidate
    /// error strings (for example from a DOM snapshot) and only pattern
    /// matching remains.
    pub fn detect_error_in_text(&self, kind: ErrorKind, text: &str) -> Option<(&str, String)> {
        let lowered = text.to_lowercase();
        error_patterns_for(kind)
            .iter()
            .find(|pattern| lowered.contains(pattern.to_lowercase().as_str()))
            .map(|pattern| (*pattern, truncate(text, INNER_HTML_LIMIT)))
    }
}

fn truncate(value: &str, limit: usize) -> String {
    if value.chars().count() <= limit {
        value.to_string()
    } else {
        value.chars().take(limit).collect()
    }
}

/// Convenience detector sharing the settings object with a finder.
#[derive(Debug, Clone, Default)]
pub struct HeuristicDetector {
    settings: HeuristicSettings,
}

impl HeuristicDetector {
    /// Build a detector with empty state.
    pub fn new() -> Self {
        Self::default()
    }

    /// Discovery state accumulated so far.
    pub fn settings(&self) -> &HeuristicSettings {
        &self.settings
    }

    /// Scan for an error using a probe.
    pub fn detect(
        &mut self,
        probe: &mut impl Probe,
        kind: ErrorKind,
    ) -> Result<Option<ErrorSignal>, KernelError> {
        let mut finder = HeuristicFinder::with_settings(self.settings.clone());
        let signal = finder.detect_error(probe, kind)?;
        self.settings = finder.settings().clone();
        Ok(signal)
    }

    /// Apply a text-mode match to the settings, returning the matched pattern.
    pub fn match_text(&mut self, kind: ErrorKind, text: &str) -> Option<String> {
        let lowered = text.to_lowercase();
        let pattern = error_patterns_for(kind)
            .iter()
            .find(|candidate| lowered.contains(candidate.to_lowercase().as_str()))
            .map(|value| (*value).to_string());
        if pattern.is_some() {
            let inner = truncate(text, INNER_HTML_LIMIT);
            match kind {
                ErrorKind::InvalidCredentials => {
                    self.settings.invalid_account_enabled = true;
                    self.settings.invalid_inner_html = Some(inner);
                }
                ErrorKind::CaptchaError => {
                    self.settings.captcha_wrong_enabled = true;
                    self.settings.captcha_inner_html = Some(inner);
                }
            }
        }
        pattern
    }
}

/// Validate that a selector string can be dispatched to a CSS engine.
///
/// Rejects empty, over-long, or control-character-bearing selectors before the
/// browser is touched.
pub fn validate_selector(selector: &str) -> Result<(), KernelError> {
    let trimmed = selector.trim();
    if trimmed.is_empty() {
        return Err(KernelError::Settings("selector is empty".to_string()));
    }
    if trimmed.chars().count() > 512 {
        return Err(KernelError::Settings(format!(
            "selector too long ({} chars > 512)",
            trimmed.chars().count()
        )));
    }
    if trimmed.chars().any(|ch| ch.is_control()) {
        return Err(KernelError::Settings(
            "selector contains control characters".to_string(),
        ));
    }
    Ok(())
}
