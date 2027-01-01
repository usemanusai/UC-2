//! Per-session isolated device fingerprints.
//!
//! Every browser profile gets its own persistent device identity: user agent,
//! platform, languages/locale, timezone, screen/viewport, device scale,
//! hardware concurrency, device memory, WebGL vendor/renderer and deterministic
//! canvas/audio noise seeds. The identity is stored in the profile directory so
//! a profile keeps the same device across launches, while fresh profiles get a
//! fresh identity. Native CDP overrides (UA, timezone, locale, metrics) are
//! applied first, then the stealth payload is registered for every new document.

use std::path::{Path, PathBuf};

use rand::rngs::StdRng;
use rand::{Rng, SeedableRng};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::cdp::CdpSession;
use crate::error::BrowserResult;
use crate::stealth::StealthConfig;

/// File name inside the profile directory that stores the device identity.
pub const FINGERPRINT_FILE: &str = "uc-device-fingerprint.json";

struct OsProfile {
    key: &'static str,
    ua_platform: &'static str,
    js_platform: &'static str,
    webgl: &'static [(&'static str, &'static str)],
}

const OS_PROFILES: &[OsProfile] = &[
    OsProfile {
        key: "windows",
        ua_platform: "Windows NT 10.0; Win64; x64",
        js_platform: "Win32",
        webgl: &[
            (
                "Google Inc. (NVIDIA)",
                "ANGLE (NVIDIA, NVIDIA GeForce RTX 3060 Direct3D11 vs_5_0 ps_5_0, D3D11)",
            ),
            (
                "Google Inc. (Intel)",
                "ANGLE (Intel, Intel(R) UHD Graphics 620 Direct3D11 vs_5_0 ps_5_0, D3D11)",
            ),
            (
                "Google Inc. (AMD)",
                "ANGLE (AMD, AMD Radeon RX 6700 XT Direct3D11 vs_5_0 ps_5_0, D3D11)",
            ),
            (
                "Google Inc. (NVIDIA)",
                "ANGLE (NVIDIA, NVIDIA GeForce GTX 1660 SUPER Direct3D11 vs_5_0 ps_5_0, D3D11)",
            ),
        ],
    },
    OsProfile {
        key: "macos",
        ua_platform: "Macintosh; Intel Mac OS X 10_15_7",
        js_platform: "MacIntel",
        webgl: &[
            ("Apple Inc.", "Apple M1"),
            ("Apple Inc.", "Apple M2"),
            ("Intel Inc.", "Intel Iris OpenGL Engine"),
        ],
    },
    OsProfile {
        key: "linux",
        ua_platform: "X11; Linux x86_64",
        js_platform: "Linux x86_64",
        webgl: &[
            (
                "Google Inc. (Intel)",
                "ANGLE (Intel, Mesa Intel(R) UHD Graphics 620 (KBL GT2), OpenGL 4.6)",
            ),
            (
                "Google Inc. (AMD)",
                "ANGLE (AMD, AMD Radeon RX 6600 (radeonsi, navi23, LLVM 15.0.7, DRM 3.49, 6.5.0), OpenGL 4.6)",
            ),
        ],
    },
];

const LOCALES: &[(&str, &[&str], &str)] = &[
    ("en-US", &["en-US", "en"], "Europe/Berlin"),
    ("en-GB", &["en-GB", "en"], "Europe/London"),
    ("de-DE", &["de-DE", "de", "en-US", "en"], "Europe/Berlin"),
    ("nl-NL", &["nl-NL", "nl", "en-US", "en"], "Europe/Amsterdam"),
    ("fr-FR", &["fr-FR", "fr", "en-US", "en"], "Europe/Paris"),
    ("es-ES", &["es-ES", "es", "en-US", "en"], "Europe/Madrid"),
    ("it-IT", &["it-IT", "it", "en-US", "en"], "Europe/Rome"),
    ("sv-SE", &["sv-SE", "sv", "en-US", "en"], "Europe/Stockholm"),
];

const SCREENS: &[(u32, u32)] = &[
    (1920, 1080),
    (1600, 900),
    (1536, 864),
    (1440, 900),
    (1366, 768),
    (1280, 800),
    (1280, 720),
    (1680, 1050),
];

const SCALE_FACTORS: &[f64] = &[1.0, 1.0, 1.0, 1.25, 1.5];
const HARDWARE_CONCURRENCY: &[u32] = &[4, 6, 8, 12, 16];
const DEVICE_MEMORY: &[u32] = &[4, 8, 16];

/// A persistent, isolated device fingerprint for one browser profile.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DeviceFingerprint {
    pub version: u32,
    pub seed: u64,
    pub os: String,
    pub chrome_major: String,
    pub user_agent: String,
    pub platform: String,
    pub vendor: String,
    pub languages: Vec<String>,
    pub locale: String,
    pub timezone: String,
    pub screen_width: u32,
    pub screen_height: u32,
    pub avail_width: u32,
    pub avail_height: u32,
    pub viewport_width: u32,
    pub viewport_height: u32,
    pub color_depth: u32,
    pub pixel_depth: u32,
    pub device_scale_factor: f64,
    pub hardware_concurrency: u32,
    pub device_memory: u32,
    pub max_touch_points: u32,
    pub webgl_vendor: String,
    pub webgl_renderer: String,
    pub noise_seed: u32,
}

impl DeviceFingerprint {
    /// Generate a deterministic fingerprint for `seed` and the installed Chrome
    /// major version.
    pub fn generate(seed: u64, chrome_major: &str) -> Self {
        let mut rng = StdRng::seed_from_u64(seed);
        let host_os = if cfg!(target_os = "windows") {
            "windows"
        } else if cfg!(target_os = "macos") {
            "macos"
        } else {
            "linux"
        };
        let preferred = std::env::var("UC_FINGERPRINT_OS")
            .ok()
            .map(|value| value.trim().to_ascii_lowercase())
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| host_os.to_string());
        let os = OS_PROFILES
            .iter()
            .find(|profile| profile.key == preferred)
            .unwrap_or_else(|| &OS_PROFILES[0]);
        let (locale, languages, timezone) = LOCALES[rng.random_range(0..LOCALES.len())];
        let (screen_width, screen_height) = SCREENS[rng.random_range(0..SCREENS.len())];
        let viewport_height = screen_height.saturating_sub(rng.random_range(90..150));
        let device_scale_factor = SCALE_FACTORS[rng.random_range(0..SCALE_FACTORS.len())];
        let hardware_concurrency =
            HARDWARE_CONCURRENCY[rng.random_range(0..HARDWARE_CONCURRENCY.len())];
        let device_memory = DEVICE_MEMORY[rng.random_range(0..DEVICE_MEMORY.len())];
        let (webgl_vendor, webgl_renderer) = os.webgl[rng.random_range(0..os.webgl.len())];
        let major = chrome_major.trim();
        let major = if major.is_empty() { "158" } else { major };
        let user_agent = format!(
            "Mozilla/5.0 ({}) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/{major}.0.0.0 Safari/537.36",
            os.ua_platform
        );
        let noise_seed = rng.random_range(1..=0x00FF_FFFF);
        DeviceFingerprint {
            version: 1,
            seed,
            os: os.key.to_string(),
            chrome_major: major.to_string(),
            user_agent,
            platform: os.js_platform.to_string(),
            vendor: "Google Inc.".to_string(),
            languages: languages.iter().map(|code| code.to_string()).collect(),
            locale: locale.to_string(),
            timezone: timezone.to_string(),
            screen_width,
            screen_height,
            avail_width: screen_width,
            avail_height: screen_height.saturating_sub(40),
            viewport_width: screen_width,
            viewport_height,
            color_depth: 24,
            pixel_depth: 24,
            device_scale_factor,
            hardware_concurrency,
            device_memory,
            max_touch_points: 0,
            webgl_vendor: webgl_vendor.to_string(),
            webgl_renderer: webgl_renderer.to_string(),
            noise_seed,
        }
    }

    /// Load the identity stored in `profile_dir`, or create and persist one.
    ///
    /// A caller-supplied seed makes a fresh profile reproducible; without one
    /// each fresh profile gets a random identity. Existing profiles always keep
    /// the identity written on their first launch.
    pub fn load_or_create(profile_dir: &Path, seed: Option<u64>, chrome_major: &str) -> Self {
        let path = profile_dir.join(FINGERPRINT_FILE);
        if let Ok(raw) = std::fs::read_to_string(&path) {
            if let Ok(fingerprint) = serde_json::from_str::<DeviceFingerprint>(&raw) {
                if fingerprint.version == 1 {
                    return fingerprint;
                }
            }
        }
        let fingerprint =
            DeviceFingerprint::generate(seed.unwrap_or_else(rand::random), chrome_major);
        if let Err(error) = std::fs::create_dir_all(profile_dir) {
            tracing::warn!(
                "[Fingerprint] Could not create profile dir {}: {error}",
                profile_dir.display()
            );
        }
        match serde_json::to_vec_pretty(&fingerprint) {
            Ok(rendered) => {
                if let Err(error) = std::fs::write(&path, rendered) {
                    tracing::warn!("[Fingerprint] Could not write {}: {error}", path.display());
                }
            }
            Err(error) => tracing::warn!("[Fingerprint] Could not serialize identity: {error}"),
        }
        fingerprint
    }

    /// Profile path used for this identity.
    pub fn file_path(profile_dir: &Path) -> PathBuf {
        profile_dir.join(FINGERPRINT_FILE)
    }

    /// Stealth payload configuration matching this identity.
    pub fn stealth_config(&self) -> StealthConfig {
        let enabled = |name: &str, default: bool| {
            std::env::var(name)
                .ok()
                .map(|value| {
                    !matches!(
                        value.trim().to_ascii_lowercase().as_str(),
                        "0" | "false" | "no" | "off"
                    )
                })
                .unwrap_or(default)
        };
        StealthConfig {
            languages: self.languages.clone(),
            vendor: self.vendor.clone(),
            platform: self.platform.clone(),
            webgl_vendor: self.webgl_vendor.clone(),
            webgl_renderer: self.webgl_renderer.clone(),
            fix_hairline: true,
            exclude_hosts: Vec::new(),
            apply_patches: enabled("UC_FINGERPRINT_PATCHES", true),
            user_agent: Some(self.user_agent.clone()),
            hardware_concurrency: Some(self.hardware_concurrency),
            device_memory: Some(self.device_memory),
            max_touch_points: Some(self.max_touch_points),
            screen_width: Some(self.screen_width),
            screen_height: Some(self.screen_height),
            avail_width: Some(self.avail_width),
            avail_height: Some(self.avail_height),
            color_depth: Some(self.color_depth),
            pixel_depth: Some(self.pixel_depth),
            noise_seed: self.noise_seed,
            patch_webgl: enabled("UC_FINGERPRINT_WEBGL", true),
            patch_canvas: enabled("UC_FINGERPRINT_CANVAS", true),
            patch_audio: enabled("UC_FINGERPRINT_AUDIO", true),
        }
    }

    /// User-agent metadata for `Emulation.setUserAgentOverride`.
    pub fn user_agent_metadata(&self) -> Value {
        let full = format!("{}.0.0.0", self.chrome_major);
        let (platform, platform_version) = match self.os.as_str() {
            "windows" => ("Windows", "10.0.0"),
            "macos" => ("macOS", "14.5.0"),
            _ => ("Linux", "6.5.0"),
        };
        json!({
            "brands": [
                {"brand": "Not)A;Brand", "version": "99"},
                {"brand": "Google Chrome", "version": self.chrome_major},
                {"brand": "Chromium", "version": self.chrome_major}
            ],
            "fullVersionList": [
                {"brand": "Not)A;Brand", "version": "99.0.0.0"},
                {"brand": "Google Chrome", "version": full},
                {"brand": "Chromium", "version": full}
            ],
            "platform": platform,
            "platformVersion": platform_version,
            "architecture": "x86",
            "model": "",
            "mobile": false,
            "bitness": "64",
            "wow64": false
        })
    }

    /// Apply native CDP overrides and register the stealth payload for every
    /// document. Unsupported optional overrides are reported, not fatal.
    pub async fn apply(&self, cdp: &mut CdpSession) -> BrowserResult<Value> {
        let config = self.stealth_config();
        self.apply_with_config(cdp, &config).await
    }

    /// Apply native CDP overrides and register the supplied stealth payload.
    pub async fn apply_with_config(
        &self,
        cdp: &mut CdpSession,
        config: &StealthConfig,
    ) -> BrowserResult<Value> {
        let mut applied: Vec<&str> = Vec::new();
        let mut errors: Vec<Value> = Vec::new();

        let accept_language = self.languages.join(",");
        let ua_params = json!({
            "userAgent": self.user_agent,
            "acceptLanguage": accept_language,
            "platform": self.platform,
            "userAgentMetadata": self.user_agent_metadata()
        });
        match cdp.call("Emulation.setUserAgentOverride", ua_params).await {
            Ok(_) => applied.push("userAgent"),
            Err(error) => errors.push(
                json!({"method": "Emulation.setUserAgentOverride", "error": error.to_string()}),
            ),
        }

        match cdp
            .call(
                "Emulation.setTimezoneOverride",
                json!({"timezoneId": self.timezone}),
            )
            .await
        {
            Ok(_) => applied.push("timezone"),
            Err(error) => errors.push(
                json!({"method": "Emulation.setTimezoneOverride", "error": error.to_string()}),
            ),
        }

        match cdp
            .call(
                "Emulation.setLocaleOverride",
                json!({"locale": self.locale}),
            )
            .await
        {
            Ok(_) => applied.push("locale"),
            Err(error) => errors
                .push(json!({"method": "Emulation.setLocaleOverride", "error": error.to_string()})),
        }

        let metrics = json!({
            "width": self.viewport_width,
            "height": self.viewport_height,
            "deviceScaleFactor": self.device_scale_factor,
            "mobile": false,
            "screenWidth": self.screen_width,
            "screenHeight": self.screen_height,
            "positionX": 0,
            "positionY": 0,
            "dontSetVisibleSize": false,
            "screenOrientation": {"type": "landscapePrimary", "angle": 90}
        });
        match cdp
            .call("Emulation.setDeviceMetricsOverride", metrics)
            .await
        {
            Ok(_) => applied.push("screen"),
            Err(error) => errors.push(
                json!({"method": "Emulation.setDeviceMetricsOverride", "error": error.to_string()}),
            ),
        }

        match cdp
            .call(
                "Emulation.setHardwareConcurrencyOverride",
                json!({"hardwareConcurrency": self.hardware_concurrency}),
            )
            .await
        {
            Ok(_) => applied.push("hardwareConcurrency"),
            Err(error) => errors.push(json!({"method": "Emulation.setHardwareConcurrencyOverride", "error": error.to_string()})),
        }

        let script = config.script();
        let script_id = match cdp
            .call(
                "Page.addScriptToEvaluateOnNewDocument",
                json!({"source": script}),
            )
            .await
        {
            Ok(response) => {
                applied.push("script");
                response
                    .get("identifier")
                    .and_then(Value::as_str)
                    .map(str::to_string)
            }
            Err(error) => {
                errors.push(json!({"method": "Page.addScriptToEvaluateOnNewDocument", "error": error.to_string()}));
                None
            }
        };
        let _ = cdp
            .call(
                "Runtime.evaluate",
                json!({"expression": script, "silent": true, "returnByValue": true}),
            )
            .await;

        Ok(json!({
            "fingerprint": self,
            "applied": applied,
            "errors": errors,
            "script_id": script_id,
            "file": FINGERPRINT_FILE
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generation_is_deterministic_and_seed_isolated() {
        let first = DeviceFingerprint::generate(42, "158");
        let second = DeviceFingerprint::generate(42, "158");
        let other = DeviceFingerprint::generate(43, "158");
        assert_eq!(first, second);
        assert_ne!(first, other);
        assert_ne!(first.seed, other.seed);
        assert!(first.user_agent.contains("Chrome/158.0.0.0"));
        assert!(first.languages.len() >= 2);
        assert!(first.noise_seed > 0);
    }

    #[test]
    fn profile_identity_persists_and_fresh_profiles_differ() {
        let dir = tempfile::tempdir().expect("tempdir");
        let first = DeviceFingerprint::load_or_create(dir.path(), Some(7), "158");
        let again = DeviceFingerprint::load_or_create(dir.path(), Some(999), "158");
        assert_eq!(first, again);
        assert!(DeviceFingerprint::file_path(dir.path()).is_file());
        let other_dir = tempfile::tempdir().expect("tempdir");
        let other = DeviceFingerprint::load_or_create(other_dir.path(), Some(8), "158");
        assert_ne!(first.seed, other.seed);
    }

    #[test]
    fn stealth_payload_carries_device_specific_values() {
        let fingerprint = DeviceFingerprint::generate(11, "158");
        let script = fingerprint.stealth_config().script();
        assert!(script.contains(&format!("const noiseSeed = {};", fingerprint.noise_seed)));
        assert!(script.contains("hardwareConcurrency"));
        assert!(script.contains("deviceMemory"));
        assert!(script.contains("screenWidth"));
        assert!(script.contains("userAgent"));
    }
}
