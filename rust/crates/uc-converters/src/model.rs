//! Order-preserving native configuration model.
//!
//! The Python implementation is a plain `dict` whose insertion order drives
//! `_serialize_native` output. [`IndexMap`] reproduces that contract exactly
//! while keeping strongly typed accessors for every structured section.

use indexmap::IndexMap;
use serde_json::Value;

/// Placeholder written by the GUI for unfilled fields.
pub const PLACEHOLDER: &str = "Enter value here...";

/// Placeholder used for redirect fields.
pub const REDIRECT_PLACEHOLDER: &str = "Enter redirect link here...";

/// Values treated as unset during serialization.
pub const PLACEHOLDERS: [&str; 3] = [PLACEHOLDER, REDIRECT_PLACEHOLDER, ""];

/// Ordered native configuration.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct NativeConfig {
    entries: IndexMap<String, Value>,
}

impl NativeConfig {
    /// Build the default configuration in the Python insertion order.
    pub fn defaults() -> Self {
        let mut entries: IndexMap<String, Value> = IndexMap::new();
        let initial: [(&str, Value); 37] = [
            ("website_target_link", Value::from(PLACEHOLDER)),
            ("website_valid_link", Value::from(PLACEHOLDER)),
            ("redirect_url", Value::from(REDIRECT_PLACEHOLDER)),
            ("css_selector_email", Value::from(PLACEHOLDER)),
            ("sleep_email", Value::from("25")),
            ("css_selector_password", Value::from(PLACEHOLDER)),
            ("sleep_password", Value::from("25")),
            ("css_selector_submit", Value::from(PLACEHOLDER)),
            ("sleep_submit", Value::from("25")),
            ("css_selector_next_button", Value::from(PLACEHOLDER)),
            (
                "css_selector_next_button_password",
                Value::from(PLACEHOLDER),
            ),
            ("invalid_redirect", Value::from(PLACEHOLDER)),
            ("invalid_error_selector", Value::from(PLACEHOLDER)),
            (
                "invalid_inner_html",
                Value::from("Wrong username or password"),
            ),
            ("invalid_outer_html", Value::from(PLACEHOLDER)),
            ("captcha_redirect", Value::from(PLACEHOLDER)),
            ("captcha_error_selector", Value::from(PLACEHOLDER)),
            ("captcha_inner_html", Value::from("Wrong captcha")),
            ("captcha_outer_html", Value::from(PLACEHOLDER)),
            ("redirect_link", Value::from(REDIRECT_PLACEHOLDER)),
            ("inner_html_capture", Value::from("False")),
            ("outer_html_capture", Value::from("False")),
            ("telegram_enabled", Value::from("False")),
            ("telegram_bot_token", Value::from("")),
            ("telegram_chat_id", Value::from("")),
            ("openrouter_keys", Value::from("")),
            ("openrouter_model", Value::from("")),
            ("proxy_list_path", Value::from("")),
            ("cookie_list_path", Value::from("")),
            ("isolation_enabled", Value::from("True")),
            ("jitter_enabled", Value::from("True")),
            ("reinstall_enabled", Value::from("True")),
            ("hwid_spoof_enabled", Value::from("True")),
            ("log_ingestion_enabled", Value::from("False")),
            ("log_ingestion_isolate", Value::from("True")),
            ("rektcaptcha_enabled", Value::from("True")),
            ("proxy_enabled", Value::from("False")),
        ];
        for (key, value) in initial {
            entries.insert(key.to_string(), value);
        }

        let extended: [(&str, Value); 10] = [
            ("capture_css_selectors", Value::Array(Vec::new())),
            ("captcha_type", Value::from("recaptcha_v2")),
            ("captcha_sitekey", Value::from("")),
            ("captcha_pageurl", Value::from("")),
            ("captcha_enterprise", Value::from("False")),
            (
                "captcha_response_field",
                Value::from("g-recaptcha-response"),
            ),
            ("proxy_protocol", Value::from("http")),
            ("proxy_username", Value::from("")),
            ("proxy_password", Value::from("")),
            ("ban_patterns", Value::Array(Vec::new())),
        ];
        for (key, value) in extended {
            entries.insert(key.to_string(), value);
        }
        entries.insert(
            "custom_headers".to_string(),
            Value::Object(serde_json::Map::new()),
        );
        entries.insert("pre_auth_transforms".to_string(), Value::Array(Vec::new()));
        Self { entries }
    }

    /// Raw field map in insertion order.
    pub fn entries(&self) -> &IndexMap<String, Value> {
        &self.entries
    }

    /// Mutable field map, for parsers that need to add keys.
    pub fn entries_mut(&mut self) -> &mut IndexMap<String, Value> {
        &mut self.entries
    }

    /// Raw value lookup.
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.entries.get(key)
    }

    /// String rendering of a field: strings verbatim, scalars rendered, empty
    /// for absent/object/array values.
    pub fn get_str(&self, key: &str) -> String {
        match self.entries.get(key) {
            Some(Value::String(text)) => text.clone(),
            Some(Value::Number(number)) => number.to_string(),
            Some(Value::Bool(flag)) => {
                if *flag {
                    "True".to_string()
                } else {
                    "False".to_string()
                }
            }
            Some(Value::Null) | None => String::new(),
            Some(other) => other.to_string(),
        }
    }

    /// Set a string scalar.
    pub fn set_str(&mut self, key: &str, value: impl Into<String>) {
        self.entries
            .insert(key.to_string(), Value::String(value.into()));
    }

    /// Set an arbitrary JSON value.
    pub fn set_value(&mut self, key: &str, value: Value) {
        self.entries.insert(key.to_string(), value);
    }

    /// Interpret a field as a boolean.
    ///
    /// Accepts real booleans and the GUI's string forms; absent fields use the
    /// provided default, matching `str(config.get(key, default)).lower() == "true"`.
    pub fn truthy(&self, key: &str, default: bool) -> bool {
        match self.entries.get(key) {
            Some(Value::Bool(flag)) => *flag,
            Some(Value::String(text)) => text.eq_ignore_ascii_case("true"),
            Some(Value::Number(number)) => number.as_i64().unwrap_or(0) != 0,
            Some(Value::Null) | None => default,
            _ => default,
        }
    }

    /// True when a string field is non-empty and not a placeholder.
    pub fn is_set(&self, key: &str) -> bool {
        let value = self.get_str(key);
        !PLACEHOLDERS.contains(&value.as_str())
    }

    /// Ban patterns as a string list.
    pub fn ban_patterns(&self) -> Vec<String> {
        match self.entries.get("ban_patterns") {
            Some(Value::Array(items)) => items
                .iter()
                .filter_map(|item| item.as_str().map(str::to_string))
                .collect(),
            _ => Vec::new(),
        }
    }

    /// Replace the ban pattern list.
    pub fn set_ban_patterns(&mut self, patterns: Vec<String>) {
        self.set_value(
            "ban_patterns",
            Value::Array(patterns.into_iter().map(Value::from).collect()),
        );
    }

    /// Custom headers as ordered name→value pairs.
    pub fn custom_headers(&self) -> IndexMap<String, String> {
        let mut out = IndexMap::new();
        if let Some(Value::Object(map)) = self.entries.get("custom_headers") {
            for (name, value) in map {
                out.insert(name.clone(), value.as_str().unwrap_or("").to_string());
            }
        }
        out
    }

    /// Replace the custom header map.
    pub fn set_custom_headers(&mut self, headers: IndexMap<String, String>) {
        let mut map = serde_json::Map::new();
        for (name, value) in headers {
            map.insert(name, Value::String(value));
        }
        self.set_value("custom_headers", Value::Object(map));
    }

    /// Rich capture selectors.
    pub fn capture_selectors(&self) -> Vec<CaptureItem> {
        match self.entries.get("capture_css_selectors") {
            Some(Value::Array(items)) => items
                .iter()
                .filter_map(|item| item.as_object().map(CaptureItem::from_map))
                .collect(),
            _ => Vec::new(),
        }
    }

    /// Replace the rich capture list.
    pub fn set_capture_selectors(&mut self, items: Vec<CaptureItem>) {
        self.set_value(
            "capture_css_selectors",
            Value::Array(items.into_iter().map(CaptureItem::into_value).collect()),
        );
    }

    /// Pre-auth transforms.
    pub fn transforms(&self) -> Vec<Transform> {
        match self.entries.get("pre_auth_transforms") {
            Some(Value::Array(items)) => items
                .iter()
                .filter_map(|item| item.as_object().map(Transform::from_map))
                .collect(),
            _ => Vec::new(),
        }
    }

    /// Replace the transform list.
    pub fn set_transforms(&mut self, transforms: Vec<Transform>) {
        self.set_value(
            "pre_auth_transforms",
            Value::Array(transforms.into_iter().map(Transform::into_value).collect()),
        );
    }

    /// DND field sequence reconstructed from a script, used by LoliScript output.
    pub fn fields_sequence(&self) -> Vec<FieldSequenceEntry> {
        match self.entries.get("fields_sequence") {
            Some(Value::Array(items)) => items
                .iter()
                .filter_map(|item| item.as_object().map(FieldSequenceEntry::from_map))
                .collect(),
            _ => Vec::new(),
        }
    }

    /// Replace the field sequence.
    pub fn set_fields_sequence(&mut self, sequence: Vec<FieldSequenceEntry>) {
        self.set_value(
            "fields_sequence",
            Value::Array(
                sequence
                    .into_iter()
                    .map(FieldSequenceEntry::into_value)
                    .collect(),
            ),
        );
    }

    /// Copy non-placeholder scalar values from `other` into this configuration.
    ///
    /// Mirrors the OPK merge rule: `if v and v not in placeholders`.
    pub fn merge_non_placeholder(&mut self, other: &NativeConfig) {
        for (key, value) in other.entries() {
            let rendered = match value {
                Value::String(text) => text.clone(),
                other => other.to_string(),
            };
            let placeholder = PLACEHOLDERS.contains(&rendered.as_str());
            if !placeholder {
                self.entries.insert(key.clone(), value.clone());
            }
        }
    }
}

/// One rich capture entry (`PARSE` destination).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CaptureItem {
    fields: IndexMap<String, Value>,
}

impl CaptureItem {
    /// Build from a JSON object.
    pub fn from_map(map: &serde_json::Map<String, Value>) -> Self {
        Self {
            fields: map
                .iter()
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect(),
        }
    }

    /// Convert into a JSON object.
    pub fn into_value(self) -> Value {
        let mut map = serde_json::Map::new();
        for (key, value) in self.fields {
            map.insert(key, value);
        }
        Value::Object(map)
    }

    /// Read a field as text.
    pub fn get_str(&self, key: &str) -> String {
        match self.fields.get(key) {
            Some(Value::String(text)) => text.clone(),
            Some(other) => other.to_string(),
            None => String::new(),
        }
    }

    /// Read a field as a boolean (string forms accepted).
    pub fn get_bool(&self, key: &str, default: bool) -> bool {
        match self.fields.get(key) {
            Some(Value::Bool(flag)) => *flag,
            Some(Value::String(text)) => text.eq_ignore_ascii_case("true"),
            Some(Value::Number(number)) => number.as_i64().unwrap_or(0) != 0,
            Some(Value::Null) | None => default,
            _ => default,
        }
    }

    /// Set a text field.
    pub fn set_str(&mut self, key: &str, value: impl Into<String>) {
        self.fields
            .insert(key.to_string(), Value::String(value.into()));
    }

    /// Set a boolean field.
    pub fn set_bool(&mut self, key: &str, value: bool) {
        self.fields.insert(key.to_string(), Value::Bool(value));
    }

    /// Raw fields in insertion order.
    pub fn fields(&self) -> &IndexMap<String, Value> {
        &self.fields
    }
}

/// One pre-auth transform (`FUNCTION` block).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Transform {
    fields: IndexMap<String, Value>,
}

impl Transform {
    /// Build from a JSON object.
    pub fn from_map(map: &serde_json::Map<String, Value>) -> Self {
        Self {
            fields: map
                .iter()
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect(),
        }
    }

    /// Convert into a JSON object.
    pub fn into_value(self) -> Value {
        let mut map = serde_json::Map::new();
        for (key, value) in self.fields {
            map.insert(key, value);
        }
        Value::Object(map)
    }

    /// Read a field as text.
    pub fn get_str(&self, key: &str) -> String {
        match self.fields.get(key) {
            Some(Value::String(text)) => text.clone(),
            Some(other) => other.to_string(),
            None => String::new(),
        }
    }

    /// Set a text field.
    pub fn set_str(&mut self, key: &str, value: impl Into<String>) {
        self.fields
            .insert(key.to_string(), Value::String(value.into()));
    }

    /// Raw fields in insertion order.
    pub fn fields(&self) -> &IndexMap<String, Value> {
        &self.fields
    }
}

/// One entry of the reconstructed DND field sequence.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FieldSequenceEntry {
    fields: IndexMap<String, Value>,
}

impl FieldSequenceEntry {
    /// Build from a JSON object.
    pub fn from_map(map: &serde_json::Map<String, Value>) -> Self {
        Self {
            fields: map
                .iter()
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect(),
        }
    }

    /// Convert into a JSON object.
    pub fn into_value(self) -> Value {
        let mut map = serde_json::Map::new();
        for (key, value) in self.fields {
            map.insert(key, value);
        }
        Value::Object(map)
    }

    /// Build an entry with explicit fields.
    pub fn new(pairs: &[(&str, Value)]) -> Self {
        let mut fields = IndexMap::new();
        for (key, value) in pairs {
            fields.insert((*key).to_string(), value.clone());
        }
        Self { fields }
    }

    /// Read a field as text.
    pub fn get_str(&self, key: &str) -> String {
        match self.fields.get(key) {
            Some(Value::String(text)) => text.clone(),
            Some(other) => other.to_string(),
            None => String::new(),
        }
    }

    /// Raw fields in insertion order.
    pub fn fields(&self) -> &IndexMap<String, Value> {
        &self.fields
    }
}
