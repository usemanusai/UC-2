//! Fingerprint-hardening patches installed into the page.
//!
//! Port of the `selenium-stealth` layer from `engine/kernel/stealth_adapter.py`.
//! The reference calls the third-party `selenium_stealth.stealth(driver, …)`
//! helper, so the patch set is reproduced here directly: `navigator.webdriver`,
//! `navigator.languages`, `navigator.plugins`, `navigator.vendor`,
//! `navigator.platform`, the WebGL vendor/renderer strings, deterministic canvas
//! noise, audio-analyser noise, and the hairline rect fix.
//!
//! Two installation modes exist because the reference only patches the document
//! that is already open:
//!
//! * [`apply_stealth`] evaluates the payload in the current document, which is
//!   what `stealth(driver, …)` does;
//! * [`install_stealth_source`] registers the payload through
//!   `Page.addScriptToEvaluateOnNewDocument`, so it also covers every document
//!   the session navigates to afterwards.

use serde_json::{json, Value};

use crate::page::AutomationPage;

/// Languages the reference spoofs by default.
pub const DEFAULT_LANGUAGES: [&str; 2] = ["en-US", "en"];

/// `navigator.vendor` value the reference passes.
pub const DEFAULT_VENDOR: &str = "Google Inc.";

/// `navigator.platform` value the reference passes.
pub const DEFAULT_PLATFORM: &str = "Win32";

/// `UNMASKED_VENDOR_WEBGL` parameter name.
pub const WEBGL_VENDOR_PARAM: u32 = 0x9245;

/// `UNMASKED_RENDERER_WEBGL` parameter name.
pub const WEBGL_RENDERER_PARAM: u32 = 0x9246;

/// WebGL vendor string the reference passes.
pub const DEFAULT_WEBGL_VENDOR: &str = "Intel Inc.";

/// WebGL renderer string the reference passes.
pub const DEFAULT_WEBGL_RENDERER: &str = "Intel Iris OpenGL Engine";

/// Values written into the page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StealthConfig {
    /// `navigator.languages`, most preferred first.
    pub languages: Vec<String>,
    /// `navigator.vendor`.
    pub vendor: String,
    /// `navigator.platform`.
    pub platform: String,
    /// `UNMASKED_VENDOR_WEBGL` answer.
    pub webgl_vendor: String,
    /// `UNMASKED_RENDERER_WEBGL` answer.
    pub webgl_renderer: String,
    /// Apply the hairline rect fix.
    pub fix_hairline: bool,
    /// Host suffixes whose pages keep their native fingerprint untouched.
    ///
    /// The canvas/WebGL/audio perturbations below are what a fingerprinting
    /// risk engine (Aliyun Captcha 2.0, for one) detects as automation: a
    /// patched getImageData returns pixels the real device never produces.
    /// Excluding a host keeps the navigator patches but leaves the surfaces
    /// that the risk engine reads alone, so a session can be hardened for the
    /// sites that need it without poisoning the ones that fingerprint it.
    pub exclude_hosts: Vec<String>,
    /// When false the script is a no-op: the session is left with its native
    /// fingerprint while the caller still gets a probe reading.
    pub apply_patches: bool,
    /// Optional per-session user agent (also set natively through CDP).
    pub user_agent: Option<String>,
    /// Optional per-session hardwareConcurrency value.
    pub hardware_concurrency: Option<u32>,
    /// Optional per-session deviceMemory value (GiB).
    pub device_memory: Option<u32>,
    /// Optional per-session maxTouchPoints value.
    pub max_touch_points: Option<u32>,
    /// Optional per-session screen width.
    pub screen_width: Option<u32>,
    /// Optional per-session screen height.
    pub screen_height: Option<u32>,
    /// Optional per-session screen availWidth.
    pub avail_width: Option<u32>,
    /// Optional per-session screen availHeight.
    pub avail_height: Option<u32>,
    /// Optional per-session screen colorDepth.
    pub color_depth: Option<u32>,
    /// Optional per-session screen pixelDepth.
    pub pixel_depth: Option<u32>,
    /// Deterministic canvas/audio noise seed; 0 keeps the per-document random seed.
    pub noise_seed: u32,
    /// Apply the WebGL vendor/renderer override.
    pub patch_webgl: bool,
    /// Apply the canvas getImageData/toDataURL noise.
    pub patch_canvas: bool,
    /// Apply the audio analyser noise.
    pub patch_audio: bool,
}

impl Default for StealthConfig {
    fn default() -> Self {
        StealthConfig {
            languages: DEFAULT_LANGUAGES
                .iter()
                .map(|code| code.to_string())
                .collect(),
            vendor: DEFAULT_VENDOR.to_string(),
            platform: DEFAULT_PLATFORM.to_string(),
            webgl_vendor: DEFAULT_WEBGL_VENDOR.to_string(),
            webgl_renderer: DEFAULT_WEBGL_RENDERER.to_string(),
            fix_hairline: true,
            exclude_hosts: Vec::new(),
            apply_patches: true,
            user_agent: None,
            hardware_concurrency: None,
            device_memory: None,
            max_touch_points: None,
            screen_width: None,
            screen_height: None,
            avail_width: None,
            avail_height: None,
            color_depth: None,
            pixel_depth: None,
            noise_seed: 0,
            patch_webgl: true,
            patch_canvas: true,
            patch_audio: true,
        }
    }
}

impl StealthConfig {
    /// The `navigator.language` value, which is the first preference.
    pub fn primary_language(&self) -> &str {
        self.languages
            .first()
            .map(String::as_str)
            .unwrap_or(DEFAULT_LANGUAGES[0])
    }

    /// True when the host is excluded from patching.
    ///
    /// Matching is suffix based on the hostname only: example.com covers
    /// example.com and app.example.com, never notexample.com.
    pub fn host_excluded(&self, host: &str) -> bool {
        let host = host.trim().trim_end_matches('.').to_ascii_lowercase();
        if host.is_empty() {
            return false;
        }
        self.exclude_hosts.iter().any(|raw| {
            let suffix = raw.trim().trim_start_matches('.').to_ascii_lowercase();
            if suffix.is_empty() {
                return false;
            }
            host == suffix || host.ends_with(&format!(".{suffix}"))
        })
    }

    /// Render the patch payload for these values.
    pub fn script(&self) -> String {
        let languages = serde_json::to_string(&self.languages).unwrap_or_else(|_| "[]".to_string());
        let exclude_hosts =
            serde_json::to_string(&self.exclude_hosts).unwrap_or_else(|_| "[]".to_string());
        let user_agent =
            serde_json::to_string(&self.user_agent).unwrap_or_else(|_| "null".to_string());
        let number = |value: Option<u32>| {
            value
                .map(|number| number.to_string())
                .unwrap_or_else(|| "null".to_string())
        };
        let hardware_concurrency = number(self.hardware_concurrency);
        let device_memory = number(self.device_memory);
        let max_touch_points = number(self.max_touch_points);
        let screen_width = number(self.screen_width);
        let screen_height = number(self.screen_height);
        let avail_width = number(self.avail_width);
        let avail_height = number(self.avail_height);
        let color_depth = number(self.color_depth);
        let pixel_depth = number(self.pixel_depth);
        let noise_seed_expr = if self.noise_seed == 0 {
            "Math.floor(Math.random() * 0xFFFFFF) + 1".to_string()
        } else {
            self.noise_seed.to_string()
        };
        format!(
            r#"(function() {{
  'use strict';
  const ucHost = String(location.hostname || '').toLowerCase();
  const ucExcluded = {exclude_hosts};
  const ucHostExcluded = ucExcluded.some((raw) => {{
    const suffix = String(raw || '').trim().replace(/^\.+/, '').toLowerCase();
    if (!suffix) return false;
    return ucHost === suffix || ucHost.endsWith('.' + suffix);
  }});
  const ucApplyPatches = {apply_patches};
  if (!ucApplyPatches || ucHostExcluded) {{
    window.__ucStealthSkipped = ucHostExcluded ? 'host' : 'disabled';
    return;
  }}
  if (window.__ucStealthApplied) return;
  window.__ucStealthApplied = true;

  const languages = {languages};
  const vendor = {vendor};
  const platform = {platform};
  const webglVendor = {webgl_vendor};
  const webglRenderer = {webgl_renderer};
  const fixHairline = {fix_hairline};
  const userAgent = {user_agent};
  const hardwareConcurrency = {hardware_concurrency};
  const deviceMemory = {device_memory};
  const maxTouchPoints = {max_touch_points};
  const screenWidth = {screen_width};
  const screenHeight = {screen_height};
  const availWidth = {avail_width};
  const availHeight = {avail_height};
  const colorDepth = {color_depth};
  const pixelDepth = {pixel_depth};

  function define(target, name, value) {{
    try {{
      Object.defineProperty(target, name, {{ get: () => value, configurable: true }});
    }} catch (e) {{}}
  }}

  define(Navigator.prototype, 'webdriver', false);
  define(Navigator.prototype, 'languages', languages);
  define(Navigator.prototype, 'language', languages[0]);
  define(Navigator.prototype, 'vendor', vendor);
  define(Navigator.prototype, 'platform', platform);
  if (userAgent) {{
    define(Navigator.prototype, 'userAgent', userAgent);
    define(Navigator.prototype, 'appVersion', String(userAgent).replace(/^Mozilla\//, ''));
  }}
  if (hardwareConcurrency) define(Navigator.prototype, 'hardwareConcurrency', hardwareConcurrency);
  if (deviceMemory) define(Navigator.prototype, 'deviceMemory', deviceMemory);
  if (maxTouchPoints !== null) define(Navigator.prototype, 'maxTouchPoints', maxTouchPoints);

  try {{
    if (screenWidth) define(Screen.prototype, 'width', screenWidth);
    if (screenHeight) define(Screen.prototype, 'height', screenHeight);
    if (availWidth || screenWidth) define(Screen.prototype, 'availWidth', availWidth || screenWidth);
    if (availHeight || screenHeight) define(Screen.prototype, 'availHeight', availHeight || screenHeight);
    if (colorDepth) define(Screen.prototype, 'colorDepth', colorDepth);
    if (pixelDepth || colorDepth) define(Screen.prototype, 'pixelDepth', pixelDepth || colorDepth);
  }} catch (e) {{}}

  // Plugins must look like the standard PDF/Chrome set, not an empty array.
  try {{
    const plugins = [
      {{ name: 'PDF Viewer', filename: 'internal-pdf-viewer', description: 'Portable Document Format' }},
      {{ name: 'Chrome PDF Viewer', filename: 'internal-pdf-viewer', description: 'Portable Document Format' }},
      {{ name: 'Chromium PDF Viewer', filename: 'internal-pdf-viewer', description: 'Portable Document Format' }},
      {{ name: 'Microsoft Edge PDF Viewer', filename: 'internal-pdf-viewer', description: 'Portable Document Format' }},
      {{ name: 'WebKit built-in PDF', filename: 'internal-pdf-viewer', description: 'Portable Document Format' }}
    ];
    plugins.item = (index) => plugins[index] || null;
    plugins.namedItem = (name) => plugins.find((plugin) => plugin.name === name) || null;
    Object.defineProperty(Navigator.prototype, 'plugins', {{
      get: () => plugins, configurable: true
    }});
  }} catch (e) {{}}

  // WebGL vendor/renderer, both masked and unmasked parameter names.
  if ({patch_webgl}) {{
    try {{
      const patch = (prototype) => {{
        if (!prototype) return;
        const original = prototype.getParameter;
        prototype.getParameter = function(parameter) {{
          if (parameter === {webgl_vendor_param} || parameter === 0x1F00) return webglVendor;
          if (parameter === {webgl_renderer_param} || parameter === 0x1F01) return webglRenderer;
          return original.apply(this, arguments);
        }};
      }};
      patch(window.WebGLRenderingContext && WebGLRenderingContext.prototype);
      patch(window.WebGL2RenderingContext && WebGL2RenderingContext.prototype);
    }} catch (e) {{}}
  }}

  // Deterministic canvas noise: stable within a session, different across them.
  const noiseSeed = {noise_seed_expr};
  const perturb = (data, limit) => {{
    for (let index = 0; index < limit; index += 4) {{
      const delta = ((noiseSeed >> (index % 24)) & 0x03) - 1;
      data[index] = Math.min(255, Math.max(0, data[index] + delta));
    }}
    return data;
  }};
  if ({patch_canvas}) {{
    try {{
      const originalGetImageData = CanvasRenderingContext2D.prototype.getImageData;
      CanvasRenderingContext2D.prototype.getImageData = function() {{
        const image = originalGetImageData.apply(this, arguments);
        perturb(image.data, Math.min(image.data.length, 4096));
        return image;
      }};
      const originalToDataUrl = HTMLCanvasElement.prototype.toDataURL;
      HTMLCanvasElement.prototype.toDataURL = function() {{
        try {{
          const context = this.getContext('2d');
          if (context) {{
            const image = originalGetImageData.call(context, 0, 0, this.width, this.height);
            perturb(image.data, Math.min(image.data.length, 4096));
            context.putImageData(image, 0, 0);
          }}
        }} catch (e) {{}}
        return originalToDataUrl.apply(this, arguments);
      }};
    }} catch (e) {{}}
  }}

  // Audio-analyser noise, same scheme.
  if ({patch_audio}) {{
    try {{
      const originalGetFloatFrequencyData = AnalyserNode.prototype.getFloatFrequencyData;
      AnalyserNode.prototype.getFloatFrequencyData = function(array) {{
        originalGetFloatFrequencyData.apply(this, arguments);
        for (let index = 0; index < array.length; index += 32) {{
          array[index] = array[index] + ((noiseSeed % 13) - 6) * 1e-4;
        }}
      }};
    }} catch (e) {{}}
  }}

  // Hairline fix: a sub-pixel rect is a fingerprint, so report at least 1px.
  if (fixHairline) {{
    try {{
      const originalRect = Element.prototype.getBoundingClientRect;
      Element.prototype.getBoundingClientRect = function() {{
        const rect = originalRect.apply(this, arguments);
        if (rect.width > 0 && rect.width < 1) {{
          Object.defineProperty(rect, 'width', {{ value: 1, configurable: true }});
        }}
        if (rect.height > 0 && rect.height < 1) {{
          Object.defineProperty(rect, 'height', {{ value: 1, configurable: true }});
        }}
        return rect;
      }};
    }} catch (e) {{}}
  }}
}})();
"#,
            languages = languages,
            vendor = serde_json::to_string(&self.vendor).unwrap_or_default(),
            platform = serde_json::to_string(&self.platform).unwrap_or_default(),
            webgl_vendor = serde_json::to_string(&self.webgl_vendor).unwrap_or_default(),
            webgl_renderer = serde_json::to_string(&self.webgl_renderer).unwrap_or_default(),
            fix_hairline = self.fix_hairline,
            exclude_hosts = exclude_hosts,
            apply_patches = self.apply_patches,
            webgl_vendor_param = WEBGL_VENDOR_PARAM,
            webgl_renderer_param = WEBGL_RENDERER_PARAM,
            user_agent = user_agent,
            hardware_concurrency = hardware_concurrency,
            device_memory = device_memory,
            max_touch_points = max_touch_points,
            screen_width = screen_width,
            screen_height = screen_height,
            avail_width = avail_width,
            avail_height = avail_height,
            color_depth = color_depth,
            pixel_depth = pixel_depth,
            noise_seed_expr = noise_seed_expr,
            patch_webgl = self.patch_webgl,
            patch_canvas = self.patch_canvas,
            patch_audio = self.patch_audio,
        )
    }
}

/// Probe used to confirm the patches are live.
pub const STEALTH_PROBE: &str = r#"(function() {
  let webglVendor = null;
  let webglRenderer = null;
  try {
    const canvas = document.createElement('canvas');
    const context = canvas.getContext('webgl') || canvas.getContext('experimental-webgl');
    if (context) {
      webglVendor = context.getParameter(0x9245);
      webglRenderer = context.getParameter(0x9246);
    }
  } catch (e) {}
  return {
    webdriver: navigator.webdriver,
    languages: Array.from(navigator.languages || []),
    language: navigator.language,
    platform: navigator.platform,
    vendor: navigator.vendor,
    userAgent: navigator.userAgent,
    hardwareConcurrency: navigator.hardwareConcurrency,
    deviceMemory: navigator.deviceMemory,
    maxTouchPoints: navigator.maxTouchPoints,
    screenWidth: screen.width,
    screenHeight: screen.height,
    availWidth: screen.availWidth,
    availHeight: screen.availHeight,
    colorDepth: screen.colorDepth,
    timezone: Intl.DateTimeFormat().resolvedOptions().timeZone,
    locale: Intl.DateTimeFormat().resolvedOptions().locale,
    plugins: navigator.plugins ? navigator.plugins.length : 0,
    webglVendor: webglVendor,
    webglRenderer: webglRenderer,
    patched: window.__ucStealthApplied === true,
  };
})()"#;

/// Apply the patches to the document that is already open.
pub async fn apply_stealth(page: &mut impl AutomationPage, config: &StealthConfig) -> bool {
    let script = config.script();
    match page
        .cdp(
            "Runtime.evaluate",
            json!({
                "expression": script,
                "includeCommandLineAPI": false,
                "silent": true,
                "returnByValue": true,
            }),
        )
        .await
    {
        Ok(_) => {
            tracing::info!("[Stealth] Stealth patches applied to the current document.");
            true
        }
        Err(error) => {
            tracing::error!("[Stealth] Stealth patch failed: {error}");
            false
        }
    }
}

/// Register the patches for every document this session opens.
///
/// Returns the DevTools script identifier so the registration can be removed.
pub async fn install_stealth_source(
    page: &mut impl AutomationPage,
    config: &StealthConfig,
) -> Option<String> {
    match page
        .cdp(
            "Page.addScriptToEvaluateOnNewDocument",
            json!({"source": config.script()}),
        )
        .await
    {
        Ok(response) => {
            let identifier = response
                .get("identifier")
                .and_then(Value::as_str)
                .map(str::to_string);
            tracing::info!(
                "[Stealth] Stealth patches registered for new documents ({identifier:?})."
            );
            identifier
        }
        Err(error) => {
            tracing::warn!("[Stealth] Registering stealth source failed: {error}");
            None
        }
    }
}

/// Read back what the page now reports.
pub async fn probe_stealth(page: &mut impl AutomationPage) -> Option<Value> {
    page.js(STEALTH_PROBE).await.ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::ScriptedPage;

    #[test]
    fn defaults_match_the_reference_arguments() {
        let config = StealthConfig::default();
        assert_eq!(
            config.languages,
            vec!["en-US".to_string(), "en".to_string()]
        );
        assert_eq!(config.primary_language(), "en-US");
        assert_eq!(config.vendor, "Google Inc.");
        assert_eq!(config.platform, "Win32");
        assert_eq!(config.webgl_vendor, "Intel Inc.");
        assert_eq!(config.webgl_renderer, "Intel Iris OpenGL Engine");
        assert!(config.fix_hairline);
    }

    #[test]
    fn the_payload_covers_every_patched_surface() {
        let script = StealthConfig::default().script();
        for needle in [
            "__ucStealthApplied",
            "Navigator.prototype, 'webdriver'",
            "Navigator.prototype, 'languages'",
            "Navigator.prototype, 'language'",
            "Navigator.prototype, 'vendor'",
            "Navigator.prototype, 'platform'",
            "Navigator.prototype, 'plugins'",
            "getParameter",
            "getImageData",
            "toDataURL",
            "getFloatFrequencyData",
            "getBoundingClientRect",
            "\"en-US\"",
            "\"Intel Iris OpenGL Engine\"",
            "37445",
            "37446",
        ] {
            assert!(script.contains(needle), "payload must mention {needle}");
        }
    }

    #[test]
    fn the_hairline_fix_can_be_switched_off() {
        let config = StealthConfig {
            fix_hairline: false,
            ..StealthConfig::default()
        };
        assert!(config.script().contains("const fixHairline = false;"));
        let config = StealthConfig {
            fix_hairline: true,
            ..StealthConfig::default()
        };
        assert!(config.script().contains("const fixHairline = true;"));
    }

    #[tokio::test]
    async fn applying_uses_runtime_evaluate_with_the_reference_flags() {
        let mut page = ScriptedPage::new();
        page.push_cdp(json!({"result": {"type": "undefined"}}));
        assert!(apply_stealth(&mut page, &StealthConfig::default()).await);
        let (method, params) = &page.cdp_calls()[0];
        assert_eq!(method, "Runtime.evaluate");
        assert_eq!(params["silent"], json!(true));
        assert_eq!(params["returnByValue"], json!(true));
        assert!(params["expression"]
            .as_str()
            .unwrap_or_default()
            .contains("__ucStealthApplied"));
    }

    #[tokio::test]
    async fn registering_returns_the_script_identifier() {
        let mut page = ScriptedPage::new();
        page.push_cdp(json!({"identifier": "42"}));
        let identifier = install_stealth_source(&mut page, &StealthConfig::default()).await;
        assert_eq!(identifier.as_deref(), Some("42"));
        assert_eq!(
            page.cdp_calls()[0].0,
            "Page.addScriptToEvaluateOnNewDocument"
        );

        let mut failing = ScriptedPage::new();
        failing.push_cdp(json!({}));
        assert_eq!(
            install_stealth_source(&mut failing, &StealthConfig::default()).await,
            None
        );
    }

    #[tokio::test]
    async fn the_probe_reports_the_page_view() {
        let mut page = ScriptedPage::new();
        page.push(json!({"webdriver": false, "platform": "Win32", "patched": true}));
        let report = probe_stealth(&mut page).await.expect("probe");
        assert_eq!(report["webdriver"], json!(false));
        assert_eq!(report["patched"], json!(true));
    }

    #[tokio::test]
    async fn a_live_page_reports_the_patched_values() {
        let _guard = crate::test_support::chrome_test_lock().await;
        let binary = match uc_env::find_chrome_binary() {
            Some(binary) => binary,
            None => return,
        };
        let dir = tempfile::tempdir().expect("tempdir");
        let options = crate::launch::LaunchOptions::new(binary, dir.path().join("profile"))
            .with_headless(true)
            .with_start_url("about:blank".to_string());
        let mut browser = crate::process::launch(&options).await.expect("launch");
        let mut page = crate::cdp::CdpSession::attach(&browser, Some("about:blank"))
            .await
            .expect("attach");

        apply_stealth(&mut page, &StealthConfig::default())
            .await
            .then_some(())
            .expect("patches applied");
        let report = probe_stealth(&mut page).await.expect("probe");
        assert_eq!(report["patched"], json!(true));
        assert_eq!(report["webdriver"], json!(false));
        assert_eq!(report["platform"], json!("Win32"));
        assert_eq!(report["vendor"], json!("Google Inc."));
        assert_eq!(report["languages"], json!(["en-US", "en"]));
        // Headless Linux runners have no GL context, so the WebGL strings are
        // only asserted where the browser can create one.
        if report["webglVendor"].is_string() {
            assert_eq!(report["webglVendor"], json!("Intel Inc."));
            assert_eq!(report["webglRenderer"], json!("Intel Iris OpenGL Engine"));
        } else {
            assert_eq!(
                report["webglVendor"],
                Value::Null,
                "a missing context must be reported as null, not a spoofed value"
            );
        }
        assert!(report["plugins"].as_u64().unwrap_or(0) >= 1);

        browser.kill();
    }
}
