//! Parsing of native, LoliScript, SilverBullet, and OPK configurations.

use std::collections::BTreeMap;
use std::io::Read;

use indexmap::IndexMap;
use regex::Regex;
use serde_json::Value;

use crate::formats::{ConfigFormat, ConversionResult, ConverterError};
use crate::model::{CaptureItem, FieldSequenceEntry, NativeConfig, Transform};
use crate::serialize::serialize_native;

fn is_collection(value: &Value) -> bool {
    matches!(value, Value::Array(_) | Value::Object(_))
}

/// Parse a native `key=value` configuration.
pub fn parse_native(raw_data: &str) -> NativeConfig {
    let mut config = NativeConfig::defaults();
    let field_regex = Regex::new(r"^transform_(\d+)_(.+)$").expect("transform regex");
    let capture_regex = Regex::new(r"^cap_(\d+)_(.+)$").expect("capture regex");
    let bare_key_regex = Regex::new(r"^css_selector_key_(\d+)$").expect("bare key regex");
    let bare_selector_regex = Regex::new(r"^css_selector_(\d+)$").expect("bare selector regex");

    let mut capture_raw: BTreeMap<u64, IndexMap<String, Value>> = BTreeMap::new();
    let mut ban_raw: BTreeMap<u64, String> = BTreeMap::new();
    let mut header_key_raw: BTreeMap<u64, String> = BTreeMap::new();
    let mut header_value_raw: BTreeMap<u64, String> = BTreeMap::new();
    let mut transform_raw: BTreeMap<u64, Transform> = BTreeMap::new();

    for line in raw_data.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        let value = value.trim();

        if let Some(existing) = config.get(key) {
            if !is_collection(existing) {
                config.set_str(key, value);
                continue;
            }
            continue;
        }

        if let Some(index) = key.strip_prefix("ban_pattern_") {
            if let Ok(index) = index.parse::<u64>() {
                ban_raw.insert(index, value.to_string());
            }
            continue;
        }
        if let Some(index) = key.strip_prefix("custom_header_key_") {
            if let Ok(index) = index.parse::<u64>() {
                header_key_raw.insert(index, value.to_string());
            }
            continue;
        }
        if let Some(index) = key.strip_prefix("custom_header_val_") {
            if let Ok(index) = index.parse::<u64>() {
                header_value_raw.insert(index, value.to_string());
            }
            continue;
        }
        if let Some(captures) = field_regex.captures(key) {
            if let Some(index) = captures.get(1).and_then(|m| m.as_str().parse::<u64>().ok()) {
                let field = captures.get(2).map(|m| m.as_str()).unwrap_or("");
                let entry = transform_raw.entry(index).or_default();
                entry.set_str(field, value);
            }
            continue;
        }
        if let Some(captures) = capture_regex.captures(key) {
            if let Some(index) = captures.get(1).and_then(|m| m.as_str().parse::<u64>().ok()) {
                let field = captures.get(2).map(|m| m.as_str()).unwrap_or("");
                let entry = capture_raw.entry(index).or_default();
                entry.insert(field.to_string(), Value::String(value.to_string()));
            }
            continue;
        }
        if let Some(captures) = bare_key_regex.captures(key) {
            if let Some(index) = captures.get(1).and_then(|m| m.as_str().parse::<u64>().ok()) {
                let entry = capture_raw.entry(index).or_default();
                entry.insert("key".to_string(), Value::String(value.to_string()));
                if !entry.contains_key("type") {
                    entry.insert("type".to_string(), Value::String("css".to_string()));
                }
            }
            continue;
        }
        if let Some(captures) = bare_selector_regex.captures(key) {
            if let Some(index) = captures.get(1).and_then(|m| m.as_str().parse::<u64>().ok()) {
                let entry = capture_raw.entry(index).or_default();
                entry.insert("selector".to_string(), Value::String(value.to_string()));
                if !entry.contains_key("type") {
                    entry.insert("type".to_string(), Value::String("css".to_string()));
                }
            }
        }
    }

    if !ban_raw.is_empty() {
        config.set_ban_patterns(ban_raw.values().cloned().collect());
    }

    if !header_key_raw.is_empty() || !header_value_raw.is_empty() {
        let mut headers: IndexMap<String, String> = IndexMap::new();
        let indices: std::collections::BTreeSet<u64> = header_key_raw
            .keys()
            .chain(header_value_raw.keys())
            .copied()
            .collect();
        for index in indices {
            let name = header_key_raw.get(&index).cloned().unwrap_or_default();
            let value = header_value_raw.get(&index).cloned().unwrap_or_default();
            if !name.is_empty() {
                headers.insert(name, value);
            }
        }
        config.set_custom_headers(headers);
    }

    if !transform_raw.is_empty() {
        config.set_transforms(transform_raw.values().cloned().collect());
    }

    if !capture_raw.is_empty() {
        let mut captures: Vec<CaptureItem> = Vec::new();
        for entry in capture_raw.values() {
            let mut item = CaptureItem::default();
            for (key, value) in entry {
                item.set_str(
                    key,
                    match value {
                        Value::String(text) => text.clone(),
                        other => other.to_string(),
                    },
                );
            }
            let raw_capture = item.get_str("is_capture");
            item.set_bool(
                "is_capture",
                if raw_capture.is_empty() {
                    true
                } else {
                    raw_capture.eq_ignore_ascii_case("true")
                },
            );
            let raw_recursive = item.get_str("recursive");
            item.set_bool(
                "recursive",
                if raw_recursive.is_empty() {
                    false
                } else {
                    raw_recursive.eq_ignore_ascii_case("true")
                },
            );
            captures.push(item);
        }
        config.set_capture_selectors(captures);
    }

    config
}

/// Translate an external payload into the native configuration.
pub fn to_native(raw_data: &str, file_format: ConfigFormat) -> ConversionResult {
    match file_format {
        ConfigFormat::Native => {
            ConversionResult::ok_text(serialize_native(&parse_native(raw_data)))
        }
        ConfigFormat::Loli | ConfigFormat::Svb => {
            let config = parse_loli_or_svb(raw_data);
            ConversionResult::ok_text(serialize_native(&config))
        }
        ConfigFormat::Opk => ConversionResult::fail(
            "Direct parsing of OPK binary data requires from_opk_bytes method.",
        ),
    }
}

// ── OPK ──────────────────────────────────────────────────────────────────

/// Load an OpenBullet 2 `.opk` archive (or plain LoliScript) into native form.
pub fn from_opk_bytes(zip_bytes: &[u8]) -> ConversionResult {
    use std::io::Cursor;

    let mut reader = match zip::ZipArchive::new(Cursor::new(zip_bytes)) {
        Ok(archive) => archive,
        Err(zip::result::ZipError::InvalidArchive(_)) => {
            let text = String::from_utf8_lossy(zip_bytes).trim().to_string();
            if text.is_empty() {
                return ConversionResult::fail("Not a valid ZIP or LoliScript: empty payload");
            }
            let parsed = parse_loli_or_svb(&text);
            return ConversionResult::ok_text(serialize_native(&parsed));
        }
        Err(err) => return ConversionResult::fail(format!("Not a valid ZIP or LoliScript: {err}")),
    };

    let mut config_json: Option<String> = None;
    let mut script_content = String::new();
    let mut fallback_json: Option<String> = None;
    let names: Vec<String> = reader.file_names().map(str::to_string).collect();

    for name in &names {
        let lower = name.to_lowercase();
        let basename = lower.rsplit('/').next().unwrap_or(&lower);
        if (basename == "config.json" || basename == "config.jsonc") && config_json.is_none() {
            if let Ok(mut file) = reader.by_name(name) {
                let mut buffer = String::new();
                if file.read_to_string(&mut buffer).is_ok() {
                    config_json = Some(buffer);
                }
            }
        } else if (lower.ends_with(".loli")
            || lower.ends_with(".lolicode")
            || lower.ends_with(".script")
            || lower.ends_with(".ls"))
            && script_content.is_empty()
        {
            if let Ok(mut file) = reader.by_name(name) {
                let mut buffer = String::new();
                if file.read_to_string(&mut buffer).is_ok() {
                    script_content = buffer;
                }
            }
        } else if lower.ends_with(".json") && fallback_json.is_none() {
            fallback_json = Some(name.to_string());
        }
    }

    if config_json.is_none() {
        if let Some(name) = fallback_json {
            if let Ok(mut file) = reader.by_name(&name) {
                let mut buffer = String::new();
                if file.read_to_string(&mut buffer).is_ok() {
                    config_json = Some(buffer);
                }
            }
        }
    }

    if config_json.is_none() && script_content.is_empty() {
        for name in &names {
            if let Ok(mut file) = reader.by_name(name) {
                let mut buffer = String::new();
                if file.read_to_string(&mut buffer).is_ok() && !buffer.trim().is_empty() {
                    script_content = buffer;
                    break;
                }
            }
        }
    }

    if config_json.is_none() && script_content.is_empty() {
        return ConversionResult::fail(format!(
            "Could not find a recognisable config or script file inside the .opk package.\nArchive contents: {}",
            if names.is_empty() {
                "(empty)".to_string()
            } else {
                names.join(", ")
            }
        ));
    }

    let mut native = NativeConfig::defaults();

    if let Some(content) = config_json.clone() {
        match serde_json::from_str::<Value>(&content) {
            Ok(Value::Object(metadata)) => {
                let settings = match metadata.get("settings") {
                    Some(Value::Object(settings)) => settings.clone(),
                    _ => metadata.clone(),
                };
                for key in ["target", "url", "startUrl", "starturl", "StartUrl"] {
                    if let Some(value) = settings.get(key).and_then(Value::as_str) {
                        native.set_str("website_target_link", value);
                        break;
                    }
                }
                if let Some(proxy_settings) =
                    settings.get("proxySettings").and_then(Value::as_object)
                {
                    if let Some(mode) = proxy_settings.get("proxyMode").and_then(Value::as_str) {
                        if !mode.is_empty() && !mode.eq_ignore_ascii_case("none") {
                            native.set_str("proxy_mode", mode);
                        }
                    }
                }
                if script_content.is_empty() {
                    for key in ["script", "loliScript", "lolicode", "Script"] {
                        if let Some(value) = metadata.get(key) {
                            script_content = match value {
                                Value::String(text) => text.clone(),
                                other => other.to_string(),
                            };
                            break;
                        }
                    }
                }
            }
            Ok(_) => {
                if script_content.is_empty() {
                    script_content = content;
                }
            }
            Err(_) => {
                if script_content.is_empty() {
                    script_content = content;
                }
            }
        }
    }

    if !script_content.is_empty() {
        let parsed = parse_loli_or_svb(&script_content);
        native.merge_non_placeholder(&parsed);
    }

    ConversionResult::ok_text(serialize_native(&native))
}

// ── LoliScript / SilverBullet ───────────────────────────────────────────

/// Parse LoliScript or SilverBullet content into a native configuration.
pub fn parse_loli_or_svb(script_content: &str) -> NativeConfig {
    let mut config = NativeConfig::defaults();
    let lines: Vec<&str> = script_content.lines().collect();

    let url_regex = Regex::new(r#"(?:REQUEST\s+(?:POST|GET|HEAD)\s+|NAVIGATE\s+)"([^"]+)""#)
        .expect("url regex");
    let urls: Vec<String> = url_regex
        .captures_iter(script_content)
        .map(|captures| captures[1].to_string())
        .collect();
    if let Some(first) = urls.first() {
        config.set_str("website_target_link", first.clone());
        if urls.len() > 1 {
            config.set_str("website_valid_link", urls[urls.len() - 1].clone());
        }
    }

    let action_regex = Regex::new(
        r#"(?:ELEMENTACTION\s+(SendKeys|Click|Type|WaitForElement|Wait)\s+"([^"]+)"(?:\s+"([^"]+)")?|(INPUT|CLICK|TYPE)\s+"([^"]+)"(?:\s+"([^"]+)")?)"#,
    )
    .expect("element action regex");
    let mut last_input_action: Option<String> = None;
    for captures in action_regex.captures_iter(script_content) {
        let first = captures.get(1).map(|m| m.as_str()).unwrap_or("");
        let action_type = if first.is_empty() {
            captures.get(4).map(|m| m.as_str()).unwrap_or("")
        } else {
            first
        }
        .to_uppercase();
        let selector = if captures.get(1).is_some() {
            captures.get(2).map(|m| m.as_str()).unwrap_or("")
        } else {
            captures.get(5).map(|m| m.as_str()).unwrap_or("")
        };
        let value = if captures.get(1).is_some() {
            captures.get(3).map(|m| m.as_str()).unwrap_or("")
        } else {
            captures.get(6).map(|m| m.as_str()).unwrap_or("")
        };

        match action_type.as_str() {
            "SENDKEYS" | "TYPE" | "INPUT" => {
                let selector_lower = selector.to_lowercase();
                if value.contains("<USER>")
                    || value.contains("<USERNAME>")
                    || selector_lower.contains("email")
                    || selector_lower.contains("user")
                {
                    config.set_str("css_selector_email", selector);
                    last_input_action = Some("email".to_string());
                } else if value.contains("<PASS>")
                    || value.contains("<PASSWORD>")
                    || selector_lower.contains("pass")
                {
                    config.set_str("css_selector_password", selector);
                    last_input_action = Some("password".to_string());
                }
            }
            "CLICK" | "CLICKACTION" => {
                if last_input_action.as_deref() == Some("email") {
                    config.set_str("css_selector_next_button", selector);
                    last_input_action = None;
                } else if last_input_action.as_deref() == Some("password")
                    || !config.is_set("css_selector_submit")
                {
                    config.set_str("css_selector_submit", selector);
                    last_input_action = None;
                }
            }
            _ => {}
        }
    }

    let content_regex = Regex::new(r#"\bCONTENT\s+"(.*)""#).expect("content regex");
    for line in &lines {
        if !line.to_uppercase().contains("CONTENT ") {
            continue;
        }
        if let Some(captures) = content_regex.captures(line) {
            let body = captures[1].to_string().replace("\\\"", "\"");
            if body.contains("<USER>")
                || body.contains("<PASS>")
                || body.contains("<USERNAME>")
                || body.contains("<PASSWORD>")
            {
                let (email_selector, password_selector) = derive_selectors_from_body(&body);
                if let Some(selector) = email_selector {
                    config.set_str("css_selector_email", selector);
                }
                if let Some(selector) = password_selector {
                    config.set_str("css_selector_password", selector);
                }
            }
        }
    }

    let js_regex = Regex::new(r#"EXECUTEJS\s+"([^"]+)""#).expect("executejs regex");
    for captures in js_regex.captures_iter(script_content) {
        let code = captures[1].to_string();
        let (email, password, click) = analyze_js_selectors(&code);
        if let Some(selector) = email {
            config.set_str("css_selector_email", selector);
        }
        if let Some(selector) = password {
            config.set_str("css_selector_password", selector);
        }
        if let Some(selector) = click {
            if !config.is_set("css_selector_submit") {
                config.set_str("css_selector_submit", selector);
            }
        }
    }

    apply_key_checks(&mut config, &lines);
    apply_parse_blocks(&mut config, script_content);
    let sequence = rebuild_field_sequence(&config, &lines, &urls);
    if !sequence.is_empty() {
        config.set_fields_sequence(sequence);
    }
    apply_settings_block(&mut config, script_content);
    apply_proxy_credentials(&mut config, script_content);
    apply_captcha_dispatch(&mut config, script_content);
    apply_transforms(&mut config, &lines);
    apply_headers(&mut config, script_content);
    apply_cookie_hint(&mut config, script_content);
    apply_ban_patterns(&mut config, &lines);

    if script_content.contains("EXECUTEJS") || script_content.contains("Delay") {
        config.set_str("hwid_spoof_enabled", "True");
        config.set_str("isolation_enabled", "True");
        config.set_str("jitter_enabled", "True");
    }

    config
}

fn apply_key_checks(config: &mut NativeConfig, lines: &[&str]) {
    let key_url = Regex::new(r#"^KEY\s+(?P<status>[A-Za-z]+)\s+URL\s+\w+\s+"(?P<value>[^"]+)""#)
        .expect("KEY URL regex");
    let key_css = Regex::new(
        r#"^KEY\s+(?P<status>[A-Za-z]+)\s+CSS\s+"(?P<sel>[^"]+)"\s+(?P<cond>\w+(?:\s+\w+)?)\s+"(?P<value>[^"]+)""#,
    )
    .expect("KEY CSS regex");
    let key_plain = Regex::new(
        r#"^KEY\s+(?P<status>[A-Za-z]+)\s+(?:Contains|Matches|Equals)\s+"(?P<value>[^"]+)""#,
    )
    .expect("KEY plain regex");

    let mut ban_patterns = config.ban_patterns();
    for line in lines {
        let trimmed = line.trim();
        if !trimmed.to_uppercase().starts_with("KEY ") {
            continue;
        }

        if let Some(captures) = key_url.captures(trimmed) {
            let status = captures["status"].to_uppercase();
            let value = captures["value"].to_string();
            match status.as_str() {
                "SUCCESS" => {
                    config.set_str("redirect_url", value.clone());
                    config.set_str("redirect_link", value);
                }
                "FAIL" => config.set_str("invalid_redirect", value),
                "RETRY" => config.set_str("captcha_redirect", value),
                "BAN" if !ban_patterns.contains(&value) => {
                    ban_patterns.push(value);
                }
                _ => {}
            }
            continue;
        }

        if let Some(captures) = key_css.captures(trimmed) {
            let status = captures["status"].to_uppercase();
            let selector = captures["sel"].to_string();
            let condition = captures["cond"].to_uppercase().replace(' ', "");
            let value = captures["value"].to_string();
            match status.as_str() {
                "SUCCESS" => {
                    if !config.is_set("website_valid_link") {
                        config.set_str("website_valid_link", value);
                    }
                }
                "FAIL" => {
                    config.set_str("invalid_error_selector", selector);
                    if condition.contains("OUTERHTML") {
                        config.set_str("invalid_outer_html", value);
                    } else {
                        config.set_str("invalid_inner_html", value);
                    }
                }
                "RETRY" => {
                    config.set_str("captcha_error_selector", selector);
                    if condition.contains("OUTERHTML") {
                        config.set_str("captcha_outer_html", value);
                    } else {
                        config.set_str("captcha_inner_html", value);
                    }
                }
                "BAN" if !ban_patterns.contains(&value) => {
                    ban_patterns.push(value);
                }
                _ => {}
            }
            continue;
        }

        if let Some(captures) = key_plain.captures(trimmed) {
            let status = captures["status"].to_uppercase();
            let value = captures["value"].to_string();
            match status.as_str() {
                "SUCCESS" => config.set_str("website_valid_link", value),
                "FAIL" => config.set_str("invalid_inner_html", value),
                "RETRY" => config.set_str("captcha_inner_html", value),
                "BAN" if !ban_patterns.contains(&value) => {
                    ban_patterns.push(value);
                }
                _ => {}
            }
        }
    }

    if !ban_patterns.is_empty() {
        config.set_ban_patterns(ban_patterns);
    }
}

fn apply_parse_blocks(config: &mut NativeConfig, script: &str) {
    let parse_regex = Regex::new(
        r#"PARSE\s+"(?P<source>[^"]*)"\s+(?P<ptype>CSS|LR|JSON|REGEX)\s+"(?P<param1>[^"]+)"(?:\s+"(?P<param2>[^"]+)")?(?P<flags>(?:\s+\w+=(?:TRUE|FALSE|"[^"]*"))*)\s+->\s+(?P<dest>CAP|VAR)\s+"(?P<label>[^"]+)""#,
    )
    .expect("PARSE regex");
    let recursive_regex = Regex::new(r"Recursive=TRUE").expect("recursive flag regex");
    let prefix_regex = Regex::new(r#"Prefix="([^"]*)""#).expect("prefix flag regex");
    let suffix_regex = Regex::new(r#"Suffix="([^"]*)""#).expect("suffix flag regex");

    let mut items: Vec<CaptureItem> = Vec::new();
    for captures in parse_regex.captures_iter(script) {
        let source = if captures.name("source").is_some() {
            captures["source"].to_string()
        } else {
            "<SOURCE>".to_string()
        };
        let ptype = captures["ptype"].to_uppercase();
        let param1 = captures.name("param1").map(|m| m.as_str()).unwrap_or("");
        let param2 = captures.name("param2").map(|m| m.as_str()).unwrap_or("");
        let flags = captures.name("flags").map(|m| m.as_str()).unwrap_or("");
        let dest = captures["dest"].to_uppercase();
        let label = captures.name("label").map(|m| m.as_str()).unwrap_or("");

        let recursive = recursive_regex.is_match(flags);
        let prefix = prefix_regex
            .captures(flags)
            .map(|c| c[1].to_string())
            .unwrap_or_default();
        let suffix = suffix_regex
            .captures(flags)
            .map(|c| c[1].to_string())
            .unwrap_or_default();

        let mut item = CaptureItem::default();
        item.set_str("key", label);
        item.set_str("type", ptype.to_lowercase());
        item.set_str("source", source);
        item.set_bool("is_capture", dest == "CAP");
        item.set_bool("recursive", recursive);
        if !prefix.is_empty() {
            item.set_str("prefix", prefix);
        }
        if !suffix.is_empty() {
            item.set_str("suffix", suffix);
        }

        match ptype.as_str() {
            "CSS" => {
                item.set_str("selector", param1);
                item.set_str(
                    "attribute",
                    if param2.is_empty() {
                        "textContent"
                    } else {
                        param2
                    },
                );
            }
            "LR" => {
                item.set_str("left", param1);
                item.set_str("right", param2);
            }
            "JSON" => item.set_str("path", param1),
            "REGEX" => item.set_str("pattern", param1),
            _ => {}
        }
        items.push(item);
    }

    if !items.is_empty() {
        config.set_capture_selectors(items);
    }
}

fn rebuild_field_sequence(
    config: &NativeConfig,
    lines: &[&str],
    urls: &[String],
) -> Vec<FieldSequenceEntry> {
    let navigate_regex = Regex::new(r#"^NAVIGATE\s+"([^"]+)""#).expect("NAVIGATE regex");
    let action_regex = Regex::new(r#"^ELEMENTACTION\s+([A-Za-z]+)\s+"([^"]+)"(?:\s+"([^"]+)")?"#)
        .expect("ELEMENTACTION regex");
    let delay_regex = Regex::new(r#"^UTILITY\s+Delay\s+"([^"]+)""#).expect("UTILITY regex");

    let mut sequence: Vec<FieldSequenceEntry> = Vec::new();
    let mut custom_index = 1usize;
    let epoch = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0);

    if !urls.is_empty() {
        sequence.push(FieldSequenceEntry::new(&[
            ("id", Value::from("website_target_link")),
            ("type", Value::from("default")),
            ("label", Value::from("Website Target Link (Required):")),
            ("var_name", Value::from("website_target_link")),
        ]));
    }

    for line in lines {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with('[') {
            continue;
        }

        if navigate_regex.is_match(trimmed) {
            if !sequence
                .iter()
                .any(|entry| entry.get_str("id") == "website_target_link")
            {
                sequence.push(FieldSequenceEntry::new(&[
                    ("id", Value::from("website_target_link")),
                    ("type", Value::from("default")),
                    ("label", Value::from("Website Target Link (Required):")),
                    ("var_name", Value::from("website_target_link")),
                ]));
            }
            continue;
        }

        if let Some(captures) = action_regex.captures(trimmed) {
            let action_type = captures[1].to_uppercase();
            let selector = captures[2].to_string();
            let value = captures.get(3).map(|m| m.as_str()).unwrap_or("");
            let selector_lower = selector.to_lowercase();

            match action_type.as_str() {
                "SENDKEYS" | "TYPE" => {
                    if value.contains("<USER>") || value.contains("<USERNAME>") {
                        sequence.push(FieldSequenceEntry::new(&[
                            ("id", Value::from("css_selector_email")),
                            ("type", Value::from("default")),
                            (
                                "label",
                                Value::from("CSS Selector for Email / Username (Required):"),
                            ),
                            ("var_name", Value::from("css_selector_email")),
                            ("selector", Value::from(selector)),
                        ]));
                    } else if value.contains("<PASS>") || value.contains("<PASSWORD>") {
                        sequence.push(FieldSequenceEntry::new(&[
                            ("id", Value::from("css_selector_password")),
                            ("type", Value::from("default")),
                            (
                                "label",
                                Value::from("CSS Selector for Password (Required):"),
                            ),
                            ("var_name", Value::from("css_selector_password")),
                            ("selector", Value::from(selector)),
                        ]));
                    } else {
                        let id = format!("custom_field_{epoch}_{custom_index}");
                        sequence.push(FieldSequenceEntry::new(&[
                            ("id", Value::from(id.clone())),
                            ("type", Value::from("custom_text")),
                            ("label", Value::from(format!("Custom Text {custom_index}"))),
                            ("var_name", Value::from(id)),
                            ("selector", Value::from(selector)),
                            ("value", Value::from(value)),
                        ]));
                        custom_index += 1;
                    }
                }
                "CLICK" => {
                    if selector_lower.contains("next") {
                        if selector_lower.contains("pass") || selector_lower.contains("pwd") {
                            sequence.push(FieldSequenceEntry::new(&[
                                ("id", Value::from("css_selector_next_button_password")),
                                ("type", Value::from("default")),
                                (
                                    "label",
                                    Value::from("CSS Selector for Next Button (Optional):"),
                                ),
                                ("var_name", Value::from("css_selector_next_button_password")),
                                ("selector", Value::from(selector)),
                            ]));
                        } else {
                            sequence.push(FieldSequenceEntry::new(&[
                                ("id", Value::from("css_selector_next_button")),
                                ("type", Value::from("default")),
                                (
                                    "label",
                                    Value::from("CSS Selector for Next Button (Optional):"),
                                ),
                                ("var_name", Value::from("css_selector_next_button")),
                                ("selector", Value::from(selector)),
                            ]));
                        }
                    } else if selector_lower.contains("submit")
                        || selector_lower.contains("login")
                        || selector_lower.contains("signin")
                        || !sequence
                            .iter()
                            .any(|entry| entry.get_str("id") == "css_selector_submit")
                    {
                        sequence.push(FieldSequenceEntry::new(&[
                            ("id", Value::from("css_selector_submit")),
                            ("type", Value::from("default")),
                            (
                                "label",
                                Value::from("CSS Selector for Submit / Login Button (Required):"),
                            ),
                            ("var_name", Value::from("css_selector_submit")),
                            ("selector", Value::from(selector)),
                        ]));
                    } else {
                        let id = format!("custom_field_{epoch}_{custom_index}");
                        sequence.push(FieldSequenceEntry::new(&[
                            ("id", Value::from(id.clone())),
                            ("type", Value::from("custom_click")),
                            ("label", Value::from(format!("Custom Click {custom_index}"))),
                            ("var_name", Value::from(id)),
                            ("selector", Value::from(selector)),
                        ]));
                        custom_index += 1;
                    }
                }
                _ => {}
            }
            continue;
        }

        if let Some(captures) = delay_regex.captures(trimmed) {
            let raw = captures[1].to_string();
            let seconds = match raw.parse::<f64>() {
                Ok(value) => (value / 1000.0).to_string(),
                Err(_) => raw,
            };
            let id = format!("custom_field_{epoch}_{custom_index}");
            sequence.push(FieldSequenceEntry::new(&[
                ("id", Value::from(id.clone())),
                ("type", Value::from("custom_sleep")),
                ("label", Value::from(format!("Custom Sleep {custom_index}"))),
                ("var_name", Value::from(id)),
                ("value", Value::from(seconds)),
            ]));
            custom_index += 1;
        }
    }

    let _ = config;
    sequence
}

fn apply_settings_block(config: &mut NativeConfig, script: &str) {
    let settings_regex = Regex::new(r"(?s)\[SETTINGS\]\s*(\{.*?\})").expect("settings regex");
    if let Some(captures) = settings_regex.captures(script) {
        let raw = captures[1].to_string();
        if let Ok(Value::Object(settings)) = serde_json::from_str::<Value>(&raw) {
            let needs_proxies = settings
                .get("NeedsProxies")
                .or_else(|| settings.get("needsProxies"))
                .map(|value| value.as_bool().unwrap_or(false) || value == "true")
                .unwrap_or(false);
            if needs_proxies {
                config.set_str("proxy_enabled", "True");
                if config.get_str("proxy_list_path").is_empty() {
                    config.set_str("proxy_list_path", "configs/proxies.txt");
                }
            }
            let only_socks = settings
                .get("OnlySocks")
                .or_else(|| settings.get("onlySocks"))
                .map(|value| value.as_bool().unwrap_or(false) || value == "true")
                .unwrap_or(false);
            if only_socks {
                config.set_str("proxy_protocol", "socks5");
            }
        }
    }
}

fn apply_proxy_credentials(config: &mut NativeConfig, script: &str) {
    let proxy_regex = Regex::new(
        r"(?:USEPROXY|PROXY)\s+(?:(socks[45]|http)://)?(?:([^:]+):([^@]+)@)?([^:\s]+):(\d+)",
    )
    .expect("proxy credential regex");
    if let Some(captures) = proxy_regex.captures(script) {
        if let Some(protocol) = captures.get(1) {
            config.set_str("proxy_protocol", protocol.as_str().to_lowercase());
        }
        if let Some(username) = captures.get(2) {
            config.set_str("proxy_username", username.as_str());
        }
        if let Some(password) = captures.get(3) {
            config.set_str("proxy_password", password.as_str());
        }
        config.set_str("proxy_enabled", "True");
    }
}

fn apply_ban_patterns(config: &mut NativeConfig, lines: &[&str]) {
    let ban_regex = Regex::new(r#"^KEY\s+(BAN|RETRY)\s+(?:[A-Za-z]+\s+)?"([^"]+)""#)
        .expect("ban pattern regex");
    let mut patterns: Vec<String> = Vec::new();
    for line in lines {
        if let Some(captures) = ban_regex.captures(line.trim()) {
            patterns.push(captures[2].to_string());
        }
    }
    if patterns.is_empty() {
        return;
    }
    config.set_ban_patterns(patterns.clone());
    for pattern in &patterns {
        let lower = pattern.to_lowercase();
        if [
            "captcha",
            "challenge",
            "robot",
            "bot",
            "verify",
            "blocked",
            "rate",
        ]
        .iter()
        .any(|term| lower.contains(term))
        {
            config.set_str("captcha_error_selector", pattern);
            break;
        }
    }
}

fn apply_captcha_dispatch(config: &mut NativeConfig, script: &str) {
    let solve_regex =
        Regex::new(r#"SOLVECAPTCHA\s+(\S+)\s+"([^"]*)"\s+"([^"]*)""#).expect("SOLVECAPTCHA regex");
    let word_types: BTreeMap<&str, (&str, &str)> = BTreeMap::from([
        ("recaptchav2", ("recaptcha_v2", "g-recaptcha-response")),
        ("recaptchav3", ("recaptcha_v3", "g-recaptcha-response")),
        ("hcaptcha", ("hcaptcha", "h-captcha-response")),
        ("geetest", ("geetest", "")),
        ("funcaptcha", ("funcaptcha", "")),
        ("imagetotext", ("image_select", "")),
        ("audiocaptcha", ("audio_captcha", "")),
    ]);
    let bare_types: BTreeMap<&str, (&str, &str)> = BTreeMap::from([
        ("HCAPTCHA", ("hcaptcha", "h-captcha-response")),
        ("GEETEST", ("geetest", "")),
        ("FUNCAPTCHA", ("funcaptcha", "")),
        ("RECAPTCHAV3", ("recaptcha_v3", "g-recaptcha-response")),
    ]);

    if let Some(captures) = solve_regex.captures(script) {
        let type_word = captures[1].to_lowercase().replace('-', "");
        let sitekey = captures[2].to_string();
        let pageurl = captures[3].to_string();
        let (caption_type, response_field) = word_types
            .get(type_word.as_str())
            .copied()
            .unwrap_or(("recaptcha_v2", "g-recaptcha-response"));
        config.set_str("rektcaptcha_enabled", "True");
        config.set_str("captcha_type", caption_type);
        config.set_str("captcha_sitekey", sitekey);
        config.set_str("captcha_pageurl", pageurl.clone());
        if !response_field.is_empty() {
            config.set_str("captcha_response_field", response_field);
        }
        if !config.is_set("website_target_link") {
            config.set_str("website_target_link", pageurl.clone());
        }
        let current = config.get_str("captcha_inner_html");
        if current.is_empty() || current == "Wrong captcha" || current == crate::model::PLACEHOLDER
        {
            config.set_str("captcha_inner_html", "solve, captcha, challenge");
        }
        return;
    }

    let upper = script.to_uppercase();
    for (keyword, (caption_type, response_field)) in &bare_types {
        if upper.contains(keyword) {
            config.set_str("rektcaptcha_enabled", "True");
            config.set_str("captcha_type", *caption_type);
            if !(*response_field).is_empty() {
                config.set_str("captcha_response_field", *response_field);
            }
            let current = config.get_str("captcha_inner_html");
            if current.is_empty()
                || current == "Wrong captcha"
                || current == crate::model::PLACEHOLDER
            {
                config.set_str("captcha_inner_html", "solve, captcha, challenge");
            }
            break;
        }
    }
    if upper.contains("CAPTCHA") && config.get_str("rektcaptcha_enabled") != "True" {
        config.set_str("rektcaptcha_enabled", "True");
        let current = config.get_str("captcha_inner_html");
        if current.is_empty() || current == "Wrong captcha" || current == crate::model::PLACEHOLDER
        {
            config.set_str("captcha_inner_html", "solve, captcha, challenge");
        }
    }
}

fn apply_transforms(config: &mut NativeConfig, lines: &[&str]) {
    let func_ops: BTreeMap<&str, &str> = BTreeMap::from([
        ("MD5", "md5"),
        ("SHA256", "sha256"),
        ("SHA1", "sha1"),
        ("BASE64ENCODE", "base64encode"),
        ("BASE64DECODE", "base64decode"),
        ("URLENCODE", "urlencode"),
        ("URLDECODE", "urldecode"),
        ("HMACSHA256", "hmacsha256"),
    ]);
    let func_regex = Regex::new(
        r#"^FUNCTION\s+([A-Za-z0-9]+)\s+"([^"]+)"(?:\s+"([^"]+)")?\s+->\s+VAR\s+"([^"]+)""#,
    )
    .expect("FUNCTION regex");

    let mut transforms: Vec<Transform> = Vec::new();
    for line in lines {
        if let Some(captures) = func_regex.captures(line.trim()) {
            let op_raw = captures[1].to_uppercase();
            let input = captures[2].to_string();
            let extra = captures.get(3).map(|m| m.as_str()).unwrap_or("");
            let output = captures[4].to_string();
            let op = func_ops
                .get(op_raw.as_str())
                .map(|value| value.to_string())
                .unwrap_or_else(|| op_raw.to_lowercase());
            let mut transform = Transform::default();
            transform.set_str("op", op);
            transform.set_str("input", input);
            transform.set_str("output", output);
            if !extra.is_empty() {
                transform.set_str("param", extra);
            }
            transforms.push(transform);
        }
    }
    if !transforms.is_empty() {
        config.set_transforms(transforms);
    }
}

fn apply_headers(config: &mut NativeConfig, script: &str) {
    let header_regex =
        Regex::new(r#"(?:SETHEADER|HEADER)\s+"([^"]+)"\s+"([^"]+)""#).expect("header regex");
    let mut headers: IndexMap<String, String> = IndexMap::new();
    for captures in header_regex.captures_iter(script) {
        headers.insert(captures[1].to_string(), captures[2].to_string());
    }
    if !headers.is_empty() {
        config.set_custom_headers(headers);
    }
}

fn apply_cookie_hint(config: &mut NativeConfig, script: &str) {
    let cookie_regex =
        Regex::new(r"(COOKIEJAR|SETCOOKIE|BROWSERACTION\s+SetCookie)").expect("cookie regex");
    if cookie_regex.is_match(script) && config.get_str("cookie_list_path").is_empty() {
        config.set_str("cookie_list_path", "configs/cookies.txt");
    }
}

/// Derive CSS selectors from a JSON or URL-encoded request body.
pub fn derive_selectors_from_body(body: &str) -> (Option<String>, Option<String>) {
    let trimmed = body.trim();
    let mut email_selector: Option<String> = None;
    let mut password_selector: Option<String> = None;

    if trimmed.starts_with('{') && trimmed.ends_with('}') {
        if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(trimmed) {
            for (key, value) in map {
                let rendered = match value {
                    Value::String(text) => text.clone(),
                    other => other.to_string(),
                };
                if rendered.contains("<USER>") || rendered.contains("<USERNAME>") {
                    email_selector = Some(format!("input[name='{key}'], [name='{key}']"));
                } else if rendered.contains("<PASS>") || rendered.contains("<PASSWORD>") {
                    password_selector = Some(format!("input[name='{key}'], [name='{key}']"));
                }
            }
        }
    } else {
        for pair in trimmed.split('&') {
            if pair.is_empty() {
                continue;
            }
            let (raw_key, raw_value) = match pair.split_once('=') {
                Some((key, value)) => (key, value),
                None => (pair, ""),
            };
            let key = urldecode(raw_key);
            let value = urldecode(raw_value);
            if value.contains("<USER>") || value.contains("<USERNAME>") {
                email_selector = Some(format!("input[name='{key}'], [name='{key}']"));
            } else if value.contains("<PASS>") || value.contains("<PASSWORD>") {
                password_selector = Some(format!("input[name='{key}'], [name='{key}']"));
            }
        }
    }
    (email_selector, password_selector)
}

fn urldecode(value: &str) -> String {
    // Decode into bytes first so multi-byte UTF-8 sequences (and malformed
    // percent escapes) are handled without slicing at non-character boundaries.
    let bytes = value.as_bytes();
    let mut decoded: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut index = 0usize;
    while index < bytes.len() {
        match bytes[index] {
            b'%' if index + 2 < bytes.len() => {
                let high = (bytes[index + 1] as char).to_digit(16);
                let low = (bytes[index + 2] as char).to_digit(16);
                match (high, low) {
                    (Some(high), Some(low)) => {
                        decoded.push((high * 16 + low) as u8);
                        index += 3;
                    }
                    _ => {
                        decoded.push(b'%');
                        index += 1;
                    }
                }
            }
            b'+' => {
                decoded.push(b' ');
                index += 1;
            }
            other => {
                decoded.push(other);
                index += 1;
            }
        }
    }
    String::from_utf8_lossy(&decoded).into_owned()
}

/// Extract DOM selectors from an `EXECUTEJS` block.
pub fn analyze_js_selectors(js_code: &str) -> (Option<String>, Option<String>, Option<String>) {
    let query_regex =
        Regex::new(r#"document\.querySelector\(['"]([^'"]+)['"]\)(?:\.value|\.click\(\))?"#)
            .expect("querySelector regex");
    let id_regex = Regex::new(r#"document\.getElementById\(['"]([^'"]+)['"]\)"#)
        .expect("getElementById regex");
    let name_regex = Regex::new(r#"document\.getElementsByName\(['"]([^'"]+)['"]\)"#)
        .expect("getElementsByName regex");
    let class_regex = Regex::new(r#"document\.getElementsByClassName\(['"]([^'"]+)['"]\)"#)
        .expect("getElementsByClassName regex");

    let mut email: Option<String> = None;
    let mut password: Option<String> = None;
    let mut click: Option<String> = None;
    let has_user = js_code.contains("<USER>") || js_code.contains("<USERNAME>");
    let has_pass = js_code.contains("<PASS>") || js_code.contains("<PASSWORD>");

    for captures in query_regex.captures_iter(js_code) {
        let selector = captures[1].to_string();
        let lower = selector.to_lowercase();
        if has_user && (lower.contains("user") || lower.contains("mail") || lower.contains("login"))
        {
            email = Some(selector.clone());
        }
        if has_pass && lower.contains("pass") {
            password = Some(selector.clone());
        }
        if js_code.contains(".click()") || lower.contains("submit") || lower.contains("btn") {
            click = Some(selector);
        }
    }

    for captures in id_regex.captures_iter(js_code) {
        let identifier = captures[1].to_string();
        let lower = identifier.to_lowercase();
        let selector = format!("#{identifier}");
        if js_code.contains("<USER>")
            && (lower.contains("user") || lower.contains("mail") || lower.contains("login"))
        {
            email = Some(selector.clone());
        }
        if js_code.contains("<PASS>") && lower.contains("pass") {
            password = Some(selector.clone());
        }
        if js_code.contains(".click()") || lower.contains("submit") {
            click = Some(selector);
        }
    }

    for captures in name_regex.captures_iter(js_code) {
        let name = captures[1].to_string();
        let lower = name.to_lowercase();
        let selector = format!("[name='{name}']");
        if js_code.contains("<USER>")
            && (lower.contains("user") || lower.contains("mail") || lower.contains("login"))
        {
            email = Some(selector.clone());
        }
        if js_code.contains("<PASS>") && lower.contains("pass") {
            password = Some(selector.clone());
        }
    }

    for captures in class_regex.captures_iter(js_code) {
        let class_name = captures[1].to_string();
        if js_code.contains(".click()") || class_name.to_lowercase().contains("submit") {
            click = Some(format!(".{class_name}"));
        }
    }

    (email, password, click)
}

/// Convenience wrapper returning a `Result` for CLI callers.
pub fn parse_any(raw: &str, format: ConfigFormat) -> Result<NativeConfig, ConverterError> {
    match format {
        ConfigFormat::Native => Ok(parse_native(raw)),
        ConfigFormat::Loli | ConfigFormat::Svb => Ok(parse_loli_or_svb(raw)),
        ConfigFormat::Opk => Err(ConverterError::Unsupported(
            "OPK input must be supplied as archive bytes".to_string(),
        )),
    }
}

#[cfg(test)]
mod urldecode_tests {
    use super::urldecode;

    #[test]
    fn decodes_utf8_percent_sequences() {
        assert_eq!(urldecode("%C3%A9"), "é");
        assert_eq!(urldecode("a+b%20c"), "a b c");
        assert_eq!(urldecode("naïve"), "naïve");
    }

    #[test]
    fn malformed_escapes_do_not_panic() {
        assert_eq!(urldecode("%€"), "%€");
        assert_eq!(urldecode("%zz"), "%zz");
        assert_eq!(urldecode("%"), "%");
    }
}
