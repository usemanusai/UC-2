//! Chrome process kernel for the UC validator.
//!
//! Port of the launch and hygiene half of `engine/kernel/browser_factory.py`.
//! Python drives Chrome through Selenium/undetected-chromedriver; the Rust
//! kernel launches the real Chrome binary with the same flags, the same profile
//! guard, and the same DevTools readiness contract, then exposes the DevTools
//! HTTP surface for target management. The WebSocket CDP session layer builds on
//! top of this crate.
//!
//! Ported pieces:
//!
//! * `_launch_physical_chrome` → [`launch`] / [`LaunchOptions`]
//! * `_unlock_profile` → [`prepare_profile`]
//! * `_prune_tabs_to_one` → [`Browser::prune_tabs`] (DevTools `/json` instead of
//!   Selenium window handles)
//! * `_kill_chrome_processes_for_profile` → [`kill_chrome_processes_for_profile`]

pub mod account;
pub mod cdp;
pub mod cloudflare;
pub mod daemon;
pub mod device_fingerprint;
pub mod discoverer;
pub mod dom_probe;
pub mod error;
pub mod extension_config;
pub mod finder;
pub mod hid;
pub mod interaction;
pub mod keyboard_nav;
pub mod launch;
pub mod locators;
pub mod network;
pub mod orchestrator;
pub mod page;
pub mod process;
pub mod profile;
pub mod rea_bridge;
pub mod reinstaller;
pub mod rules;
pub mod session;
pub mod slider;
pub mod solver_switchboard;
pub mod stealth;
pub mod tab_monitor;
#[cfg(test)]
pub(crate) mod test_support;

pub use account::{
    matches_link, record_verdict, run_account_check, Account, CaptchaSolver, CheckReport,
    CheckSettings, FieldDiscovery, FieldRole, LifecycleHooks, NoCaptchaSolver, NoDiscovery,
    NoHooks, ResultSink, SelectorSet, Verdict,
};
pub use cdp::CdpSession;
pub use device_fingerprint::{DeviceFingerprint, FINGERPRINT_FILE};
pub use cloudflare::{
    challenge_from_signals, detect_challenge, find_challenge_frame, solve_cloudflare_challenge,
    solve_interstitial, solve_turnstile, ChallengeType, SolveOutcome, SolverOptions,
    CHALLENGE_HOST, CHALLENGE_PATH, CLICK_X_OFFSET, SOLVER_WORLD,
};
pub use daemon::{
    CleanupService, Daemon, DaemonConfig, DaemonReport, MonitorService, ProxyService,
    DEFAULT_CLEANUP_INTERVAL_SECS, DEFAULT_MAX_SESSION_AGE_SECS, DEFAULT_MONITOR_INTERVAL_MS,
    DEFAULT_PROXY_INTERVAL_SECS,
};
pub use discoverer::{
    ai_prompt, best_selector, discover as discover_selectors, discover_without_ai, extract_dom,
    heuristic_score, is_dynamic_value, stability_rank, DiscoveredSelectors, DomElement, SelectorAi,
    DOM_EXTRACTION_SCRIPT, DYNAMIC_PATTERN, MIN_CONFIDENCE,
};
pub use error::{BrowserError, BrowserResult};
pub use extension_config::{
    configure_extensions_post_launch, custom_extension_ids, extension_rules, extension_rules_with,
    rule_index_for_extension_id, rule_index_for_manifest, rule_index_for_name,
    rule_index_for_reference, rule_index_for_slug, storage_script, storage_script_for,
    ConfigurationReport, ExtensionConfigurator, ExtensionRule, DEFAULT_CONFIGURE_TIMEOUT,
    KNOWN_DEFAULT_IDS,
};
pub use finder::{detect_error, find_field, page_text, snapshot, BrowserProbe, DetectedError};
pub use hid::{
    hid_spoof_enabled, screen_to_absolute, HidEventSpoofer, IsTrustedPatcher, HID_SPOOF_ENV,
    IS_TRUSTED_PAYLOAD, IS_TRUSTED_PROBE,
};
pub use interaction::{
    bezier_curve, bezier_curve_with_easing, bezier_path, move_mouse_stealth, scroll, type_text,
    typing_operations, MouseOutcome, ScrollStats, TypingOp, TypingStats,
};
pub use keyboard_nav::{tab_and_enter_dismiss, KeyboardNavOptions};
pub use launch::{build_arguments, LaunchOptions};
pub use locators::{
    ensure_session, find_in_frames, html_to_dom_node, safe_find, text_in_all_frames,
    topological_fallback, verify_render_time, FramePath, Located, LocatorError, RenderVerdict,
};
pub use network::{
    check_residential_asn, http2_settings, inject_cookies, inject_cookies_json, ja4_cipher_suites,
    spoofed_network_parameters, AsnLookup, AsnLookupError, AsnRecord, GeoLiteAsn, IpQuality,
    NetworkStealth, QualitySource, CHROME_JA4_CIPHERS, DATACENTER_KEYWORDS, GEOLITE_DB_PATH,
    HTTP2_WINDOW_UPDATE_DELTA, IPAPI_URL, ONLINE_TIMEOUT,
};
pub use orchestrator::{
    plan_schedule, run_account_checks, AccountRunner, OrchestrationSettings, ProgressReporter,
    RunControl, RunSummary, ScheduledAccount, SilentReporter,
};
pub use page::{AutomationPage, LogLevel};
pub use process::{launch, launch_with_retries, Browser, RetryPolicy, TargetInfo};
pub use profile::{prepare_profile, ProfileOutcome};
pub use rea_bridge::{
    bridge_expression, bridge_expression_with, bridge_expression_with_payload, capture_login_form,
    capture_login_form_with, capture_page_evidence, challenge_verdict, challenge_verdict_with,
    live_selectors, live_selectors_with, page_snapshot, page_snapshot_with, ReaChallengeVerdict,
    ReaDomSummary, ReaFieldRole, ReaFormField, ReaFormSummary, ReaFrameSummary, ReaHtmlCapture,
    ReaLinkSummary, ReaLiveSelectorSnapshot, ReaLoginField, ReaLoginFormCapture, ReaPageEvidence,
    ReaPageMeta, ReaPageSnapshot, ReaPageSnapshotOptions, ReaPageText, ReaPostLoginVerdict,
    ReaScriptSummary, ReaSelectorRecord, ReaStorageSummary, ReaTagCount, DEFAULT_BRIDGE_ATTEMPTS,
    DEFAULT_BRIDGE_TIMEOUT_MS,
};
pub use reinstaller::{
    is_automation_command_line, purge, rotate_hwid_with, should_rotate, uuid_v4,
    wipe_fingerprint_state, BrowserReinstaller, HwidOptions, HwidOutcome, PortableReport,
    PurgeOptions, PurgeReport, RegistryError, RegistryWriter, SystemRegistry, AUTOMATION_MARKERS,
    DIGITAL_PRODUCT_ID_VALUE, FINGERPRINT_STATE_DIRS, FINGERPRINT_STATE_FILES, HWID_KEY,
    MACHINE_GUID_VALUE, REGISTRY_CRYPTOGRAPHY, REGISTRY_CURRENT_VERSION,
};
pub use rules::{
    execute_rule_actions, trigger_lifecycle_hook, NetAbort, NetMock, RuleAi, RuleContext,
    RuleOutcome, UnavailableAi,
};
pub use session::{
    find_free_port, session_key, IsolatedSession, SessionAllocation, SessionIsolationManager,
};
pub use solver_switchboard::{
    solver_directory, switchboard_arguments, ActivationReport, LoadedExtension, SolverSwitchboard,
    EXTENSION_DEBUGGING_ARGUMENT, SWITCHBOARD_COMMAND_TIMEOUT,
};
pub use stealth::{
    apply_stealth, install_stealth_source, probe_stealth, StealthConfig, DEFAULT_LANGUAGES,
    DEFAULT_PLATFORM, DEFAULT_VENDOR, DEFAULT_WEBGL_RENDERER, DEFAULT_WEBGL_VENDOR, STEALTH_PROBE,
};
pub use tab_monitor::{
    fetch_tabs, is_chrome_devtools, parse_tabs, port_open, render_tab_line, timestamp, TabInfo,
    TabMonitor, CANDIDATE_PORTS, HTTP_TIMEOUT, LOG_FILE, POLL_INTERVAL, REDISCOVER_EVERY,
    SCAN_CHUNK, SCAN_END, SCAN_START,
};
