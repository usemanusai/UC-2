//! Serialization of native configurations to every supported format.

use std::io::{Cursor, Write};

use indexmap::IndexMap;
use serde_json::Value;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

use crate::formats::{ConfigFormat, ConversionResult, ConverterError};
use crate::model::NativeConfig;

/// Keys serialized as structured sections rather than scalars.
const STRUCTURED_KEYS: [&str; 4] = [
    "capture_css_selectors",
    "ban_patterns",
    "custom_headers",
    "pre_auth_transforms",
];

/// Serialize to the native `key=value` configuration.
pub fn serialize_native(config: &NativeConfig) -> String {
    let mut lines: Vec<String> = Vec::new();

    for (key, value) in config.entries() {
        if STRUCTURED_KEYS.contains(&key.as_str()) {
            continue;
        }
        let rendered = match value {
            Value::String(text) => text.clone(),
            Value::Bool(flag) => {
                if *flag {
                    "True".to_string()
                } else {
                    "False".to_string()
                }
            }
            other => other.to_string(),
        };
        lines.push(format!("{key}={rendered}"));
    }

    for (index, pattern) in config.ban_patterns().iter().enumerate() {
        lines.push(format!("ban_pattern_{}={}", index + 1, pattern));
    }

    for (index, (name, value)) in config.custom_headers().iter().enumerate() {
        lines.push(format!("custom_header_key_{}={}", index + 1, name));
        lines.push(format!("custom_header_val_{}={}", index + 1, value));
    }

    for (index, transform) in config.transforms().iter().enumerate() {
        for (field, value) in transform.fields() {
            let rendered = match value {
                Value::String(text) => text.clone(),
                other => other.to_string(),
            };
            lines.push(format!("transform_{}_{}={}", index + 1, field, rendered));
        }
    }

    for (index, item) in config.capture_selectors().iter().enumerate() {
        for (field, value) in item.fields() {
            let rendered = match value {
                Value::String(text) => text.clone(),
                Value::Bool(flag) => {
                    if *flag {
                        "True".to_string()
                    } else {
                        "False".to_string()
                    }
                }
                other => other.to_string(),
            };
            lines.push(format!("cap_{}_{}={}", index + 1, field, rendered));
        }
    }

    lines.join("\n") + "\n"
}

/// Serialize to OpenBullet 1 LoliScript.
pub fn serialize_loli(config: &NativeConfig, name: &str) -> String {
    let mut lines: Vec<String> = Vec::new();
    lines.push("[SETTINGS]".to_string());

    let has_proxies =
        config.truthy("proxy_enabled", false) || !config.get_str("proxy_list_path").is_empty();
    let proxy_protocol = {
        let value = config.get_str("proxy_protocol").to_lowercase();
        if value.is_empty() {
            "http".to_string()
        } else {
            value
        }
    };
    let only_socks = proxy_protocol == "socks4" || proxy_protocol == "socks5";

    let settings = serde_json::json!({
        "Name": name,
        "SuggestedBots": 100,
        "LastModified": "2026-07-02T00:00:00",
        "AdditionalInfo": "Translated via Validator Pro v2 ConfigConverter Engine",
        "Author": "ValidatorProV2",
        "Version": "1.0.0",
        "IgnoreResponseSize": false,
        "NeedsProxies": has_proxies,
        "OnlySocks": only_socks,
        "OnlySsl": false,
        "MaxRedirects": 8,
        "EncodeCredentials": false,
    });
    lines.push(serde_json::to_string_pretty(&settings).expect("settings JSON"));
    lines.push(String::new());
    lines.push("[SCRIPT]".to_string());

    if has_proxies {
        let username = config.get_str("proxy_username");
        let password = config.get_str("proxy_password");
        if !username.is_empty() && !password.is_empty() {
            lines.push(format!("// Bind {proxy_protocol} proxies with credentials"));
            lines.push(format!(
                "USEPROXY {proxy_protocol}://{username}:{password}@<proxy_host>:<proxy_port>"
            ));
        } else {
            lines.push(format!(
                "// Bind {proxy_protocol} proxies dynamically with residential rotation"
            ));
            lines.push("USEPROXY TRUE".to_string());
        }
    }

    if config.truthy("isolation_enabled", true) {
        lines.push("BROWSERACTION ClearCookies".to_string());
        lines.push(
            "EXECUTEJS \"window.localStorage.clear(); window.sessionStorage.clear();\"".to_string(),
        );
    }

    lines.push(
        "EXECUTEJS \"Object.defineProperty(navigator, 'webdriver', {get: () => undefined})\""
            .to_string(),
    );
    lines.push("EXECUTEJS \"window.chrome = {runtime: {}}\"".to_string());

    if config.truthy("hwid_spoof_enabled", true) {
        lines.push("// Spoof WebGL fingerprint vendor and renderer".to_string());
        lines.push(
            "EXECUTEJS \"const getParam = WebGLRenderingContext.prototype.getParameter; WebGLRenderingContext.prototype.getParameter = function(p) { if (p===37445) return 'Intel Inc.'; if (p===37446) return 'Intel(R) Iris(TM) Plus Graphics 640'; return getParam.apply(this, arguments); };\""
                .to_string(),
        );
        lines.push("// Spoof AudioContext channel latency and sampleRate".to_string());
        lines.push(
            "EXECUTEJS \"const origGetChannelData = AudioBuffer.prototype.getChannelData; AudioBuffer.prototype.getChannelData = function() { const data = origGetChannelData.apply(this, arguments); for (let i=0; i<data.length; i+=100) { data[i] += (Math.random() - 0.5) * 1e-5; } return data; };\""
                .to_string(),
        );
        lines.push("// Spoof Screen and Client dimensions".to_string());
        lines.push(
            "EXECUTEJS \"Object.defineProperty(window.screen, 'width', {get: () => 1920}); Object.defineProperty(window.screen, 'height', {get: () => 1080});\""
                .to_string(),
        );
    }

    if config.truthy("jitter_enabled", true) {
        lines.push("// Jitter delay".to_string());
        lines.push("UTILITY Delay \"1500\"".to_string());
    }

    let sequence = config.fields_sequence();
    if !sequence.is_empty() {
        for field in &sequence {
            let identifier = field.get_str("id");
            let field_type = {
                let value = field.get_str("type");
                if value.is_empty() {
                    "default".to_string()
                } else {
                    value
                }
            };
            match identifier.as_str() {
                "website_target_link" => {
                    let url = fallback(
                        &config.get_str("website_target_link"),
                        "https://example.com",
                    );
                    lines.push(format!("NAVIGATE \"{url}\""));
                }
                "css_selector_email" => {
                    let selector = config.get_str("css_selector_email");
                    if !selector.is_empty() && selector != crate::model::PLACEHOLDER {
                        lines.push(format!("ELEMENTACTION WaitForElement \"{selector}\""));
                        lines.push(format!("ELEMENTACTION SendKeys \"{selector}\" \"<USER>\""));
                    }
                }
                "css_selector_next_button" => {
                    let selector = config.get_str("css_selector_next_button");
                    if !selector.is_empty() && selector != crate::model::PLACEHOLDER {
                        lines.push(format!("ELEMENTACTION Click \"{selector}\""));
                        lines.push(format!(
                            "UTILITY Delay \"{}00\"",
                            fallback(&config.get_str("sleep_email"), "25")
                        ));
                    }
                }
                "css_selector_password" => {
                    let selector = config.get_str("css_selector_password");
                    if !selector.is_empty() && selector != crate::model::PLACEHOLDER {
                        lines.push(format!("ELEMENTACTION WaitForElement \"{selector}\""));
                        lines.push(format!("ELEMENTACTION SendKeys \"{selector}\" \"<PASS>\""));
                    }
                }
                "css_selector_next_button_password" => {
                    let selector = config.get_str("css_selector_next_button_password");
                    if !selector.is_empty() && selector != crate::model::PLACEHOLDER {
                        lines.push(format!("ELEMENTACTION Click \"{selector}\""));
                        lines.push(format!(
                            "UTILITY Delay \"{}00\"",
                            fallback(&config.get_str("sleep_password"), "25")
                        ));
                    }
                }
                "css_selector_submit" => {
                    let selector = config.get_str("css_selector_submit");
                    if !selector.is_empty() && selector != crate::model::PLACEHOLDER {
                        lines.push(format!("ELEMENTACTION WaitForElement \"{selector}\""));
                        lines.push(format!("ELEMENTACTION Click \"{selector}\""));
                        lines.push(format!(
                            "UTILITY Delay \"{}00\"",
                            fallback(&config.get_str("sleep_submit"), "25")
                        ));
                    }
                }
                _ => match field_type.as_str() {
                    "custom_text" => {
                        let selector = field.get_str("selector");
                        let value = field.get_str("value");
                        if !selector.is_empty() && !value.is_empty() {
                            lines.push(format!("ELEMENTACTION WaitForElement \"{selector}\""));
                            lines
                                .push(format!("ELEMENTACTION SendKeys \"{selector}\" \"{value}\""));
                        }
                    }
                    "custom_click" => {
                        let selector = field.get_str("selector");
                        if !selector.is_empty() {
                            lines.push(format!("ELEMENTACTION WaitForElement \"{selector}\""));
                            lines.push(format!("ELEMENTACTION Click \"{selector}\""));
                        }
                    }
                    "custom_sleep" => {
                        let value = fallback(&field.get_str("value"), "5");
                        match value.parse::<f64>() {
                            Ok(seconds) => lines
                                .push(format!("UTILITY Delay \"{}\"", (seconds * 1000.0) as i64)),
                            Err(_) => lines.push(format!("UTILITY Delay \"{value}\"")),
                        }
                    }
                    _ => {}
                },
            }
        }
    } else {
        let target_link = config.get_str("website_target_link");
        lines.push(format!(
            "NAVIGATE \"{}\"",
            fallback(&target_link, "https://example.com")
        ));
        let email = config.get_str("css_selector_email");
        if !email.is_empty() && email != crate::model::PLACEHOLDER {
            lines.push(format!("ELEMENTACTION WaitForElement \"{email}\""));
            lines.push(format!("ELEMENTACTION SendKeys \"{email}\" \"<USER>\""));
        }
        let next = config.get_str("css_selector_next_button");
        if !next.is_empty() && next != crate::model::PLACEHOLDER {
            lines.push(format!("ELEMENTACTION Click \"{next}\""));
            lines.push(format!(
                "UTILITY Delay \"{}00\"",
                fallback(&config.get_str("sleep_email"), "25")
            ));
        }
        let password = config.get_str("css_selector_password");
        if !password.is_empty() && password != crate::model::PLACEHOLDER {
            lines.push(format!("ELEMENTACTION WaitForElement \"{password}\""));
            lines.push(format!("ELEMENTACTION SendKeys \"{password}\" \"<PASS>\""));
        }
        let next_password = config.get_str("css_selector_next_button_password");
        if !next_password.is_empty() && next_password != crate::model::PLACEHOLDER {
            lines.push(format!("ELEMENTACTION Click \"{next_password}\""));
            lines.push(format!(
                "UTILITY Delay \"{}00\"",
                fallback(&config.get_str("sleep_password"), "25")
            ));
        }
        let submit = config.get_str("css_selector_submit");
        if !submit.is_empty() && submit != crate::model::PLACEHOLDER {
            lines.push(format!("ELEMENTACTION WaitForElement \"{submit}\""));
            lines.push(format!("ELEMENTACTION Click \"{submit}\""));
            lines.push(format!(
                "UTILITY Delay \"{}00\"",
                fallback(&config.get_str("sleep_submit"), "25")
            ));
        }
    }

    for transform in config.transforms() {
        let op = transform.get_str("op").to_uppercase();
        let input = transform.get_str("input");
        let output = transform.get_str("output");
        let param = transform.get_str("param");
        let op_loli = match op.as_str() {
            "MD5" => "MD5".to_string(),
            "SHA256" => "SHA256".to_string(),
            "SHA1" => "SHA1".to_string(),
            "BASE64ENCODE" => "Base64Encode".to_string(),
            "BASE64DECODE" => "Base64Decode".to_string(),
            "URLENCODE" => "UrlEncode".to_string(),
            "URLDECODE" => "UrlDecode".to_string(),
            "HMACSHA256" => "HmacSHA256".to_string(),
            other => {
                let mut chars = other.chars();
                match chars.next() {
                    Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
                    None => String::new(),
                }
            }
        };
        if !input.is_empty() && !output.is_empty() {
            if !param.is_empty() {
                lines.push(format!(
                    "FUNCTION {op_loli} \"{input}\" \"{param}\" -> VAR \"{output}\""
                ));
            } else {
                lines.push(format!(
                    "FUNCTION {op_loli} \"{input}\" -> VAR \"{output}\""
                ));
            }
        }
    }

    for (name, value) in config.custom_headers() {
        lines.push(format!("SETHEADER \"{name}\" \"{value}\""));
    }

    let cookie_path = config.get_str("cookie_list_path");
    if !cookie_path.is_empty() {
        lines.push(format!("// Load cookies from {cookie_path}"));
        lines.push("BROWSERACTION SetCookie \"<cookie_name>\" \"<cookie_value>\"".to_string());
    }

    if config.truthy("rektcaptcha_enabled", true) {
        let caption_type = {
            let value = config.get_str("captcha_type").to_lowercase();
            if value.is_empty() {
                "recaptcha_v2".to_string()
            } else {
                value
            }
        };
        let sitekey = fallback(
            &config.get_str("captcha_sitekey"),
            "6Le-wvkSAAAAAPBqCwGg2Jvq3w4Vw2CY4oG7ja3w",
        );
        let pageurl = if config.get_str("captcha_pageurl").is_empty() {
            fallback(
                &config.get_str("website_target_link"),
                "https://example.com",
            )
        } else {
            config.get_str("captcha_pageurl")
        };
        let response_field = {
            let value = config.get_str("captcha_response_field");
            if value.is_empty() {
                "g-recaptcha-response".to_string()
            } else {
                value
            }
        };

        let dispatch = match caption_type.as_str() {
            "recaptcha_v2" => Some(format!(
                "SOLVECAPTCHA ReCaptchaV2 \"{sitekey}\" \"{pageurl}\" -> VAR \"captcha_token\""
            )),
            "recaptcha_v3" => Some(format!(
                "SOLVECAPTCHA ReCaptchaV3 \"{sitekey}\" \"{pageurl}\" -> VAR \"captcha_token\""
            )),
            "hcaptcha" => Some(format!(
                "SOLVECAPTCHA HCaptcha \"{sitekey}\" \"{pageurl}\" -> VAR \"captcha_token\""
            )),
            "geetest" => Some(format!(
                "SOLVECAPTCHA GeeTest \"{sitekey}\" \"{pageurl}\" -> VAR \"captcha_token\""
            )),
            "funcaptcha" => Some(format!(
                "SOLVECAPTCHA FunCaptcha \"{sitekey}\" \"{pageurl}\" -> VAR \"captcha_token\""
            )),
            "image_select" | "math_captcha" => Some(format!(
                "SOLVECAPTCHA ImageToText \"{pageurl}\" -> VAR \"captcha_token\""
            )),
            "audio_captcha" => Some(format!(
                "SOLVECAPTCHA AudioCaptcha \"{pageurl}\" -> VAR \"captcha_token\""
            )),
            _ => None,
        };
        lines.push(format!("// Solve {caption_type} challenge"));
        lines.push(dispatch.unwrap_or_else(|| {
            format!("SOLVECAPTCHA ReCaptchaV2 \"{sitekey}\" \"{pageurl}\" -> VAR \"captcha_token\"")
        }));
        if !response_field.is_empty() {
            lines.push(format!(
                "EXECUTEJS \"var f=document.getElementById('{response_field}') || document.querySelector('[name=\\\"{response_field}\\\"]'); if(f) f.value='<captcha_token>';\""
            ));
        }
    }

    lines.push("KEYCHECK".to_string());

    let placeholder = crate::model::PLACEHOLDERS;
    let redirect_url = config.get_str("redirect_url");
    if is_meaningful(&redirect_url) {
        lines.push(format!("  KEY SUCCESS URL Contains \"{redirect_url}\""));
    }
    let valid_link = config.get_str("website_valid_link");
    if is_meaningful(&valid_link) {
        lines.push(format!("  KEY SUCCESS Contains \"{valid_link}\""));
    }

    let invalid_redirect = config.get_str("invalid_redirect");
    let invalid_selector = config.get_str("invalid_error_selector");
    let invalid_inner = config.get_str("invalid_inner_html");
    let invalid_outer = config.get_str("invalid_outer_html");
    if is_meaningful(&invalid_redirect) {
        lines.push(format!("  KEY FAIL URL Contains \"{invalid_redirect}\""));
    }
    if is_meaningful(&invalid_selector) {
        if is_meaningful(&invalid_outer) {
            lines.push(format!(
                "  KEY FAIL CSS \"{invalid_selector}\" OuterHTML Contains \"{invalid_outer}\""
            ));
        }
        if is_meaningful(&invalid_inner) {
            lines.push(format!(
                "  KEY FAIL CSS \"{invalid_selector}\" Contains \"{invalid_inner}\""
            ));
        }
    } else if is_meaningful(&invalid_inner) {
        lines.push(format!("  KEY FAIL Contains \"{invalid_inner}\""));
    }

    let captcha_redirect = config.get_str("captcha_redirect");
    let captcha_selector = config.get_str("captcha_error_selector");
    let captcha_inner = config.get_str("captcha_inner_html");
    let captcha_outer = config.get_str("captcha_outer_html");
    if is_meaningful(&captcha_redirect) {
        lines.push(format!("  KEY RETRY URL Contains \"{captcha_redirect}\""));
    }
    if is_meaningful(&captcha_selector) {
        if is_meaningful(&captcha_outer) {
            lines.push(format!(
                "  KEY RETRY CSS \"{captcha_selector}\" OuterHTML Contains \"{captcha_outer}\""
            ));
        }
        if is_meaningful(&captcha_inner) {
            lines.push(format!(
                "  KEY RETRY CSS \"{captcha_selector}\" Contains \"{captcha_inner}\""
            ));
        }
    } else if is_meaningful(&captcha_inner) {
        lines.push(format!("  KEY RETRY Contains \"{captcha_inner}\""));
    }

    for pattern in config.ban_patterns() {
        lines.push(format!("  KEY BAN Contains \"{pattern}\""));
    }

    let _ = placeholder;

    for item in config.capture_selectors() {
        let key = item.get_str("key");
        let capture_type = {
            let value = item.get_str("type").to_lowercase();
            if value.is_empty() {
                "css".to_string()
            } else {
                value
            }
        };
        let source = {
            let value = item.get_str("source");
            if value.is_empty() {
                "<SOURCE>".to_string()
            } else {
                value
            }
        };
        let is_capture = item.get_bool("is_capture", true);
        let recursive = item.get_bool("recursive", false);
        let prefix = item.get_str("prefix");
        let suffix = item.get_str("suffix");
        let destination = if is_capture { "CAP" } else { "VAR" };
        if key.is_empty() {
            continue;
        }
        let mut flags = String::new();
        if recursive {
            flags.push_str(" Recursive=TRUE");
        }
        if !prefix.is_empty() {
            flags.push_str(&format!(" Prefix=\"{prefix}\""));
        }
        if !suffix.is_empty() {
            flags.push_str(&format!(" Suffix=\"{suffix}\""));
        }
        match capture_type.as_str() {
            "css" => {
                let selector = item.get_str("selector");
                let attribute = {
                    let value = item.get_str("attribute");
                    if value.is_empty() {
                        "textContent".to_string()
                    } else {
                        value
                    }
                };
                if !selector.is_empty() {
                    lines.push(format!(
                        "PARSE \"{source}\" CSS \"{selector}\" \"{attribute}\"{flags} -> {destination} \"{key}\""
                    ));
                }
            }
            "lr" => {
                let left = item.get_str("left");
                let right = item.get_str("right");
                lines.push(format!(
                    "PARSE \"{source}\" LR \"{left}\" \"{right}\"{flags} -> {destination} \"{key}\""
                ));
            }
            "json" => {
                let path = item.get_str("path");
                lines.push(format!(
                    "PARSE \"{source}\" JSON \"{path}\"{flags} -> {destination} \"{key}\""
                ));
            }
            "regex" => {
                let pattern = item.get_str("pattern");
                lines.push(format!(
                    "PARSE \"{source}\" REGEX \"{pattern}\"{flags} -> {destination} \"{key}\""
                ));
            }
            _ => {}
        }
    }

    lines.join("\n")
}

/// Serialize to SilverBullet, which extends LoliScript.
pub fn serialize_svb(config: &NativeConfig, name: &str) -> String {
    serialize_loli(config, name)
}

/// Serialize to an OpenBullet 2 `.opk` package.
pub fn serialize_opk(config: &NativeConfig, name: &str) -> Result<Vec<u8>, ConverterError> {
    let mut buffer = Cursor::new(Vec::new());
    {
        let mut writer = ZipWriter::new(&mut buffer);
        let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);

        let has_proxies =
            config.truthy("proxy_enabled", false) || !config.get_str("proxy_list_path").is_empty();
        let target_link = config.get_str("website_target_link");
        let settings = serde_json::json!({
            "name": name,
            "author": "ValidatorProV2",
            "version": "1.0.0",
            "settings": {
                "needsProxies": has_proxies,
                "suggestedBots": 100,
                "target": fallback(&target_link, "https://example.com"),
                "description": "Translated via Validator Pro v2 ConfigConverter Engine",
            },
        });
        writer
            .start_file("config.json", options)
            .map_err(|err| ConverterError::Serialize(err.to_string()))?;
        let settings_json = serde_json::to_string_pretty(&settings)
            .map_err(|err| ConverterError::Serialize(err.to_string()))?;
        writer
            .write_all(settings_json.as_bytes())
            .map_err(|err| ConverterError::Serialize(err.to_string()))?;

        writer
            .start_file("script.loli", options)
            .map_err(|err| ConverterError::Serialize(err.to_string()))?;
        writer
            .write_all(serialize_loli(config, name).as_bytes())
            .map_err(|err| ConverterError::Serialize(err.to_string()))?;

        writer
            .start_file("readme.md", options)
            .map_err(|err| ConverterError::Serialize(err.to_string()))?;
        writer
            .write_all(
                format!("# {name}\n\nConverted by Validator Pro v2 ConfigConverter Engine.")
                    .as_bytes(),
            )
            .map_err(|err| ConverterError::Serialize(err.to_string()))?;

        writer
            .finish()
            .map_err(|err| ConverterError::Serialize(err.to_string()))?;
    }
    Ok(buffer.into_inner())
}

/// Translate a native configuration into an external format.
pub fn to_external(
    config: &NativeConfig,
    target_format: ConfigFormat,
    name: &str,
) -> ConversionResult {
    match target_format {
        ConfigFormat::Native => ConversionResult::ok_text(serialize_native(config)),
        ConfigFormat::Loli => ConversionResult::ok_text(serialize_loli(config, name)),
        ConfigFormat::Svb => ConversionResult::ok_text(serialize_svb(config, name)),
        ConfigFormat::Opk => match serialize_opk(config, name) {
            Ok(bytes) => ConversionResult::ok_bytes(bytes),
            Err(err) => ConversionResult::fail(err.to_string()),
        },
    }
}

fn fallback(value: &str, default: &str) -> String {
    if value.is_empty() || value == crate::model::PLACEHOLDER {
        default.to_string()
    } else {
        value.to_string()
    }
}

fn is_meaningful(value: &str) -> bool {
    !crate::model::PLACEHOLDERS.contains(&value)
}

/// Re-export for callers that build header maps directly.
pub fn header_map(pairs: &[(&str, &str)]) -> IndexMap<String, String> {
    let mut map = IndexMap::new();
    for (name, value) in pairs {
        map.insert((*name).to_string(), (*value).to_string());
    }
    map
}
