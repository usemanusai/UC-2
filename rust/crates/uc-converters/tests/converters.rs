//! Configuration converter tests.

use uc_converters::formats::ConfigFormat;
use uc_converters::model::{CaptureItem, NativeConfig, Transform};
use uc_converters::parse::{
    analyze_js_selectors, derive_selectors_from_body, from_opk_bytes, parse_loli_or_svb,
    parse_native, to_native,
};
use uc_converters::serialize::{serialize_loli, serialize_native, serialize_opk};

#[test]
fn native_round_trip_preserves_structured_sections() {
    let source = "\
website_target_link=https://target.example/login\n\
css_selector_email=input#email\n\
css_selector_password=input#password\n\
css_selector_submit=button[type='submit']\n\
ban_pattern_1=blocked\n\
ban_pattern_2=rate limit\n\
custom_header_key_1=X-Test\n\
custom_header_val_1=abc\n\
transform_1_op=md5\n\
transform_1_input=<PASS>\n\
transform_1_output=hashed\n\
cap_1_key=Balance\n\
cap_1_type=css\n\
cap_1_selector=.balance\n\
cap_1_attribute=textContent\n\
cap_1_is_capture=True\n\
cap_1_recursive=False\n";

    let config = parse_native(source);
    assert_eq!(
        config.get_str("website_target_link"),
        "https://target.example/login"
    );
    assert_eq!(config.ban_patterns(), vec!["blocked", "rate limit"]);
    assert_eq!(
        config.custom_headers().get("X-Test").map(String::as_str),
        Some("abc")
    );
    assert_eq!(config.transforms().len(), 1);
    assert_eq!(config.transforms()[0].get_str("op"), "md5");
    assert_eq!(config.capture_selectors().len(), 1);
    assert!(config.capture_selectors()[0].get_bool("is_capture", true));

    let rendered = serialize_native(&config);
    assert!(rendered.contains("ban_pattern_1=blocked"));
    assert!(rendered.contains("ban_pattern_2=rate limit"));
    assert!(rendered.contains("custom_header_key_1=X-Test"));
    assert!(rendered.contains("transform_1_op=md5"));
    assert!(rendered.contains("cap_1_selector=.balance"));
    // Structured keys are not emitted as scalars.
    assert!(!rendered.contains("capture_css_selectors="));
    assert!(rendered.ends_with('\n'));

    let reparsed = parse_native(&rendered);
    assert_eq!(reparsed.ban_patterns(), config.ban_patterns());
}

#[test]
fn legacy_capture_keys_are_accepted() {
    let config = parse_native("css_selector_key_1=Username\ncss_selector_1=.user\n");
    let captures = config.capture_selectors();
    assert_eq!(captures.len(), 1);
    assert_eq!(captures[0].get_str("key"), "Username");
    assert_eq!(captures[0].get_str("selector"), ".user");
    assert_eq!(captures[0].get_str("type"), "css");
}

#[test]
fn loli_script_is_parsed_end_to_end() {
    let script = r##"
[SETTINGS]
{
  "Name": "Demo",
  "NeedsProxies": true,
  "OnlySocks": true
}
[SCRIPT]
NAVIGATE "https://target.example/signin"
USEPROXY socks5://user:pass@10.0.0.1:1080
ELEMENTACTION WaitForElement "input#email"
ELEMENTACTION SendKeys "input#email" "<USER>"
ELEMENTACTION Click "button#next"
ELEMENTACTION WaitForElement "input#password"
ELEMENTACTION SendKeys "input#password" "<PASS>"
ELEMENTACTION Click "button#submit"
CONTENT "{\"username\":\"<USER>\",\"password\":\"<PASS>\"}"
EXECUTEJS "document.querySelector('#mail').value = '<USER>'; document.querySelector('#pwd').value = '<PASS>'; document.querySelector('.submit').click();"
SETHEADER "X-Trace" "on"
FUNCTION MD5 "<PASS>" -> VAR "hashed"
SOLVECAPTCHA ReCaptchaV2 "site-key" "https://target.example/signin" -> VAR "captcha_token"
KEYCHECK
  KEY SUCCESS URL Contains "/dashboard"
  KEY SUCCESS Contains "Welcome back"
  KEY FAIL URL Contains "error=true"
  KEY FAIL CSS "#err" Contains "Wrong password"
  KEY RETRY CSS ".captcha" Contains "solve the challenge"
  KEY BAN Contains "rate limit"
PARSE "<SOURCE>" CSS "#balance" "textContent" -> CAP "Balance"
PARSE "<SOURCE>" REGEX "id=(\d+)" Recursive=TRUE Prefix="$" -> VAR "AccountId"
"##;

    let config = parse_loli_or_svb(script);
    assert_eq!(
        config.get_str("website_target_link"),
        "https://target.example/signin"
    );
    // The EXECUTEJS block is analysed after the element actions and, as in the
    // Python parser, its selectors override the earlier ELEMENTACTION values.
    assert_eq!(config.get_str("css_selector_email"), "#mail");
    // The CONTENT body derivation runs after the element actions and rewrites
    // the password selector from the JSON payload key.
    assert_eq!(
        config.get_str("css_selector_password"),
        "input[name='password'], [name='password']"
    );
    assert_eq!(config.get_str("css_selector_next_button"), "button#next");
    assert_eq!(config.get_str("css_selector_submit"), "button#submit");
    assert_eq!(config.get_str("redirect_url"), "/dashboard");
    assert_eq!(config.get_str("website_valid_link"), "Welcome back");
    assert_eq!(config.get_str("invalid_redirect"), "error=true");
    assert_eq!(config.get_str("invalid_error_selector"), "#err");
    assert_eq!(config.get_str("invalid_inner_html"), "Wrong password");
    assert_eq!(config.get_str("captcha_error_selector"), ".captcha");
    assert_eq!(config.get_str("captcha_inner_html"), "solve the challenge");
    assert_eq!(config.get_str("proxy_protocol"), "socks5");
    assert_eq!(config.get_str("proxy_username"), "user");
    assert_eq!(config.get_str("proxy_password"), "pass");
    assert_eq!(config.get_str("proxy_enabled"), "True");
    assert_eq!(config.get_str("proxy_list_path"), "configs/proxies.txt");
    assert_eq!(config.get_str("captcha_type"), "recaptcha_v2");
    assert_eq!(config.get_str("captcha_sitekey"), "site-key");
    assert_eq!(
        config.get_str("captcha_response_field"),
        "g-recaptcha-response"
    );
    assert!(config.ban_patterns().contains(&"rate limit".to_string()));

    let headers = config.custom_headers();
    assert_eq!(headers.get("X-Trace").map(String::as_str), Some("on"));

    let transforms = config.transforms();
    assert_eq!(transforms.len(), 1);
    assert_eq!(transforms[0].get_str("op"), "md5");
    assert_eq!(transforms[0].get_str("input"), "<PASS>");
    assert_eq!(transforms[0].get_str("output"), "hashed");

    let captures = config.capture_selectors();
    assert_eq!(captures.len(), 2);
    assert_eq!(captures[0].get_str("key"), "Balance");
    assert_eq!(captures[0].get_str("selector"), "#balance");
    assert!(captures[0].get_bool("is_capture", true));
    assert_eq!(captures[1].get_str("type"), "regex");
    assert_eq!(captures[1].get_str("pattern"), "id=(\\d+)");
    assert!(captures[1].get_bool("recursive", false));
    assert_eq!(captures[1].get_str("prefix"), "$");

    let sequence = config.fields_sequence();
    assert!(sequence
        .iter()
        .any(|entry| entry.get_str("id") == "css_selector_email"));
    assert!(sequence
        .iter()
        .any(|entry| entry.get_str("id") == "css_selector_submit"));
}

#[test]
fn loli_serialization_emits_every_block() {
    let mut config = NativeConfig::defaults();
    config.set_str("website_target_link", "https://target.example/login");
    config.set_str("css_selector_email", "input#email");
    config.set_str("css_selector_password", "input#password");
    config.set_str("css_selector_submit", "button#submit");
    config.set_str("redirect_url", "/dashboard");
    config.set_str("invalid_error_selector", "#err");
    config.set_str("invalid_inner_html", "Wrong password");
    config.set_str("captcha_error_selector", ".captcha");
    config.set_str("captcha_inner_html", "solve the challenge");
    config.set_ban_patterns(vec!["rate limit".to_string()]);
    config.set_str("captcha_type", "hcaptcha");
    config.set_str("captcha_sitekey", "site-key");
    let mut header_map = indexmap::IndexMap::new();
    header_map.insert("X-Test".to_string(), "abc".to_string());
    config.set_custom_headers(header_map);
    let mut transform = Transform::default();
    transform.set_str("op", "sha256");
    transform.set_str("input", "<PASS>");
    transform.set_str("output", "hashed");
    config.set_transforms(vec![transform]);
    let mut capture = CaptureItem::default();
    capture.set_str("key", "Balance");
    capture.set_str("type", "css");
    capture.set_str("selector", "#balance");
    capture.set_str("attribute", "textContent");
    capture.set_bool("is_capture", true);
    config.set_capture_selectors(vec![capture]);

    let script = serialize_loli(&config, "Demo");
    assert!(script.starts_with("[SETTINGS]"));
    assert!(script.contains("\"Name\": \"Demo\""));
    assert!(script.contains("[SCRIPT]"));
    assert!(script.contains("NAVIGATE \"https://target.example/login\""));
    assert!(script.contains("ELEMENTACTION SendKeys \"input#email\" \"<USER>\""));
    assert!(script.contains("ELEMENTACTION SendKeys \"input#password\" \"<PASS>\""));
    assert!(script.contains("FUNCTION SHA256 \"<PASS>\" -> VAR \"hashed\""));
    assert!(script.contains("SETHEADER \"X-Test\" \"abc\""));
    assert!(script.contains("SOLVECAPTCHA HCaptcha \"site-key\""));
    assert!(script.contains("KEY SUCCESS URL Contains \"/dashboard\""));
    assert!(script.contains("KEY FAIL CSS \"#err\" Contains \"Wrong password\""));
    assert!(script.contains("KEY RETRY CSS \".captcha\" Contains \"solve the challenge\""));
    assert!(script.contains("KEY BAN Contains \"rate limit\""));
    assert!(
        script.contains("PARSE \"<SOURCE>\" CSS \"#balance\" \"textContent\" -> CAP \"Balance\"")
    );

    // Round-trip: parsing the generated script restores the key selectors.
    let reparsed = parse_loli_or_svb(&script);
    assert_eq!(reparsed.get_str("css_selector_email"), "input#email");
    assert_eq!(reparsed.get_str("redirect_url"), "/dashboard");
}

#[test]
fn opk_archive_wraps_config_and_script() {
    let mut config = NativeConfig::defaults();
    config.set_str("website_target_link", "https://target.example/login");
    config.set_str("proxy_list_path", "configs/proxies.txt");
    config.set_str("css_selector_email", "input#email");

    let bytes = serialize_opk(&config, "Packed").unwrap();
    assert!(bytes.starts_with(b"PK"));

    let parsed = from_opk_bytes(&bytes);
    assert!(parsed.success, "{:?}", parsed.error);
    let text = parsed.data.unwrap().as_text();
    let reparsed = parse_native(&text);
    assert_eq!(
        reparsed.get_str("website_target_link"),
        "https://target.example/login"
    );
    assert_eq!(reparsed.get_str("css_selector_email"), "input#email");
}

#[test]
fn opk_plain_loliscrip_fallback_is_supported() {
    let script = "NAVIGATE \"https://plain.example\"\nKEY SUCCESS URL Contains \"/home\"\n";
    let parsed = from_opk_bytes(script.as_bytes());
    assert!(parsed.success);
    let config = parse_native(&parsed.data.unwrap().as_text());
    assert_eq!(
        config.get_str("website_target_link"),
        "https://plain.example"
    );
    assert_eq!(config.get_str("redirect_url"), "/home");
}

#[test]
fn opk_direct_text_parsing_reports_the_documented_error() {
    let result = to_native("anything", ConfigFormat::Opk);
    assert!(!result.success);
    assert_eq!(
        result.error.as_deref(),
        Some("Direct parsing of OPK binary data requires from_opk_bytes method.")
    );
}

#[test]
fn selectors_derive_from_json_and_query_bodies() {
    let (email, password) = derive_selectors_from_body(r#"{"user":"<USER>","pass":"<PASS>"}"#);
    assert_eq!(email.as_deref(), Some("input[name='user'], [name='user']"));
    assert_eq!(
        password.as_deref(),
        Some("input[name='pass'], [name='pass']")
    );

    let (email, password) = derive_selectors_from_body("email=<USER>&secret=<PASS>&other=1");
    assert_eq!(
        email.as_deref(),
        Some("input[name='email'], [name='email']")
    );
    assert_eq!(
        password.as_deref(),
        Some("input[name='secret'], [name='secret']")
    );
}

#[test]
fn javascript_selector_analysis_covers_dom_apis() {
    let code = "document.querySelector('#mail').value='<USER>'; document.querySelector('#pwd').value='<PASS>'; document.querySelector('.submit').click();";
    let (email, password, click) = analyze_js_selectors(code);
    assert_eq!(email.as_deref(), Some("#mail"));
    // `#pwd` does not contain "pass", so — exactly like the Python parser — the
    // password selector is not derived from this query.
    assert_eq!(password, None);
    assert_eq!(click.as_deref(), Some(".submit"));

    let code = "document.getElementById('login').value='<USER>'; document.getElementsByName('password')[0].value='<PASS>';";
    let (email, password, _) = analyze_js_selectors(code);
    assert_eq!(email.as_deref(), Some("#login"));
    assert_eq!(password.as_deref(), Some("[name='password']"));
}

#[test]
fn bare_captcha_keywords_enable_rektcaptcha() {
    let script = "NAVIGATE \"https://target.example\"\nHCAPTCHA challenge present\n";
    let config = parse_loli_or_svb(script);
    assert_eq!(config.get_str("rektcaptcha_enabled"), "True");
    assert_eq!(config.get_str("captcha_type"), "hcaptcha");
    assert_eq!(
        config.get_str("captcha_response_field"),
        "h-captcha-response"
    );
}

#[test]
fn format_inference_from_paths() {
    assert_eq!(
        ConfigFormat::from_path(std::path::Path::new("x.loli")),
        Some(ConfigFormat::Loli)
    );
    assert_eq!(
        ConfigFormat::from_path(std::path::Path::new("nested/config.OPK")),
        Some(ConfigFormat::Opk)
    );
    assert_eq!(ConfigFormat::parse("silverbullet"), Some(ConfigFormat::Svb));
    assert_eq!(ConfigFormat::parse("bogus"), None);
}
