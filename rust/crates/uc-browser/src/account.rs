//! Account login orchestration and verdict detection.
//!
//! Port of `check_account` and the verdict rules it ends with. The sequence is
//! the reference's field order: open the site, fill the login (explicit
//! selector, heuristic fallback, optional AI discovery, optional keyboard
//! navigation), optional next step, optional CAPTCHA solve, password, optional
//! second next step, submit with the reCAPTCHA token wait, then classification
//! by CAPTCHA-wrong markers, custom link, 2FA link, valid link, and invalid
//! markers.
//!
//! Collaborators the caller owns are injected as traits: the CAPTCHA solver, the
//! AI discovery tier, and lifecycle hooks. Each has a disabled implementation
//! that behaves exactly like the reference when the feature is not configured.

use std::future::Future;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::keyboard_nav::{is_overlay_present, tab_and_enter_dismiss, KeyboardNavOptions};
use crate::locators::{
    find_in_frames, outer_html_in_all_frames, safe_find, text_in_all_frames, Located,
};
use crate::page::{clear_value, element_png, type_text, AutomationPage, LogLevel, KEY_ENTER};
use uc_kernel::heuristics::{selectors_for, FieldKind};

/// Poll interval used by the submit-time CAPTCHA wait.
pub const CAPTCHA_POLL: Duration = Duration::from_secs(2);

/// How long the static-link validation polls for a capture selector.
pub const STATIC_VALIDATION_WINDOW: Duration = Duration::from_secs(25);

/// Markers that indicate an authenticated session when the page has no
/// configured capture selector.
pub const LOGGED_IN_INDICATORS: [&str; 6] = [
    "button.m-logout",
    "[at-attr='logout']",
    ".l-sidebar__avatar",
    "a[href*='/my/settings']",
    "a[href*='/my/payments']",
    "a[href*='/posts/create']",
];

/// Selector keys that belong to the login form and are never captured.
pub const LOGIN_SELECTOR_KEYS: [&str; 8] = [
    "email",
    "password",
    "next",
    "next_password",
    "submit",
    "captcha_image",
    "captcha_input",
    "captcha_submit",
];

/// A field the login sequence fills.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FieldRole {
    /// Login / email field.
    Email,
    /// Password field.
    Password,
}

impl FieldRole {
    /// Human label used in logs.
    pub fn label(self) -> &'static str {
        match self {
            FieldRole::Email => "email/username field",
            FieldRole::Password => "password field",
        }
    }

    fn kind(self) -> FieldKind {
        match self {
            FieldRole::Email => FieldKind::Email,
            FieldRole::Password => FieldKind::Password,
        }
    }
}

/// CSS selectors configured for one site.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SelectorSet {
    /// Login field.
    pub email: String,
    /// Password field.
    pub password: String,
    /// Optional intermediate next button.
    pub next: String,
    /// Optional next button after the password.
    pub next_password: String,
    /// Submit button.
    pub submit: String,
    /// CAPTCHA image.
    pub captcha_image: String,
    /// CAPTCHA input.
    pub captcha_input: String,
    /// CAPTCHA submit button.
    pub captcha_submit: String,
    /// Extra `key → selector` captures used to prove a logged-in page.
    pub captures: Vec<(String, String)>,
}

impl SelectorSet {
    /// Non-empty capture selectors, excluding the login-form keys.
    pub fn validation_selectors(&self) -> Vec<(String, String)> {
        self.captures
            .iter()
            .filter(|(key, selector)| {
                !LOGIN_SELECTOR_KEYS.contains(&key.as_str()) && !selector.trim().is_empty()
            })
            .map(|(key, selector)| (key.clone(), selector.trim().to_string()))
            .collect()
    }
}

/// Everything the sequence needs to behave like the reference.
#[derive(Debug, Clone, PartialEq)]
pub struct CheckSettings {
    /// Selectors for this site.
    pub selectors: SelectorSet,
    /// URL (with an optional `*` wildcard) that proves a valid login.
    pub valid_link: String,
    /// Custom valid link, checked before `valid_link`.
    pub custom_valid_link: String,
    /// URL that indicates a 2FA or verification wall.
    pub two_factor_link: String,
    /// Page to visit before validating, when static validation is on.
    pub redirect_link: String,
    /// Require a capture selector (or a logged-in marker) before accepting a URL match.
    pub static_link_validation: bool,
    /// Typing speed percentage; delays are `15 / (speed + 1)` seconds.
    pub speed_percentage: f64,
    /// Pause before the email field.
    pub sleep_email: f64,
    /// Pause before the password field.
    pub sleep_password: f64,
    /// Pause before the submit button.
    pub sleep_submit: f64,
    /// Type one character at a time with jitter.
    pub human_typing: bool,
    /// Tab+Enter last resort, and whether it is enabled.
    pub tab_nav: KeyboardNavOptions,
    /// Whether the Tab+Enter last resort may run.
    pub tab_nav_enabled: bool,
    /// Upper bound on CAPTCHA solve attempts; zero means unbounded like the reference.
    pub max_captcha_attempts: usize,
    /// Optional bound on the submit-time CAPTCHA token wait. The reference
    /// waits indefinitely; `None` keeps that behaviour.
    pub captcha_wait: Option<Duration>,
    /// Run the Cloudflare click solver after navigation. Enabled by default,
    /// matching the reference, which calls it unconditionally and ignores
    /// failures.
    pub cloudflare_solver: bool,
}

impl Default for CheckSettings {
    fn default() -> Self {
        Self {
            selectors: SelectorSet::default(),
            valid_link: String::new(),
            custom_valid_link: String::new(),
            two_factor_link: String::new(),
            redirect_link: String::new(),
            static_link_validation: false,
            speed_percentage: 500.0,
            sleep_email: 25.0,
            sleep_password: 25.0,
            sleep_submit: 25.0,
            human_typing: false,
            tab_nav: KeyboardNavOptions::default(),
            tab_nav_enabled: false,
            max_captcha_attempts: 0,
            captcha_wait: None,
            cloudflare_solver: true,
        }
    }
}

impl CheckSettings {
    /// The reference's inter-step delay: `15 / (speed + 1)` seconds.
    pub fn step_delay_ms(&self) -> u64 {
        let divisor = self.speed_percentage + 1.0;
        if divisor <= 0.0 {
            return 0;
        }
        ((15.0 / divisor) * 1000.0).round().max(0.0) as u64
    }
}

/// One account to check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Account {
    /// Login.
    pub email: String,
    /// Password.
    pub password: String,
}

impl Account {
    /// Build an account.
    pub fn new(email: impl Into<String>, password: impl Into<String>) -> Self {
        Self {
            email: email.into(),
            password: password.into(),
        }
    }
}

/// Outcome of one account check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// Custom valid link matched and passed validation.
    ValidCustom,
    /// Valid link matched and passed validation.
    Valid,
    /// 2FA or verification wall reached.
    TwoFactor,
    /// CAPTCHA gate reached, prompting a re-check.
    Captcha,
    /// Login failed.
    Invalid,
    /// The sequence could not complete.
    Aborted(String),
}

impl Verdict {
    /// Whether the account is usable.
    pub fn is_valid(&self) -> bool {
        matches!(self, Verdict::Valid | Verdict::ValidCustom)
    }

    /// Short machine-readable label.
    pub fn label(&self) -> &'static str {
        match self {
            Verdict::ValidCustom => "valid_custom",
            Verdict::Valid => "valid",
            Verdict::TwoFactor => "two_factor",
            Verdict::Captcha => "captcha",
            Verdict::Invalid => "invalid",
            Verdict::Aborted(_) => "aborted",
        }
    }
}

/// What one check produced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckReport {
    /// Final verdict.
    pub verdict: Verdict,
    /// URL the browser finished on.
    pub final_url: String,
    /// Diagnostics written when static validation failed.
    pub diagnostics: Vec<PathBuf>,
}

/// Solves an image CAPTCHA; the reference's unified dispatcher.
pub trait CaptchaSolver {
    /// Solve `image_png`, given the solutions already tried.
    fn solve_image(
        &mut self,
        image_png: Vec<u8>,
        previous: &[String],
    ) -> impl Future<Output = Option<String>>;
}

/// A solver that is not configured, matching the reference's `keys` guard.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoCaptchaSolver;

impl CaptchaSolver for NoCaptchaSolver {
    async fn solve_image(&mut self, _image_png: Vec<u8>, _previous: &[String]) -> Option<String> {
        None
    }
}

/// AI self-discovery tier: locate a field the selectors and heuristics missed.
pub trait FieldDiscovery {
    /// Fill `role` with `value`; `true` when the field was located and filled.
    fn discover_and_fill(
        &mut self,
        page: &mut impl AutomationPage,
        role: FieldRole,
        value: &str,
    ) -> impl Future<Output = bool>;
}

/// Discovery that reports the tier as unavailable, so the sequence aborts the
/// way the reference does when self-discovery fails.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoDiscovery;

impl FieldDiscovery for NoDiscovery {
    async fn discover_and_fill(
        &mut self,
        _page: &mut impl AutomationPage,
        _role: FieldRole,
        _value: &str,
    ) -> bool {
        false
    }
}

/// Lifecycle hook dispatch for one account.
pub trait LifecycleHooks {
    /// Run every rule registered for `hook`.
    fn fire(
        &mut self,
        page: &mut impl AutomationPage,
        hook: &str,
        email: &str,
        password: &str,
    ) -> impl Future<Output = ()>;
}

/// Hooks that do nothing, for callers without rule sets.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoHooks;

impl LifecycleHooks for NoHooks {
    async fn fire(
        &mut self,
        _page: &mut impl AutomationPage,
        _hook: &str,
        _email: &str,
        _password: &str,
    ) {
    }
}

/// Where results are appended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResultSink {
    /// Result directory holding `valid.txt`, `custom.txt`, and diagnostics.
    pub folder: PathBuf,
}

impl ResultSink {
    /// Build a sink for `folder`.
    pub fn new(folder: impl Into<PathBuf>) -> Self {
        Self {
            folder: folder.into(),
        }
    }

    fn append(&self, file: &str, line: &str) -> std::io::Result<PathBuf> {
        std::fs::create_dir_all(&self.folder)?;
        let path = self.folder.join(file);
        let mut existing = std::fs::read_to_string(&path).unwrap_or_default();
        existing.push_str(line);
        existing.push('\n');
        std::fs::write(&path, existing)?;
        Ok(path)
    }
}

/// Run one account through the login sequence and classify the outcome.
pub async fn run_account_check<P, C, D, L>(
    page: &mut P,
    solver: &mut C,
    discovery: &mut D,
    hooks: &mut L,
    account: &Account,
    website_link: &str,
    settings: &CheckSettings,
) -> CheckReport
where
    P: AutomationPage,
    C: CaptchaSolver,
    D: FieldDiscovery,
    L: LifecycleHooks,
{
    let mut aborted: Option<String> = None;

    hooks
        .fire(page, "before_open_url", &account.email, &account.password)
        .await;
    page.log(LogLevel::Info, &format!("Opening website: {website_link}"));
    if !crate::locators::ensure_session(page, website_link, 3).await {
        return CheckReport {
            verdict: Verdict::Aborted("browser session could not be established".to_string()),
            final_url: String::new(),
            diagnostics: Vec::new(),
        };
    }
    hooks
        .fire(page, "page_dom_ready", &account.email, &account.password)
        .await;

    // Cloudflare's Turnstile/interstitial gate sits between navigation and the
    // login form. The reference solves it here and treats any failure as
    // non-fatal: the field tiers below still run and decide the verdict.
    if settings.cloudflare_solver {
        let outcome = crate::cloudflare::solve_cloudflare_challenge(
            page,
            &crate::cloudflare::SolverOptions::default(),
        )
        .await;
        match outcome {
            crate::cloudflare::SolveOutcome::Solved { attempts } => page.log(
                LogLevel::Info,
                &format!("[Session] Cloudflare challenge cleared on attempt {attempts}."),
            ),
            crate::cloudflare::SolveOutcome::Failed { attempts } => page.log(
                LogLevel::Warning,
                &format!(
                    "[Session] Cloudflare challenge not cleared after {attempts} attempt(s); continuing."
                ),
            ),
            crate::cloudflare::SolveOutcome::NotDetected => {}
        }
    }

    if settings.sleep_email > 0.0 {
        page.log(
            LogLevel::Info,
            &format!(
                "Sleeping for {} seconds before Email field...",
                settings.sleep_email
            ),
        );
        page.pause((settings.sleep_email * 1000.0) as u64).await;
    }

    hooks
        .fire(
            page,
            "before_field_interaction",
            &account.email,
            &account.password,
        )
        .await;

    match fill_field(
        page,
        discovery,
        FieldRole::Email,
        &account.email,
        &settings.selectors.email,
        settings,
    )
    .await
    {
        Ok(true) => {}
        Ok(false) => {
            aborted = Some("AI self-discovery failed to fill email field. Aborting.".to_string())
        }
        Err(error) => aborted = Some(error),
    }

    if aborted.is_none() {
        click_next(page, &settings.selectors.next, "next button", settings).await;
        page.pause(settings.step_delay_ms()).await;

        if settings.sleep_password > 0.0 {
            page.log(
                LogLevel::Info,
                &format!(
                    "Sleeping for {} seconds before Password field...",
                    settings.sleep_password
                ),
            );
            page.pause((settings.sleep_password * 1000.0) as u64).await;
        }
        hooks
            .fire(
                page,
                "before_field_interaction",
                &account.email,
                &account.password,
            )
            .await;

        solve_captcha_loop(
            page,
            solver,
            settings,
            &account.email,
            &account.password,
            hooks,
        )
        .await;

        match fill_field(
            page,
            discovery,
            FieldRole::Password,
            &account.password,
            &settings.selectors.password,
            settings,
        )
        .await
        {
            Ok(true) => {}
            Ok(false) => {
                aborted =
                    Some("AI self-discovery failed to fill password field. Aborting.".to_string())
            }
            Err(error) => aborted = Some(error),
        }
    }

    if aborted.is_none() {
        click_next(
            page,
            &settings.selectors.next_password,
            "second next button",
            settings,
        )
        .await;
        page.pause(settings.step_delay_ms()).await;

        if settings.sleep_submit > 0.0 {
            page.log(
                LogLevel::Info,
                &format!(
                    "Sleeping for {} seconds before Submit button...",
                    settings.sleep_submit
                ),
            );
            page.pause((settings.sleep_submit * 1000.0) as u64).await;
        }

        wait_for_captcha_token(page, settings.captcha_wait).await;
        if settings.selectors.submit.is_empty() {
            page.log(
                LogLevel::Warning,
                "[Account] No submit selector configured; relying on the form's own submission.",
            );
        } else if let Ok(located) = safe_find(
            page,
            &settings.selectors.submit,
            Duration::from_secs(5),
            "submit button",
        )
        .await
        {
            let _ = crate::page::click(page, &located.selector).await;
        } else {
            page.log(
                LogLevel::Warning,
                "[Account] Submit button not found; the form may submit on the password's Enter key.",
            );
            let _ = crate::page::press_key(page, KEY_ENTER, 0).await;
        }
    }

    let final_url = match page.js("return String(location.href);").await {
        Ok(Value::String(url)) => url,
        _ => String::new(),
    };

    let (verdict, diagnostics) = match aborted {
        Some(reason) => (Verdict::Aborted(reason), Vec::new()),
        None => classify(page, &final_url, settings, &account.email).await,
    };

    hooks
        .fire(
            page,
            if verdict.is_valid() {
                "on_success"
            } else {
                "on_failure"
            },
            &account.email,
            &account.password,
        )
        .await;

    page.log(
        match verdict.is_valid() {
            true => LogLevel::Info,
            false => LogLevel::Error,
        },
        &format!(
            "{} Account: {}",
            match verdict.is_valid() {
                true => "Valid",
                false => "Invalid",
            },
            account.email
        ),
    );

    CheckReport {
        verdict,
        final_url,
        diagnostics,
    }
}

/// True when `url` starts with the part of `pattern` before its `*`.
pub fn matches_link(url: &str, pattern: &str) -> bool {
    if pattern.is_empty() {
        return false;
    }
    let prefix = pattern.split('*').next().unwrap_or(pattern);
    !prefix.is_empty() && url.starts_with(prefix)
}

async fn fill_field<P, D>(
    page: &mut P,
    discovery: &mut D,
    role: FieldRole,
    value: &str,
    configured: &str,
    settings: &CheckSettings,
) -> Result<bool, String>
where
    P: AutomationPage,
    D: FieldDiscovery,
{
    page.log(LogLevel::Info, &format!("Locating {}...", role.label()));
    let mut located: Option<Located> = None;
    if !configured.trim().is_empty() {
        located = safe_find(page, configured, Duration::from_secs(5), role.label())
            .await
            .ok();
    }
    if located.is_none() {
        page.log(
            LogLevel::Info,
            "[Account] Standard locator failed. Trying fast heuristic...",
        );
        located = heuristic_find(page, role.kind()).await;
    }
    let Some(located) = located else {
        page.log(
            LogLevel::Warning,
            "[Account] Heuristic also failed. Triggering AI self-discovery fallback...",
        );
        if discovery.discover_and_fill(page, role, value).await {
            return Ok(true);
        }
        if settings.tab_nav_enabled && is_overlay_present(page).await {
            page.log(
                LogLevel::Warning,
                &format!(
                    "[Account] Overlay detected — attempting Tab+Enter keyboard-nav last resort ({} stage).",
                    role.label()
                ),
            );
            tab_and_enter_dismiss(page, settings.tab_nav).await;
        }
        return Ok(false);
    };

    let _ = page.js("document.body.click();").await;
    let _ = crate::page::focus(page, &located.selector).await;
    let _ = crate::page::click(page, &located.selector).await;
    let _ = clear_value(page, &located.selector).await;
    type_value(page, &located.selector, value, settings.human_typing).await;
    Ok(true)
}

async fn heuristic_find(page: &mut impl AutomationPage, kind: FieldKind) -> Option<Located> {
    for selector in selectors_for(kind) {
        if let Some(located) = find_in_frames(page, selector).await {
            return Some(located);
        }
    }
    None
}

async fn type_value(page: &mut impl AutomationPage, selector: &str, value: &str, human: bool) {
    if !human {
        if type_text(page, selector, value).await.unwrap_or(false) {
            return;
        }
        let _ = crate::page::set_value(page, selector, value).await;
        return;
    }
    let _ = crate::page::focus(page, selector).await;
    for character in value.chars() {
        let _ = page
            .cdp(
                "Input.insertText",
                serde_json::json!({"text": character.to_string()}),
            )
            .await;
        let jitter = 40 + (random_u64() % 141);
        page.pause(jitter).await;
    }
}

async fn click_next(
    page: &mut impl AutomationPage,
    selector: &str,
    description: &str,
    settings: &CheckSettings,
) {
    if selector.trim().is_empty() {
        return;
    }
    page.log(
        LogLevel::Info,
        &format!("Locating and clicking {description}..."),
    );
    let mut located = safe_find(page, selector, Duration::from_secs(5), description)
        .await
        .ok();
    if located.is_none() {
        page.log(
            LogLevel::Info,
            "[Account] Standard Next locator failed. Trying fast heuristic...",
        );
        located = heuristic_find(page, FieldKind::Next).await;
    }
    let Some(located) = located else {
        page.log(
            LogLevel::Warning,
            &format!("[Account] {description} not found on page. Skipping (site may use single-page login)."),
        );
        return;
    };
    if crate::page::click(page, &located.selector).await != Ok(true) {
        page.log(
            LogLevel::Warning,
            &format!("[Account] {description} click failed. Skipping step."),
        );
    }
    let _ = settings;
}

async fn solve_captcha_loop<P, C, L>(
    page: &mut P,
    solver: &mut C,
    settings: &CheckSettings,
    email: &str,
    password: &str,
    hooks: &mut L,
) where
    P: AutomationPage,
    C: CaptchaSolver,
    L: LifecycleHooks,
{
    let image_selector = settings.selectors.captcha_image.trim().to_string();
    let input_selector = settings.selectors.captcha_input.trim().to_string();
    if image_selector.is_empty() || input_selector.is_empty() {
        return;
    }
    let mut attempts = 0usize;
    let mut previous: Vec<String> = Vec::new();
    loop {
        attempts += 1;
        if settings.max_captcha_attempts > 0 && attempts > settings.max_captcha_attempts {
            return;
        }
        if find_in_frames(page, &image_selector).await.is_none() {
            return;
        }
        hooks.fire(page, "before_captcha", email, password).await;
        page.log(
            LogLevel::Info,
            &format!("CAPTCHA detected! Starting unified AI dispatcher (Attempt {attempts})..."),
        );
        let image = match element_png(page, &image_selector).await {
            Ok(bytes) => bytes,
            Err(error) => {
                page.log(
                    LogLevel::Warning,
                    &format!("CAPTCHA capture failed: {error}. Retrying..."),
                );
                page.pause(2000).await;
                continue;
            }
        };
        let Some(solution) = solver.solve_image(image, &previous).await else {
            page.log(LogLevel::Warning, "AI Solver failed to solve. Retrying...");
            page.pause(2000).await;
            continue;
        };
        page.log(LogLevel::Info, &format!("AI CAPTCHA solved: {solution}"));
        if find_in_frames(page, &input_selector).await.is_none() {
            page.log(
                LogLevel::Warning,
                "CAPTCHA input field disappeared. Retrying...",
            );
            continue;
        }
        let _ = clear_value(page, &input_selector).await;
        if !type_text(page, &input_selector, &solution)
            .await
            .unwrap_or(false)
        {
            page.log(LogLevel::Warning, "Failed to type CAPTCHA. Retrying...");
            continue;
        }
        hooks.fire(page, "after_captcha", email, password).await;
        if !settings.selectors.captcha_submit.trim().is_empty() {
            if let Ok(located) = safe_find(
                page,
                &settings.selectors.captcha_submit,
                Duration::from_secs(5),
                "captcha submit button",
            )
            .await
            {
                let _ = crate::page::click(page, &located.selector).await;
            }
        }
        page.pause(5000).await;
        if find_in_frames(page, &image_selector).await.is_some() {
            page.log(LogLevel::Warning, "CAPTCHA still present. Retrying...");
            previous.push(solution);
            continue;
        }
        page.log(
            LogLevel::Info,
            "CAPTCHA solved successfully (element gone).",
        );
        return;
    }
}

/// True when any CAPTCHA widget is present on the page.
pub async fn has_captcha_widget(page: &mut impl AutomationPage) -> bool {
    const PROBE: &str = r#"return !!(
        document.querySelector('iframe[src*="recaptcha"]') ||
        document.querySelector('iframe[src*="hcaptcha"]') ||
        document.querySelector('.g-recaptcha') ||
        document.querySelector('[data-sitekey]') ||
        document.querySelector('#g-recaptcha-response') ||
        document.querySelector('textarea[name="g-recaptcha-response"]')
    );"#;
    page.js(PROBE).await == Ok(Value::Bool(true))
}

/// Wait, without a timeout like the reference, until a CAPTCHA token appears or
/// the widget disappears.
pub async fn wait_for_captcha_token(page: &mut impl AutomationPage, limit: Option<Duration>) {
    if !has_captcha_widget(page).await {
        return;
    }
    let deadline = limit.map(|limit| Instant::now() + limit);
    page.log(
        LogLevel::Info,
        "[CAPTCHA] reCAPTCHA/hCaptcha detected on page. Waiting adaptively for browser extension to solve it (no timeout — runs until solved or widget gone)...",
    );
    loop {
        const TOKEN: &str = r#"(function() {
            var ta = document.querySelector('textarea[name="g-recaptcha-response"]') || document.getElementById('g-recaptcha-response');
            if (ta && ta.value && ta.value.length > 20) return 'TOKEN:' + ta.value.substring(0, 40) + '...';
            var hc = document.querySelector('textarea[name="h-captcha-response"]') || document.querySelector('[name="h-captcha-response"]');
            if (hc && hc.value && hc.value.length > 20) return 'TOKEN:' + hc.value.substring(0, 40) + '...';
            var cf = document.querySelector('input[name="cf-turnstile-response"]');
            if (cf && cf.value && cf.value.length > 20) return 'TOKEN:' + cf.value.substring(0, 40) + '...';
            var markers = document.querySelectorAll('.rc-anchor-checked, .rc-anchor-normal-checked, [data-callback-invoked="true"], .captcha-solved');
            if (markers.length > 0) return 'MARKER:solved_marker_detected';
            return null;
        })()"#;
        match page.js(TOKEN).await {
            Ok(Value::String(token)) if !token.is_empty() => {
                page.log(
                    LogLevel::Info,
                    &format!("[CAPTCHA] Browser extension solved CAPTCHA! ({token})"),
                );
                return;
            }
            Ok(_) => {}
            Err(_) => {
                page.log(
                    LogLevel::Warning,
                    "[CAPTCHA] JS execution failed (page may have navigated). Exiting wait loop.",
                );
                return;
            }
        }
        if !has_captcha_widget(page).await {
            return;
        }
        if deadline
            .map(|deadline| Instant::now() >= deadline)
            .unwrap_or(false)
        {
            page.log(
                LogLevel::Warning,
                "[CAPTCHA] Token wait reached its configured limit; continuing without a token.",
            );
            return;
        }
        page.pause(CAPTCHA_POLL.as_millis() as u64).await;
    }
}

async fn classify(
    page: &mut impl AutomationPage,
    final_url: &str,
    settings: &CheckSettings,
    email: &str,
) -> (Verdict, Vec<PathBuf>) {
    page.log(LogLevel::Info, "Checking for valid link...");

    if matches_link(final_url, &settings.custom_valid_link) {
        let (passed, diagnostics) = validate_link(page, settings, email).await;
        return if passed {
            page.log(
                LogLevel::Info,
                &format!("Valid Account Found (custom): {email}"),
            );
            (Verdict::ValidCustom, diagnostics)
        } else {
            (Verdict::Invalid, diagnostics)
        };
    }

    if matches_link(final_url, &settings.two_factor_link) {
        page.log(
            LogLevel::Warning,
            "2FA/Verification Detected! Waiting for resolution...",
        );
        return (Verdict::TwoFactor, Vec::new());
    }

    if matches_link(final_url, &settings.valid_link) {
        let (passed, diagnostics) = validate_link(page, settings, email).await;
        return if passed {
            page.log(LogLevel::Info, &format!("Valid Account Found: {email}"));
            (Verdict::Valid, diagnostics)
        } else {
            (Verdict::Invalid, diagnostics)
        };
    }

    if let Some(reason) = captcha_marker(page, settings).await {
        page.log(
            LogLevel::Error,
            &format!("CAPTCHA triggered according to {reason}"),
        );
        page.log(
            LogLevel::Warning,
            "Re-checking the same account due to wrong captcha.",
        );
        return (Verdict::Captcha, Vec::new());
    }

    (Verdict::Invalid, Vec::new())
}

async fn captcha_marker(
    page: &mut impl AutomationPage,
    settings: &CheckSettings,
) -> Option<String> {
    if let Some((key, selector)) = settings
        .selectors
        .captures
        .iter()
        .find(|(key, _)| key == "captcha_alert")
        .filter(|(_, selector)| !selector.trim().is_empty())
    {
        if find_in_frames(page, selector.trim()).await.is_some() {
            return Some(format!("error alert detection ('{key}')"));
        }
    }
    if let Some((_, selector)) = settings
        .selectors
        .captures
        .iter()
        .find(|(key, _)| key == "captcha_inner_html")
        .filter(|(_, selector)| !selector.is_empty())
    {
        if text_in_all_frames(page, selector).await {
            return Some("inner HTML match".to_string());
        }
    }
    if let Some((_, html)) = settings
        .selectors
        .captures
        .iter()
        .find(|(key, _)| key == "captcha_outer_html")
        .filter(|(_, html)| !html.is_empty())
    {
        if outer_html_in_all_frames(page, html).await {
            return Some("outer HTML match".to_string());
        }
    }
    None
}

async fn validate_link(
    page: &mut impl AutomationPage,
    settings: &CheckSettings,
    email: &str,
) -> (bool, Vec<PathBuf>) {
    if !settings.static_link_validation {
        return (true, Vec::new());
    }
    let mut diagnostics = Vec::new();
    if !settings.redirect_link.is_empty() {
        let current = match page.js("return String(location.href);").await {
            Ok(Value::String(url)) => url,
            _ => String::new(),
        };
        if !matches_link(&current, &settings.redirect_link) {
            page.log(
                LogLevel::Info,
                &format!(
                    "[Static Link Validation] Redirect link specified. Redirecting to {} first...",
                    settings.redirect_link
                ),
            );
            let _ = page.go(&settings.redirect_link).await;
            page.pause(2000).await;
        }
    }

    let selectors = settings.selectors.validation_selectors();
    if selectors.is_empty() {
        page.log(
            LogLevel::Warning,
            "[Static Link Validation] Toggle is ON but no capture CSS selectors are defined — falling back to URL-only validation.",
        );
        return (true, diagnostics);
    }

    page.log(
        LogLevel::Info,
        &format!(
            "[Static Link Validation] Checking for capture selectors: {:?} (timeout up to {}s)...",
            selectors
                .iter()
                .map(|(_, selector)| selector.clone())
                .collect::<Vec<_>>(),
            STATIC_VALIDATION_WINDOW.as_secs()
        ),
    );
    let started = Instant::now();
    while started.elapsed() < STATIC_VALIDATION_WINDOW {
        for (key, selector) in &selectors {
            if find_in_frames(page, selector).await.is_some() {
                page.log(
                    LogLevel::Info,
                    &format!(
                        "[Static Link Validation] CSS selector '{key}' ('{selector}') found in DOM — validity confirmed."
                    ),
                );
                return (true, diagnostics);
            }
        }
        page.pause(1000).await;
    }

    page.log(
        LogLevel::Info,
        "[Static Link Validation] No capture selector found in DOM after 25s. Verifying logged-in session indicators...",
    );
    for indicator in LOGGED_IN_INDICATORS {
        if find_in_frames(page, indicator).await.is_some() {
            page.log(
                LogLevel::Info,
                &format!(
                    "[Static Link Validation] Active logged-in indicator '{indicator}' found in DOM."
                ),
            );
            page.log(
                LogLevel::Info,
                "[Static Link Validation] Capture selectors not found, but active logged-in session confirmed. Marking account VALID.",
            );
            return (true, diagnostics);
        }
    }

    let prefix = format!("static_val_failed_{}", email.replace(['@', '.'], "_"));
    if let Some(folder) = settings
        .selectors
        .captures
        .iter()
        .find_map(|(key, value)| (key == "results_folder").then(|| PathBuf::from(value)))
    {
        let _ = std::fs::create_dir_all(&folder);
        if let Ok(png) = page.screenshot_png().await {
            let path = folder.join(format!("{prefix}.png"));
            if std::fs::write(&path, png).is_ok() {
                page.log(
                    LogLevel::Warning,
                    &format!(
                        "[Diagnostics] Saved failure screenshot to: {}",
                        path.display()
                    ),
                );
                diagnostics.push(path);
            }
        }
        if let Ok(Value::String(source)) = page
            .js("return String(document.documentElement ? document.documentElement.outerHTML : '');")
            .await
        {
            let path = folder.join(format!("{prefix}.html"));
            if std::fs::write(&path, source).is_ok() {
                page.log(
                    LogLevel::Warning,
                    &format!("[Diagnostics] Saved failure page source to: {}", path.display()),
                );
                diagnostics.push(path);
            }
        }
    }

    page.log(
        LogLevel::Error,
        "[Static Link Validation] URL matched but NO CSS capture selectors found after waiting — marking account INVALID.",
    );
    (false, diagnostics)
}

/// Append the account to the file its verdict belongs in.
pub fn record_verdict(sink: &ResultSink, verdict: &Verdict, account: &Account) -> Vec<PathBuf> {
    let line = format!("{}:{}", account.email, account.password);
    let file = match verdict {
        Verdict::Valid | Verdict::ValidCustom if matches!(verdict, Verdict::ValidCustom) => {
            "custom.txt"
        }
        Verdict::Valid | Verdict::ValidCustom => "valid.txt",
        Verdict::TwoFactor => "2fa_required.txt",
        _ => return Vec::new(),
    };
    sink.append(file, &line).into_iter().collect()
}

fn random_u64() -> u64 {
    use rand::RngCore;
    rand::rng().next_u64()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::ScriptedPage;
    use serde_json::json;

    struct FixedSolver {
        solution: Option<String>,
    }

    impl CaptchaSolver for FixedSolver {
        async fn solve_image(
            &mut self,
            _image_png: Vec<u8>,
            _previous: &[String],
        ) -> Option<String> {
            self.solution.clone()
        }
    }

    fn settings() -> CheckSettings {
        CheckSettings {
            selectors: SelectorSet {
                email: "#email".to_string(),
                password: "#password".to_string(),
                next: String::new(),
                next_password: String::new(),
                submit: "#submit".to_string(),
                ..SelectorSet::default()
            },
            speed_percentage: 500.0,
            sleep_email: 0.0,
            sleep_password: 0.0,
            sleep_submit: 0.0,
            captcha_wait: Some(Duration::ZERO),
            // The solver probes the page before any field is looked up; these
            // tests script the page for field work only.
            cloudflare_solver: false,
            ..CheckSettings::default()
        }
    }

    #[test]
    fn step_delay_matches_the_reference_formula() {
        let settings = CheckSettings {
            speed_percentage: 500.0,
            ..CheckSettings::default()
        };
        assert_eq!(settings.step_delay_ms(), 30);
        let settings = CheckSettings {
            speed_percentage: 0.0,
            ..CheckSettings::default()
        };
        assert_eq!(settings.step_delay_ms(), 15_000);
    }

    #[test]
    fn links_match_on_the_wildcard_prefix() {
        assert!(matches_link("https://app.test/home", "https://app.test/*"));
        assert!(matches_link("https://app.test", "https://app.test"));
        assert!(!matches_link("https://other.test", "https://app.test"));
        assert!(!matches_link("https://app.test", ""));
    }

    #[test]
    fn validation_selectors_skip_login_keys_and_blanks() {
        let selectors = SelectorSet {
            captures: vec![
                ("email".to_string(), "#email".to_string()),
                ("balance".to_string(), " #balance ".to_string()),
                ("blank".to_string(), "   ".to_string()),
            ],
            ..SelectorSet::default()
        };
        assert_eq!(
            selectors.validation_selectors(),
            vec![("balance".to_string(), "#balance".to_string())]
        );
    }

    #[test]
    fn verdicts_record_to_the_reference_files() {
        let dir = tempfile::tempdir().expect("tempdir");
        let sink = ResultSink::new(dir.path());
        let account = Account::new("a@test.dev", "secret");
        record_verdict(&sink, &Verdict::Valid, &account);
        record_verdict(&sink, &Verdict::ValidCustom, &account);
        record_verdict(&sink, &Verdict::TwoFactor, &account);
        assert!(record_verdict(&sink, &Verdict::Invalid, &account).is_empty());
        assert_eq!(
            std::fs::read_to_string(dir.path().join("valid.txt")).expect("valid"),
            "a@test.dev:secret\n"
        );
        assert_eq!(
            std::fs::read_to_string(dir.path().join("custom.txt")).expect("custom"),
            "a@test.dev:secret\n"
        );
        assert_eq!(
            std::fs::read_to_string(dir.path().join("2fa_required.txt")).expect("2fa"),
            "a@test.dev:secret\n"
        );
    }

    #[tokio::test]
    async fn valid_link_with_static_validation_disabled_is_accepted() {
        let mut page = ScriptedPage::new();
        page.fallback(Value::Bool(true));
        page.set_ready_state("complete");
        page.set_url("https://app.test/home");
        let mut solver = NoCaptchaSolver;
        let mut discovery = NoDiscovery;
        let mut hooks = NoHooks;
        let mut settings = settings();
        settings.valid_link = "https://app.test/home*".to_string();
        let report = run_account_check(
            &mut page,
            &mut solver,
            &mut discovery,
            &mut hooks,
            &Account::new("a@test.dev", "secret"),
            "https://app.test/login",
            &settings,
        )
        .await;
        assert_eq!(report.verdict, Verdict::Valid);
        assert_eq!(report.final_url, "https://app.test/home");
    }

    #[tokio::test]
    async fn the_cloudflare_solver_probes_the_page_before_field_resolution() {
        let mut page = ScriptedPage::new();
        let mut settings = settings();
        settings.cloudflare_solver = true;
        let report = run_account_check(
            &mut page,
            &mut NoCaptchaSolver,
            &mut NoDiscovery,
            &mut NoHooks,
            &Account::new("a@test.dev", "secret"),
            "https://app.test/login",
            &settings,
        )
        .await;
        assert!(
            page.scripts()
                .iter()
                .any(|script| script.contains("challenges.cloudflare.com")),
            "the challenge probe must run after navigation"
        );
        assert!(
            page.logs()
                .iter()
                .all(|line| !line.contains("Cloudflare challenge")),
            "a clean page logs nothing about Cloudflare"
        );
        assert!(!report.final_url.is_empty());
    }

    #[tokio::test]
    async fn two_factor_link_wins_over_the_valid_link() {
        let mut page = ScriptedPage::new();
        page.fallback(Value::Bool(true));
        page.set_url("https://app.test/verify");
        let mut settings = settings();
        settings.valid_link = "https://app.test/home".to_string();
        settings.two_factor_link = "https://app.test/verify".to_string();
        let report = run_account_check(
            &mut page,
            &mut NoCaptchaSolver,
            &mut NoDiscovery,
            &mut NoHooks,
            &Account::new("a@test.dev", "secret"),
            "https://app.test/login",
            &settings,
        )
        .await;
        assert_eq!(report.verdict, Verdict::TwoFactor);
    }

    #[tokio::test]
    async fn missing_password_field_aborts_with_the_reference_message() {
        let mut page = ScriptedPage::new();
        page.fallback(Value::Bool(false));
        page.push_cdp(json!({"frameTree": {"frame": {"id": "main"}}}));
        let mut settings = settings();
        settings.selectors.email = "#email".to_string();
        settings.selectors.password = "#password".to_string();
        let report = run_account_check(
            &mut page,
            &mut NoCaptchaSolver,
            &mut NoDiscovery,
            &mut NoHooks,
            &Account::new("a@test.dev", "secret"),
            "https://app.test/login",
            &settings,
        )
        .await;
        assert!(matches!(report.verdict, Verdict::Aborted(_)));
    }

    #[tokio::test]
    async fn captcha_loop_types_each_solution_until_the_attempt_limit() {
        let mut page = ScriptedPage::new();
        page.fallback(Value::Bool(true));
        let mut solver = FixedSolver {
            solution: Some("4xt9".to_string()),
        };
        let settings = CheckSettings {
            selectors: SelectorSet {
                captcha_image: "#cap-img".to_string(),
                captcha_input: "#cap-in".to_string(),
                ..settings().selectors
            },
            max_captcha_attempts: 1,
            ..settings()
        };
        let mut hooks = NoHooks;
        solve_captcha_loop(
            &mut page,
            &mut solver,
            &settings,
            "a@test.dev",
            "secret",
            &mut hooks,
        )
        .await;
        assert!(page
            .logs()
            .iter()
            .any(|line| line.contains("AI CAPTCHA solved: 4xt9")));
        let typed = page
            .cdp_calls()
            .iter()
            .find(|(method, _)| method == "Input.insertText")
            .expect("solution typed");
        assert_eq!(typed.1["text"], "4xt9");
    }

    #[tokio::test]
    async fn captcha_loop_returns_immediately_without_an_image() {
        let mut page = ScriptedPage::new();
        page.fallback(Value::Bool(false));
        let mut solver = FixedSolver {
            solution: Some("unused".to_string()),
        };
        let settings = CheckSettings {
            selectors: SelectorSet {
                captcha_image: "#cap-img".to_string(),
                captcha_input: "#cap-in".to_string(),
                ..SelectorSet::default()
            },
            ..CheckSettings::default()
        };
        let mut hooks = NoHooks;
        solve_captcha_loop(
            &mut page,
            &mut solver,
            &settings,
            "a@test.dev",
            "secret",
            &mut hooks,
        )
        .await;
        assert!(page
            .logs()
            .iter()
            .all(|line| !line.contains("CAPTCHA detected")));
    }
}
