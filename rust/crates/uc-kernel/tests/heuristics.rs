//! Heuristic corpus and engine tests.

use std::collections::HashMap;

use uc_kernel::heuristics::{
    corpus_counts, error_patterns_for, error_selectors_for, selectors_for, validate_selector,
    ErrorKind, FieldKind, HeuristicDetector, HeuristicFinder, Probe, ProbedElement,
};
use uc_kernel::KernelError;

/// Probe backed by an explicit selector→element table.
struct TableProbe {
    elements: HashMap<String, ProbedElement>,
}

impl Probe for TableProbe {
    fn query_css(&mut self, selector: &str) -> Result<Option<ProbedElement>, KernelError> {
        Ok(self.elements.get(selector).cloned())
    }
}

fn element(selector: &str, tag: &str, displayed: bool, enabled: bool, text: &str) -> ProbedElement {
    ProbedElement {
        selector: selector.to_string(),
        displayed,
        enabled,
        text: text.to_string(),
        tag: tag.to_string(),
        attributes: HashMap::new(),
        outer_html: format!("<{tag}>{text}</{tag}>"),
    }
}

#[test]
fn corpus_contains_the_full_python_tables() {
    let counts = corpus_counts();
    assert_eq!(counts["field_groups"], 4);
    assert_eq!(counts["field_selectors"], 9936);
    assert_eq!(counts["error_text_groups"], 2);
    assert_eq!(counts["error_text_patterns"], 364);
    assert_eq!(counts["error_selector_groups"], 2);
    assert_eq!(counts["error_selectors"], 94);
}

#[test]
fn selectors_cover_every_field_role() {
    for field in [
        FieldKind::Email,
        FieldKind::Password,
        FieldKind::Submit,
        FieldKind::Next,
    ] {
        assert!(
            !selectors_for(field).is_empty(),
            "missing corpus for {field:?}"
        );
    }
    assert!(selectors_for(FieldKind::Password).contains(&"input[type='password']"));
    assert!(error_selectors_for(ErrorKind::InvalidCredentials).contains(&"div.alert-danger"));
    assert!(error_patterns_for(ErrorKind::InvalidCredentials).contains(&"invalid credentials"));
}

#[test]
fn finder_respects_display_enabled_and_password_type() {
    let mut hidden = element("input#email", "input", false, true, "");
    hidden.attributes.insert("type".into(), "email".into());
    let mut usable = element("input#username", "input", true, true, "");
    usable.attributes.insert("type".into(), "text".into());

    let mut probe = TableProbe {
        elements: HashMap::from([
            ("input#email".to_string(), hidden),
            ("input#username".to_string(), usable),
        ]),
    };
    let mut finder = HeuristicFinder::new();
    let candidate = finder.find_element(&mut probe, FieldKind::Email).unwrap();
    let matched = candidate.expect("email field should resolve through the corpus");
    assert_eq!(matched.selector, "input#username");
    assert_eq!(finder.settings().email.as_deref(), Some("input#username"));
}

#[test]
fn finder_rejects_non_password_input_for_password_role() {
    let mut text_input = element("input#password", "input", true, true, "");
    text_input.attributes.insert("type".into(), "text".into());
    let mut password_input = element("input[type='password']", "input", true, true, "");
    password_input
        .attributes
        .insert("type".into(), "password".into());

    let mut probe = TableProbe {
        elements: HashMap::from([
            ("input#password".to_string(), text_input),
            ("input[type='password']".to_string(), password_input),
        ]),
    };
    let mut finder = HeuristicFinder::new();
    let matched = finder
        .find_element(&mut probe, FieldKind::Password)
        .unwrap()
        .expect("password input should resolve");
    assert_eq!(matched.selector, "input[type='password']");
}

#[test]
fn detector_captures_invalid_credentials_evidence() {
    let error_box = element(
        "div.alert-danger",
        "div",
        true,
        true,
        "  Invalid credentials, please try again ",
    );
    let mut probe = TableProbe {
        elements: HashMap::from([("div.alert-danger".to_string(), error_box)]),
    };
    let mut detector = HeuristicDetector::new();
    let signal = detector
        .detect(&mut probe, ErrorKind::InvalidCredentials)
        .unwrap()
        .expect("error container should match a corpus pattern");
    assert_eq!(signal.kind, ErrorKind::InvalidCredentials);
    assert_eq!(signal.inner_html, "Invalid credentials, please try again");
    assert!(signal.outer_html.starts_with("<div>"));
    assert!(signal
        .matched_pattern
        .to_lowercase()
        .contains("invalid credentials"));

    let settings = detector.settings();
    assert!(settings.invalid_account_enabled);
    assert_eq!(
        settings.invalid_error_selector.as_deref(),
        Some("div.alert-danger")
    );
}

#[test]
fn detector_truncates_outer_html_to_limit() {
    let mut error_box = element(
        "div.captcha-error",
        "div",
        true,
        true,
        "captcha verification failed",
    );
    error_box.outer_html = format!("<div>{}</div>", "x".repeat(2000));
    let mut probe = TableProbe {
        elements: HashMap::from([("div.captcha-error".to_string(), error_box)]),
    };
    let mut detector = HeuristicDetector::new();
    let signal = detector
        .detect(&mut probe, ErrorKind::CaptchaError)
        .unwrap()
        .unwrap();
    assert_eq!(signal.outer_html.chars().count(), 500);
}

#[test]
fn text_mode_detection_matches_multilingual_patterns() {
    let mut detector = HeuristicDetector::new();
    let matched = detector.match_text(ErrorKind::CaptchaError, "Неверная капча");
    assert!(matched.is_some());
    assert!(detector.settings().captcha_wrong_enabled);

    let unmatched = detector.match_text(ErrorKind::CaptchaError, "everything is fine");
    assert!(unmatched.is_none());
}

#[test]
fn selector_validation_rejects_control_characters() {
    assert!(validate_selector("input#email").is_ok());
    assert!(validate_selector("   ").is_err());
    assert!(validate_selector("input\u{0000}").is_err());
    assert!(validate_selector(&"x".repeat(513)).is_err());
}
