//! Third-tier selector discovery from the live DOM.
//!
//! Port of `engine/kernel/selector_discoverer.py`. The reference connects to a
//! running Chrome over its debugging socket, reads the form controls out of the
//! live DOM (not static HTML), scores them with a stability table, and escalates
//! to the AI client only when the heuristic pass cannot name both the username
//! and password fields.
//!
//! The socket plumbing is not repeated here: [`crate::cdp::CdpSession`] is the
//! session, and everything below takes the [`AutomationPage`] bound so the flow
//! is exercisable with a scripted page.

use std::future::Future;

use serde_json::{json, Value};

use crate::page::AutomationPage;

/// Stability rank of an `id` selector.
pub const RANK_ID: u32 = 100;
/// Stability rank of a `name` selector.
pub const RANK_NAME: u32 = 90;
/// Stability rank of a `data-testid` selector.
pub const RANK_DATA_TESTID: u32 = 85;
/// Stability rank of a `data-cy` selector.
pub const RANK_DATA_CY: u32 = 84;
/// Stability rank of a `data-qa` selector.
pub const RANK_DATA_QA: u32 = 83;
/// Stability rank of an `aria-label` selector.
pub const RANK_ARIA_LABEL: u32 = 70;
/// Stability rank of a class selector.
pub const RANK_CLASS: u32 = 40;
/// Stability rank of an XPath expression (never generated, listed for parity).
pub const RANK_XPATH: u32 = 10;

/// Minimum confidence to accept a discovered selector.
pub const MIN_CONFIDENCE: f64 = 0.65;

/// Length at which a hex-only token is certainly a hash.
pub const HASH_MIN_RUN: usize = 7;

/// Length at which a mixed letter/digit run is treated as generated.
pub const GENERATED_MIN_LEN: usize = 5;

/// Minimum length of a whole-token hex hash.
pub const HASH_MIN_TOKEN: usize = 6;

/// The reference regex, kept for reference.
///
/// It rejects any `-[a-z0-9]{5,}` suffix, so ordinary hyphenated classes such as
/// `form-input` and `btn-primary` are discarded, and it also rejects any
/// `_field`-style suffix. The port follows [`is_dynamic_value`] instead, which
/// only rejects runs that are actually generated; see the deviation note in
/// `rust/PARITY.md`.
pub const DYNAMIC_PATTERN: &str =
    r"(?:[a-f0-9]{6,}|_[a-z0-9]{4,}|-[a-z0-9]{5,}|__[a-zA-Z0-9]{4,})";

/// Keyword list that marks a typeless input as the login field.
pub const USERNAME_KEYWORDS: [&str; 5] = ["email", "user", "login", "account", "username"];

/// Button labels that mark the submit control.
pub const SUBMIT_LABELS: [&str; 5] = ["sign in", "log in", "login", "submit", "continue"];

/// The stability rank of a selector attribute.
pub fn stability_rank(attribute: &str) -> u32 {
    match attribute {
        "id" => RANK_ID,
        "name" => RANK_NAME,
        "data-testid" => RANK_DATA_TESTID,
        "data-cy" => RANK_DATA_CY,
        "data-qa" => RANK_DATA_QA,
        "aria-label" => RANK_ARIA_LABEL,
        "class" => RANK_CLASS,
        "xpath" => RANK_XPATH,
        _ => 0,
    }
}

/// Whether a class or id value looks auto-generated.
///
/// Generated names are hashes and hash-like suffixes: a hex run of at least 7
/// characters, a shorter hex run that mixes letters with digits, or a
/// hyphen/underscore segment of at least 5 characters that mixes letters with
/// digits (`css-1a2b3c`, `field_abc12`). Ordinary words are kept even when they
/// sit behind a separator, so `form-input`, `btn-primary`, and `form__field`
/// stay usable — the reference regex discarded those.
pub fn is_dynamic_value(value: &str) -> bool {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return false;
    }
    // A whole-token hash: hex-only, long enough to be generated.
    if is_hex_run(trimmed) && trimmed.chars().count() >= HASH_MIN_RUN {
        return true;
    }
    if is_hex_run(trimmed)
        && trimmed.chars().count() >= HASH_MIN_TOKEN
        && has_digit(trimmed)
        && has_letter(trimmed)
    {
        return true;
    }
    // A generated suffix after a separator mixes letters and digits.
    for (index, segment) in trimmed.split(['-', '_']).enumerate() {
        if index == 0 {
            continue;
        }
        let length = segment.chars().count();
        if length >= GENERATED_MIN_LEN && has_digit(segment) && has_letter(segment) {
            return true;
        }
        if length >= HASH_MIN_RUN && is_hex_run(segment) {
            return true;
        }
    }
    false
}

fn is_hex_run(run: &str) -> bool {
    run.chars().all(|character| character.is_ascii_hexdigit())
}

fn has_digit(run: &str) -> bool {
    run.chars().any(|character| character.is_ascii_digit())
}

fn has_letter(run: &str) -> bool {
    run.chars().any(|character| character.is_ascii_alphabetic())
}

/// One form control read out of the live DOM.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DomElement {
    /// Upper-case tag name.
    pub tag: String,
    /// `id` attribute.
    pub id: Option<String>,
    /// `name` attribute.
    pub name: Option<String>,
    /// `type` attribute.
    pub element_type: Option<String>,
    /// `placeholder` attribute.
    pub placeholder: Option<String>,
    /// `class` attribute.
    pub class_name: Option<String>,
    /// `aria-label` attribute.
    pub aria_label: Option<String>,
    /// `data-testid` attribute.
    pub data_test_id: Option<String>,
    /// `data-cy` attribute.
    pub data_cy: Option<String>,
    /// Whether the element has a layout box.
    pub visible: bool,
    /// `getBoundingClientRect()` serialised as the reference does.
    pub rect: Option<String>,
}

fn string_field(value: &Value, key: &str) -> Option<String> {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(str::to_string)
        .filter(|text| !text.is_empty())
}

impl DomElement {
    /// Read one element out of the extraction script's output.
    pub fn from_value(value: &Value) -> Option<Self> {
        let tag = value.get("tag").and_then(Value::as_str)?.to_uppercase();
        Some(DomElement {
            tag,
            id: string_field(value, "id"),
            name: string_field(value, "name"),
            element_type: string_field(value, "type"),
            placeholder: string_field(value, "placeholder"),
            class_name: string_field(value, "className"),
            aria_label: string_field(value, "ariaLabel"),
            data_test_id: string_field(value, "dataTestId"),
            data_cy: string_field(value, "dataCy"),
            visible: value
                .get("visible")
                .and_then(Value::as_bool)
                .unwrap_or(true),
            rect: string_field(value, "rect"),
        })
    }

    fn lower_type(&self) -> String {
        self.element_type
            .as_deref()
            .unwrap_or_default()
            .to_lowercase()
    }

    fn lower_tag(&self) -> String {
        if self.tag.is_empty() {
            "input".to_string()
        } else {
            self.tag.to_lowercase()
        }
    }
}

/// Selectors found for the three fields.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DiscoveredSelectors {
    /// Username or email input.
    pub username: String,
    /// Password input.
    pub password: String,
    /// Submit control.
    pub submit: String,
}

impl DiscoveredSelectors {
    /// Whether both login fields were identified, which the reference treats as
    /// sufficient without an AI call.
    pub fn is_confident(&self) -> bool {
        !self.username.is_empty() && !self.password.is_empty()
    }

    /// Whether any selector was found.
    pub fn has_any(&self) -> bool {
        !self.username.is_empty() || !self.password.is_empty() || !self.submit.is_empty()
    }

    /// Read the three keys out of an AI reply.
    pub fn from_value(value: &Value) -> Self {
        let read = |key: &str| {
            value
                .get(key)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string()
        };
        DiscoveredSelectors {
            username: read("username"),
            password: read("password"),
            submit: read("submit"),
        }
    }
}

/// JavaScript that reads every form control out of the live DOM.
pub const DOM_EXTRACTION_SCRIPT: &str = r#"
(function() {
    var results = [];
    var inputs = document.querySelectorAll('input, button, [role="button"], a[class*="btn"]');
    inputs.forEach(function(el) {
        results.push({
            tag: el.tagName,
            id: el.id || null,
            name: el.name || null,
            type: el.type || null,
            placeholder: el.placeholder || null,
            className: el.className || null,
            ariaLabel: el.getAttribute('aria-label') || null,
            dataTestId: el.getAttribute('data-testid') || null,
            dataCy: el.getAttribute('data-cy') || null,
            visible: el.offsetParent !== null,
            rect: JSON.stringify(el.getBoundingClientRect())
        });
    });
    return results;
})()
"#;

/// The highest-stability selector for one element, and its score.
pub fn best_selector(element: &DomElement) -> Option<(String, u32)> {
    if let Some(id) = &element.id {
        if !is_dynamic_value(id) {
            return Some((format!("#{id}"), RANK_ID));
        }
    }
    if let Some(test_id) = &element.data_test_id {
        return Some((format!("[data-testid='{test_id}']"), RANK_DATA_TESTID));
    }
    if let Some(cy) = &element.data_cy {
        return Some((format!("[data-cy='{cy}']"), RANK_DATA_CY));
    }
    if let Some(name) = &element.name {
        return Some((
            format!("{}[name='{name}']", element.lower_tag()),
            RANK_NAME,
        ));
    }
    if let Some(label) = &element.aria_label {
        return Some((
            format!("{}[aria-label='{label}']", element.lower_tag()),
            RANK_ARIA_LABEL,
        ));
    }
    if let Some(class_name) = &element.class_name {
        let stable: Vec<&str> = class_name
            .split_whitespace()
            .filter(|class| !is_dynamic_value(class))
            .collect();
        if let Some(first) = stable.first() {
            return Some((format!("{}.{first}", element.lower_tag()), RANK_CLASS));
        }
    }
    None
}

/// Classify and score every visible element.
pub fn heuristic_score(elements: &[DomElement]) -> DiscoveredSelectors {
    let mut username: Vec<(u32, String)> = Vec::new();
    let mut password: Vec<(u32, String)> = Vec::new();
    let mut submit: Vec<(u32, String)> = Vec::new();

    for element in elements {
        if !element.visible {
            continue;
        }
        let Some((selector, score)) = best_selector(element) else {
            continue;
        };
        let element_type = element.lower_type();
        match element.tag.as_str() {
            "INPUT" => {
                if element_type == "password" {
                    password.push((score, selector));
                } else if matches!(element_type.as_str(), "email" | "text" | "tel") {
                    username.push((score, selector));
                } else if element_type.is_empty() {
                    let haystack = format!(
                        "{} {}",
                        element.name.clone().unwrap_or_default().to_lowercase(),
                        element
                            .placeholder
                            .clone()
                            .unwrap_or_default()
                            .to_lowercase()
                    );
                    if USERNAME_KEYWORDS
                        .iter()
                        .any(|keyword| haystack.contains(keyword))
                    {
                        username.push((score, selector));
                    }
                }
            }
            "BUTTON" | "A" => {
                let label = element
                    .aria_label
                    .clone()
                    .unwrap_or_default()
                    .to_lowercase();
                if element_type == "submit"
                    || SUBMIT_LABELS.iter().any(|keyword| label.contains(keyword))
                {
                    submit.push((score, selector));
                }
            }
            _ => {}
        }
    }

    DiscoveredSelectors {
        username: best_of(&username),
        password: best_of(&password),
        submit: best_of(&submit),
    }
}

fn best_of(candidates: &[(u32, String)]) -> String {
    candidates
        .iter()
        .max_by_key(|(score, _)| *score)
        .map(|(_, selector)| selector.clone())
        .unwrap_or_default()
}

/// Read every form control from the page.
pub async fn extract_dom(page: &mut impl AutomationPage) -> Vec<DomElement> {
    match page.js(DOM_EXTRACTION_SCRIPT).await {
        Ok(Value::Array(items)) => items
            .iter()
            .filter_map(DomElement::from_value)
            .collect(),
        Ok(other) => serde_json::from_str::<Vec<Value>>(&other.to_string())
            .map(|items| items.iter().filter_map(DomElement::from_value).collect())
            .unwrap_or_default(),
        Err(error) => {
            tracing::warn!("[SelectorDiscoverer] DOM extraction failed: {error}");
            Vec::new()
        }
    }
}

/// The prompt sent to the AI tier.
///
/// The DOM snapshot is capped at 60 elements, matching the reference.
pub fn ai_prompt(target_url: &str, elements: &[DomElement]) -> String {
    let snapshot: Vec<Value> = elements
        .iter()
        .take(60)
        .map(|element| {
            json!({
                "tag": element.tag,
                "id": element.id,
                "name": element.name,
                "type": element.element_type,
                "placeholder": element.placeholder,
                "className": element.class_name,
                "ariaLabel": element.aria_label,
                "dataTestId": element.data_test_id,
                "dataCy": element.data_cy,
                "visible": element.visible,
                "rect": element.rect,
            })
        })
        .collect();
    let rendered = serde_json::to_string_pretty(&snapshot).unwrap_or_else(|_| "[]".to_string());
    format!(
        "You are analyzing a login form on {target_url}.\n\
         Here are the DOM elements extracted from the live page:\n{rendered}\n\n\
         Identify the best CSS selectors for:\n\
         1. The username / email input field\n\
         2. The password input field\n\
         3. The submit / sign-in button\n\n\
         Prefer stable selectors in this order: id > name > data-testid > aria-label > class.\n\
         Reject any selector with hash-like class names or numeric suffixes.\n\
         Return ONLY a JSON object with keys: username, password, submit.\n\
         Example: {{\"username\": \"input[name='email']\", \"password\": \"input[type='password']\", \"submit\": \"button[type='submit']\"}}"
    )
}

/// The AI tier, as the discoverer needs it.
pub trait SelectorAi {
    /// Send the prompt and return the parsed JSON reply.
    fn chat_json(&self, prompt: &str) -> impl Future<Output = Result<Value, String>> + Send;
}

/// Run the heuristic pass only, matching a reference caller with no AI client.
pub async fn discover_without_ai<P: AutomationPage>(
    page: &mut P,
) -> Option<DiscoveredSelectors> {
    let elements = extract_dom(page).await;
    if elements.is_empty() {
        tracing::warn!("[SelectorDiscoverer] DOM extraction returned no elements.");
        return None;
    }
    tracing::info!(
        "[SelectorDiscoverer] Extracted {} DOM elements.",
        elements.len()
    );
    let heuristic = heuristic_score(&elements);
    if heuristic.is_confident() {
        tracing::info!("[SelectorDiscoverer] Heuristic discovery sufficient.");
    } else {
        tracing::info!(
            "[SelectorDiscoverer] Discovery incomplete — returning best heuristic guess."
        );
    }
    heuristic.has_any().then_some(heuristic)
}

/// Run the full discovery flow: heuristic first, AI only when needed.
pub async fn discover<P: AutomationPage, A: SelectorAi>(
    page: &mut P,
    target_url: &str,
    ai: Option<&A>,
) -> Option<DiscoveredSelectors> {
    let elements = extract_dom(page).await;
    if elements.is_empty() {
        tracing::warn!("[SelectorDiscoverer] DOM extraction returned no elements.");
        return None;
    }
    tracing::info!(
        "[SelectorDiscoverer] Extracted {} DOM elements.",
        elements.len()
    );

    let heuristic = heuristic_score(&elements);
    if heuristic.is_confident() {
        tracing::info!("[SelectorDiscoverer] Heuristic discovery sufficient.");
        return Some(heuristic);
    }

    if let Some(ai) = ai {
        tracing::info!("[SelectorDiscoverer] Escalating to AI analysis...");
        let prompt = ai_prompt(target_url, &elements);
        match ai.chat_json(&prompt).await {
            Ok(reply) => {
                let selectors = DiscoveredSelectors::from_value(&reply);
                if selectors.has_any() {
                    tracing::info!("[SelectorDiscoverer] AI result: {selectors:?}");
                    return Some(selectors);
                }
                tracing::warn!("[SelectorDiscoverer] AI reply held no selectors.");
            }
            Err(error) => {
                tracing::warn!("[SelectorDiscoverer] AI discovery failed: {error}");
            }
        }
    }

    tracing::info!("[SelectorDiscoverer] Discovery incomplete — returning best heuristic guess.");
    heuristic.has_any().then_some(heuristic)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn element(tag: &str, element_type: Option<&str>) -> DomElement {
        DomElement {
            tag: tag.to_uppercase(),
            element_type: element_type.map(str::to_string),
            visible: true,
            ..DomElement::default()
        }
    }

    #[test]
    fn stability_ranks_match_the_reference_table() {
        assert_eq!(stability_rank("id"), 100);
        assert_eq!(stability_rank("name"), 90);
        assert_eq!(stability_rank("data-testid"), 85);
        assert_eq!(stability_rank("data-cy"), 84);
        assert_eq!(stability_rank("data-qa"), 83);
        assert_eq!(stability_rank("aria-label"), 70);
        assert_eq!(stability_rank("class"), 40);
        assert_eq!(stability_rank("xpath"), 10);
        assert_eq!(stability_rank("title"), 0);
    }

    #[test]
    fn dynamic_values_are_rejected() {
        assert!(is_dynamic_value("a3f9c1d2e4"));
        assert!(is_dynamic_value("8f3a2b1c"));
        assert!(is_dynamic_value("field_abc12"));
        assert!(is_dynamic_value("__modifier42"));
        assert!(is_dynamic_value("css-1a2b3c"));
        assert!(is_dynamic_value("input-9f2a1"));
    }

    #[test]
    fn ordinary_names_are_kept() {
        for value in [
            "email",
            "password",
            "login-form",
            "form-input",
            "btn-primary",
            "form__field",
            "decade",
            "loginbox",
        ] {
            assert!(
                !is_dynamic_value(value),
                "{value} is a readable name, not generated"
            );
        }
    }

    #[test]
    fn selector_precedence_follows_the_ranking() {
        let mut element = DomElement {
            tag: "INPUT".to_string(),
            id: Some("email".to_string()),
            name: Some("email".to_string()),
            class_name: Some("form-input".to_string()),
            visible: true,
            ..DomElement::default()
        };
        assert_eq!(
            best_selector(&element),
            Some(("#email".to_string(), RANK_ID))
        );

        element.id = Some("a3f9c1d2e4".to_string());
        assert_eq!(
            best_selector(&element),
            Some(("input[name='email']".to_string(), RANK_NAME))
        );

        element.data_test_id = Some("email".to_string());
        assert_eq!(
            best_selector(&element),
            Some(("[data-testid='email']".to_string(), RANK_DATA_TESTID))
        );

        element.data_test_id = None;
        element.data_cy = Some("email".to_string());
        assert_eq!(
            best_selector(&element),
            Some(("[data-cy='email']".to_string(), RANK_DATA_CY))
        );

        element.data_cy = None;
        element.name = None;
        element.aria_label = Some("Email address".to_string());
        assert_eq!(
            best_selector(&element),
            Some((
                "input[aria-label='Email address']".to_string(),
                RANK_ARIA_LABEL
            ))
        );

        element.aria_label = None;
        element.class_name = Some("loginbox".to_string());
        assert_eq!(
            best_selector(&element),
            Some(("input.loginbox".to_string(), RANK_CLASS))
        );

        // A hyphenated but readable class is usable; only generated runs are not.
        element.class_name = Some("form-input".to_string());
        assert_eq!(
            best_selector(&element),
            Some(("input.form-input".to_string(), RANK_CLASS))
        );

        element.class_name = Some("a3f9c1d2e4".to_string());
        assert_eq!(best_selector(&element), None);
    }

    #[test]
    fn classification_picks_the_best_candidate_per_field() {
        let mut email = element("input", Some("email"));
        email.id = Some("email".to_string());
        let mut weak_email = element("input", Some("text"));
        weak_email.class_name = Some("field".to_string());
        let mut password = element("input", Some("password"));
        password.name = Some("password".to_string());
        let mut submit = element("button", None);
        submit.id = Some("go".to_string());
        submit.aria_label = Some("Sign in".to_string());
        let mut hidden = element("input", Some("password"));
        hidden.id = Some("hidden".to_string());
        hidden.visible = false;

        let result = heuristic_score(&[
            weak_email.clone(),
            email.clone(),
            password.clone(),
            submit,
            hidden,
        ]);
        assert_eq!(result.username, "#email");
        assert_eq!(result.password, "input[name='password']");
        assert_eq!(result.submit, "#go");
        assert!(result.is_confident());
        assert!(result.has_any());
    }

    #[test]
    fn a_typeless_input_needs_a_login_keyword() {
        let mut hinted = element("input", None);
        hinted.placeholder = Some("Your username".to_string());
        hinted.name = Some("login".to_string());
        hinted.id = Some("u".to_string());

        let mut unrelated = element("input", None);
        unrelated.name = Some("search".to_string());
        unrelated.id = Some("s".to_string());
        unrelated.element_type = Some(String::new());

        let result = heuristic_score(&[hinted, unrelated]);
        assert_eq!(result.username, "#u");
        assert!(!result.is_confident());
    }

    #[test]
    fn sub_type_buttons_count_as_submit() {
        let mut button = element("button", Some("submit"));
        button.class_name = Some("primary".to_string());
        let result = heuristic_score(&[button]);
        assert_eq!(result.submit, "button.primary");
    }

    #[tokio::test]
    async fn extraction_reads_the_script_payload() {
        use crate::test_support::ScriptedPage;
        let mut page = ScriptedPage::new();
        page.push(json!([
            {"tag": "INPUT", "id": "email", "type": "email", "visible": true},
            {"tag": "BUTTON", "id": "go", "ariaLabel": "Sign in", "visible": true}
        ]));
        let elements = extract_dom(&mut page).await;
        assert_eq!(elements.len(), 2);
        assert_eq!(elements[0].tag, "INPUT");
        assert_eq!(elements[1].aria_label.as_deref(), Some("Sign in"));
    }

    #[tokio::test]
    async fn an_empty_extraction_reports_no_discovery() {
        use crate::test_support::ScriptedPage;
        let mut page = ScriptedPage::new();
        page.push(json!([]));
        assert_eq!(discover_without_ai(&mut page).await, None);
    }

    #[tokio::test]
    async fn a_confident_heuristic_result_skips_the_ai_tier() {
        struct FailingAi;
        impl SelectorAi for FailingAi {
            async fn chat_json(&self, _prompt: &str) -> Result<Value, String> {
                panic!("the AI tier must not run when the heuristic pass is confident");
            }
        }

        use crate::test_support::ScriptedPage;
        let mut page = ScriptedPage::new();
        page.push(json!([
            {"tag": "INPUT", "name": "email", "type": "email", "visible": true},
            {"tag": "INPUT", "name": "password", "type": "password", "visible": true}
        ]));
        let result = discover(&mut page, "https://app.test", Some(&FailingAi))
            .await
            .expect("selectors");
        assert_eq!(result.username, "input[name='email']");
        assert_eq!(result.password, "input[name='password']");
    }

    #[tokio::test]
    async fn an_unconfident_result_escalates_to_the_ai_tier() {
        struct RecordingAi;
        impl SelectorAi for RecordingAi {
            async fn chat_json(&self, prompt: &str) -> Result<Value, String> {
                assert!(prompt.contains("from the live page"));
                Ok(json!({"username": "#user", "password": "#pass", "submit": "#go"}))
            }
        }

        use crate::test_support::ScriptedPage;
        let mut page = ScriptedPage::new();
        page.push(json!([{"tag": "INPUT", "name": "password", "type": "password", "visible": true}]));
        let result = discover(&mut page, "https://app.test", Some(&RecordingAi))
            .await
            .expect("selectors");
        assert_eq!(result.username, "#user");
        assert_eq!(result.submit, "#go");
    }

    #[tokio::test]
    async fn a_failed_ai_tier_falls_back_to_the_heuristic_guess() {
        struct BrokenAi;
        impl SelectorAi for BrokenAi {
            async fn chat_json(&self, _prompt: &str) -> Result<Value, String> {
                Err("model unavailable".to_string())
            }
        }

        use crate::test_support::ScriptedPage;
        let mut page = ScriptedPage::new();
        page.push(json!([{"tag": "INPUT", "name": "password", "type": "password", "visible": true}]));
        let result = discover(&mut page, "https://app.test", Some(&BrokenAi))
            .await
            .expect("selectors");
        assert_eq!(result.password, "input[name='password']");
        assert!(result.username.is_empty());
    }

    #[test]
    fn the_prompt_caps_the_snapshot_at_sixty_elements() {
        let elements: Vec<DomElement> = (0..70)
            .map(|index| DomElement {
                tag: "INPUT".to_string(),
                id: Some(format!("field{index}")),
                visible: true,
                ..DomElement::default()
            })
            .collect();
        let prompt = ai_prompt("https://app.test", &elements);
        assert!(prompt.contains("field59"));
        assert!(!prompt.contains("field60"));
        assert!(prompt.contains("Return ONLY a JSON object"));
    }

    #[test]
    fn ai_replies_are_read_by_key_with_defaults() {
        let selectors = DiscoveredSelectors::from_value(&json!({"username": "#u"}));
        assert_eq!(selectors.username, "#u");
        assert!(selectors.password.is_empty());
        let empty = DiscoveredSelectors::from_value(&json!({}));
        assert!(!empty.has_any());
    }
}
