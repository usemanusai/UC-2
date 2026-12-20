//! Hardware-level input injection (`SendInput`) and the `isTrusted` patch.
//!
//! Port of `engine/kernel/hid_spoof.py`. Two orthogonal mechanisms:
//!
//! * [`HidEventSpoofer`] injects mouse and keyboard events through the Win32
//!   `SendInput` API, so they enter the kernel input stack as raw-input events
//!   instead of script-level ones. Only the final send call differs from
//!   software injection; the trajectory math stays with [`crate::interaction`].
//! * [`IsTrustedPatcher`] rewrites `Event.prototype.isTrusted` in the page, so
//!   events the page generates itself read as user gestures.
//!
//! `USE_HID_SPOOF=1` is the reference's opt-in switch; callers use
//! [`hid_spoof_enabled`] to decide between the two input paths.

/// Environment variable that enables hardware-level injection.
pub const HID_SPOOF_ENV: &str = "USE_HID_SPOOF";

/// `SM_CXVIRTUALSCREEN`.
pub const SM_CXVIRTUALSCREEN: i32 = 78;

/// `SM_CYVIRTUALSCREEN`.
pub const SM_CYVIRTUALSCREEN: i32 = 79;

/// Upper bound of the absolute coordinate space `SendInput` expects.
pub const ABSOLUTE_RANGE: i64 = 65535;

/// Default pause between path waypoints, in milliseconds.
pub const DEFAULT_PATH_DELAY_MS: f64 = 2.0;

/// Default button hold duration, in milliseconds.
pub const DEFAULT_HOLD_MS: f64 = 60.0;

/// Whether hardware-level injection is switched on.
pub fn hid_spoof_enabled() -> bool {
    std::env::var(HID_SPOOF_ENV)
        .map(|value| value.trim() == "1")
        .unwrap_or(false)
}

/// Convert pixel coordinates to `SendInput`'s 0..=65535 absolute space.
///
/// A zero-sized virtual screen (session without a desktop) maps to the full
/// range, matching the reference's `65535 × 65535` fallback.
pub fn screen_to_absolute(x: i64, y: i64, screen_width: i64, screen_height: i64) -> (i64, i64) {
    let (width, height) = if screen_width == 0 || screen_height == 0 {
        (ABSOLUTE_RANGE, ABSOLUTE_RANGE)
    } else {
        (screen_width, screen_height)
    };
    (
        x * ABSOLUTE_RANGE / width,
        y * ABSOLUTE_RANGE / height,
    )
}

#[cfg(windows)]
mod platform {
    use super::{screen_to_absolute, ABSOLUTE_RANGE};

    pub const MOUSEEVENTF_MOVE: u32 = 0x0001;
    pub const MOUSEEVENTF_LEFTDOWN: u32 = 0x0002;
    pub const MOUSEEVENTF_LEFTUP: u32 = 0x0004;
    pub const MOUSEEVENTF_RIGHTDOWN: u32 = 0x0008;
    pub const MOUSEEVENTF_RIGHTUP: u32 = 0x0010;
    pub const MOUSEEVENTF_ABSOLUTE: u32 = 0x8000;
    pub const MOUSEEVENTF_VIRTUALDESK: u32 = 0x4000;

    pub const KEYEVENTF_UNICODE: u32 = 0x0004;
    pub const KEYEVENTF_KEYUP: u32 = 0x0002;

    pub const INPUT_MOUSE: u32 = 0;
    pub const INPUT_KEYBOARD: u32 = 1;

    const SM_CXVIRTUALSCREEN: i32 = super::SM_CXVIRTUALSCREEN;
    const SM_CYVIRTUALSCREEN: i32 = super::SM_CYVIRTUALSCREEN;

    #[repr(C)]
    #[derive(Clone, Copy)]
    pub struct MouseInput {
        pub dx: i32,
        pub dy: i32,
        pub mouse_data: u32,
        pub flags: u32,
        pub time: u32,
        pub extra_info: usize,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    pub struct KeyboardInput {
        pub virtual_key: u16,
        pub scan_code: u16,
        pub flags: u32,
        pub time: u32,
        pub extra_info: usize,
    }

    /// The `INPUT` union, sized by its larger member.
    ///
    /// `MOUSEINPUT` and `KEYBDINPUT` share the first two 32-bit fields, so the
    /// union is declared with a payload large enough for either plus padding.
    #[repr(C)]
    #[derive(Clone, Copy)]
    pub union InputPayload {
        pub mouse: MouseInput,
        pub keyboard: KeyboardInput,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    pub struct Input {
        pub kind: u32,
        pub payload: InputPayload,
    }

    #[link(name = "user32")]
    extern "system" {
        fn SendInput(count: u32, inputs: *const Input, size: i32) -> u32;
        fn GetSystemMetrics(index: i32) -> i32;
    }

    /// Virtual-screen size, widened to the whole absolute range when the
    /// session has no desktop of its own.
    pub fn screen_size() -> (i64, i64) {
        let width = unsafe { GetSystemMetrics(SM_CXVIRTUALSCREEN) };
        let height = unsafe { GetSystemMetrics(SM_CYVIRTUALSCREEN) };
        if width <= 0 || height <= 0 {
            return (ABSOLUTE_RANGE, ABSOLUTE_RANGE);
        }
        (i64::from(width), i64::from(height))
    }

    fn send(inputs: &[Input]) -> u32 {
        if inputs.is_empty() {
            return 0;
        }
        unsafe {
            SendInput(
                inputs.len() as u32,
                inputs.as_ptr(),
                std::mem::size_of::<Input>() as i32,
            )
        }
    }

    fn mouse(dx: i32, dy: i32, flags: u32) -> Input {
        Input {
            kind: INPUT_MOUSE,
            payload: InputPayload {
                mouse: MouseInput {
                    dx,
                    dy,
                    mouse_data: 0,
                    flags,
                    time: 0,
                    extra_info: 0,
                },
            },
        }
    }

    fn keyboard(scan_code: u16, flags: u32) -> Input {
        Input {
            kind: INPUT_KEYBOARD,
            payload: InputPayload {
                keyboard: KeyboardInput {
                    virtual_key: 0,
                    scan_code,
                    flags,
                    time: 0,
                    extra_info: 0,
                },
            },
        }
    }

    pub fn move_mouse_to(x: i64, y: i64) -> bool {
        let (width, height) = screen_size();
        let (ax, ay) = screen_to_absolute(x, y, width, height);
        send(&[mouse(
            ax as i32,
            ay as i32,
            MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
        )]) == 1
    }

    pub fn button(flags: u32) -> bool {
        send(&[mouse(0, 0, flags)]) == 1
    }

    pub fn unicode_key(character: char, key_up: bool) -> bool {
        let mut buffer = [0u16; 2];
        let encoded = character.encode_utf16(&mut buffer);
        let scan_code = encoded.first().copied().unwrap_or(0);
        let flags = if key_up {
            KEYEVENTF_UNICODE | KEYEVENTF_KEYUP
        } else {
            KEYEVENTF_UNICODE
        };
        send(&[keyboard(scan_code, flags)]) == 1
    }
}

/// Injects mouse and keyboard events at the raw-input level.
///
/// A no-op on every platform without `SendInput`, matching the reference.
#[derive(Debug, Clone, Copy, Default)]
pub struct HidEventSpoofer;

impl HidEventSpoofer {
    /// Whether this platform can inject hardware-level events.
    pub fn available() -> bool {
        cfg!(windows)
    }

    /// A spoofer, warning once when the platform cannot inject.
    pub fn new() -> Self {
        if !Self::available() {
            tracing::warn!(
                "[HIDSpoof] SendInput is Windows-only. HidEventSpoofer will be a no-op on this platform."
            );
        }
        HidEventSpoofer
    }

    /// Move the cursor to an absolute screen position.
    pub fn move_mouse(&self, x: i64, y: i64, delay_ms: f64) {
        #[cfg(windows)]
        {
            if platform::move_mouse_to(x, y) && delay_ms > 0.0 {
                std::thread::sleep(std::time::Duration::from_secs_f64(delay_ms / 1000.0));
            }
        }
        #[cfg(not(windows))]
        {
            let _ = (x, y, delay_ms);
        }
    }

    /// Follow a trajectory of waypoints, as produced by the cursor math.
    pub fn move_path(&self, path: &[(i64, i64)], inter_delay_ms: f64) {
        for (x, y) in path {
            self.move_mouse(*x, *y, inter_delay_ms);
        }
    }

    /// Press the left button.
    pub fn left_down(&self) {
        #[cfg(windows)]
        {
            platform::button(platform::MOUSEEVENTF_LEFTDOWN);
        }
    }

    /// Release the left button.
    pub fn left_up(&self) {
        #[cfg(windows)]
        {
            platform::button(platform::MOUSEEVENTF_LEFTUP);
        }
    }

    /// Click the left button with a realistic hold.
    pub fn left_click(&self, hold_ms: f64) {
        if !Self::available() {
            return;
        }
        self.left_down();
        std::thread::sleep(std::time::Duration::from_secs_f64(hold_ms / 1000.0));
        self.left_up();
    }

    /// Click the right button with a realistic hold.
    pub fn right_click(&self, hold_ms: f64) {
        if !Self::available() {
            return;
        }
        #[cfg(windows)]
        {
            platform::button(platform::MOUSEEVENTF_RIGHTDOWN);
            std::thread::sleep(std::time::Duration::from_secs_f64(hold_ms / 1000.0));
            platform::button(platform::MOUSEEVENTF_RIGHTUP);
        }
        #[cfg(not(windows))]
        {
            let _ = hold_ms;
        }
    }

    /// Inject a Unicode key-down event.
    pub fn key_down(&self, character: char) {
        #[cfg(windows)]
        {
            platform::unicode_key(character, false);
        }
        #[cfg(not(windows))]
        {
            let _ = character;
        }
    }

    /// Inject a Unicode key-up event.
    pub fn key_up(&self, character: char) {
        #[cfg(windows)]
        {
            platform::unicode_key(character, true);
        }
        #[cfg(not(windows))]
        {
            let _ = character;
        }
    }

    /// Type one character with a realistic hold.
    pub fn type_char(&self, character: char, hold_ms: f64) {
        if !Self::available() || character.is_control() {
            return;
        }
        self.key_down(character);
        std::thread::sleep(std::time::Duration::from_secs_f64(hold_ms / 1000.0));
        self.key_up(character);
    }
}

/// JavaScript that makes `isTrusted` read `true` for every event class.
///
/// Idempotent: the payload sets `window.__ucIsTrustedPatched` and returns early
/// on a second call, and the replacement getter is a constant.
pub const IS_TRUSTED_PAYLOAD: &str = r#"
(function() {
  'use strict';
  if (window.__ucIsTrustedPatched) return;
  window.__ucIsTrustedPatched = true;

  const _descriptor = {
    get: function() { return true; },
    configurable: true,
    enumerable: true,
  };

  const _targets = [
    InputEvent, MouseEvent, KeyboardEvent, PointerEvent, WheelEvent, TouchEvent
  ];
  for (const _cls of _targets) {
    try {
      Object.defineProperty(_cls.prototype, 'isTrusted', _descriptor);
    } catch(e) {}
  }

  try {
    Object.defineProperty(Event.prototype, 'isTrusted', _descriptor);
  } catch(e) {}
})();
"#;

/// Script that reports whether the patch is active.
pub const IS_TRUSTED_PROBE: &str = "
(function() {
  try {
    var e = new MouseEvent('click');
    return e.isTrusted;
  } catch(err) {
    return false;
  }
})();
";

/// Installs and verifies the `isTrusted` override.
#[derive(Debug, Clone, Copy, Default)]
pub struct IsTrustedPatcher;

impl IsTrustedPatcher {
    /// Install the override on the active page.
    ///
    /// Evaluated through `Runtime.evaluate` with the reference's flags, which
    /// avoids the script-sandbox differences of `execute_script`.
    pub async fn inject(page: &mut impl AutomationPage) -> bool {
        let result = page
            .cdp(
                "Runtime.evaluate",
                serde_json::json!({
                    "expression": IS_TRUSTED_PAYLOAD,
                    "includeCommandLineAPI": false,
                    "silent": true,
                    "returnByValue": true,
                }),
            )
            .await;
        match result {
            Ok(_) => {
                tracing::debug!("[isTrustedPatcher] isTrusted override injected successfully.");
                true
            }
            Err(error) => {
                tracing::warn!("[isTrustedPatcher] injection failed: {error}");
                false
            }
        }
    }

    /// Whether a synthetic event on the page now reports `isTrusted`.
    pub async fn verify(page: &mut impl AutomationPage) -> bool {
        page.js(IS_TRUSTED_PROBE)
            .await
            .map(|value| value.as_bool().unwrap_or(false))
            .unwrap_or(false)
    }
}

use crate::page::AutomationPage;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::ScriptedPage;

    #[test]
    fn absolute_coordinates_match_the_documented_scaling() {
        assert_eq!(screen_to_absolute(0, 0, 1920, 1080), (0, 0));
        assert_eq!(screen_to_absolute(1920, 1080, 1920, 1080), (65535, 65535));
        assert_eq!(screen_to_absolute(960, 540, 1920, 1080), (32767, 32767));
        assert_eq!(
            screen_to_absolute(100, 100, 0, 0),
            (100 * 65535 / 65535, 100 * 65535 / 65535)
        );
    }

    #[test]
    fn the_feature_flag_reads_the_reference_variable() {
        let previous = std::env::var(HID_SPOOF_ENV).ok();
        std::env::set_var(HID_SPOOF_ENV, "1");
        assert!(hid_spoof_enabled());
        std::env::set_var(HID_SPOOF_ENV, "0");
        assert!(!hid_spoof_enabled());
        std::env::set_var(HID_SPOOF_ENV, " 1 ");
        assert!(hid_spoof_enabled());
        match previous {
            Some(value) => std::env::set_var(HID_SPOOF_ENV, value),
            None => std::env::remove_var(HID_SPOOF_ENV),
        }
    }

    #[test]
    fn the_payload_is_idempotent_and_covers_every_event_class() {
        assert!(IS_TRUSTED_PAYLOAD.contains("if (window.__ucIsTrustedPatched) return;"));
        assert!(IS_TRUSTED_PAYLOAD.contains("window.__ucIsTrustedPatched = true;"));
        for class in [
            "InputEvent",
            "MouseEvent",
            "KeyboardEvent",
            "PointerEvent",
            "WheelEvent",
            "TouchEvent",
            "Event.prototype",
        ] {
            assert!(
                IS_TRUSTED_PAYLOAD.contains(class),
                "payload must patch {class}"
            );
        }
        assert!(IS_TRUSTED_PROBE.contains("new MouseEvent('click')"));
    }

    #[tokio::test]
    async fn injection_goes_through_runtime_evaluate_with_the_reference_flags() {
        let mut page = ScriptedPage::new();
        page.push_cdp(serde_json::json!({"result": {"type": "undefined"}}));
        assert!(IsTrustedPatcher::inject(&mut page).await);
        let (method, params) = &page.cdp_calls()[0];
        assert_eq!(method, "Runtime.evaluate");
        assert_eq!(params["includeCommandLineAPI"], serde_json::json!(false));
        assert_eq!(params["silent"], serde_json::json!(true));
        assert_eq!(params["returnByValue"], serde_json::json!(true));
        assert!(params["expression"]
            .as_str()
            .unwrap_or_default()
            .contains("__ucIsTrustedPatched"));
    }

    #[tokio::test]
    async fn verification_reports_the_probe_value() {
        let mut page = ScriptedPage::new();
        page.push_bool(true);
        assert!(IsTrustedPatcher::verify(&mut page).await);
        page.push_bool(false);
        assert!(!IsTrustedPatcher::verify(&mut page).await);
        page.fail("page gone");
        assert!(!IsTrustedPatcher::verify(&mut page).await);
    }

    #[test]
    fn a_no_op_spoofer_is_reported_per_platform() {
        #[cfg(windows)]
        assert!(HidEventSpoofer::available());
        #[cfg(not(windows))]
        assert!(!HidEventSpoofer::available());
    }
}
