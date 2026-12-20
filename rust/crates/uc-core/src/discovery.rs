//! Strict schema boundary between LLM discovery output and deterministic GUI
//! updates.
//!
//! Port of `engine/core/discovery_schema.py`. The Pydantic model validated ten
//! selector fields, two URLs, four error-page texts and an auth-pattern index;
//! this module reproduces the same rules, including the hallucination-prefix
//! rejection list, so a malformed CrewAI answer can never reach the browser
//! kernel.

use std::collections::BTreeMap;

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::UcError;

/// Validated selectors produced by the discovery squad.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct DiscoveryResult {
    /// 1–8 index of the detected authentication pattern.
    pub auth_pattern: Option<u8>,
    /// Final login page URL.
    pub login_url: Option<String>,
    /// Email / username input selector.
    pub email_field: Option<String>,
    /// Password input selector.
    pub password_field: Option<String>,
    /// Primary submit button selector.
    pub submit_button: Option<String>,
    /// "Next" button selector for two-step forms.
    pub next_button: Option<String>,
    /// Button that opens the login modal/page.
    pub trigger_button: Option<String>,
    /// Human-readable SSO provider name.
    pub sso_provider: Option<String>,
    /// SSO button selector.
    pub sso_button_selector: Option<String>,
    /// Post-login redirect URL.
    pub redirect_url: Option<String>,
    /// One-time-password input selector.
    pub mfa_otp_field: Option<String>,
    /// OTP submit button selector.
    pub mfa_submit_button: Option<String>,
    // Error detection
    /// Container selector for invalid-credential errors.
    pub invalid_error_selector: Option<String>,
    /// Inner HTML fragment of an invalid-credential error.
    pub invalid_inner_html: Option<String>,
    /// Outer HTML fragment of an invalid-credential error.
    pub invalid_outer_html: Option<String>,
    /// Container selector for captcha errors.
    pub captcha_error_selector: Option<String>,
    /// Inner HTML fragment of a captcha error.
    pub captcha_inner_html: Option<String>,
    /// Outer HTML fragment of a captcha error.
    pub captcha_outer_html: Option<String>,
}

/// Field order used by `to_gui_dict` and `model_dump`.
pub const ALL_FIELDS: &[&str] = &[
    "email_field",
    "password_field",
    "submit_button",
    "next_button",
    "trigger_button",
    "sso_button_selector",
    "mfa_otp_field",
    "mfa_submit_button",
    "invalid_error_selector",
    "captcha_error_selector",
    "redirect_url",
    "login_url",
    "invalid_inner_html",
    "invalid_outer_html",
    "captcha_inner_html",
    "captcha_outer_html",
    "sso_provider",
    "auth_pattern",
];

const SELECTOR_FIELDS: &[&str] = &[
    "email_field",
    "password_field",
    "submit_button",
    "next_button",
    "trigger_button",
    "sso_button_selector",
    "mfa_otp_field",
    "mfa_submit_button",
    "invalid_error_selector",
    "captcha_error_selector",
];

const URL_FIELDS: &[&str] = &["redirect_url", "login_url"];

const TEXT_FIELDS: &[&str] = &[
    "invalid_inner_html",
    "invalid_outer_html",
    "captcha_inner_html",
    "captcha_outer_html",
    "sso_provider",
];

/// Prefixes that indicate an LLM hallucination rather than a selector.
pub const HALLUCINATION_PREFIXES: &[&str] = &[
    "http://",
    "https://",
    "```",
    "//",
    "import ",
    "def ",
    "class ",
    "Traceback",
    "File \"",
    "{\"",
    "Error:",
    "None",
    "null",
];

fn css_safe_regex() -> &'static Regex {
    static RE: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"^[^\x00-\x08\x0a-\x1f\x7f]{1,512}$").expect("CSS safety regex is invalid")
    })
}

/// Normalise and validate one CSS selector.
///
/// `None`/blank inputs collapse to `None` (the Python validators returned
/// `None` for empty strings), and every rejection lists the offending value.
pub fn validate_css_selector(value: Option<&str>) -> Result<Option<String>, String> {
    let Some(raw) = value else { return Ok(None) };
    if raw.is_empty() {
        return Ok(None);
    }
    let cleaned = raw.trim();
    if cleaned.is_empty() {
        return Ok(None);
    }
    if cleaned.chars().count() > 512 {
        return Err(format!(
            "CSS selector too long ({} chars > 512): {}...",
            cleaned.chars().count(),
            cleaned.chars().take(60).collect::<String>()
        ));
    }
    if !css_safe_regex().is_match(cleaned) {
        return Err(format!(
            "CSS selector contains illegal characters: {}...",
            cleaned.chars().take(60).collect::<String>()
        ));
    }
    let lower = cleaned.to_lowercase();
    for prefix in HALLUCINATION_PREFIXES {
        if lower.starts_with(prefix.to_lowercase().as_str()) {
            return Err(format!(
                "CSS selector looks like a hallucination (starts with {prefix:?}): {}...",
                cleaned.chars().take(60).collect::<String>()
            ));
        }
    }
    Ok(Some(cleaned.to_string()))
}

/// Accept only HTTP(S) URLs or `None`.
pub fn validate_url(value: Option<&str>) -> Result<Option<String>, String> {
    let Some(raw) = value else { return Ok(None) };
    let cleaned = raw.trim();
    if cleaned.is_empty() {
        return Ok(None);
    }
    if !cleaned.starts_with("http://") && !cleaned.starts_with("https://") {
        return Err(format!(
            "redirect_url must start with http:// or https://: {}",
            cleaned.chars().take(60).collect::<String>()
        ));
    }
    if cleaned.chars().count() > 2048 {
        return Err(format!(
            "redirect_url too long ({} chars)",
            cleaned.chars().count()
        ));
    }
    Ok(Some(cleaned.to_string()))
}

/// Validate the auth pattern index (1–8).
pub fn validate_auth_pattern(value: Option<i64>) -> Result<Option<u8>, String> {
    match value {
        None => Ok(None),
        Some(number) => {
            if !(1..=8).contains(&number) {
                return Err(format!("auth_pattern must be 1–8, got {number}"));
            }
            Ok(Some(number as u8))
        }
    }
}

/// One validation failure, rendered with the Python Pydantic message shape.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FieldError {
    /// Offending field name.
    pub field: String,
    /// Human-readable explanation.
    pub msg: String,
}

/// Raised when the raw LLM dictionary cannot become a [`DiscoveryResult`].
#[derive(Debug, Clone)]
pub struct DiscoveryValidationError {
    /// Raw payload as received (truncated string values are kept verbatim).
    pub raw: Value,
    /// Every collected field error.
    pub errors: Vec<FieldError>,
}

impl std::fmt::Display for DiscoveryValidationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let summary = self
            .errors
            .iter()
            .take(5)
            .map(|e| e.msg.as_str())
            .collect::<Vec<_>>()
            .join("; ");
        write!(
            f,
            "LLM discovery output failed schema validation: {summary}"
        )
    }
}

impl From<DiscoveryValidationError> for UcError {
    fn from(err: DiscoveryValidationError) -> UcError {
        UcError::DiscoveryValidation(err.to_string())
    }
}

impl DiscoveryResult {
    /// Fields that carry a non-empty value, ready for `update_selectors()`.
    pub fn to_gui_dict(&self) -> BTreeMap<&'static str, String> {
        let mut out = BTreeMap::new();
        let auth_pattern_text = self.auth_pattern.map(|n| n.to_string());
        let pairs: [(&'static str, Option<&String>); 18] = [
            ("email_field", self.email_field.as_ref()),
            ("password_field", self.password_field.as_ref()),
            ("submit_button", self.submit_button.as_ref()),
            ("next_button", self.next_button.as_ref()),
            ("trigger_button", self.trigger_button.as_ref()),
            ("sso_button_selector", self.sso_button_selector.as_ref()),
            ("mfa_otp_field", self.mfa_otp_field.as_ref()),
            ("mfa_submit_button", self.mfa_submit_button.as_ref()),
            (
                "invalid_error_selector",
                self.invalid_error_selector.as_ref(),
            ),
            (
                "captcha_error_selector",
                self.captcha_error_selector.as_ref(),
            ),
            ("redirect_url", self.redirect_url.as_ref()),
            ("login_url", self.login_url.as_ref()),
            ("invalid_inner_html", self.invalid_inner_html.as_ref()),
            ("invalid_outer_html", self.invalid_outer_html.as_ref()),
            ("captcha_inner_html", self.captcha_inner_html.as_ref()),
            ("captcha_outer_html", self.captcha_outer_html.as_ref()),
            ("sso_provider", self.sso_provider.as_ref()),
            ("auth_pattern", auth_pattern_text.as_ref()),
        ];
        for (key, value) in pairs {
            if let Some(text) = value {
                if !text.is_empty() {
                    out.insert(key, text.clone());
                }
            }
        }
        out
    }

    /// True when at least one primary login selector was discovered.
    pub fn found_any(&self) -> bool {
        self.email_field.is_some()
            || self.password_field.is_some()
            || self.submit_button.is_some()
            || self.sso_button_selector.is_some()
            || self.mfa_otp_field.is_some()
    }

    /// Login selectors still missing, accounting for passwordless auth patterns.
    pub fn missing_fields(&self) -> Vec<&'static str> {
        let mut required: Vec<&'static str> = vec!["email_field", "submit_button"];
        if !matches!(self.auth_pattern, Some(5..=7)) {
            required.push("password_field");
        }
        required
            .into_iter()
            .filter(|field| match *field {
                "email_field" => self.email_field.is_none(),
                "submit_button" => self.submit_button.is_none(),
                "password_field" => self.password_field.is_none(),
                _ => false,
            })
            .collect()
    }

    /// Serialise every field, including `None`s (Python `model_dump`).
    pub fn model_dump(&self) -> BTreeMap<&'static str, Option<String>> {
        BTreeMap::from([
            ("email_field", self.email_field.clone()),
            ("password_field", self.password_field.clone()),
            ("submit_button", self.submit_button.clone()),
            ("next_button", self.next_button.clone()),
            ("trigger_button", self.trigger_button.clone()),
            ("sso_button_selector", self.sso_button_selector.clone()),
            ("mfa_otp_field", self.mfa_otp_field.clone()),
            ("mfa_submit_button", self.mfa_submit_button.clone()),
            (
                "invalid_error_selector",
                self.invalid_error_selector.clone(),
            ),
            (
                "captcha_error_selector",
                self.captcha_error_selector.clone(),
            ),
            ("redirect_url", self.redirect_url.clone()),
            ("login_url", self.login_url.clone()),
            ("invalid_inner_html", self.invalid_inner_html.clone()),
            ("invalid_outer_html", self.invalid_outer_html.clone()),
            ("captcha_inner_html", self.captcha_inner_html.clone()),
            ("captcha_outer_html", self.captcha_outer_html.clone()),
            ("sso_provider", self.sso_provider.clone()),
            ("auth_pattern", self.auth_pattern.map(|n| n.to_string())),
        ])
    }
}

fn string_field(raw: &Value, field: &str) -> Option<String> {
    raw.get(field).and_then(|value| match value {
        Value::String(text) => Some(text.clone()),
        Value::Null => None,
        other => Some(other.to_string()),
    })
}

fn apply_selector(
    target: &mut Option<String>,
    raw: &Value,
    field: &str,
    errors: &mut Vec<FieldError>,
) -> bool {
    match validate_css_selector(string_field(raw, field).as_deref()) {
        Ok(value) => {
            *target = value;
            true
        }
        Err(message) => {
            errors.push(FieldError {
                field: field.to_string(),
                msg: message,
            });
            false
        }
    }
}

/// Parse and validate a raw LLM-output dictionary.
pub fn parse_result(raw: Value) -> Result<DiscoveryResult, DiscoveryValidationError> {
    let object = match raw.as_object() {
        Some(object) => object,
        None => {
            return Err(DiscoveryValidationError {
                raw: Value::String(truncate_debug(&raw)),
                errors: vec![FieldError {
                    field: "_input".to_string(),
                    msg: format!("Expected dict, got {}", json_type_name(&raw)),
                }],
            });
        }
    };

    let mut errors: Vec<FieldError> = Vec::new();
    let mut result = DiscoveryResult::default();

    for field in SELECTOR_FIELDS {
        let target = match *field {
            "email_field" => &mut result.email_field,
            "password_field" => &mut result.password_field,
            "submit_button" => &mut result.submit_button,
            "next_button" => &mut result.next_button,
            "trigger_button" => &mut result.trigger_button,
            "sso_button_selector" => &mut result.sso_button_selector,
            "mfa_otp_field" => &mut result.mfa_otp_field,
            "mfa_submit_button" => &mut result.mfa_submit_button,
            "invalid_error_selector" => &mut result.invalid_error_selector,
            "captcha_error_selector" => &mut result.captcha_error_selector,
            other => unreachable!("unhandled selector field {other}"),
        };
        apply_selector(target, &Value::Object(object.clone()), field, &mut errors);
    }

    for field in URL_FIELDS {
        let target = match *field {
            "redirect_url" => &mut result.redirect_url,
            "login_url" => &mut result.login_url,
            other => unreachable!("unhandled URL field {other}"),
        };
        match validate_url(string_field(&Value::Object(object.clone()), field).as_deref()) {
            Ok(value) => *target = value,
            Err(message) => errors.push(FieldError {
                field: field.to_string(),
                msg: message,
            }),
        }
    }

    for field in TEXT_FIELDS {
        let value = string_field(&Value::Object(object.clone()), field)
            .map(|text| text.trim().to_string())
            .filter(|text| !text.is_empty());
        match *field {
            "invalid_inner_html" => result.invalid_inner_html = value,
            "invalid_outer_html" => result.invalid_outer_html = value,
            "captcha_inner_html" => result.captcha_inner_html = value,
            "captcha_outer_html" => result.captcha_outer_html = value,
            "sso_provider" => result.sso_provider = value,
            other => unreachable!("unhandled text field {other}"),
        }
    }

    let auth_pattern = object.get("auth_pattern").and_then(|value| match value {
        Value::Null => None,
        Value::Number(number) => number.as_i64(),
        Value::String(text) => text.trim().parse::<i64>().ok(),
        _ => None,
    });
    match validate_auth_pattern(auth_pattern) {
        Ok(value) => result.auth_pattern = value,
        Err(message) => errors.push(FieldError {
            field: "auth_pattern".to_string(),
            msg: message,
        }),
    }

    if !result.found_any() {
        errors.push(FieldError {
            field: "_model".to_string(),
            msg: "DiscoveryResult must contain at least one login selector \
(email_field, submit_button, sso_button_selector, or mfa_otp_field)."
                .to_string(),
        });
    }

    if errors.is_empty() {
        Ok(result)
    } else {
        Err(DiscoveryValidationError {
            raw: Value::Object(object.clone()),
            errors,
        })
    }
}

fn json_type_name(value: &Value) -> &'static str {
    match value {
        Value::Null => "NoneType",
        Value::Bool(_) => "bool",
        Value::Number(_) => "int",
        Value::String(_) => "str",
        Value::Array(_) => "list",
        Value::Object(_) => "dict",
    }
}

fn truncate_debug(value: &Value) -> String {
    value.to_string().chars().take(200).collect()
}
