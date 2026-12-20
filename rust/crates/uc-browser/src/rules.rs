//! Workflow rule actions and lifecycle hooks.
//!
//! Port of `execute_rule_actions` and `trigger_lifecycle_hook`. A rule is one
//! `workflow_rule` field from the field sequence: an `actions` object holding
//! up to twenty independently enabled actions, and a `timing` object naming the
//! lifecycle hooks it should run on. Every action is best-effort, exactly like
//! the reference: a failure is logged and the next action still runs.

use std::future::Future;
use std::path::PathBuf;

use regex::Regex;
use serde_json::{json, Value};

use crate::keyboard_nav::{tab_and_enter_dismiss, KeyboardNavOptions};
use crate::page::{
    body_text, clear_value, click, cookie_count, current_url, dispatch_event, dispatch_mouse,
    document_title, element_attribute, element_text, page_source_length, parse_shortcut, press_key,
    set_value, type_text, AutomationPage, LogLevel, KEY_ENTER, KEY_TAB,
};

/// Largest slice of page text handed to the model, matching `text[:3000]`.
const PAGE_TEXT_LIMIT: usize = 3000;

/// Default model for the vision action.
const DEFAULT_VISION_MODEL: &str = "google/gemini-2.5-flash:free";

/// Default mock body for the intercept action.
const DEFAULT_MOCK_BODY: &str = "{\"status\":\"ok\"}";

/// Text model call used by the AI actions.
pub trait RuleAi {
    /// Send chat `messages` and return the assistant text.
    fn chat(
        &mut self,
        messages: Value,
        model: Option<&str>,
        max_tokens: u32,
        temperature: f64,
    ) -> impl Future<Output = Result<String, String>> + Send;
}

/// An AI client that reports itself unavailable, matching the reference's
/// behaviour when the OpenRouter integration has not been configured.
#[derive(Debug, Clone, Copy, Default)]
pub struct UnavailableAi;

impl RuleAi for UnavailableAi {
    async fn chat(
        &mut self,
        _messages: Value,
        _model: Option<&str>,
        _max_tokens: u32,
        _temperature: f64,
    ) -> Result<String, String> {
        Err("OpenRouter integration not available".to_string())
    }
}

/// A registered response mock from the intercept action.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NetMock {
    /// URL pattern.
    pub pattern: String,
    /// Status to reply with.
    pub status: u32,
    /// Base64 body.
    pub body_b64: String,
    /// Disarm after the first match.
    pub auto_disable: bool,
}

/// A registered abort rule from the intercept action.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NetAbort {
    /// URL pattern.
    pub pattern: String,
    /// Disarm after the first match.
    pub auto_disable: bool,
}

/// Values a rule carries between actions and back to the caller.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RuleContext {
    /// Account login.
    pub email: String,
    /// Account password.
    pub password: String,
    /// Latest vision result, also exposed as `{vision_result}`.
    pub vision_result: String,
    /// Latest value extracted from a second tab.
    pub tab_extract: String,
    /// Mock registered by the intercept action.
    pub net_mock: Option<NetMock>,
    /// Abort rule registered by the intercept action.
    pub net_abort: Option<NetAbort>,
}

impl RuleContext {
    /// A context for one account.
    pub fn new(email: impl Into<String>, password: impl Into<String>) -> Self {
        Self {
            email: email.into(),
            password: password.into(),
            ..Self::default()
        }
    }

    /// Resolve `{email}`, `{password}`, and `{vision_result}` placeholders.
    pub fn resolve(&self, text: &str) -> String {
        text.replace("{email}", &self.email)
            .replace("{password}", &self.password)
            .replace("{vision_result}", &self.vision_result)
    }
}

/// What a rule run produced.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RuleOutcome {
    /// The rule aborted early (vision keyword match).
    pub aborted: bool,
    /// Screenshot written by the vision action.
    pub vision_screenshot: Option<PathBuf>,
}

/// Run every enabled action of `rule` in the reference's fixed order.
pub async fn execute_rule_actions<P, A>(
    page: &mut P,
    ai: &mut A,
    rule: &Value,
    ctx: &mut RuleContext,
) -> RuleOutcome
where
    P: AutomationPage,
    A: RuleAi,
{
    let actions = rule.get("actions").cloned().unwrap_or(Value::Null);
    page.log(LogLevel::Info, "[Workflow Rule] Executing rule actions...");
    let mut outcome = RuleOutcome::default();

    basic_click(page, &actions).await;
    basic_capture(page, &actions).await;
    basic_type(page, &actions, ctx).await;
    basic_wait(page, &actions).await;
    security_captcha(page, &actions).await;
    security_fingerprint(page, &actions).await;
    security_antibot(page, &actions).await;
    kb_nav(page, &actions).await;
    session_store(page, &actions).await;
    session_cookies(page, &actions).await;
    session_refresh(page, &actions).await;
    logic_set(page, &actions, ctx).await;
    logic_dispatch(page, &actions).await;
    logic_js(page, &actions).await;
    ai_input(page, ai, &actions, ctx).await;
    if vision_act(page, ai, &actions, ctx, &mut outcome)
        .await
        .aborted
    {
        outcome.aborted = true;
        return outcome;
    }
    shadow_dom(page, &actions, ctx).await;
    net_intercept(page, &actions, ctx).await;
    multi_tab(page, &actions, ctx).await;
    navigate_to(page, &actions, ctx).await;
    send_shortcut(page, &actions).await;

    outcome
}

/// Run the rules whose `timing[hook]` is enabled and whose conditions match.
///
/// Returns the rules that ran, in field order.
pub async fn trigger_lifecycle_hook<P, A>(
    page: &mut P,
    ai: &mut A,
    rules: &[Value],
    hook: &str,
    ctx: &mut RuleContext,
) -> Vec<usize>
where
    P: AutomationPage,
    A: RuleAi,
{
    let mut executed = Vec::new();
    for (index, rule) in rules.iter().enumerate() {
        if rule.get("type").and_then(Value::as_str) != Some("workflow_rule") {
            continue;
        }
        let Some(timing) = rule.get("timing").and_then(|timing| timing.get(hook)) else {
            continue;
        };
        if !flag(timing, "enabled") {
            continue;
        }

        let pattern = text_field(timing, "pattern");
        if !pattern.is_empty() {
            let Ok(regex) = Regex::new(&pattern) else {
                continue;
            };
            let Ok(url) = current_url(page).await else {
                continue;
            };
            if !regex.is_match(&url) {
                continue;
            }
        }

        if hook == "after_capture" {
            let selector = text_field(timing, "selector");
            let expected = text_field(timing, "value");
            if !selector.is_empty() {
                let matched = match element_text(page, &selector).await {
                    Ok(Some(value)) => {
                        let value = value.trim().to_string();
                        value.contains(expected.trim()) || expected.trim().is_empty()
                    }
                    _ => false,
                };
                if !matched {
                    continue;
                }
            }
        }

        if hook == "after_condition" {
            let condition = text_field(timing, "if_val");
            if !condition.is_empty() {
                let evaluated = page
                    .js(&format!("return Boolean({condition});"))
                    .await
                    .unwrap_or(Value::Bool(false));
                if evaluated != Value::Bool(true) {
                    continue;
                }
            }
        }

        page.log(
            LogLevel::Info,
            &format!("[Lifecycle Hook] '{hook}' triggered a rule match!"),
        );
        execute_rule_actions(page, ai, rule, ctx).await;
        executed.push(index);
    }
    executed
}

fn action<'a>(actions: &'a Value, key: &str) -> &'a Value {
    actions.get(key).unwrap_or(&Value::Null)
}

fn flag(node: &Value, key: &str) -> bool {
    node.get(key)
        .map(|value| match value {
            Value::Bool(value) => *value,
            Value::Number(number) => number.as_i64().unwrap_or(0) != 0,
            Value::String(text) => text.eq_ignore_ascii_case("true"),
            _ => false,
        })
        .unwrap_or(false)
}

fn text_field(node: &Value, key: &str) -> String {
    match node.get(key) {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Number(number)) => number.to_string(),
        Some(Value::Bool(value)) => value.to_string(),
        _ => String::new(),
    }
}

fn text_or(node: &Value, key: &str, default: &str) -> String {
    match node.get(key) {
        Some(Value::String(text)) if !text.is_empty() => text.clone(),
        _ => default.to_string(),
    }
}

fn int_field(node: &Value, key: &str, default: i64) -> i64 {
    match node.get(key) {
        Some(Value::Number(number)) => number.as_i64().unwrap_or(default),
        Some(Value::String(text)) => text.trim().parse().unwrap_or(default),
        _ => default,
    }
}

fn float_field(node: &Value, key: &str, default: f64) -> f64 {
    match node.get(key) {
        Some(Value::Number(number)) => number.as_f64().unwrap_or(default),
        Some(Value::String(text)) => text.trim().parse().unwrap_or(default),
        _ => default,
    }
}

fn bool_field(node: &Value, key: &str, default: bool) -> bool {
    match node.get(key) {
        Some(Value::Bool(value)) => *value,
        Some(Value::Number(number)) => number.as_i64().unwrap_or(0) != 0,
        Some(Value::String(text)) => text.eq_ignore_ascii_case("true"),
        _ => default,
    }
}

async fn basic_click(page: &mut impl AutomationPage, actions: &Value) {
    let action = action(actions, "basic_click");
    let selector = text_field(action, "selector");
    if !flag(action, "enabled") || selector.is_empty() {
        return;
    }
    let mode = text_or(action, "type", "Left");
    page.log(
        LogLevel::Info,
        &format!("[Action] Clicking element '{selector}' (Mode: {mode})..."),
    );
    let performed = match mode.as_str() {
        "Left" => click(page, &selector).await.unwrap_or(false),
        "Right" => dispatch_mouse(page, &selector, "contextmenu")
            .await
            .unwrap_or(false),
        "Double Left" => dispatch_mouse(page, &selector, "dblclick")
            .await
            .unwrap_or(false),
        "Press Enter" => {
            let focused = crate::page::focus(page, &selector).await.unwrap_or(false);
            if focused {
                press_key(page, KEY_ENTER, 0).await.is_ok()
            } else {
                false
            }
        }
        "Press Tab" => {
            let focused = crate::page::focus(page, &selector).await.unwrap_or(false);
            if focused {
                press_key(page, KEY_TAB, 0).await.is_ok()
            } else {
                false
            }
        }
        _ => false,
    };
    if !performed {
        let fallback = click(page, &selector).await.unwrap_or(false);
        if !fallback {
            page.log(
                LogLevel::Warning,
                &format!(
                    "[Action] Click action failed for '{selector}'; JS fallback did not land."
                ),
            );
        }
    }
}

async fn basic_capture(page: &mut impl AutomationPage, actions: &Value) {
    let action = action(actions, "basic_capture");
    if !flag(action, "enabled") {
        return;
    }
    let selector = text_field(action, "selector");
    let mode = text_or(action, "mode", "Text Content");
    page.log(
        LogLevel::Info,
        &format!("[Action] Capturing data from '{selector}' (Mode: {mode})..."),
    );
    if mode == "Full HTML" {
        let length = page_source_length(page).await.unwrap_or(0);
        page.log(
            LogLevel::Info,
            &format!("[Capture Result] Page Source Length: {length}"),
        );
        return;
    }
    if selector.is_empty() {
        return;
    }
    let captured = match mode.as_str() {
        "Text Content" => match element_text(page, &selector).await {
            Ok(Some(text)) => text,
            _ => element_attribute(page, &selector, "textContent")
                .await
                .ok()
                .flatten()
                .unwrap_or_default(),
        },
        "Input Value" => element_attribute(page, &selector, "value")
            .await
            .ok()
            .flatten()
            .unwrap_or_default(),
        "Attribute Value" => {
            let mut value = None;
            for attribute in ["href", "src", "class"] {
                if let Ok(Some(found)) = element_attribute(page, &selector, attribute).await {
                    value = Some(found);
                    break;
                }
            }
            value.unwrap_or_default()
        }
        _ => String::new(),
    };
    page.log(
        LogLevel::Info,
        &format!("[Capture Result] Element '{selector}' value: {captured}"),
    );
}

async fn basic_type(page: &mut impl AutomationPage, actions: &Value, ctx: &RuleContext) {
    let action = action(actions, "basic_type");
    let selector = text_field(action, "selector");
    if !flag(action, "enabled") || selector.is_empty() {
        return;
    }
    let value = ctx.resolve(&text_field(action, "value"));
    page.log(
        LogLevel::Info,
        &format!("[Action] Typing into '{selector}'..."),
    );
    let _ = clear_value(page, &selector).await;
    if type_text(page, &selector, &value).await.unwrap_or(false) {
        return;
    }
    let _ = set_value(page, &selector, &value).await;
}

async fn basic_wait(page: &mut impl AutomationPage, actions: &Value) {
    let action = action(actions, "basic_wait");
    if !flag(action, "enabled") {
        return;
    }
    let milliseconds = int_field(action, "ms", 500).max(0) as u64;
    page.log(
        LogLevel::Info,
        &format!("[Action] Waiting for {milliseconds}ms..."),
    );
    page.pause(milliseconds).await;
}

async fn security_captcha(page: &mut impl AutomationPage, actions: &Value) {
    let action = action(actions, "security_captcha");
    if !flag(action, "enabled") {
        return;
    }
    let service = text_or(action, "service", "ai_captcha");
    page.log(
        LogLevel::Info,
        &format!("[Action] CAPTCHA Override active via {service}..."),
    );
}

async fn security_fingerprint(page: &mut impl AutomationPage, actions: &Value) {
    let action = action(actions, "security_fingerprint");
    if !flag(action, "enabled") {
        return;
    }
    page.log(
        LogLevel::Info,
        "[Action] Validating fingerprint anti-detection spoof...",
    );
}

async fn security_antibot(page: &mut impl AutomationPage, actions: &Value) {
    let action = action(actions, "security_antibot");
    if !flag(action, "enabled") {
        return;
    }
    page.log(
        LogLevel::Info,
        "[Action] Injecting modern anti-detection properties...",
    );
    const SCRIPT: &str = r#"(function() {
        Object.defineProperty(navigator, 'webdriver', {get: () => undefined});
        window.chrome = { runtime: {} };
        Object.defineProperty(navigator, 'plugins', {get: () => [1, 2, 3]});
    })()"#;
    let _ = page.js(SCRIPT).await;
}

async fn kb_nav(page: &mut impl AutomationPage, actions: &Value) {
    let action = action(actions, "kb_nav");
    if !flag(action, "enabled") {
        return;
    }
    page.log(
        LogLevel::Warning,
        "[Action] Keyboard Navigation (Last Resort) activated via Workflow Rule...",
    );
    let options = KeyboardNavOptions {
        max_tabs: int_field(action, "max_tabs", 15).max(0) as usize,
        pause_ms: int_field(action, "pause_ms", 120).max(0) as u64,
        arrow_keys: bool_field(action, "arrow_keys", true),
        esc_first: bool_field(action, "esc_first", true),
    };
    tab_and_enter_dismiss(page, options).await;
}

async fn session_store(page: &mut impl AutomationPage, actions: &Value) {
    let action = action(actions, "session_store");
    if !flag(action, "enabled") {
        return;
    }
    let kind = text_or(action, "type", "Cookies");
    page.log(
        LogLevel::Info,
        &format!("[Action] Storing session data ({kind})..."),
    );
    if kind == "Cookies" {
        let count = cookie_count(page).await.unwrap_or(0);
        page.log(
            LogLevel::Info,
            &format!("[Session Cookies]: {count} cookies active."),
        );
    }
}

async fn session_cookies(page: &mut impl AutomationPage, actions: &Value) {
    let action = action(actions, "session_cookies");
    let code = text_field(action, "code");
    if !flag(action, "enabled") || code.is_empty() {
        return;
    }
    page.log(
        LogLevel::Info,
        "[Action] Running Cookie/Headers manipulation script...",
    );
    if let Err(error) = page.js(&code).await {
        page.log(LogLevel::Error, &format!("[Session Cookies Error] {error}"));
    }
}

async fn session_refresh(page: &mut impl AutomationPage, actions: &Value) {
    let action = action(actions, "session_refresh");
    if !flag(action, "enabled") {
        return;
    }
    let target = text_or(action, "target", "Refresh Page");
    page.log(
        LogLevel::Info,
        &format!("[Action] Navigation Action: {target}"),
    );
    if target == "Refresh Page" {
        let _ = page.js("return location.reload(), true;").await;
        return;
    }
    let selector = text_field(action, "selector");
    if !selector.is_empty() {
        let script = format!(
            "(() => {{ const el = document.querySelector({}); if (!el) return false; el.contentWindow.location.reload(); return true; }})()",
            crate::page::js_string(&selector)
        );
        let _ = page.js(&script).await;
    }
}

async fn logic_set(page: &mut impl AutomationPage, actions: &Value, ctx: &RuleContext) {
    let action = action(actions, "logic_set");
    let selector = text_field(action, "selector");
    if !flag(action, "enabled") || selector.is_empty() {
        return;
    }
    let value = ctx.resolve(&text_field(action, "value"));
    page.log(
        LogLevel::Info,
        &format!("[Action] Logic: Setting value of '{selector}' to '{value}'..."),
    );
    let _ = set_value(page, &selector, &value).await;
}

async fn logic_dispatch(page: &mut impl AutomationPage, actions: &Value) {
    let action = action(actions, "logic_dispatch");
    let selector = text_field(action, "selector");
    if !flag(action, "enabled") || selector.is_empty() {
        return;
    }
    let event = text_or(action, "event", "click");
    page.log(
        LogLevel::Info,
        &format!("[Action] Logic: Dispatching event '{event}' on '{selector}'..."),
    );
    let _ = dispatch_event(page, &selector, &event).await;
}

async fn logic_js(page: &mut impl AutomationPage, actions: &Value) {
    let action = action(actions, "logic_js");
    let code = text_field(action, "code");
    if !flag(action, "enabled") || code.is_empty() {
        return;
    }
    page.log(
        LogLevel::Info,
        "[Action] Logic: Evaluating custom JavaScript...",
    );
    match page.js(&code).await {
        Ok(value) if !value.is_null() && value != Value::Bool(false) => {
            page.log(LogLevel::Info, &format!("[JS Return] {value}"));
        }
        Ok(_) => {}
        Err(error) => page.log(LogLevel::Error, &format!("[JS Execution Error] {error}")),
    }
}

async fn ai_input<P, A>(page: &mut P, ai: &mut A, actions: &Value, ctx: &RuleContext)
where
    P: AutomationPage,
    A: RuleAi,
{
    let action = action(actions, "ai_input");
    let selector = text_field(action, "selector");
    if !flag(action, "enabled") || selector.is_empty() {
        return;
    }
    let system_prompt = text_or(action, "sys_prompt", "Answer concisely.");
    let user_prompt = text_field(action, "user_prompt");
    let model_override = text_field(action, "model");
    let clear_first = bool_field(action, "clear_first", true);
    let human_typing = bool_field(action, "human_typing", false);
    let max_tokens = int_field(action, "max_tokens", 120).max(0) as u32;
    let temperature = float_field(action, "temperature", 0.7);
    page.log(
        LogLevel::Info,
        &format!("[Action 14] AI Response as Input → '{selector}'..."),
    );

    let page_text = body_text(page)
        .await
        .unwrap_or_default()
        .chars()
        .take(PAGE_TEXT_LIMIT)
        .collect::<String>();
    let title = document_title(page).await.unwrap_or_default();
    let url = current_url(page).await.unwrap_or_default();
    let resolved = user_prompt
        .replace("{email}", &ctx.email)
        .replace("{password}", &ctx.password)
        .replace("{page_text}", &page_text)
        .replace("{page_title}", &title)
        .replace("{current_url}", &url);

    let messages = json!([
        {"role": "system", "content": system_prompt},
        {"role": "user", "content": resolved},
    ]);
    let model = (!model_override.is_empty()).then_some(model_override.as_str());
    let response = match ai.chat(messages, model, max_tokens, temperature).await {
        Ok(response) => response,
        Err(error) => {
            page.log(
                LogLevel::Warning,
                &format!("[Action 14] AI call error: {error}"),
            );
            return;
        }
    };
    let response = response.trim().to_string();
    if response.is_empty() {
        return;
    }
    let preview: String = response.chars().take(200).collect();
    page.log(
        LogLevel::Info,
        &format!("[Action 14] AI responded: {preview}"),
    );
    if !crate::page::element_exists(page, &selector)
        .await
        .unwrap_or(false)
    {
        page.log(
            LogLevel::Warning,
            &format!("[Action 14] Target selector '{selector}' not found."),
        );
        return;
    }
    if clear_first {
        let _ = clear_value(page, &selector).await;
    }
    if human_typing {
        crate::page::focus(page, &selector).await.ok();
        for character in response.chars() {
            let _ = page
                .cdp("Input.insertText", json!({"text": character.to_string()}))
                .await;
            let pause = 40 + (rand_u64() % 141);
            page.pause(pause).await;
        }
    } else if !type_text(page, &selector, &response).await.unwrap_or(false) {
        let _ = set_value(page, &selector, &response).await;
    }
    page.log(
        LogLevel::Info,
        &format!("[Action 14] Typed AI response into '{selector}'."),
    );
}

async fn vision_act<P, A>(
    page: &mut P,
    ai: &mut A,
    actions: &Value,
    ctx: &mut RuleContext,
    outcome: &mut RuleOutcome,
) -> RuleOutcome
where
    P: AutomationPage,
    A: RuleAi,
{
    let action = action(actions, "vision_act");
    if !flag(action, "enabled") {
        return RuleOutcome::default();
    }
    let prompt = text_or(action, "prompt", "Describe what you see on the page.");
    let on_response = text_or(action, "on_response", "Log Only");
    let target_selector = text_field(action, "selector");
    let abort_keyword = text_or(action, "abort_keyword", "FAIL").to_lowercase();
    let model = text_or(action, "model", DEFAULT_VISION_MODEL);
    let save_screenshot = bool_field(action, "save_screenshot", false);
    let preview: String = prompt.chars().take(80).collect();
    page.log(
        LogLevel::Info,
        &format!("[Action 15] Vision analysis — prompt: '{preview}...'"),
    );

    let png = match page.screenshot_png().await {
        Ok(png) => png,
        Err(error) => {
            page.log(
                LogLevel::Error,
                &format!("[Action 15] Unhandled error: {error}"),
            );
            return RuleOutcome::default();
        }
    };
    let encoded = crate::page::base64_encode(&png);
    if save_screenshot {
        let stamp = timestamp();
        let path = std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join("output")
            .join(format!("vision_shot_{stamp}.png"));
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if std::fs::write(&path, &png).is_ok() {
            page.log(
                LogLevel::Info,
                &format!("[Action 15] Screenshot saved → {}", path.display()),
            );
            outcome.vision_screenshot = Some(path);
        }
    }

    let messages = json!([{
        "role": "user",
        "content": [
            {"type": "image_url", "image_url": {"url": format!("data:image/png;base64,{encoded}")}},
            {"type": "text", "text": prompt},
        ]
    }]);
    let response = match ai.chat(messages, Some(&model), 300, 0.2).await {
        Ok(response) => response.trim().to_string(),
        Err(error) => {
            page.log(
                LogLevel::Warning,
                &format!("[Action 15] Vision call error: {error}"),
            );
            return RuleOutcome::default();
        }
    };
    if response.is_empty() {
        return RuleOutcome::default();
    }
    let preview: String = response.chars().take(300).collect();
    page.log(
        LogLevel::Info,
        &format!("[Action 15] Vision response: {preview}"),
    );
    ctx.vision_result = response.clone();

    match on_response.as_str() {
        "Type into Selector" => {
            if !target_selector.is_empty() {
                let _ = clear_value(page, &target_selector).await;
                if !type_text(page, &target_selector, &response)
                    .await
                    .unwrap_or(false)
                {
                    let _ = set_value(page, &target_selector, &response).await;
                }
                page.log(
                    LogLevel::Info,
                    &format!("[Action 15] Typed vision response into '{target_selector}'."),
                );
            }
        }
        "Abort if contains" => {
            if response.to_lowercase().contains(&abort_keyword) {
                page.log(
                    LogLevel::Error,
                    &format!(
                        "[Action 15] Abort keyword '{abort_keyword}' found in vision response — aborting rule."
                    ),
                );
                return RuleOutcome {
                    aborted: true,
                    ..RuleOutcome::default()
                };
            }
        }
        "Store to {vision_result}" => page.log(
            LogLevel::Info,
            "[Action 15] Vision result stored as {vision_result} for downstream actions.",
        ),
        _ => {}
    }
    RuleOutcome::default()
}

async fn shadow_dom(page: &mut impl AutomationPage, actions: &Value, ctx: &RuleContext) {
    let action = action(actions, "shadow_dom");
    let chain = text_field(action, "chain");
    if !flag(action, "enabled") || chain.is_empty() {
        return;
    }
    let operation = text_or(action, "operation", "Click");
    let value = ctx.resolve(&text_field(action, "value"));
    let wait_visible = bool_field(action, "wait_visible", true);
    let scroll_into = bool_field(action, "scroll_into_view", true);
    page.log(
        LogLevel::Warning,
        &format!("[Action 16] Shadow DOM Piercing — chain: '{chain}', op: {operation}"),
    );

    let segments: Vec<String> = chain
        .split(">>>")
        .map(|segment| segment.trim().to_string())
        .collect();
    let segments_json = serde_json::to_string(&segments).unwrap_or_else(|_| "[]".to_string());
    let pierce = format!(
        r#"(function() {{
    var segments = {segments_json};
    var el = document;
    for (var i = 0; i < segments.length; i++) {{
        var root = (i === 0) ? document : el.shadowRoot;
        if (!root) {{ return null; }}
        el = root.querySelector(segments[i]);
        if (!el) {{ return null; }}
    }}
    if ({wait_visible}) {{ el.scrollIntoView && el.scrollIntoView({{block:'nearest'}}); }}
    window.__ucShadowTarget = el;
    return true;
}})()"#
    );
    let found = matches!(page.js(&pierce).await, Ok(Value::Bool(true)));
    if !found {
        page.log(
            LogLevel::Warning,
            &format!("[Action 16] Shadow element not found for chain: '{chain}'"),
        );
        return;
    }
    if scroll_into {
        let _ = page
            .js("(() => { const el = window.__ucShadowTarget; if (!el) return false; el.scrollIntoView({block:'center'}); return true; })()")
            .await;
        page.pause(150).await;
    }
    let script = match operation.as_str() {
        "Click" => "(() => { const el = window.__ucShadowTarget; if (!el) return false; el.click(); return true; })()".to_string(),
        "Type Text" => format!(
            "(() => {{ const el = window.__ucShadowTarget; if (!el) return false; el.value = {}; el.dispatchEvent(new Event('input', {{bubbles:true}})); el.dispatchEvent(new Event('change', {{bubbles:true}})); return true; }})()",
            crate::page::js_string(&value)
        ),
        "Get Value" => "(() => { const el = window.__ucShadowTarget; if (!el) return null; return String(el.value || el.textContent || ''); })()".to_string(),
        "Clear" => "(() => { const el = window.__ucShadowTarget; if (!el) return false; el.value=''; el.dispatchEvent(new Event('input',{bubbles:true})); return true; })()".to_string(),
        "Scroll Into View" => "(() => { const el = window.__ucShadowTarget; if (!el) return false; el.scrollIntoView({block:'center'}); return true; })()".to_string(),
        "Focus" => "(() => { const el = window.__ucShadowTarget; if (!el) return false; el.focus(); return true; })()".to_string(),
        "Blur" => "(() => { const el = window.__ucShadowTarget; if (!el) return false; el.blur(); return true; })()".to_string(),
        _ => return,
    };
    match page.js(&script).await {
        Ok(value) => {
            let message = match operation.as_str() {
                "Click" => "[Action 16] Clicked shadow element.".to_string(),
                "Type Text" => "[Action 16] Typed into shadow element.".to_string(),
                "Get Value" => format!("[Action 16] Shadow element value: {value}"),
                "Clear" => "[Action 16] Cleared shadow element.".to_string(),
                "Scroll Into View" => "[Action 16] Scrolled shadow element into view.".to_string(),
                "Focus" => "[Action 16] Focused shadow element.".to_string(),
                "Blur" => "[Action 16] Blurred shadow element.".to_string(),
                _ => String::new(),
            };
            page.log(LogLevel::Info, &message);
        }
        Err(error) => page.log(
            LogLevel::Error,
            &format!("[Action 16] Shadow DOM error: {error}"),
        ),
    }
}

async fn net_intercept(page: &mut impl AutomationPage, actions: &Value, ctx: &mut RuleContext) {
    let action = action(actions, "net_intercept");
    if !flag(action, "enabled") {
        return;
    }
    let mode = text_or(action, "mode", "Log Requests");
    let pattern = text_field(action, "pattern");
    let mock_status = int_field(action, "mock_status", 200).max(0) as u32;
    let mock_body = text_or(action, "mock_body", DEFAULT_MOCK_BODY);
    let auto_disable = bool_field(action, "auto_disable", false);
    let log_body = bool_field(action, "log_body", true);
    page.log(
        LogLevel::Error,
        &format!("[Action 17] Network Intercept — mode: {mode}, pattern: '{pattern}'"),
    );

    let result = match mode.as_str() {
        "Log Requests" => {
            let enable = page.cdp("Network.enable", json!({})).await;
            if let Err(error) = enable {
                Err(error)
            } else {
                match page
                    .js("return performance.getEntriesByType('resource').map(function(e){ return {name: e.name, duration: e.duration.toFixed(0), size: e.transferSize}; });")
                    .await
                {
                    Ok(Value::Array(entries)) => {
                        let matcher = if pattern.is_empty() {
                            None
                        } else {
                            Regex::new(&pattern).ok()
                        };
                        let matched: Vec<Value> = entries
                            .into_iter()
                            .filter(|entry| match &matcher {
                                Some(regex) => entry
                                    .get("name")
                                    .and_then(Value::as_str)
                                    .map(|name| regex.is_match(name))
                                    .unwrap_or(false),
                                None => true,
                            })
                            .collect();
                        for entry in matched.iter().take(20) {
                            let name = entry
                                .get("name")
                                .and_then(Value::as_str)
                                .unwrap_or_default();
                            let name: String = name.chars().take(120).collect();
                            let duration = entry
                                .get("duration")
                                .map(|value| value.to_string())
                                .unwrap_or_default();
                            let size = entry
                                .get("size")
                                .map(|value| value.to_string())
                                .unwrap_or_default();
                            page.log(
                                LogLevel::Info,
                                &format!("[Action 17] Network: {name} ({duration}ms, {size}B)"),
                            );
                        }
                        if log_body {
                            page.log(
                                LogLevel::Info,
                                &format!("[Action 17] Total matched requests: {}", matched.len()),
                            );
                        }
                        Ok(())
                    }
                    Ok(_) => Ok(()),
                    Err(error) => Err(error),
                }
            }
        }
        "Block URL" => {
            let enable = page.cdp("Network.enable", json!({})).await;
            match enable {
                Err(error) => Err(error),
                Ok(_) if pattern.is_empty() => Ok(()),
                Ok(_) => {
                    let block = page
                        .cdp(
                            "Network.setBlockedURLs",
                            json!({"urls": [format!("*{pattern}*")]}),
                        )
                        .await;
                    match block {
                        Ok(_) => {
                            page.log(
                                LogLevel::Info,
                                &format!("[Action 17] Blocking URLs matching: '{pattern}'"),
                            );
                            Ok(())
                        }
                        Err(error) => Err(error),
                    }
                }
            }
        }
        "Mock Response" => {
            let armed = page
                .cdp(
                    "Fetch.enable",
                    json!({"patterns": [{"urlPattern": format!("*{pattern}*")}]}),
                )
                .await;
            match armed {
                Ok(_) => {
                    page.log(
                        LogLevel::Info,
                        &format!(
                            "[Action 17] Mock intercept armed for: '{pattern}' → HTTP {mock_status}"
                        ),
                    );
                    ctx.net_mock = Some(NetMock {
                        pattern,
                        status: mock_status,
                        body_b64: crate::page::base64_encode(mock_body.as_bytes()),
                        auto_disable,
                    });
                    Ok(())
                }
                Err(error) => Err(error),
            }
        }
        "Abort Request" => {
            let armed = page
                .cdp(
                    "Fetch.enable",
                    json!({"patterns": [{"urlPattern": format!("*{pattern}*")}]}),
                )
                .await;
            match armed {
                Ok(_) => {
                    page.log(
                        LogLevel::Info,
                        &format!("[Action 17] Abort intercept armed for: '{pattern}'"),
                    );
                    ctx.net_abort = Some(NetAbort {
                        pattern,
                        auto_disable,
                    });
                    Ok(())
                }
                Err(error) => Err(error),
            }
        }
        _ => Ok(()),
    };
    if let Err(error) = result {
        page.log(
            LogLevel::Error,
            &format!("[Action 17] Network intercept error: {error}"),
        );
    }
}

async fn multi_tab(page: &mut impl AutomationPage, actions: &Value, ctx: &mut RuleContext) {
    let action = action(actions, "multi_tab");
    let raw_url = text_field(action, "url");
    if !flag(action, "enabled") || raw_url.is_empty() {
        return;
    }
    let tab_url = ctx.resolve(&raw_url);
    let wait_selector = text_field(action, "wait_selector");
    let extract_selector = text_field(action, "extract_selector");
    let target_selector = text_field(action, "target_selector");
    let timeout = int_field(action, "timeout", 20).max(0) as u64;
    let close_after = bool_field(action, "close_after", true);
    let extract_attribute = text_or(action, "extract_attr", "text");
    let extract_regex = text_field(action, "extract_regex");
    let preview: String = tab_url.chars().take(80).collect();
    page.log(
        LogLevel::Info,
        &format!("[Action 18] Multi-Tab Orchestrator → opening: {preview}"),
    );

    let original = current_target_id(page).await;
    let opened = page
        .js(&format!(
            "window.open({}, '_blank'); return true;",
            crate::page::js_string(&tab_url)
        ))
        .await;
    if opened.is_err() {
        page.log(
            LogLevel::Error,
            "[Action 18] Multi-tab error: window.open was rejected",
        );
        return;
    }
    page.pause(1000).await;

    let targets = page_targets(page).await;
    let current = original.clone().unwrap_or_default();
    let new_target = targets
        .iter()
        .rev()
        .find(|target| **target != current)
        .cloned();
    let Some(new_target) = new_target else {
        page.log(LogLevel::Warning, "[Action 18] No new tab handle found.");
        return;
    };

    let mut error: Option<String> = None;
    if let Err(message) = focus_target(page, &new_target).await {
        error = Some(message);
    } else {
        page.log(
            LogLevel::Info,
            &format!(
                "[Action 18] Switched to new tab. Waiting for '{wait_selector}' (timeout={timeout}s)..."
            ),
        );
        if wait_selector.is_empty() {
            page.pause(timeout.min(5) * 1000).await;
        } else {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(timeout);
            let mut found = false;
            while std::time::Instant::now() < deadline {
                if crate::page::element_exists(page, &wait_selector)
                    .await
                    .unwrap_or(false)
                {
                    found = true;
                    break;
                }
                page.pause(250).await;
            }
            if found {
                page.log(
                    LogLevel::Info,
                    &format!("[Action 18] Wait selector found: '{wait_selector}'"),
                );
            } else {
                page.log(
                    LogLevel::Warning,
                    &format!("[Action 18] Timed out waiting for '{wait_selector}' in new tab."),
                );
            }
        }

        let mut extracted = String::new();
        if !extract_selector.is_empty() {
            let raw = match extract_attribute.as_str() {
                "text" => match element_text(page, &extract_selector).await {
                    Ok(Some(text)) => text,
                    _ => element_attribute(page, &extract_selector, "textContent")
                        .await
                        .ok()
                        .flatten()
                        .unwrap_or_default(),
                },
                other => element_attribute(page, &extract_selector, other)
                    .await
                    .ok()
                    .flatten()
                    .unwrap_or_default(),
            };
            if !raw.is_empty() {
                extracted = match Regex::new(&extract_regex) {
                    Ok(regex) if !extract_regex.is_empty() => match regex.captures(&raw) {
                        Some(captures) => captures
                            .get(1)
                            .or_else(|| captures.get(0))
                            .map(|group| group.as_str().to_string())
                            .unwrap_or(raw.clone()),
                        None => raw.clone(),
                    },
                    _ => raw.trim().to_string(),
                };
                page.log(
                    LogLevel::Info,
                    &format!("[Action 18] Extracted value: '{extracted}'"),
                );
            }
        }
        if !extracted.is_empty() {
            ctx.tab_extract = extracted.clone();
        }

        if close_after {
            if let Err(message) = page
                .cdp("Target.closeTarget", json!({"targetId": new_target}))
                .await
            {
                page.log(
                    LogLevel::Warning,
                    &format!("[Action 18] New tab close error: {message}"),
                );
            } else {
                page.log(LogLevel::Info, "[Action 18] New tab closed.");
            }
        }
        if let Some(original) = &original {
            if focus_target(page, original).await.is_ok() {
                page.log(LogLevel::Info, "[Action 18] Returned to original tab.");
            }
        }
        if !target_selector.is_empty() && !extracted.is_empty() {
            let _ = clear_value(page, &target_selector).await;
            if !type_text(page, &target_selector, &extracted)
                .await
                .unwrap_or(false)
            {
                let _ = set_value(page, &target_selector, &extracted).await;
            }
            page.log(
                LogLevel::Info,
                &format!("[Action 18] Typed extracted value into '{target_selector}'."),
            );
        }
    }

    if let Some(message) = error {
        page.log(
            LogLevel::Error,
            &format!("[Action 18] Multi-tab error: {message}"),
        );
        if let Some(original) = &original {
            let _ = focus_target(page, original).await;
        }
    }
}

async fn navigate_to(page: &mut impl AutomationPage, actions: &Value, ctx: &RuleContext) {
    let action = action(actions, "navigate_to");
    let raw_url = text_field(action, "url");
    if !flag(action, "enabled") || raw_url.is_empty() {
        return;
    }
    let destination = ctx.resolve(raw_url.trim());
    let new_tab = bool_field(action, "new_tab", false);
    let wait_load = bool_field(action, "wait_load", true);
    page.log(
        LogLevel::Info,
        &format!("[Action 19] Navigate/Redirect → '{destination}' (new_tab={new_tab})"),
    );
    if new_tab {
        let opened = page
            .js(&format!(
                "window.open({}, '_blank'); return true;",
                crate::page::js_string(&destination)
            ))
            .await;
        if opened.is_err() {
            page.log(
                LogLevel::Error,
                "[Action 19] Navigate error: window.open was rejected",
            );
            return;
        }
        page.pause(500).await;
        if let Some(latest) = page_targets(page).await.last().cloned() {
            let _ = focus_target(page, &latest).await;
        }
        return;
    }
    if let Err(error) = page.go(&destination).await {
        page.log(
            LogLevel::Error,
            &format!("[Action 19] Navigate error: {error}"),
        );
        return;
    }
    if !wait_load {
        return;
    }
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while std::time::Instant::now() < deadline {
        match page.js("return document.readyState;").await {
            Ok(Value::String(state)) if state == "complete" => {
                page.log(LogLevel::Info, "[Action 19] Page loaded successfully.");
                return;
            }
            Ok(_) => page.pause(250).await,
            // A navigation destroys the execution context; retry until the
            // deadline instead of failing the wait outright.
            Err(_) => page.pause(250).await,
        }
    }
    page.log(
        LogLevel::Warning,
        "[Action 19] Page load wait timed out: document.readyState never reached complete",
    );
}

async fn send_shortcut(page: &mut impl AutomationPage, actions: &Value) {
    let action = action(actions, "send_shortcut");
    let raw_entry = text_field(action, "key");
    if !flag(action, "enabled") || raw_entry.is_empty() {
        return;
    }
    let combo = raw_entry
        .split("\u{2014}")
        .next()
        .unwrap_or(&raw_entry)
        .trim()
        .to_string();
    let repeat = int_field(action, "repeat", 1).max(1);
    let delay_ms = int_field(action, "delay_ms", 200).max(0) as u64;
    page.log(
        LogLevel::Info,
        &format!("[Action 20] Sending keyboard shortcut: {combo} (x{repeat})"),
    );
    let Some((mask, key)) = parse_shortcut(&combo) else {
        page.log(
            LogLevel::Warning,
            &format!("[Action 20] Could not parse key from '{combo}' — skipping."),
        );
        return;
    };
    crate::page::focus(page, "body").await.ok();
    for iteration in 0..repeat {
        if let Err(error) = press_key(page, key, mask).await {
            page.log(
                LogLevel::Error,
                &format!("[Action 20] Shortcut send error: {error}"),
            );
            return;
        }
        if iteration < repeat - 1 && delay_ms > 0 {
            page.pause(delay_ms).await;
        }
    }
    page.log(
        LogLevel::Info,
        &format!("[Action 20] Shortcut '{combo}' sent {repeat}x successfully."),
    );
}

async fn current_target_id(page: &mut impl AutomationPage) -> Option<String> {
    let response = page.cdp("Target.getTargets", json!({})).await.ok()?;
    let infos = response.get("targetInfos")?.as_array()?;
    infos
        .iter()
        .filter(|info| info.get("type").and_then(Value::as_str) == Some("page"))
        .filter(|info| {
            info.get("attached")
                .and_then(Value::as_bool)
                .unwrap_or(false)
                || info.get("url").is_some()
        })
        .find(|info| {
            info.get("url")
                .and_then(Value::as_str)
                .map(|url| !url.is_empty())
                .unwrap_or(false)
        })
        .and_then(|info| info.get("targetId"))
        .and_then(Value::as_str)
        .map(|value| value.to_string())
}

async fn page_targets(page: &mut impl AutomationPage) -> Vec<String> {
    match page.cdp("Target.getTargets", json!({})).await {
        Ok(response) => response
            .get("targetInfos")
            .and_then(Value::as_array)
            .map(|infos| {
                infos
                    .iter()
                    .filter(|info| info.get("type").and_then(Value::as_str) == Some("page"))
                    .filter_map(|info| info.get("targetId").and_then(Value::as_str))
                    .map(|value| value.to_string())
                    .collect()
            })
            .unwrap_or_default(),
        Err(_) => Vec::new(),
    }
}

async fn focus_target(page: &mut impl AutomationPage, target_id: &str) -> Result<(), String> {
    page.cdp("Target.activateTarget", json!({"targetId": target_id}))
        .await
        .map(|_| ())
}

fn rand_u64() -> u64 {
    use rand::RngCore;
    rand::rng().next_u64()
}

fn timestamp() -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    format!("{now}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::page::base64_encode;
    use crate::test_support::ScriptedPage;
    use serde_json::json;

    struct FakeAi {
        reply: Result<String, String>,
        seen: Vec<Value>,
    }

    impl FakeAi {
        fn new(reply: &str) -> Self {
            Self {
                reply: Ok(reply.to_string()),
                seen: Vec::new(),
            }
        }
    }

    impl RuleAi for FakeAi {
        async fn chat(
            &mut self,
            messages: Value,
            _model: Option<&str>,
            _max_tokens: u32,
            _temperature: f64,
        ) -> Result<String, String> {
            self.seen.push(messages);
            self.reply.clone()
        }
    }

    fn rule(actions: Value) -> Value {
        json!({"type": "workflow_rule", "actions": actions})
    }

    #[tokio::test]
    async fn click_modes_dispatch_the_matching_event() {
        let mut page = ScriptedPage::new();
        page.fallback(Value::Bool(true));
        let mut ai = UnavailableAi;
        let mut ctx = RuleContext::default();
        execute_rule_actions(
            &mut page,
            &mut ai,
            &rule(json!({"basic_click": {"enabled": true, "selector": "#go", "type": "Right"}})),
            &mut ctx,
        )
        .await;
        assert!(page
            .scripts()
            .iter()
            .any(|script| script.contains("#go") && script.contains("contextmenu")));
    }

    #[tokio::test]
    async fn type_action_resolves_account_tokens() {
        let mut page = ScriptedPage::new();
        page.fallback(Value::Bool(true));
        let mut ai = UnavailableAi;
        let mut ctx = RuleContext::new("a@test.dev", "secret");
        execute_rule_actions(
            &mut page,
            &mut ai,
            &rule(json!({"basic_type": {"enabled": true, "selector": "#pw", "value": "{email}:{password}"}})),
            &mut ctx,
        )
        .await;
        let typed = page
            .cdp_calls()
            .iter()
            .find(|(method, _)| method == "Input.insertText")
            .expect("insert into the field");
        assert_eq!(typed.1["text"], "a@test.dev:secret");
    }

    #[tokio::test]
    async fn ai_input_feeds_page_context_and_types_the_reply() {
        let mut page = ScriptedPage::new();
        page.push(Value::String("page body text".to_string()));
        page.push(Value::String("Title".to_string()));
        page.push(Value::String("https://example.test".to_string()));
        page.fallback(Value::Bool(true));
        let mut ai = FakeAi::new("  forty two  ");
        let mut ctx = RuleContext::new("a@test.dev", "secret");
        execute_rule_actions(
            &mut page,
            &mut ai,
            &rule(json!({"ai_input": {
                "enabled": true,
                "selector": "#answer",
                "sys_prompt": "Answer concisely.",
                "user_prompt": "email={email} text={page_text}",
                "max_tokens": 64
            }})),
            &mut ctx,
        )
        .await;
        assert_eq!(ai.seen.len(), 1);
        let messages = &ai.seen[0];
        assert_eq!(messages[0]["content"], "Answer concisely.");
        assert!(messages[1]["content"]
            .as_str()
            .expect("user prompt")
            .contains("email=a@test.dev"));
        let typed = page
            .cdp_calls()
            .iter()
            .find(|(method, _)| method == "Input.insertText")
            .expect("insert the reply");
        assert_eq!(typed.1["text"], "forty two");
    }

    #[tokio::test]
    async fn vision_action_aborts_on_the_keyword() {
        let mut page = ScriptedPage::new();
        let mut ai = FakeAi::new("FAIL: rate limited");
        let mut ctx = RuleContext::default();
        let outcome = execute_rule_actions(
            &mut page,
            &mut ai,
            &rule(json!({"vision_act": {
                "enabled": true,
                "prompt": "What is shown?",
                "on_response": "Abort if contains",
                "abort_keyword": "fail"
            }})),
            &mut ctx,
        )
        .await;
        assert!(outcome.aborted);
        assert_eq!(ctx.vision_result, "FAIL: rate limited");
        assert!(page
            .logs()
            .iter()
            .any(|line| line.contains("Abort keyword 'fail'")));
    }

    #[tokio::test]
    async fn shadow_dom_builds_the_piercing_script() {
        let mut page = ScriptedPage::new();
        page.fallback(Value::Bool(true));
        let mut ai = UnavailableAi;
        let mut ctx = RuleContext::default();
        execute_rule_actions(
            &mut page,
            &mut ai,
            &rule(json!({"shadow_dom": {"enabled": true, "chain": "#host >>> .inner", "operation": "Click"}})),
            &mut ctx,
        )
        .await;
        assert!(page
            .scripts()
            .iter()
            .any(|script| script.contains("#host") && script.contains(".inner")));
    }

    #[tokio::test]
    async fn intercept_mock_is_registered_with_a_base64_body() {
        let mut page = ScriptedPage::new();
        let mut ai = UnavailableAi;
        let mut ctx = RuleContext::default();
        execute_rule_actions(
            &mut page,
            &mut ai,
            &rule(json!({"net_intercept": {
                "enabled": true,
                "mode": "Mock Response",
                "pattern": "/api/balance",
                "mock_status": 201,
                "mock_body": "{\"ok\":1}",
                "auto_disable": true
            }})),
            &mut ctx,
        )
        .await;
        let mock = ctx.net_mock.expect("mock registered");
        assert_eq!(mock.pattern, "/api/balance");
        assert_eq!(mock.status, 201);
        assert!(mock.auto_disable);
        assert_eq!(mock.body_b64, base64_encode(b"{\"ok\":1}"));
        assert!(page
            .cdp_calls()
            .iter()
            .any(|(method, params)| method == "Fetch.enable"
                && params["patterns"][0]["urlPattern"] == "*/api/balance*"));
    }

    #[tokio::test]
    async fn navigate_waits_for_the_document_to_complete() {
        let mut page = ScriptedPage::new();
        page.push(Value::String("complete".to_string()));
        let mut ai = UnavailableAi;
        let mut ctx = RuleContext::default();
        execute_rule_actions(
            &mut page,
            &mut ai,
            &rule(json!({"navigate_to": {"enabled": true, "url": "https://example.test/x", "wait_load": true}})),
            &mut ctx,
        )
        .await;
        assert!(page
            .cdp_calls()
            .iter()
            .any(|(method, params)| method == "Page.navigate"
                && params["url"] == "https://example.test/x"));
        assert!(page
            .logs()
            .iter()
            .any(|line| line.contains("Page loaded successfully")));
    }

    #[tokio::test]
    async fn shortcut_strips_the_display_suffix_and_repeats() {
        let mut page = ScriptedPage::new();
        page.fallback(Value::Bool(true));
        let mut ai = UnavailableAi;
        let mut ctx = RuleContext::default();
        execute_rule_actions(
            &mut page,
            &mut ai,
            &rule(json!({"send_shortcut": {"enabled": true, "key": "Ctrl+T — New Tab", "repeat": 2, "delay_ms": 0}})),
            &mut ctx,
        )
        .await;
        assert_eq!(page.keys(), vec!["t", "t"]);
        let has_control = page
            .cdp_calls()
            .iter()
            .any(|(method, params)| method == "Input.dispatchKeyEvent" && params["modifiers"] == 2);
        assert!(has_control);
        assert!(page
            .logs()
            .iter()
            .any(|line| line.contains("Shortcut 'Ctrl+T' sent 2x successfully.")));
    }

    #[tokio::test]
    async fn lifecycle_hooks_honour_url_patterns() {
        let rules = vec![
            json!({
                "type": "workflow_rule",
                "actions": {"basic_wait": {"enabled": true, "ms": 1}},
                "timing": {"before_open_url": {"enabled": true, "pattern": "nomatch\\.test"}}
            }),
            json!({
                "type": "workflow_rule",
                "actions": {"basic_wait": {"enabled": true, "ms": 1}},
                "timing": {"before_open_url": {"enabled": true, "pattern": "example\\.test"}}
            }),
        ];
        let mut page = ScriptedPage::new();
        page.push(Value::String("https://example.test/login".to_string()));
        page.push(Value::String("https://example.test/login".to_string()));
        let mut ai = UnavailableAi;
        let mut ctx = RuleContext::default();
        let executed =
            trigger_lifecycle_hook(&mut page, &mut ai, &rules, "before_open_url", &mut ctx).await;
        assert_eq!(executed, vec![1]);
    }

    #[tokio::test]
    async fn lifecycle_condition_hook_skips_false_evaluations() {
        let rules = vec![json!({
            "type": "workflow_rule",
            "actions": {"basic_wait": {"enabled": true, "ms": 1}},
            "timing": {"after_condition": {"enabled": true, "if_val": "document.title"}}
        })];
        let mut page = ScriptedPage::new();
        page.push(Value::Bool(false));
        let mut ai = UnavailableAi;
        let mut ctx = RuleContext::default();
        assert!(
            trigger_lifecycle_hook(&mut page, &mut ai, &rules, "after_condition", &mut ctx)
                .await
                .is_empty()
        );
    }

    #[tokio::test]
    async fn after_capture_hook_requires_the_expected_text() {
        let rules = vec![json!({
            "type": "workflow_rule",
            "actions": {"basic_wait": {"enabled": true, "ms": 1}},
            "timing": {"after_capture": {"enabled": true, "selector": "#status", "value": "Invalid"}}
        })];
        let mut page = ScriptedPage::new();
        page.push(Value::String("  Invalid credentials ".to_string()));
        let mut ai = UnavailableAi;
        let mut ctx = RuleContext::default();
        let executed =
            trigger_lifecycle_hook(&mut page, &mut ai, &rules, "after_capture", &mut ctx).await;
        assert_eq!(executed, vec![0]);
    }
}
