//! Last-resort keyboard navigation: Tab, Enter, and arrow keys.
//!
//! Port of `engine/kernel/keyboard_navigator.py`. The engine is deliberately
//! conservative: it never types text, never submits forms, and never follows
//! links. It only presses navigation and confirm keys, so it can clear cookie
//! banners and modals that have no stable selector.

use serde_json::Value;

use crate::page::{
    press_key, AutomationPage, LogLevel, KEY_DOWN, KEY_ENTER, KEY_ESCAPE, KEY_LEFT, KEY_RIGHT,
    KEY_TAB, KEY_UP,
};

/// Keywords that mark a focusable element as an accept/dismiss target.
pub const ACCEPT_KEYWORDS: [&str; 22] = [
    "accept",
    "agree",
    "allow",
    "ok",
    "okay",
    "got it",
    "got it!",
    "i agree",
    "i accept",
    "understood",
    "confirm",
    "continue",
    "proceed",
    "close",
    "dismiss",
    "done",
    "yes",
    "consent",
    "accept all",
    "allow all",
    "accept cookies",
    "accept & continue",
];

/// Keywords that mark an explicit reject target.
pub const REJECT_KEYWORDS: [&str; 8] = [
    "reject",
    "deny",
    "decline",
    "reject all",
    "no thanks",
    "no, thanks",
    "refuse",
    "disagree",
];

/// Options for [`tab_and_enter_dismiss`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyboardNavOptions {
    /// Maximum number of Tab presses.
    pub max_tabs: usize,
    /// Milliseconds to pause between key presses.
    pub pause_ms: u64,
    /// Also send UP/DOWN/LEFT/RIGHT after the Tab loop.
    pub arrow_keys: bool,
    /// Try a single Escape before tabbing.
    pub esc_first: bool,
}

impl Default for KeyboardNavOptions {
    fn default() -> Self {
        Self {
            max_tabs: 15,
            pause_ms: 120,
            arrow_keys: false,
            esc_first: true,
        }
    }
}

/// True when a visible fixed/absolute element with `z-index >= 100` exists.
///
/// Any JavaScript error is treated as "no overlay".
pub async fn is_overlay_present(page: &mut impl AutomationPage) -> bool {
    const SCRIPT: &str = r#"(function() {
        var els = document.querySelectorAll('*');
        for (var i = 0; i < els.length; i++) {
            var st = window.getComputedStyle(els[i]);
            var zi = parseInt(st.zIndex, 10);
            var pos = st.position;
            if (!isNaN(zi) && zi >= 100
                && (pos === 'fixed' || pos === 'absolute')
                && els[i].offsetWidth > 0
                && els[i].offsetHeight > 0
                && st.display !== 'none'
                && st.visibility !== 'hidden'
                && parseFloat(st.opacity) > 0) {
                return true;
            }
        }
        return false;
    })()"#;
    match page.js(SCRIPT).await {
        Ok(Value::Bool(present)) => present,
        _ => false,
    }
}

/// Send one Escape key to the page. Returns whether the key was dispatched.
pub async fn keyboard_nav_escape(page: &mut impl AutomationPage) -> bool {
    match press_key(page, KEY_ESCAPE, 0).await {
        Ok(()) => {
            page.log(LogLevel::Info, "[KeyboardNav] Sent ESC key to page body.");
            true
        }
        Err(error) => {
            page.log(
                LogLevel::Warning,
                &format!("[KeyboardNav] ESC key dispatch failed: {error}"),
            );
            false
        }
    }
}

/// Focus snapshot of the active element.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct FocusInfo {
    /// Lower-cased tag name.
    pub tag: String,
    /// Lower-cased inner text.
    pub text: String,
    /// Lower-cased `aria-label`.
    pub aria_label: String,
    /// Lower-cased `value` attribute.
    pub value: String,
    /// Lower-cased `role` attribute.
    pub role: String,
    /// Lower-cased `type` attribute.
    pub input_type: String,
}

/// Describe the currently focused element, when it is not the body.
pub async fn focused_element(page: &mut impl AutomationPage) -> Option<FocusInfo> {
    const SCRIPT: &str = r#"(function() {
        var el = document.activeElement;
        if (!el || el === document.body) return null;
        return {
            tag:        el.tagName.toLowerCase(),
            text:       (el.innerText || el.textContent || '').trim().toLowerCase(),
            ariaLabel:  (el.getAttribute('aria-label') || '').trim().toLowerCase(),
            value:      (el.getAttribute('value') || '').trim().toLowerCase(),
            role:       (el.getAttribute('role') || '').trim().toLowerCase(),
            inputType:  (el.getAttribute('type') || '').trim().toLowerCase()
        };
    })()"#;
    match page.js(SCRIPT).await {
        Ok(Value::Object(map)) => serde_json::from_value(Value::Object(map)).ok(),
        _ => None,
    }
}

/// Decide whether pressing Enter on the focused element would dismiss an overlay.
///
/// Returns the keyword (or close-icon marker) that matched, so callers can log
/// the reason the same way the reference does.
pub async fn dismiss_target(page: &mut impl AutomationPage) -> Option<String> {
    let info = focused_element(page).await?;
    let interactive = matches!(info.tag.as_str(), "button" | "a")
        || (info.tag == "input"
            && matches!(info.input_type.as_str(), "button" | "submit" | "reset"))
        || info.role == "button"
        || info.role == "link";
    if !interactive {
        return None;
    }
    let combined = format!("{} {} {}", info.text, info.aria_label, info.value);
    for keyword in ACCEPT_KEYWORDS.iter().chain(REJECT_KEYWORDS.iter()) {
        if combined.contains(keyword) {
            return Some((*keyword).to_string());
        }
    }
    for marker in ["×", "✕", "✖", "close", " x ", "[x]"] {
        if combined.contains(marker) {
            return Some(marker.to_string());
        }
    }
    None
}

/// Tab through focusable elements and press Enter on a likely dismiss target.
///
/// Returns `true` when Enter was sent.
pub async fn tab_and_enter_dismiss(
    page: &mut impl AutomationPage,
    options: KeyboardNavOptions,
) -> bool {
    let pause_ms = if options.pause_ms < 20 {
        20
    } else {
        options.pause_ms
    };
    page.log(
        LogLevel::Info,
        &format!(
            "[KeyboardNav] Activating Tab+Enter last-resort (max_tabs={}, pause_ms={}, arrow_keys={}, esc_first={})",
            options.max_tabs, options.pause_ms, options.arrow_keys, options.esc_first
        ),
    );

    if options.esc_first {
        keyboard_nav_escape(page).await;
        page.pause(pause_ms).await;
        if !is_overlay_present(page).await {
            page.log(
                LogLevel::Info,
                "[KeyboardNav] Overlay dismissed by ESC — keyboard nav complete.",
            );
            return true;
        }
    }

    // Focus the body so tabbing starts from a clean state; best effort.
    if let Ok(Value::Bool(_)) = page
        .js("(() => { if (!document.body) return false; document.body.click(); document.body.focus(); return true; })()")
        .await
    {
        page.pause(50).await;
    }

    let mut dismissed = false;
    for iteration in 0..options.max_tabs {
        if press_key(page, KEY_TAB, 0).await.is_err() {
            page.pause(pause_ms).await;
            continue;
        }
        page.pause(pause_ms).await;
        if let Some(reason) = dismiss_target(page).await {
            page.log(
                LogLevel::Info,
                &format!("[KeyboardNav] Dismiss target found: keyword='{reason}'"),
            );
            let _ = press_key(page, KEY_ENTER, 0).await;
            page.pause(pause_ms * 2).await;
            dismissed = true;
            page.log(
                LogLevel::Info,
                &format!(
                    "[KeyboardNav] ENTER sent on TAB iteration {}. Dismiss attempted.",
                    iteration + 1
                ),
            );
            break;
        }
    }

    if options.arrow_keys {
        page.log(
            LogLevel::Info,
            "[KeyboardNav] Sending arrow key sequence (UP / DOWN / LEFT / RIGHT).",
        );
        for key in [KEY_UP, KEY_DOWN, KEY_LEFT, KEY_RIGHT] {
            let _ = press_key(page, key, 0).await;
            page.pause(pause_ms).await;
        }
    }

    if dismissed {
        page.log(
            LogLevel::Info,
            "[KeyboardNav] Tab+Enter sequence completed — dismiss action sent.",
        );
    } else {
        page.log(
            LogLevel::Warning,
            &format!(
                "[KeyboardNav] Tab+Enter sequence exhausted {} TABs without finding a dismiss target.",
                options.max_tabs
            ),
        );
    }
    dismissed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::ScriptedPage;

    #[test]
    fn options_default_matches_the_reference() {
        let options = KeyboardNavOptions::default();
        assert_eq!(options.max_tabs, 15);
        assert_eq!(options.pause_ms, 120);
        assert!(!options.arrow_keys);
        assert!(options.esc_first);
    }

    #[tokio::test]
    async fn esc_dismiss_short_circuits_when_the_overlay_disappears() {
        let mut page = ScriptedPage::new();
        page.push_bool(false);
        assert!(tab_and_enter_dismiss(&mut page, KeyboardNavOptions::default()).await);
        assert_eq!(page.keys(), vec!["Escape"]);
        assert!(page
            .logs()
            .iter()
            .any(|line| line.contains("dismissed by ESC")));
    }

    #[tokio::test]
    async fn tabs_until_a_dismiss_target_appears() {
        let mut page = ScriptedPage::new();
        page.fallback(serde_json::json!({
            "tag": "button",
            "text": "accept all cookies",
            "ariaLabel": "",
            "value": "",
            "role": "",
            "inputType": ""
        }));
        let options = KeyboardNavOptions {
            max_tabs: 5,
            pause_ms: 20,
            arrow_keys: false,
            esc_first: false,
        };
        assert!(tab_and_enter_dismiss(&mut page, options).await);
        assert_eq!(page.keys(), vec!["Tab", "Enter"]);
    }

    #[tokio::test]
    async fn exhausts_tabs_and_reports_a_warning() {
        let mut page = ScriptedPage::new();
        page.fallback(serde_json::json!({"tag": "div"}));
        let options = KeyboardNavOptions {
            max_tabs: 3,
            pause_ms: 20,
            arrow_keys: true,
            esc_first: false,
        };
        assert!(!tab_and_enter_dismiss(&mut page, options).await);
        let keys = page.keys();
        assert_eq!(&keys[..3], &["Tab", "Tab", "Tab"]);
        assert_eq!(
            &keys[3..],
            &["ArrowUp", "ArrowDown", "ArrowLeft", "ArrowRight"]
        );
        assert!(page
            .logs()
            .iter()
            .any(|line| line.contains("exhausted 3 TABs")));
    }

    #[tokio::test]
    async fn close_icons_and_reject_labels_are_dismiss_targets() {
        let mut page = ScriptedPage::new();
        page.push_object(serde_json::json!({"tag": "a", "text": "×"}));
        assert_eq!(dismiss_target(&mut page).await.as_deref(), Some("×"));

        let mut page = ScriptedPage::new();
        page.push_object(serde_json::json!({"tag": "button", "text": "reject all"}));
        assert_eq!(dismiss_target(&mut page).await.as_deref(), Some("reject"));

        let mut page = ScriptedPage::new();
        page.push_object(serde_json::json!({"tag": "span", "text": "close"}));
        assert!(dismiss_target(&mut page).await.is_none());
    }

    #[tokio::test]
    async fn body_and_failures_are_not_targets() {
        let mut page = ScriptedPage::new();
        page.push_null();
        assert!(dismiss_target(&mut page).await.is_none());

        let mut page = ScriptedPage::new();
        page.fail("boom");
        assert!(!is_overlay_present(&mut page).await);
    }
}
