//! Coverage for `uc_browser::account`.
//!
//! The login sequence is driven through its four collaborator traits with a
//! cooperative page double, so the abort paths and the verdict classification are
//! exercised without a browser.

use std::time::Duration;

use serde_json::{json, Value};
use uc_browser::account::{
    run_account_check, Account, CaptchaSolver, CheckSettings, FieldDiscovery, FieldRole,
    LifecycleHooks, NoCaptchaSolver, NoDiscovery, NoHooks, SelectorSet, Verdict,
};
use uc_browser::page::{AutomationPage, LogLevel};

/// Page double: answers every script with a plausible value unless told to fail.
struct FakePage {
    url: String,
    body: String,
    fail_scripts: bool,
    fail_selectors: bool,
    scripts: Vec<String>,
    commands: Vec<String>,
    logs: Vec<String>,
}

impl FakePage {
    fn new(url: &str) -> Self {
        Self {
            url: url.to_string(),
            body: "fixture body".to_string(),
            fail_scripts: false,
            fail_selectors: false,
            scripts: Vec::new(),
            commands: Vec::new(),
            logs: Vec::new(),
        }
    }
}

impl AutomationPage for FakePage {
    async fn js(&mut self, script: &str) -> Result<Value, String> {
        self.scripts.push(script.to_string());
        if self.fail_scripts {
            return Err("tab did not answer".to_string());
        }
        if self.fail_selectors && script.contains("querySelector") {
            return Ok(Value::Bool(false));
        }
        if script.contains("readyState") {
            return Ok(Value::String("complete".to_string()));
        }
        if script.contains("location.href") {
            return Ok(Value::String(self.url.clone()));
        }
        if script.contains("document.title") {
            return Ok(Value::String("Fixture".to_string()));
        }
        if script.contains("innerText") || script.contains("textContent") {
            return Ok(Value::String(self.body.clone()));
        }
        if script.contains("outerHTML") {
            return Ok(json!(self.body.len()));
        }
        if script.contains("document.cookie") {
            return Ok(json!(1));
        }
        if script.contains("getBoundingClientRect") {
            return Ok(json!({"x": 0, "y": 0, "width": 10, "height": 10}));
        }
        Ok(Value::Bool(true))
    }

    async fn cdp(&mut self, method: &str, _params: Value) -> Result<Value, String> {
        self.commands.push(method.to_string());
        if method == "Page.captureScreenshot" {
            return Ok(json!({"data": "iVBORw0KGgo="}));
        }
        Ok(json!({}))
    }

    async fn go(&mut self, url: &str) -> Result<(), String> {
        self.url = url.to_string();
        Ok(())
    }

    async fn screenshot_png(&mut self) -> Result<Vec<u8>, String> {
        Ok(vec![0x89, 0x50, 0x4e, 0x47])
    }

    async fn pause(&mut self, _ms: u64) {}

    fn log(&mut self, _level: LogLevel, message: &str) {
        self.logs.push(message.to_string());
    }
}

/// Solver that always answers with the same text.
struct FixedSolver {
    answer: Option<String>,
    calls: usize,
}

impl CaptchaSolver for FixedSolver {
    async fn solve_image(&mut self, _image_png: Vec<u8>, _previous: &[String]) -> Option<String> {
        self.calls += 1;
        self.answer.clone()
    }
}

/// Discovery tier that reports success or failure on demand.
struct FixedDiscovery {
    succeeds: bool,
    calls: usize,
}

impl FieldDiscovery for FixedDiscovery {
    async fn discover_and_fill(
        &mut self,
        _page: &mut impl AutomationPage,
        _role: FieldRole,
        _value: &str,
    ) -> bool {
        self.calls += 1;
        self.succeeds
    }
}

/// Hook recorder.
#[derive(Default)]
struct RecordingHooks {
    fired: Vec<String>,
}

impl LifecycleHooks for RecordingHooks {
    async fn fire(
        &mut self,
        _page: &mut impl AutomationPage,
        hook: &str,
        _email: &str,
        _password: &str,
    ) {
        self.fired.push(hook.to_string());
    }
}

fn settings() -> CheckSettings {
    CheckSettings {
        selectors: SelectorSet {
            email: "#email".to_string(),
            password: "#password".to_string(),
            submit: "#submit".to_string(),
            ..SelectorSet::default()
        },
        valid_link: "https://example.com/dashboard".to_string(),
        speed_percentage: 500.0,
        sleep_email: 0.0,
        sleep_password: 0.0,
        sleep_submit: 0.0,
        cloudflare_solver: false,
        captcha_wait: Some(Duration::from_millis(50)),
        ..CheckSettings::default()
    }
}

// ── Pure helpers ──────────────────────────────────────────────────────────

#[test]
fn field_roles_have_stable_labels() {
    assert_eq!(FieldRole::Email.label(), "email/username field");
    assert_eq!(FieldRole::Password.label(), "password field");
}

#[test]
fn validation_selectors_drop_login_keys_and_blanks() {
    let selectors = SelectorSet {
        email: "#email".to_string(),
        password: "#password".to_string(),
        captures: vec![
            ("email".to_string(), "#email".to_string()),
            ("submit".to_string(), "#submit".to_string()),
            ("avatar".to_string(), "  .avatar  ".to_string()),
            ("empty".to_string(), "   ".to_string()),
            ("balance".to_string(), ".balance".to_string()),
        ],
        ..SelectorSet::default()
    };

    let validation = selectors.validation_selectors();
    assert_eq!(
        validation,
        vec![
            ("avatar".to_string(), ".avatar".to_string()),
            ("balance".to_string(), ".balance".to_string())
        ]
    );
}

#[test]
fn step_delay_follows_the_reference_formula() {
    let fast = CheckSettings {
        speed_percentage: 500.0,
        ..CheckSettings::default()
    };
    assert_eq!(fast.step_delay_ms(), 30, "15 / 501 seconds rounds to 30 ms");

    let slowest = CheckSettings {
        speed_percentage: 0.0,
        ..CheckSettings::default()
    };
    assert_eq!(slowest.step_delay_ms(), 15_000);

    let invalid = CheckSettings {
        speed_percentage: -1.0,
        ..CheckSettings::default()
    };
    assert_eq!(
        invalid.step_delay_ms(),
        0,
        "a non-positive divisor yields no delay"
    );
}

#[test]
fn verdicts_report_validity_and_labels() {
    assert!(Verdict::Valid.is_valid());
    assert!(Verdict::ValidCustom.is_valid());
    assert!(!Verdict::TwoFactor.is_valid());
    assert!(!Verdict::Captcha.is_valid());
    assert!(!Verdict::Invalid.is_valid());
    assert!(!Verdict::Aborted("boom".to_string()).is_valid());

    assert_eq!(Verdict::Valid.label(), "valid");
    assert_eq!(Verdict::ValidCustom.label(), "valid_custom");
    assert_eq!(Verdict::TwoFactor.label(), "two_factor");
    assert_eq!(Verdict::Captcha.label(), "captcha");
    assert_eq!(Verdict::Invalid.label(), "invalid");
    assert_eq!(Verdict::Aborted("boom".to_string()).label(), "aborted");
}

#[test]
fn accounts_keep_their_credentials() {
    let account = Account::new("user@example.com", "hunter2");
    assert_eq!(account.email, "user@example.com");
    assert_eq!(account.password, "hunter2");
}

// ── Sequence ──────────────────────────────────────────────────────────────

#[tokio::test]
async fn check_aborts_when_the_session_never_answers() {
    let mut page = FakePage::new("https://example.com/login");
    page.fail_scripts = true;
    let mut solver = NoCaptchaSolver;
    let mut discovery = NoDiscovery;
    let mut hooks = RecordingHooks::default();
    let account = Account::new("user@example.com", "hunter2");

    let report = run_account_check(
        &mut page,
        &mut solver,
        &mut discovery,
        &mut hooks,
        &account,
        "https://example.com/login",
        &settings(),
    )
    .await;

    match report.verdict {
        Verdict::Aborted(reason) => assert!(reason.contains("session"), "{reason}"),
        other => panic!("expected an abort, got {other:?}"),
    }
    assert!(report.final_url.is_empty());
    assert!(report.diagnostics.is_empty());
    assert_eq!(
        hooks.fired.first().map(String::as_str),
        Some("before_open_url")
    );
}

#[tokio::test]
async fn check_runs_the_sequence_and_classifies_the_outcome() {
    let mut page = FakePage::new("https://example.com/login");
    let mut solver = NoCaptchaSolver;
    let mut discovery = NoDiscovery;
    let mut hooks = RecordingHooks::default();
    let account = Account::new("user@example.com", "hunter2");

    let report = run_account_check(
        &mut page,
        &mut solver,
        &mut discovery,
        &mut hooks,
        &account,
        "https://example.com/login",
        &settings(),
    )
    .await;

    assert!(
        [
            "valid",
            "valid_custom",
            "two_factor",
            "captcha",
            "invalid",
            "aborted"
        ]
        .contains(&report.verdict.label()),
        "unexpected verdict {:?}",
        report.verdict
    );
    assert!(!page.logs.is_empty(), "the sequence must log its progress");
    assert!(
        page.logs
            .iter()
            .any(|line| line.contains("Opening website")),
        "{:?}",
        page.logs
    );
    assert!(
        page.commands
            .iter()
            .any(|method| method == "Input.insertText"),
        "credentials must be typed into the page: {:?}",
        page.commands
    );
    assert!(!hooks.fired.is_empty());
}

#[tokio::test]
async fn check_uses_the_captcha_solver_when_a_challenge_is_present() {
    let mut page = FakePage::new("https://example.com/login");
    page.body = "Please enter the characters you see".to_string();
    let mut solver = FixedSolver {
        answer: Some("abcd".to_string()),
        calls: 0,
    };
    let mut discovery = NoDiscovery;
    let mut hooks = NoHooks;
    let account = Account::new("user@example.com", "hunter2");
    let mut settings = settings();
    settings.selectors.captcha_image = "#captcha-image".to_string();
    settings.selectors.captcha_input = "#captcha-input".to_string();
    settings.selectors.captcha_submit = "#captcha-submit".to_string();
    settings.max_captcha_attempts = 1;

    let report = run_account_check(
        &mut page,
        &mut solver,
        &mut discovery,
        &mut hooks,
        &account,
        "https://example.com/login",
        &settings,
    )
    .await;

    assert!(!report.verdict.label().is_empty());
    assert_eq!(
        solver.calls, 1,
        "the solver is consulted once for one attempt"
    );
}

#[tokio::test]
async fn check_falls_back_to_discovery_when_selectors_miss() {
    let mut page = FakePage::new("https://example.com/login");
    let mut solver = NoCaptchaSolver;
    let mut discovery = FixedDiscovery {
        succeeds: true,
        calls: 0,
    };
    let mut hooks = NoHooks;
    let account = Account::new("user@example.com", "hunter2");
    let mut settings = settings();
    settings.selectors.email = String::new();
    settings.selectors.password = String::new();
    page.fail_selectors = true;

    let report = run_account_check(
        &mut page,
        &mut solver,
        &mut discovery,
        &mut hooks,
        &account,
        "https://example.com/login",
        &settings,
    )
    .await;

    assert!(discovery.calls >= 1, "the discovery tier must be consulted");
    assert!(!report.verdict.label().is_empty());
}
