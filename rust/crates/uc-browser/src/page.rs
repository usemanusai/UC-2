//! Page automation surface shared by the keyboard navigator and the workflow
//! rule executor.
//!
//! Both features in `validator_pro_v2.py` were written against Selenium's
//! element handles. The Rust port drives the same operations through DevTools,
//! so [`AutomationPage`] exposes the three primitives the engine needs —
//! JavaScript evaluation, raw CDP calls, and navigation — and the helpers below
//! build the element, key, and value operations on top of them.

use std::future::Future;

use serde_json::{json, Value};

use crate::cdp::CdpSession;

/// Severity of an automation log line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogLevel {
    /// Normal progress.
    Info,
    /// Recovered or degraded behaviour.
    Warning,
    /// Caller-visible failure.
    Error,
}

/// Everything the automation engine needs from a live page.
pub trait AutomationPage {
    /// Evaluate `script` in the page, awaiting promises.
    fn js(&mut self, script: &str) -> impl Future<Output = Result<Value, String>> + Send;
    /// Send one raw DevTools command.
    fn cdp(
        &mut self,
        method: &str,
        params: Value,
    ) -> impl Future<Output = Result<Value, String>> + Send;
    /// Navigate the current tab.
    fn go(&mut self, url: &str) -> impl Future<Output = Result<(), String>> + Send;
    /// Capture the viewport as PNG bytes.
    fn screenshot_png(&mut self) -> impl Future<Output = Result<Vec<u8>, String>> + Send;
    /// Pause for `ms` milliseconds.
    fn pause(&mut self, ms: u64) -> impl Future<Output = ()> + Send;
    /// Emit one log line.
    fn log(&mut self, level: LogLevel, message: &str);
}

impl AutomationPage for CdpSession {
    /// Evaluate `script` like Selenium's `execute_script`.
    ///
    /// Selenium wraps the script in a function body, so statements ending in
    /// `return` are the reference's calling convention. `Runtime.evaluate` only
    /// accepts an expression, so a script is evaluated directly first and, when
    /// that fails, retried wrapped in an immediately invoked function.
    async fn js(&mut self, script: &str) -> Result<Value, String> {
        match self.evaluate(script, true).await {
            Ok(value) => Ok(value),
            Err(first) => {
                let wrapped = format!(
                    "(function() {{
{script}
}})()"
                );
                match self.evaluate(&wrapped, true).await {
                    Ok(value) => Ok(value),
                    Err(_) => Err(first.to_string()),
                }
            }
        }
    }

    async fn cdp(&mut self, method: &str, params: Value) -> Result<Value, String> {
        self.call(method, params)
            .await
            .map_err(|error| error.to_string())
    }

    async fn go(&mut self, url: &str) -> Result<(), String> {
        self.navigate(url).await.map_err(|error| error.to_string())
    }

    async fn screenshot_png(&mut self) -> Result<Vec<u8>, String> {
        let response = self
            .call("Page.captureScreenshot", json!({"format": "png"}))
            .await
            .map_err(|error| error.to_string())?;
        let encoded = response
            .get("data")
            .and_then(Value::as_str)
            .ok_or_else(|| "Page.captureScreenshot returned no data".to_string())?;
        base64_decode(encoded).ok_or_else(|| "screenshot payload is not valid base64".to_string())
    }

    async fn pause(&mut self, ms: u64) {
        tokio::time::sleep(std::time::Duration::from_millis(ms)).await;
    }

    fn log(&mut self, level: LogLevel, message: &str) {
        match level {
            LogLevel::Info => tracing::info!("{message}"),
            LogLevel::Warning => tracing::warn!("{message}"),
            LogLevel::Error => tracing::error!("{message}"),
        }
    }
}

/// Minimal standard-alphabet base64 decoder.
pub fn base64_decode(input: &str) -> Option<Vec<u8>> {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut lookup = [255u8; 256];
    for (index, symbol) in ALPHABET.iter().enumerate() {
        lookup[*symbol as usize] = index as u8;
    }
    let mut buffer = 0u32;
    let mut bits = 0u32;
    let mut output = Vec::new();
    for byte in input.bytes() {
        if byte == b'=' {
            break;
        }
        if byte.is_ascii_whitespace() {
            continue;
        }
        let value = lookup[byte as usize];
        if value == 255 {
            return None;
        }
        buffer = (buffer << 6) | value as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            output.push((buffer >> bits) as u8);
        }
    }
    Some(output)
}

/// Encode bytes as standard base64.
pub fn base64_encode(input: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut output = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let bytes = [
            chunk[0],
            chunk.get(1).copied().unwrap_or(0),
            chunk.get(2).copied().unwrap_or(0),
        ];
        let packed = ((bytes[0] as u32) << 16) | ((bytes[1] as u32) << 8) | bytes[2] as u32;
        output.push(ALPHABET[(packed >> 18) as usize & 0x3f] as char);
        output.push(ALPHABET[(packed >> 12) as usize & 0x3f] as char);
        output.push(if chunk.len() > 1 {
            ALPHABET[(packed >> 6) as usize & 0x3f] as char
        } else {
            '='
        });
        output.push(if chunk.len() > 2 {
            ALPHABET[packed as usize & 0x3f] as char
        } else {
            '='
        });
    }
    output
}

/// Quote a string as a JavaScript literal.
pub fn js_string(value: &str) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| "\"\"".to_string())
}

/// Read the current document URL.
pub async fn current_url(page: &mut impl AutomationPage) -> Result<String, String> {
    match page.js("return String(location.href);").await? {
        Value::String(url) => Ok(url),
        _ => Ok(String::new()),
    }
}

/// Read the document title.
pub async fn document_title(page: &mut impl AutomationPage) -> Result<String, String> {
    match page.js("return String(document.title);").await? {
        Value::String(title) => Ok(title),
        _ => Ok(String::new()),
    }
}

/// Read the visible body text.
pub async fn body_text(page: &mut impl AutomationPage) -> Result<String, String> {
    match page
        .js("return (document.body && (document.body.innerText || document.body.textContent)) || '';")
        .await?
    {
        Value::String(text) => Ok(text),
        _ => Ok(String::new()),
    }
}

/// Serialized source length of the page.
pub async fn page_source_length(page: &mut impl AutomationPage) -> Result<usize, String> {
    let value = page
        .js("return String(document.documentElement ? document.documentElement.outerHTML : '').length;")
        .await?;
    Ok(value
        .as_u64()
        .map(|value| value as usize)
        .or_else(|| value.as_f64().map(|value| value as usize))
        .unwrap_or(0))
}

/// Number of document cookies.
pub async fn cookie_count(page: &mut impl AutomationPage) -> Result<usize, String> {
    let value = page.js("return String(document.cookie || '').split(';').filter(function(part){ return part.trim().length > 0; }).length;").await?;
    Ok(value.as_u64().unwrap_or(0) as usize)
}

/// True when `selector` matches an element.
pub async fn element_exists(
    page: &mut impl AutomationPage,
    selector: &str,
) -> Result<bool, String> {
    let value = page
        .js(&format!(
            "return document.querySelector({}) !== null;",
            js_string(selector)
        ))
        .await?;
    Ok(matches!(value, Value::Bool(true)))
}

/// Text of the first match, preferring `innerText`.
pub async fn element_text(
    page: &mut impl AutomationPage,
    selector: &str,
) -> Result<Option<String>, String> {
    let value = page
        .js(&format!(
            "(() => {{ const el = document.querySelector({}); if (!el) return null; return String(el.innerText || el.textContent || ''); }})()",
            js_string(selector)
        ))
        .await?;
    Ok(match value {
        Value::String(text) => Some(text),
        _ => None,
    })
}

/// Attribute value of the first match.
pub async fn element_attribute(
    page: &mut impl AutomationPage,
    selector: &str,
    attribute: &str,
) -> Result<Option<String>, String> {
    let value = page
        .js(&format!(
            "(() => {{ const el = document.querySelector({}); if (!el) return null; const v = el.getAttribute({}); return v === null ? null : String(v); }})()",
            js_string(selector),
            js_string(attribute)
        ))
        .await?;
    Ok(match value {
        Value::String(text) => Some(text),
        _ => None,
    })
}

/// Clear an element's value and notify the page.
pub async fn clear_value(page: &mut impl AutomationPage, selector: &str) -> Result<bool, String> {
    let value = page
        .js(&format!(
            "(() => {{ const el = document.querySelector({}); if (!el) return false; el.value = ''; el.dispatchEvent(new Event('input', {{bubbles:true}})); return true; }})()",
            js_string(selector)
        ))
        .await?;
    Ok(matches!(value, Value::Bool(true)))
}

/// Set an element's value and notify the page.
pub async fn set_value(
    page: &mut impl AutomationPage,
    selector: &str,
    value: &str,
) -> Result<bool, String> {
    let result = page
        .js(&format!(
            "(() => {{ const el = document.querySelector({}); if (!el) return false; el.value = {}; return true; }})()",
            js_string(selector),
            js_string(value)
        ))
        .await?;
    Ok(matches!(result, Value::Bool(true)))
}

/// Focus an element.
pub async fn focus(page: &mut impl AutomationPage, selector: &str) -> Result<bool, String> {
    let value = page
        .js(&format!(
            "(() => {{ const el = document.querySelector({}); if (!el) return false; el.focus(); return true; }})()",
            js_string(selector)
        ))
        .await?;
    Ok(matches!(value, Value::Bool(true)))
}

/// Type text into an element as real input events.
pub async fn type_text(
    page: &mut impl AutomationPage,
    selector: &str,
    text: &str,
) -> Result<bool, String> {
    if !focus(page, selector).await? {
        return Ok(false);
    }
    page.cdp("Input.insertText", json!({"text": text})).await?;
    Ok(true)
}

/// Capture the element matching `selector` as PNG bytes.
///
/// The clip rectangle comes from `getBoundingClientRect`, so the result matches
/// Selenium's `element.screenshot_as_png`.
pub async fn element_png(
    page: &mut impl AutomationPage,
    selector: &str,
) -> Result<Vec<u8>, String> {
    let rect = page
        .js(&format!(
            "(() => {{ const el = document.querySelector({}); if (!el) return null; const r = el.getBoundingClientRect(); return {{x: r.left, y: r.top, width: r.width, height: r.height}}; }})()",
            js_string(selector)
        ))
        .await?;
    let number = |key: &str| rect.get(key).and_then(Value::as_f64).unwrap_or(0.0);
    let width = number("width");
    let height = number("height");
    if width <= 0.0 || height <= 0.0 {
        return Err(format!("selector '{selector}' has no visible box"));
    }
    let response = page
        .cdp(
            "Page.captureScreenshot",
            json!({
                "format": "png",
                "clip": {
                    "x": number("x"),
                    "y": number("y"),
                    "width": width,
                    "height": height,
                    "scale": 1,
                }
            }),
        )
        .await?;
    let encoded = response
        .get("data")
        .and_then(Value::as_str)
        .ok_or_else(|| "Page.captureScreenshot returned no data".to_string())?;
    base64_decode(encoded).ok_or_else(|| "screenshot payload is not valid base64".to_string())
}

/// Click the first element matching `selector`.
pub async fn click(page: &mut impl AutomationPage, selector: &str) -> Result<bool, String> {
    let value = page
        .js(&format!(
            "(() => {{ const el = document.querySelector({}); if (!el) return false; el.scrollIntoView({{block:'center'}}); el.click(); return true; }})()",
            js_string(selector)
        ))
        .await?;
    Ok(matches!(value, Value::Bool(true)))
}

/// Dispatch a mouse event of `event` type on the first match.
pub async fn dispatch_mouse(
    page: &mut impl AutomationPage,
    selector: &str,
    event: &str,
) -> Result<bool, String> {
    let value = page
        .js(&format!(
            "(() => {{ const el = document.querySelector({}); if (!el) return false; el.dispatchEvent(new MouseEvent({}, {{bubbles:true, cancelable:true}})); return true; }})()",
            js_string(selector),
            js_string(event)
        ))
        .await?;
    Ok(matches!(value, Value::Bool(true)))
}

/// Dispatch a DOM event of `event` type on the first match.
pub async fn dispatch_event(
    page: &mut impl AutomationPage,
    selector: &str,
    event: &str,
) -> Result<bool, String> {
    let value = page
        .js(&format!(
            "(() => {{ const el = document.querySelector({}); if (!el) return false; el.dispatchEvent(new Event({}, {{bubbles:true}})); return true; }})()",
            js_string(selector),
            js_string(event)
        ))
        .await?;
    Ok(matches!(value, Value::Bool(true)))
}

/// A key that can be dispatched to the page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeySpec {
    /// DOM `key` value, such as `Enter` or `a`.
    pub key: &'static str,
    /// DOM `code` value, such as `Enter` or `KeyA`.
    pub code: &'static str,
    /// Windows virtual key code used by `Input.dispatchKeyEvent`.
    pub virtual_key: u32,
    /// `key`/`code` for the shifted variant, when it differs.
    pub text: Option<&'static str>,
}

impl KeySpec {
    const fn named(key: &'static str, code: &'static str, virtual_key: u32) -> Self {
        Self {
            key,
            code,
            virtual_key,
            text: None,
        }
    }
}

/// Named keys the automation engine presses.
pub const KEY_TAB: KeySpec = KeySpec::named("Tab", "Tab", 9);
/// Enter / Return.
pub const KEY_ENTER: KeySpec = KeySpec::named("Enter", "Enter", 13);
/// Escape.
pub const KEY_ESCAPE: KeySpec = KeySpec::named("Escape", "Escape", 27);
/// Backspace.
pub const KEY_BACKSPACE: KeySpec = KeySpec::named("Backspace", "Backspace", 8);
/// Delete.
pub const KEY_DELETE: KeySpec = KeySpec::named("Delete", "Delete", 46);
/// Home.
pub const KEY_HOME: KeySpec = KeySpec::named("Home", "Home", 36);
/// End.
pub const KEY_END: KeySpec = KeySpec::named("End", "End", 35);
/// Page Up.
pub const KEY_PAGE_UP: KeySpec = KeySpec::named("PageUp", "PageUp", 33);
/// Page Down.
pub const KEY_PAGE_DOWN: KeySpec = KeySpec::named("PageDown", "PageDown", 34);
/// Arrow left.
pub const KEY_LEFT: KeySpec = KeySpec::named("ArrowLeft", "ArrowLeft", 37);
/// Arrow up.
pub const KEY_UP: KeySpec = KeySpec::named("ArrowUp", "ArrowUp", 38);
/// Arrow right.
pub const KEY_RIGHT: KeySpec = KeySpec::named("ArrowRight", "ArrowRight", 39);
/// Arrow down.
pub const KEY_DOWN: KeySpec = KeySpec::named("ArrowDown", "ArrowDown", 40);

/// Modifier bitflags understood by `Input.dispatchKeyEvent`.
pub mod modifiers {
    /// Alt held.
    pub const ALT: u32 = 1;
    /// Control held.
    pub const CONTROL: u32 = 2;
    /// Meta (Windows/Command) held.
    pub const META: u32 = 4;
    /// Shift held.
    pub const SHIFT: u32 = 8;
}

/// Press and release `key` with the given modifier mask.
pub async fn press_key(
    page: &mut impl AutomationPage,
    key: KeySpec,
    modifier_mask: u32,
) -> Result<(), String> {
    let mut down = json!({
        "type": "keyDown",
        "key": key.key,
        "code": key.code,
        "windowsVirtualKeyCode": key.virtual_key,
        "nativeVirtualKeyCode": key.virtual_key,
        "modifiers": modifier_mask,
    });
    let text = key.text.unwrap_or(key.key);
    if modifier_mask & (modifiers::CONTROL | modifiers::META | modifiers::ALT) == 0
        && text.chars().count() == 1
    {
        down["text"] = Value::String(text.to_string());
        down["unmodifiedText"] = Value::String(text.to_string());
    }
    page.cdp("Input.dispatchKeyEvent", down).await?;
    page.cdp(
        "Input.dispatchKeyEvent",
        json!({
            "type": "keyUp",
            "key": key.key,
            "code": key.code,
            "windowsVirtualKeyCode": key.virtual_key,
            "nativeVirtualKeyCode": key.virtual_key,
            "modifiers": modifier_mask,
        }),
    )
    .await?;
    Ok(())
}

/// Resolve a shortcut component to a key.
///
/// Mirrors the reference's `_KEY_MAP`, including its fallback to the raw text
/// for single characters.
pub fn shortcut_key(component: &str) -> KeySpec {
    match component {
        "enter" => KEY_ENTER,
        "tab" => KEY_TAB,
        "escape" | "esc" => KEY_ESCAPE,
        "backspace" => KEY_BACKSPACE,
        "delete" => KEY_DELETE,
        "home" => KEY_HOME,
        "end" => KEY_END,
        "pageup" => KEY_PAGE_UP,
        "pagedown" => KEY_PAGE_DOWN,
        "left" => KEY_LEFT,
        "right" => KEY_RIGHT,
        "up" => KEY_UP,
        "down" => KEY_DOWN,
        "f1" => KeySpec::named("F1", "F1", 112),
        "f2" => KeySpec::named("F2", "F2", 113),
        "f3" => KeySpec::named("F3", "F3", 114),
        "f4" => KeySpec::named("F4", "F4", 115),
        "f5" => KeySpec::named("F5", "F5", 116),
        "f6" => KeySpec::named("F6", "F6", 117),
        "f7" => KeySpec::named("F7", "F7", 118),
        "f8" => KeySpec::named("F8", "F8", 119),
        "f9" => KeySpec::named("F9", "F9", 120),
        "f10" => KeySpec::named("F10", "F10", 121),
        "f11" => KeySpec::named("F11", "F11", 122),
        "f12" => KeySpec::named("F12", "F12", 123),
        "plus" => KeySpec::named("+", "Equal", 187),
        "minus" => KeySpec::named("-", "Minus", 189),
        other => letter_key(other),
    }
}

fn letter_key(text: &str) -> KeySpec {
    let first = text.chars().next().unwrap_or(' ');
    let upper = first.to_ascii_uppercase();
    let code: &'static str = Box::leak(format!("Key{upper}").into_boxed_str());
    let key: &'static str = Box::leak(first.to_string().into_boxed_str());
    KeySpec {
        key,
        code,
        virtual_key: upper as u32,
        text: None,
    }
}

/// Parse `Ctrl+Shift+T` into a modifier mask and a key.
pub fn parse_shortcut(combo: &str) -> Option<(u32, KeySpec)> {
    let normalized = combo.trim().replace("++", "+Plus");
    let mut mask = 0u32;
    let mut key: Option<KeySpec> = None;
    for part in normalized.split('+') {
        let component = part.trim().to_lowercase();
        match component.as_str() {
            "ctrl" | "control" => mask |= modifiers::CONTROL,
            "shift" => mask |= modifiers::SHIFT,
            "alt" => mask |= modifiers::ALT,
            "meta" | "cmd" => mask |= modifiers::META,
            "" => {}
            other => key = Some(shortcut_key(other)),
        }
    }
    key.map(|key| (mask, key))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_round_trips() {
        for sample in [b"".as_slice(), b"f", b"fo", b"foo", b"foobar"] {
            let encoded = base64_encode(sample);
            assert_eq!(base64_decode(&encoded).as_deref(), Some(sample));
        }
        assert_eq!(base64_encode(b"foobar"), "Zm9vYmFy");
        assert!(base64_decode("!!!").is_none());
    }

    #[test]
    fn parses_shortcut_combos() {
        let (mask, key) = parse_shortcut("Ctrl+T").expect("ctrl+t");
        assert_eq!(mask, modifiers::CONTROL);
        assert_eq!(key.key, "t");
        assert_eq!(key.code, "KeyT");

        let (mask, key) = parse_shortcut("Ctrl+Shift+F5").expect("ctrl+shift+f5");
        assert_eq!(mask, modifiers::CONTROL | modifiers::SHIFT);
        assert_eq!(key.virtual_key, 116);

        let (mask, key) = parse_shortcut("Ctrl++").expect("ctrl+plus");
        assert_eq!(mask, modifiers::CONTROL);
        assert_eq!(key.key, "+");
        assert!(parse_shortcut("Ctrl+").is_none());
    }

    #[test]
    fn quotes_javascript_strings() {
        assert_eq!(js_string("a\"b"), "\"a\\\"b\"");
    }
}
