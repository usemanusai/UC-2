//! Coverage for `uc_browser::rules`.
//!
//! The executor is driven through its own `AutomationPage` and `RuleAi` seams with
//! a recording fake, so the assertions are about what the rule asked the page to
//! do (scripts, DevTools calls, log lines) rather than about a live browser.

use serde_json::{json, Value};
use uc_browser::page::{AutomationPage, LogLevel};
use uc_browser::rules::{
    execute_rule_actions, trigger_lifecycle_hook, RuleAi, RuleContext, UnavailableAi,
};

/// Page double that answers the helpers' scripts and records every call.
struct FakePage {
    url: String,
    title: String,
    body: String,
    scripts: Vec<String>,
    commands: Vec<(String, Value)>,
    logs: Vec<String>,
    pauses: Vec<u64>,
    navigations: Vec<String>,
}

impl FakePage {
    fn new(url: &str) -> Self {
        Self {
            url: url.to_string(),
            title: "Fixture".to_string(),
            body: "fixture body".to_string(),
            scripts: Vec::new(),
            commands: Vec::new(),
            logs: Vec::new(),
            pauses: Vec::new(),
            navigations: Vec::new(),
        }
    }

    fn scripts_containing(&self, needle: &str) -> Vec<&String> {
        self.scripts
            .iter()
            .filter(|script| script.contains(needle))
            .collect()
    }
}

impl AutomationPage for FakePage {
    async fn js(&mut self, script: &str) -> Result<Value, String> {
        self.scripts.push(script.to_string());
        if script.contains("Boolean(") {
            return Ok(Value::Bool(true));
        }
        if script.contains("location.href") {
            return Ok(Value::String(self.url.clone()));
        }
        if script.contains("document.title") {
            return Ok(Value::String(self.title.clone()));
        }
        if script.contains("innerText") || script.contains("textContent") {
            return Ok(Value::String(self.body.clone()));
        }
        if script.contains("outerHTML") {
            return Ok(json!(self.body.len()));
        }
        if script.contains("document.cookie") {
            return Ok(json!(2));
        }
        if script.contains("getEntriesByType") {
            return Ok(json!([
                {"name": "https://example.com/api/session", "duration": "12", "size": 512},
                {"name": "https://example.com/static/app.js", "duration": "3", "size": 2048}
            ]));
        }
        Ok(Value::Bool(true))
    }

    async fn cdp(&mut self, method: &str, params: Value) -> Result<Value, String> {
        self.commands.push((method.to_string(), params));
        Ok(json!({}))
    }

    async fn go(&mut self, url: &str) -> Result<(), String> {
        self.navigations.push(url.to_string());
        self.url = url.to_string();
        Ok(())
    }

    async fn screenshot_png(&mut self) -> Result<Vec<u8>, String> {
        Ok(vec![0x89, 0x50, 0x4e, 0x47])
    }

    async fn pause(&mut self, ms: u64) {
        self.pauses.push(ms);
    }

    fn log(&mut self, _level: LogLevel, message: &str) {
        self.logs.push(message.to_string());
    }
}

/// AI double that always answers with the same text.
struct FakeAi {
    reply: String,
}

impl RuleAi for FakeAi {
    async fn chat(
        &mut self,
        _messages: Value,
        _model: Option<&str>,
        _max_tokens: u32,
        _temperature: f64,
    ) -> Result<String, String> {
        Ok(self.reply.clone())
    }
}

fn rule(actions: Value, timing: Value) -> Value {
    json!({
        "type": "workflow_rule",
        "name": "fixture",
        "actions": actions,
        "timing": timing,
    })
}

// ── Context placeholders ──────────────────────────────────────────────────

#[test]
fn context_resolves_the_documented_placeholders() {
    let mut ctx = RuleContext::new("user@example.com", "hunter2");
    ctx.vision_result = "SOLVED".to_string();

    assert_eq!(ctx.resolve("{email}"), "user@example.com");
    assert_eq!(ctx.resolve("{password}"), "hunter2");
    assert_eq!(ctx.resolve("{vision_result}"), "SOLVED");
    assert_eq!(
        ctx.resolve("{email}:{password}:{vision_result}"),
        "user@example.com:hunter2:SOLVED"
    );
    assert_eq!(ctx.resolve("{unknown}"), "{unknown}");
    assert_eq!(ctx.resolve("plain"), "plain");
}

// ── Lifecycle hook selection ──────────────────────────────────────────────

#[tokio::test]
async fn lifecycle_hook_ignores_rules_of_another_type() {
    let mut page = FakePage::new("https://example.com/login");
    let mut ai = UnavailableAi;
    let mut ctx = RuleContext::new("a@b.c", "pw");
    let rules = vec![json!({"type": "selector", "timing": {"after_capture": {"enabled": true}}})];

    let executed =
        trigger_lifecycle_hook(&mut page, &mut ai, &rules, "after_capture", &mut ctx).await;
    assert!(executed.is_empty());
}

#[tokio::test]
async fn lifecycle_hook_requires_the_named_timing_block() {
    let mut page = FakePage::new("https://example.com/login");
    let mut ai = UnavailableAi;
    let mut ctx = RuleContext::new("a@b.c", "pw");
    let rules = vec![rule(
        json!({}),
        json!({"before_capture": {"enabled": true}}),
    )];

    let executed =
        trigger_lifecycle_hook(&mut page, &mut ai, &rules, "after_capture", &mut ctx).await;
    assert!(executed.is_empty());
}

#[tokio::test]
async fn lifecycle_hook_skips_disabled_timings() {
    let mut page = FakePage::new("https://example.com/login");
    let mut ai = UnavailableAi;
    let mut ctx = RuleContext::new("a@b.c", "pw");
    let rules = vec![rule(
        json!({}),
        json!({"after_capture": {"enabled": false}}),
    )];

    let executed =
        trigger_lifecycle_hook(&mut page, &mut ai, &rules, "after_capture", &mut ctx).await;
    assert!(executed.is_empty());
}

#[tokio::test]
async fn lifecycle_hook_matches_and_rejects_url_patterns() {
    let mut page = FakePage::new("https://example.com/login");
    let mut ai = UnavailableAi;
    let mut ctx = RuleContext::new("a@b.c", "pw");
    let rules = vec![
        rule(
            json!({}),
            json!({"after_capture": {"enabled": true, "pattern": "example\\.com"}}),
        ),
        rule(
            json!({}),
            json!({"after_capture": {"enabled": true, "pattern": "other\\.test"}}),
        ),
        rule(
            json!({}),
            json!({"after_capture": {"enabled": true, "pattern": "([unclosed"}}),
        ),
    ];

    let executed =
        trigger_lifecycle_hook(&mut page, &mut ai, &rules, "after_capture", &mut ctx).await;
    assert_eq!(executed, vec![0], "only the matching pattern runs");
}

#[tokio::test]
async fn lifecycle_hook_checks_the_captured_value() {
    let mut page = FakePage::new("https://example.com/login");
    page.body = "Welcome back, operator".to_string();
    let mut ai = UnavailableAi;
    let mut ctx = RuleContext::new("a@b.c", "pw");

    let matching = vec![rule(
        json!({}),
        json!({"after_capture": {"enabled": true, "selector": "#status", "value": "Welcome"}}),
    )];
    let executed =
        trigger_lifecycle_hook(&mut page, &mut ai, &matching, "after_capture", &mut ctx).await;
    assert_eq!(executed, vec![0]);

    let missing = vec![rule(
        json!({}),
        json!({"after_capture": {"enabled": true, "selector": "#status", "value": "Rejected"}}),
    )];
    let executed =
        trigger_lifecycle_hook(&mut page, &mut ai, &missing, "after_capture", &mut ctx).await;
    assert!(executed.is_empty());
}

#[tokio::test]
async fn lifecycle_hook_evaluates_the_condition_expression() {
    let mut page = FakePage::new("https://example.com/login");
    let mut ai = UnavailableAi;
    let mut ctx = RuleContext::new("a@b.c", "pw");

    // The fake answers `true` for every script, so the condition passes.
    let passing = vec![rule(
        json!({}),
        json!({"after_condition": {"enabled": true, "if_val": "document.title"}}),
    )];
    let executed =
        trigger_lifecycle_hook(&mut page, &mut ai, &passing, "after_condition", &mut ctx).await;
    assert_eq!(executed, vec![0]);
    assert!(
        !page.scripts_containing("Boolean(").is_empty(),
        "the condition must be evaluated in the page"
    );
}

#[tokio::test]
async fn lifecycle_hook_reports_every_matching_rule_in_order() {
    let mut page = FakePage::new("https://example.com/login");
    let mut ai = UnavailableAi;
    let mut ctx = RuleContext::new("a@b.c", "pw");
    let rules = vec![
        rule(json!({}), json!({"after_capture": {"enabled": true}})),
        rule(json!({}), json!({"after_capture": {"enabled": false}})),
        rule(json!({}), json!({"after_capture": {"enabled": true}})),
    ];

    let executed =
        trigger_lifecycle_hook(&mut page, &mut ai, &rules, "after_capture", &mut ctx).await;
    assert_eq!(executed, vec![0, 2]);
}

// ── Action execution ──────────────────────────────────────────────────────

#[tokio::test]
async fn executing_a_rule_without_actions_is_a_no_op() {
    let mut page = FakePage::new("https://example.com/login");
    let mut ai = UnavailableAi;
    let mut ctx = RuleContext::new("a@b.c", "pw");

    let outcome = execute_rule_actions(&mut page, &mut ai, &json!({}), &mut ctx).await;
    assert!(!outcome.aborted);
    assert!(outcome.vision_screenshot.is_none());
    assert!(page
        .logs
        .iter()
        .any(|line| line.contains("Executing rule actions")));
}

#[tokio::test]
async fn basic_actions_reach_the_page() {
    let mut page = FakePage::new("https://example.com/login");
    let mut ai = UnavailableAi;
    let mut ctx = RuleContext::new("user@example.com", "hunter2");
    let actions = json!({
        "basic_click": {"enabled": true, "selector": "#submit", "type": "Left"},
        "basic_type": {"enabled": true, "selector": "#email", "value": "{email}"},
        "basic_wait": {"enabled": true, "ms": 250},
        "basic_capture": {"enabled": true, "path": "capture.png"}
    });

    execute_rule_actions(&mut page, &mut ai, &json!({"actions": actions}), &mut ctx).await;

    assert!(
        !page.scripts_containing("#submit").is_empty(),
        "click must target the selector"
    );
    let typed: Vec<_> = page
        .commands
        .iter()
        .filter(|(method, _)| method == "Input.insertText")
        .collect();
    assert_eq!(typed.len(), 1, "{:?}", page.commands);
    assert_eq!(typed[0].1["text"], "user@example.com");
    assert_eq!(page.pauses, vec![250]);
}

#[tokio::test]
async fn disabled_actions_are_skipped() {
    let mut page = FakePage::new("https://example.com/login");
    let mut ai = UnavailableAi;
    let mut ctx = RuleContext::new("a@b.c", "pw");
    let actions = json!({
        "basic_click": {"enabled": false, "selector": "#submit"},
        "basic_wait": {"enabled": false, "ms": 999}
    });

    execute_rule_actions(&mut page, &mut ai, &json!({"actions": actions}), &mut ctx).await;
    assert!(page.pauses.is_empty());
    assert!(page.scripts_containing("#submit").is_empty());
}

#[tokio::test]
async fn intercept_block_mode_registers_the_pattern_with_devtools() {
    let mut page = FakePage::new("https://example.com/login");
    let mut ai = UnavailableAi;
    let mut ctx = RuleContext::new("a@b.c", "pw");
    let actions = json!({
        "net_intercept": {"enabled": true, "mode": "Block URL", "pattern": "/ads/"}
    });

    execute_rule_actions(&mut page, &mut ai, &json!({"actions": actions}), &mut ctx).await;

    let blocked: Vec<_> = page
        .commands
        .iter()
        .filter(|(method, _)| method == "Network.setBlockedURLs")
        .collect();
    assert_eq!(blocked.len(), 1, "{:?}", page.commands);
    assert_eq!(blocked[0].1["urls"][0], "*/ads/*");
}

#[tokio::test]
async fn intercept_log_mode_reads_resource_timings() {
    let mut page = FakePage::new("https://example.com/login");
    let mut ai = UnavailableAi;
    let mut ctx = RuleContext::new("a@b.c", "pw");
    let actions = json!({
        "net_intercept": {"enabled": true, "mode": "Log Requests", "pattern": "api"}
    });

    execute_rule_actions(&mut page, &mut ai, &json!({"actions": actions}), &mut ctx).await;

    assert!(!page.scripts_containing("getEntriesByType").is_empty());
    assert!(
        page.logs
            .iter()
            .any(|line| line.contains("Total matched requests")),
        "{:?}",
        page.logs
    );
}

#[tokio::test]
async fn logic_js_runs_the_configured_script() {
    let mut page = FakePage::new("https://example.com/login");
    let mut ai = UnavailableAi;
    let mut ctx = RuleContext::new("a@b.c", "pw");
    let actions = json!({
        "logic_js": {"enabled": true, "code": "return document.title;"}
    });

    execute_rule_actions(&mut page, &mut ai, &json!({"actions": actions}), &mut ctx).await;
    assert!(!page.scripts_containing("document.title").is_empty());
}

#[tokio::test]
async fn vision_aborts_the_rule_when_the_model_matches_the_keyword() {
    let mut page = FakePage::new("https://example.com/login");
    let mut ai = FakeAi {
        reply: "CAPTCHA".to_string(),
    };
    let mut ctx = RuleContext::new("a@b.c", "pw");
    let actions = json!({
        "vision_act": {
            "enabled": true,
            "prompt": "What is on screen?",
            "on_response": "Abort if contains",
            "abort_keyword": "CAPTCHA"
        }
    });

    let outcome =
        execute_rule_actions(&mut page, &mut ai, &json!({"actions": actions}), &mut ctx).await;
    assert!(
        outcome.aborted,
        "keyword match must abort the remaining actions"
    );
    assert_eq!(ctx.vision_result, "CAPTCHA");
}

#[tokio::test]
async fn vision_records_the_model_answer_without_aborting() {
    let mut page = FakePage::new("https://example.com/login");
    let mut ai = FakeAi {
        reply: "A login form".to_string(),
    };
    let mut ctx = RuleContext::new("a@b.c", "pw");
    let actions = json!({
        "vision_act": {
            "enabled": true,
            "prompt": "What is on screen?",
            "abort_keyword": "CAPTCHA"
        }
    });

    let outcome =
        execute_rule_actions(&mut page, &mut ai, &json!({"actions": actions}), &mut ctx).await;
    assert!(!outcome.aborted);
    assert_eq!(ctx.vision_result, "A login form");
}

#[tokio::test]
async fn unavailable_ai_leaves_the_rule_running() {
    let mut page = FakePage::new("https://example.com/login");
    let mut ai = UnavailableAi;
    let mut ctx = RuleContext::new("a@b.c", "pw");
    let actions = json!({
        "ai_input": {"enabled": true, "prompt": "Pick the field", "selector": "#email"}
    });

    let outcome =
        execute_rule_actions(&mut page, &mut ai, &json!({"actions": actions}), &mut ctx).await;
    assert!(!outcome.aborted);
    assert!(ctx.vision_result.is_empty());
}
