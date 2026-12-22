//! Unit coverage for the helpers that live in `main.rs`.
//!
//! The command façade is thin, but these helpers carry the settings-key contract
//! (`uc settings set`), the table renderer, the duration formatter, and the URL
//! splitting used by `uc check`. They are exercised directly so a regression in
//! a key mapping fails here rather than in a live browser run.

use super::*;
use std::time::Duration;

fn settings() -> uc_core::GuiSettings {
    uc_core::GuiSettings::default()
}

// ── apply_setting: naming rules ─────────────────────────────────────────────

#[test]
fn bare_keys_are_prefixed_with_var() {
    let mut value = settings();
    assert_eq!(
        apply_setting(&mut value, "headless", "true").unwrap(),
        "var_headless"
    );
    assert!(value.headless);
}

#[test]
fn prefixed_keys_are_stored_verbatim() {
    let mut value = settings();
    assert_eq!(
        apply_setting(&mut value, "var_driver_mode", "selenium-stealth").unwrap(),
        "var_driver_mode"
    );
    assert_eq!(value.driver_mode, "selenium-stealth");
}

#[test]
fn telegram_keys_resolve_through_the_capture_alias() {
    let mut value = settings();
    assert_eq!(
        apply_setting(&mut value, "telegram_bot_token", "123:abc").unwrap(),
        "capture_telegram_bot_token"
    );
    assert_eq!(value.telegram_bot_token, "123:abc");

    assert_eq!(
        apply_setting(&mut value, "telegram_chat_id", "-100200").unwrap(),
        "capture_telegram_chat_id"
    );
    assert_eq!(value.telegram_chat_id, "-100200");
}

#[test]
fn capture_keys_written_directly_still_apply() {
    let mut value = settings();
    apply_setting(&mut value, "capture_telegram_bot_token", "token").unwrap();
    assert_eq!(value.telegram_bot_token, "token");
}

#[test]
fn entry_keys_are_not_part_of_the_settings_schema() {
    // The Rust settings document models the `var_`/`capture_` fields only; the
    // `entry_*` values stay in the GUI's own document.
    let mut value = settings();
    let error = apply_setting(
        &mut value,
        "entry_website_target_link",
        "https://example.com",
    )
    .expect_err("entry_ keys are unsupported here");
    assert!(error.to_string().contains("unknown setting"));
}

// ── apply_setting: flags ───────────────────────────────────────────────────

#[test]
fn every_truthy_spelling_enables_a_flag() {
    for raw in ["true", "TRUE", "1", "yes", "YES", "on", "On", "  true  "] {
        let mut value = settings();
        apply_setting(&mut value, "var_incognito_mode", raw).unwrap();
        assert!(
            value.incognito_mode,
            "raw value {raw:?} should enable the flag"
        );
    }
}

#[test]
fn every_other_spelling_disables_a_flag() {
    for raw in ["false", "0", "no", "off", "", "maybe", "2"] {
        let mut value = settings();
        value.incognito_mode = true;
        apply_setting(&mut value, "var_incognito_mode", raw).unwrap();
        assert!(
            !value.incognito_mode,
            "raw value {raw:?} should disable the flag"
        );
    }
}

/// Reads one boolean field of the settings document by key.
type FlagReader = fn(&uc_core::GuiSettings) -> bool;

#[test]
fn each_boolean_key_maps_onto_its_own_field() {
    let cases: [(&str, FlagReader); 12] = [
        ("var_inner_html_capture", |s| s.inner_html_capture),
        ("var_outer_html_capture", |s| s.outer_html_capture),
        ("var_cleanup_enabled", |s| s.cleanup_enabled),
        ("var_telegram_enabled", |s| s.telegram_enabled),
        ("var_load_extensions", |s| s.load_extensions),
        ("var_start_maximized", |s| s.start_maximized),
        ("var_enable_mouse_clicks", |s| s.enable_mouse_clicks),
        ("var_use_database", |s| s.use_database),
        ("var_capture_screenshot", |s| s.capture_screenshot),
        ("var_rektcaptcha_enabled", |s| s.rektcaptcha_enabled),
        ("var_tab_nav_arrow_keys", |s| s.tab_nav_arrow_keys),
        ("var_tab_nav_esc_first", |s| s.tab_nav_esc_first),
    ];
    for (key, read) in cases {
        let mut value = settings();
        let before = read(&value);
        let raw = if before { "false" } else { "true" };
        apply_setting(&mut value, key, raw).unwrap();
        assert_ne!(
            read(&value),
            before,
            "setting {key} did not change its field"
        );
    }
}

// ── apply_setting: numbers ─────────────────────────────────────────────────

#[test]
fn numeric_settings_accept_whitespace_and_reject_junk() {
    let mut value = settings();
    apply_setting(&mut value, "var_tab_nav_max_tabs", " 12 ").unwrap();
    assert_eq!(value.tab_nav_max_tabs, 12);

    let error = apply_setting(&mut value, "var_tab_nav_max_tabs", "twelve").unwrap_err();
    assert!(error.to_string().contains("expects a number"));
    assert_eq!(
        value.tab_nav_max_tabs, 12,
        "a failed parse must not touch the field"
    );
}

#[test]
fn negative_numbers_are_stored_as_given() {
    let mut value = settings();
    apply_setting(&mut value, "var_proxy_fetch_interval", "-5").unwrap();
    assert_eq!(value.proxy_fetch_interval, -5);
}

// ── apply_setting: strings ─────────────────────────────────────────────────

#[test]
fn string_settings_keep_values_verbatim() {
    let mut value = settings();
    apply_setting(&mut value, "var_openrouter_keys", " key-a , key-b ").unwrap();
    assert_eq!(value.openrouter_keys, " key-a , key-b ");

    apply_setting(
        &mut value,
        "var_openrouter_model",
        "google/gemini-3.5-flash-lite",
    )
    .unwrap();
    assert_eq!(value.openrouter_model, "google/gemini-3.5-flash-lite");
}

#[test]
fn empty_string_clears_a_string_setting() {
    let mut value = settings();
    value.claude_proxy_model = "gemini-3.5-flash-lite".to_string();
    apply_setting(&mut value, "var_claude_proxy_model", "").unwrap();
    assert!(value.claude_proxy_model.is_empty());
}

#[test]
fn unknown_settings_are_rejected_with_the_name() {
    let mut value = settings();
    let error = apply_setting(&mut value, "var_not_a_setting", "true").unwrap_err();
    assert!(error.to_string().contains("var_not_a_setting"));
}

#[test]
fn every_documented_gui_key_is_settable() {
    let boolean_keys = [
        "var_inner_html_capture",
        "var_outer_html_capture",
        "var_cleanup_enabled",
        "var_telegram_enabled",
        "var_proxy_enabled",
        "var_dynamic_proxy_enabled",
        "var_load_extensions",
        "var_disable_notifications",
        "var_disable_infobars",
        "var_start_maximized",
        "var_disable_extensions_option",
        "var_headless",
        "var_custom_user_agents",
        "var_enable_mouse_clicks",
        "var_incognito_mode",
        "var_tab_nav_enabled",
        "var_tab_nav_arrow_keys",
        "var_tab_nav_esc_first",
        "var_invalid_account_enabled",
        "var_captcha_wrong_enabled",
        "var_heuristic_invalid_enabled",
        "var_heuristic_captcha_enabled",
        "var_heuristic_valid_enabled",
        "var_static_link_validation",
        "var_use_database",
        "var_capture_screenshot",
        "var_use_same_session",
        "var_claude_proxy_enabled",
        "var_isolation",
        "var_developer_mode",
        "var_jitter",
        "var_reinstall",
        "var_hwid_spoof",
        "var_rektcaptcha_enabled",
        "var_log_ingestion_enabled",
        "var_log_ingestion_isolate",
    ];
    let numeric_keys = [
        "var_tab_nav_max_tabs",
        "var_tab_nav_pause_ms",
        "var_proxy_fetch_interval",
    ];
    let string_keys = [
        "capture_telegram_bot_token",
        "capture_telegram_chat_id",
        "var_proxy_source_url",
        "var_openrouter_keys",
        "var_openrouter_model",
        "var_claude_proxy_url",
        "var_claude_proxy_model",
        "var_proxy_list_path",
        "var_cookie_list_path",
        "var_driver_mode",
    ];

    for key in boolean_keys {
        let mut value = settings();
        apply_setting(&mut value, key, "true")
            .unwrap_or_else(|error| panic!("{key} rejected: {error}"));
    }
    for key in numeric_keys {
        let mut value = settings();
        apply_setting(&mut value, key, "42")
            .unwrap_or_else(|error| panic!("{key} rejected: {error}"));
    }
    for key in string_keys {
        let mut value = settings();
        apply_setting(&mut value, key, "value")
            .unwrap_or_else(|error| panic!("{key} rejected: {error}"));
    }
}

// ── Settings origin ────────────────────────────────────────────────────────

#[test]
fn settings_origin_names_are_stable() {
    assert_eq!(settings_origin_name(uc_core::SettingsOrigin::Main), "main");
    assert_eq!(
        settings_origin_name(uc_core::SettingsOrigin::Backup),
        "backup"
    );
    assert_eq!(
        settings_origin_name(uc_core::SettingsOrigin::Defaults),
        "defaults"
    );
}

// ── Table rendering ───────────────────────────────────────────────────────

#[test]
fn column_pads_short_text_to_the_width() {
    assert_eq!(column("abc", 6), "abc   ");
    assert_eq!(column("", 3), "   ");
    assert_eq!(column("abcdef", 6), "abcdef");
}

#[test]
fn column_truncates_long_text_with_an_ellipsis() {
    assert_eq!(column("abcdefgh", 5), "abcd…");
    assert_eq!(column("abcdefgh", 1), "…");
}

#[test]
fn column_counts_characters_not_bytes() {
    // Four characters, twelve UTF-8 bytes.
    assert_eq!(column("日本語だ", 8), "日本語だ    ");
    assert_eq!(column("日本語だ", 3), "日本…");
}

// ── Durations ─────────────────────────────────────────────────────────────

#[test]
fn durations_render_in_the_coarsest_exact_unit() {
    assert_eq!(format_duration(Duration::from_secs(7200)), "2h");
    assert_eq!(format_duration(Duration::from_secs(3600)), "1h");
    assert_eq!(format_duration(Duration::from_secs(120)), "2m");
    assert_eq!(format_duration(Duration::from_secs(60)), "1m");
    assert_eq!(format_duration(Duration::from_secs(45)), "45s");
    assert_eq!(format_duration(Duration::from_millis(1500)), "1s");
}

#[test]
fn zero_duration_is_reported_in_seconds() {
    // Zero is a multiple of 3600, but "0h" would misreport an instant.
    assert_eq!(format_duration(Duration::from_secs(0)), "0s");
}

// ── Key splitting ─────────────────────────────────────────────────────────

#[test]
fn split_keys_trims_and_drops_empty_entries() {
    assert_eq!(
        split_keys("a, b ,,c , "),
        vec!["a".to_string(), "b".to_string(), "c".to_string()]
    );
    assert!(split_keys("").is_empty());
    assert!(split_keys("  ,  , ").is_empty());
    assert_eq!(split_keys("single"), vec!["single".to_string()]);
}

#[test]
fn split_keys_keeps_internal_punctuation() {
    assert_eq!(
        split_keys("sk-or-v1-aaa.bbb,sk-or-v1-ccc.ddd"),
        vec![
            "sk-or-v1-aaa.bbb".to_string(),
            "sk-or-v1-ccc.ddd".to_string()
        ]
    );
}

// ── URL helpers ───────────────────────────────────────────────────────────

#[test]
fn host_from_url_handles_the_documented_shapes() {
    assert_eq!(
        host_from_url("https://a.b.c/login").as_deref(),
        Some("a.b.c")
    );
    assert_eq!(
        host_from_url("HTTP://EXAMPLE.COM/x").as_deref(),
        Some("example.com")
    );
    assert_eq!(
        host_from_url("https://example.com").as_deref(),
        Some("example.com")
    );
    assert_eq!(
        host_from_url("https://example.com:443/").as_deref(),
        Some("example.com")
    );
    assert_eq!(host_from_url("not a url"), None);
    assert_eq!(host_from_url("ftp://example.com"), None);
}

#[test]
fn pathname_from_url_handles_the_documented_shapes() {
    assert_eq!(
        pathname_from_url("https://example.com/a/b?c=1#d").as_deref(),
        Some("/a/b")
    );
    assert_eq!(pathname_from_url("https://example.com").as_deref(), None);
    assert_eq!(pathname_from_url("").as_deref(), None);
}

// ── AI settings resolution ────────────────────────────────────────────────

#[test]
fn explicit_keys_win_over_an_absent_config() {
    let (keys, model) = resolve_ai_settings(Some("key-aaaaaaaa".to_string()), None).unwrap();
    assert_eq!(keys, vec!["key-aaaaaaaa".to_string()]);
    assert!(model.is_empty());
}

#[test]
fn a_missing_config_file_is_an_error_naming_the_path() {
    let missing = std::path::PathBuf::from("does-not-exist-config.json");
    let error = resolve_ai_settings(None, Some(missing)).expect_err("missing config");
    assert!(error.to_string().contains("does-not-exist-config.json"));
}
