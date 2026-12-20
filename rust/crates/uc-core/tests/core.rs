//! Core runtime tests.

use std::sync::Arc;

use serde_json::{Map, Value};
use uc_core::config::{parse_list, parse_settings_document, AppConfig, CaptchaService, ProxyMode};
use uc_core::discovery::{parse_result, validate_css_selector, validate_url};
use uc_core::event_bus::{topics, EventBus, EventHandler};
use uc_core::proxy::{validate_proxy, ProxyRotator, RotationMode};
use uc_core::secure_string::{base64_decode, base64_encode, SecureStringBuffer};

#[test]
fn settings_document_parses_json_and_key_value() {
    let json = r#"{"headless": "true", "thread_count": 3, "proxy_list": ["a", "b"]}"#;
    let parsed = parse_settings_document(json).unwrap();
    assert_eq!(parsed["headless"], "true");
    assert_eq!(parsed["thread_count"], "3");
    assert_eq!(parsed["proxy_list"], "a\nb");

    let lines = "headless=false\n# comment\nthread_count=8\n";
    let parsed = parse_settings_document(lines).unwrap();
    assert_eq!(parsed["headless"], "false");
    assert_eq!(parsed["thread_count"], "8");
}

#[test]
fn settings_document_rejects_malformed_lines() {
    assert!(parse_settings_document("just-a-word").is_err());
    assert!(parse_settings_document("=value").is_err());
}

#[test]
fn config_applies_settings_with_safe_parsing() {
    let mut config = AppConfig::default();
    let settings = parse_settings_document(
        "headless=true\nthread_count=4\nproxy_mode=Rotating Proxies\ncaptcha_service=anticaptcha\nproxy_list=https://1.2.3.4:8080,2.3.4.5:3128\nsession_max_age=120",
    )
    .unwrap();
    config.apply_settings(&settings);
    assert!(config.headless);
    assert_eq!(config.thread_count, 4);
    assert_eq!(config.proxy_mode, ProxyMode::Rotating);
    assert_eq!(config.captcha_service, CaptchaService::Anticaptcha);
    assert_eq!(config.proxy_list.len(), 2);
    assert_eq!(config.session_max_age, 120);

    let mut untouched = AppConfig::default();
    untouched.apply_settings(&parse_settings_document("thread_count=abc").unwrap());
    assert_eq!(untouched.thread_count, 1);
}

#[test]
fn parse_list_handles_newlines_and_commas() {
    assert_eq!(parse_list("a\nb\nc"), vec!["a", "b", "c"]);
    assert_eq!(parse_list("a, b ,c"), vec!["a", "b", "c"]);
    assert!(parse_list("   ").is_empty());
}

#[test]
fn event_bus_delivers_once_per_handler_and_tracks_topic() {
    let bus = EventBus::new();
    let counter = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let observed = Arc::clone(&counter);
    let handler = Arc::new(move |event: &uc_core::event_bus::Event| {
        assert_eq!(event.topic(), topics::CAPTCHA_SOLVED);
        observed.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }) as Arc<dyn EventHandler>;

    bus.subscribe(topics::CAPTCHA_SOLVED, handler.clone());
    bus.subscribe("*", handler.clone());

    let payload: Map<String, Value> =
        Map::from_iter([("service".to_string(), Value::String("rektCaptcha".into()))]);
    let called = bus.publish(topics::CAPTCHA_SOLVED, Some(payload));
    assert_eq!(called, 1);
    assert_eq!(counter.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert_eq!(bus.delivered_count(), 1);

    bus.unsubscribe(topics::CAPTCHA_SOLVED, &handler);
    assert_eq!(bus.publish(topics::CAPTCHA_SOLVED, None), 1);
    bus.unsubscribe_all(None);
    assert_eq!(bus.publish(topics::CAPTCHA_SOLVED, None), 0);
}

#[test]
fn proxy_validation_matches_python_regex() {
    assert_eq!(
        validate_proxy("1.2.3.4:8080"),
        Some("1.2.3.4:8080".to_string())
    );
    assert_eq!(
        validate_proxy("http://user:pass@1.2.3.4:8080"),
        Some("http://user:pass@1.2.3.4:8080".to_string())
    );
    assert_eq!(
        validate_proxy("localhost:3128"),
        Some("localhost:3128".to_string())
    );
    assert_eq!(
        validate_proxy("proxy.example.com:8080"),
        Some("proxy.example.com:8080".to_string())
    );
    assert_eq!(validate_proxy("# comment"), None);
    assert_eq!(validate_proxy("not-a-proxy"), None);
    assert_eq!(validate_proxy("1.2.3.4:8"), None);
}

#[test]
fn rotator_round_robins_and_skips_dead_proxies() {
    let rotator = ProxyRotator::new();
    let loaded = rotator.load(
        &[
            "1.1.1.1:1000".to_string(),
            "2.2.2.2:2000".to_string(),
            "bad-entry".to_string(),
        ],
        RotationMode::Static,
    );
    assert_eq!(loaded, 2);
    assert_eq!(
        rotator.get_next("HTTP"),
        Some("http://1.1.1.1:1000".to_string())
    );
    assert_eq!(
        rotator.get_next("SOCKS5"),
        Some("socks5://2.2.2.2:2000".to_string())
    );

    for _ in 0..3 {
        rotator.report_failure("1.1.1.1:1000");
    }
    assert_eq!(
        rotator.get_next("HTTP"),
        Some("http://2.2.2.2:2000".to_string())
    );
    rotator.report_success("1.1.1.1:1000");
    assert_eq!(rotator.count(), 2);
}

#[test]
fn secure_buffer_zeroes_on_consume() {
    let mut buffer = SecureStringBuffer::new(16);
    buffer.set("hunter2");
    assert_eq!(buffer.peek_length(), 7);
    let consumed = buffer.consume();
    assert_eq!(consumed.as_str(), "hunter2");
    assert!(buffer.is_empty());
    // Re-setting and consuming again must yield the second value only.
    buffer.set("second");
    assert_eq!(buffer.consume().as_str(), "second");
}

#[test]
fn secure_buffer_truncates_to_capacity_minus_one() {
    let mut buffer = SecureStringBuffer::new(4);
    buffer.set("abcdef");
    assert_eq!(buffer.peek_length(), 3);
    assert_eq!(buffer.consume().as_str(), "abc");
}

#[test]
fn base64_round_trip_and_invalid_input() {
    let encoded = base64_encode(b"validator");
    assert_eq!(encoded, "dmFsaWRhdG9y");
    assert_eq!(base64_decode(&encoded).unwrap(), b"validator".to_vec());
    assert!(base64_decode("not-base64!!").is_none());
    assert_eq!(base64_encode(b"a"), "YQ==");
    assert_eq!(base64_decode("YQ==").unwrap(), b"a".to_vec());
}

#[test]
fn discovery_validates_selectors_and_urls() {
    assert_eq!(
        validate_css_selector(Some("input#email")).unwrap(),
        Some("input#email".to_string())
    );
    assert!(validate_css_selector(Some("https://evil.example")).is_err());
    assert!(validate_css_selector(Some("```python")).is_err());
    assert!(validate_css_selector(Some(&"x".repeat(513))).is_err());
    assert_eq!(validate_css_selector(Some("   ")).unwrap(), None);

    assert_eq!(
        validate_url(Some("https://example.com/login")).unwrap(),
        Some("https://example.com/login".to_string())
    );
    assert!(validate_url(Some("ftp://example.com")).is_err());
}

#[test]
fn discovery_result_round_trip() {
    let raw = serde_json::json!({
        "email_field": "input#email",
        "password_field": "input#password",
        "submit_button": "button[type='submit']",
        "auth_pattern": 2,
        "login_url": "https://example.com/login",
        "invalid_inner_html": "  Wrong password  "
    });
    let result = parse_result(raw).unwrap();
    assert!(result.found_any());
    assert_eq!(result.invalid_inner_html.as_deref(), Some("Wrong password"));
    assert!(result.missing_fields().is_empty());
    let gui = result.to_gui_dict();
    assert_eq!(
        gui.get("email_field").map(String::as_str),
        Some("input#email")
    );
    assert_eq!(gui.get("auth_pattern").map(String::as_str), Some("2"));

    let invalid =
        parse_result(serde_json::json!({"email_field": "https://not-a-selector"})).unwrap_err();
    assert!(invalid.to_string().contains("hallucination"));

    let empty = parse_result(serde_json::json!({})).unwrap_err();
    assert!(empty.to_string().contains("at least one login selector"));
}

#[test]
fn discovery_requires_password_only_for_passworded_patterns() {
    let raw = serde_json::json!({
        "email_field": "input#email",
        "submit_button": "button[type='submit']",
        "auth_pattern": 5
    });
    let result = parse_result(raw).unwrap();
    assert!(result.missing_fields().is_empty());
}
