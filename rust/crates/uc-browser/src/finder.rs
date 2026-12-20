//! Selector discovery over a live CDP page.
//!
//! The heuristic kernel (`uc-kernel`) walks its selector corpus through the
//! synchronous [`Probe`] trait. A CDP page is asynchronous, so this adapter
//! evaluates every candidate selector in one `Runtime.evaluate` call, builds the
//! resulting element table, and hands it to the kernel's finder — preserving the
//! corpus order, validation rules, and error-detection truncation exactly as the
//! Python/Selenium path does.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use uc_kernel::heuristics::{
    error_selectors_for, selectors_for, ErrorKind, FieldKind, HeuristicFinder, Probe,
    ProbedElement, SelectorCandidate,
};
use uc_kernel::KernelError;

use crate::cdp::CdpSession;
use crate::error::{BrowserError, BrowserResult};

/// Text captured from the page for error-pattern matching.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DetectedError {
    /// Pattern that matched.
    pub pattern: String,
    /// Truncated source text.
    pub text: String,
}

/// Synchronous probe backed by a pre-collected element table.
pub struct BrowserProbe {
    elements: HashMap<String, ProbedElement>,
}

impl BrowserProbe {
    /// Build a probe from captured elements.
    pub fn new(elements: Vec<ProbedElement>) -> Self {
        BrowserProbe {
            elements: elements
                .into_iter()
                .map(|element| (element.selector.clone(), element))
                .collect(),
        }
    }
}

impl Probe for BrowserProbe {
    fn query_css(&mut self, selector: &str) -> Result<Option<ProbedElement>, KernelError> {
        Ok(self.elements.get(selector).cloned())
    }
}

/// Capture the state of every `selectors` entry that currently resolves.
pub async fn snapshot(
    session: &mut CdpSession,
    selectors: &[String],
) -> BrowserResult<Vec<ProbedElement>> {
    if selectors.is_empty() {
        return Ok(Vec::new());
    }
    let selectors_json = serde_json::to_string(selectors)?;
    let script = format!(
        r#"(() => {{
  const selectors = {selectors_json};
  const observed = [];
  for (const selector of selectors) {{
    let element = null;
    try {{ element = document.querySelector(selector); }} catch (error) {{ element = null; }}
    if (!element) continue;
    const style = window.getComputedStyle(element);
    const rect = element.getBoundingClientRect();
    const visible = !!(element.offsetWidth || element.offsetHeight || rect.width || rect.height);
    observed.push({{
      selector: selector,
      displayed: visible && style.visibility !== 'hidden' && style.display !== 'none',
      enabled: !element.disabled,
      text: (element.innerText || element.textContent || '').slice(0, 300),
      tag: element.tagName || '',
      attributes: {{
        type: element.type || '',
        name: element.name || '',
        id: element.id || ''
      }},
      outer_html: (element.outerHTML || '').slice(0, 500)
    }});
  }}
  return observed;
}})()"#
    );

    let observed = session.evaluate(&script, false).await?;
    let array = observed.as_array().cloned().unwrap_or_default();
    let mut elements = Vec::with_capacity(array.len());
    for item in array {
        match serde_json::from_value::<ProbedElement>(item) {
            Ok(element) => elements.push(element),
            Err(error) => tracing::debug!("[Finder] skipping malformed element: {error}"),
        }
    }
    Ok(elements)
}

/// Resolve `field` against the live page using the heuristic corpus.
pub async fn find_field(
    session: &mut CdpSession,
    field: FieldKind,
) -> BrowserResult<Option<SelectorCandidate>> {
    let selectors: Vec<String> = selectors_for(field)
        .iter()
        .map(|selector| (*selector).to_string())
        .collect();
    if selectors.is_empty() {
        return Ok(None);
    }
    let elements = snapshot(session, &selectors).await?;
    let mut probe = BrowserProbe::new(elements);
    HeuristicFinder::new()
        .find_element(&mut probe, field)
        .map_err(|error| BrowserError::DevTools(format!("heuristic finder failed: {error}")))
}

/// Extract the page's visible text.
pub async fn page_text(session: &mut CdpSession) -> BrowserResult<String> {
    let text = session
        .evaluate(
            "document.body ? (document.body.innerText || document.body.textContent || '') : ''",
            false,
        )
        .await?;
    Ok(match text {
        Value::String(text) => text,
        other => other.to_string(),
    })
}

/// Match `kind` against the page text, returning the pattern and source text.
///
/// Also reports which error containers exist, mirroring the Python detector's
/// container scan without changing the text-only result contract.
pub async fn detect_error(
    session: &mut CdpSession,
    kind: ErrorKind,
) -> BrowserResult<Option<DetectedError>> {
    let text = page_text(session).await?;
    let finder = HeuristicFinder::new();
    let Some((pattern, matched)) = finder.detect_error_in_text(kind, &text) else {
        return Ok(None);
    };

    let containers: Vec<String> = error_selectors_for(kind)
        .iter()
        .map(|selector| (*selector).to_string())
        .collect();
    match snapshot(session, &containers).await {
        Ok(elements) => tracing::debug!(
            "[Finder] {} error container(s) visible for {} pattern '{}'",
            elements.iter().filter(|element| element.displayed).count(),
            kind.key(),
            pattern
        ),
        Err(error) => tracing::debug!("[Finder] container scan skipped: {error}"),
    }

    Ok(Some(DetectedError {
        pattern: pattern.to_string(),
        text: matched,
    }))
}

/// Typed probe used by tests and callers that already hold a DOM snapshot.
pub fn probe_from_json(snapshot: &str) -> BrowserResult<BrowserProbe> {
    let elements: Vec<ProbedElement> = serde_json::from_str(snapshot)?;
    Ok(BrowserProbe::new(elements))
}

/// Serialize an element table for logs and diagnostics.
pub fn elements_json(elements: &[ProbedElement]) -> BrowserResult<Value> {
    Ok(serde_json::to_value(elements)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::launch::LaunchOptions;
    use crate::process::launch;
    use std::time::Duration;

    const FORM: &str = "data:text/html,<title>finder</title>\
        <form>\
        <input type=\"email\" id=\"mail\" name=\"email\">\
        <input type=\"password\" id=\"secret\">\
        <button type=\"submit\">Sign in</button>\
        </form>\
        <div id=\"err\">Invalid email or password.</div>";

    #[tokio::test]
    async fn finds_fields_and_detects_errors_on_a_real_page() {
        let _browser_guard = crate::test_support::chrome_test_lock().await;
        let Some(binary) = uc_env::find_chrome_binary() else {
            eprintln!("Chrome not installed; skipping finder smoke test.");
            return;
        };
        let dir = tempfile::tempdir().expect("tempdir");
        let options = LaunchOptions::new(binary, dir.path().join("profile"))
            .with_headless(true)
            .with_start_url(FORM)
            .with_timeout(Duration::from_secs(60));

        let mut browser = launch(&options).await.expect("launch");
        browser
            .prune_tabs(None, Some("data:text/html"))
            .await
            .expect("prune");
        let mut session = CdpSession::attach(&browser, Some("data:text/html"))
            .await
            .expect("attach");
        session
            .wait_for_ready_state("complete", Duration::from_secs(30))
            .await
            .expect("ready");

        let email = find_field(&mut session, FieldKind::Email)
            .await
            .expect("email lookup")
            .expect("email field");
        assert!(
            email.element.attributes.get("type").map(String::as_str) == Some("email")
                || email.element.attributes.get("name").map(String::as_str) == Some("email"),
            "unexpected email candidate: {:?}",
            email
        );

        let password = find_field(&mut session, FieldKind::Password)
            .await
            .expect("password lookup")
            .expect("password field");
        assert_eq!(
            password.element.attributes.get("type").map(String::as_str),
            Some("password")
        );

        let submit = find_field(&mut session, FieldKind::Submit)
            .await
            .expect("submit lookup");
        assert!(submit.is_some(), "submit button should resolve");

        let detected = detect_error(&mut session, ErrorKind::InvalidCredentials)
            .await
            .expect("error detection")
            .expect("invalid credentials pattern");
        assert!(!detected.pattern.is_empty());
        assert!(detected.text.to_lowercase().contains("invalid"));

        let text = page_text(&mut session).await.expect("page text");
        assert!(text.contains("Invalid email"));

        browser.kill();
    }

    #[test]
    fn probe_from_json_feeds_the_finder() {
        let selector = selectors_for(FieldKind::Email)[0];
        let snapshot = serde_json::json!([{
            "selector": selector,
            "displayed": true,
            "enabled": true,
            "text": "",
            "tag": "INPUT",
            "attributes": {"type": "email"},
            "outer_html": "<input>"
        }])
        .to_string();
        let mut probe = probe_from_json(&snapshot).expect("probe");
        let mut finder = HeuristicFinder::new();
        let found = finder
            .find_element(&mut probe, FieldKind::Email)
            .expect("finder");
        assert_eq!(
            found.map(|candidate| candidate.selector).as_deref(),
            Some(selector)
        );
    }
}
