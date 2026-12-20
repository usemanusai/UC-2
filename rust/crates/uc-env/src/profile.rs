//! Chrome `Preferences` pre-seeding for isolated session profiles.
//!
//! Port of `engine/utils/profile_editor.py`. A fresh Chrome profile boots with
//! notification and pop-up prompts, the sign-in flow, the translate bubble, and
//! the "restore pages?" dialog, all of which interfere with unattended
//! validation. Seeding `Default/Preferences` before launch suppresses them and
//! pins the solver extensions.

use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use crate::error::{EnvError, EnvResult};

/// Writes and manages Chrome `Preferences` files for isolated profiles.
#[derive(Debug, Clone)]
pub struct ProfileEditor {
    profile_dir: PathBuf,
    extension_ids: Vec<String>,
}

impl ProfileEditor {
    /// Create an editor for `profile_dir`, optionally pinning `extension_ids`.
    pub fn new(profile_dir: impl Into<PathBuf>, extension_ids: Vec<String>) -> Self {
        ProfileEditor {
            profile_dir: profile_dir.into(),
            extension_ids,
        }
    }

    /// Directory passed to Chrome as `--user-data-dir`.
    pub fn profile_dir(&self) -> &Path {
        &self.profile_dir
    }

    /// Path of the `Default/Preferences` document.
    pub fn prefs_path(&self) -> PathBuf {
        self.profile_dir.join("Default").join("Preferences")
    }

    /// Write a fresh `Default/Preferences`, creating `Default/` when missing.
    pub fn seed(&self) -> EnvResult<()> {
        let default_dir = self.profile_dir.join("Default");
        std::fs::create_dir_all(&default_dir)
            .map_err(|source| EnvError::io(default_dir.display(), source))?;

        let mut prefs = base_preferences();
        if !self.extension_ids.is_empty() {
            let ids = Value::Array(
                self.extension_ids
                    .iter()
                    .map(|id| Value::String(id.clone()))
                    .collect(),
            );
            if let Some(extensions) = prefs.get_mut("extensions").and_then(Value::as_object_mut) {
                extensions.insert("pinned_extensions".to_string(), ids.clone());
                extensions.insert("toolbar".to_string(), ids);
            }
        }

        let prefs_path = self.prefs_path();
        let tmp_path = prefs_path.with_extension("tmp");
        let document = serde_json::to_string_pretty(&prefs)?;
        std::fs::write(&tmp_path, document)
            .map_err(|source| EnvError::io(tmp_path.display(), source))?;
        std::fs::rename(&tmp_path, &prefs_path)
            .map_err(|source| EnvError::io(prefs_path.display(), source))?;

        tracing::info!(
            "[ProfileEditor] Seeded Preferences at {} (extensions={:?})",
            prefs_path.display(),
            self.extension_ids
        );
        Ok(())
    }

    /// Remove the entire profile directory; `true` when it is gone afterwards.
    pub fn clear(&self) -> bool {
        if !self.profile_dir.exists() {
            return true;
        }
        match std::fs::remove_dir_all(&self.profile_dir) {
            Ok(()) => {
                tracing::info!(
                    "[ProfileEditor] Cleared profile dir: {}",
                    self.profile_dir.display()
                );
                true
            }
            Err(error) => {
                tracing::warn!(
                    "[ProfileEditor] Failed to clear profile dir {}: {error}",
                    self.profile_dir.display()
                );
                false
            }
        }
    }

    /// Deep-merge `extra` into an existing `Default/Preferences` document.
    ///
    /// Returns `false` when the profile has no Preferences file yet, matching
    /// the Python skip path.
    pub fn merge_prefs(profile_dir: impl AsRef<Path>, extra: &Value) -> EnvResult<bool> {
        let prefs_path = profile_dir.as_ref().join("Default").join("Preferences");
        if !prefs_path.exists() {
            tracing::warn!(
                "[ProfileEditor] Preferences file not found at {}; skipping merge.",
                prefs_path.display()
            );
            return Ok(false);
        }

        let raw = std::fs::read_to_string(&prefs_path)
            .map_err(|source| EnvError::io(prefs_path.display(), source))?;
        let mut existing: Value = serde_json::from_str(&raw)?;
        deep_merge(&mut existing, extra);

        let tmp_path = prefs_path.with_extension("tmp");
        let document = serde_json::to_string_pretty(&existing)?;
        std::fs::write(&tmp_path, document)
            .map_err(|source| EnvError::io(tmp_path.display(), source))?;
        std::fs::rename(&tmp_path, &prefs_path)
            .map_err(|source| EnvError::io(prefs_path.display(), source))?;

        tracing::info!(
            "[ProfileEditor] Merged extra prefs into {}",
            prefs_path.display()
        );
        Ok(true)
    }
}

/// The default Chrome preferences written before every launch.
pub fn base_preferences() -> Value {
    json!({
        "profile": {
            "default_content_setting_values": {
                "notifications": 2,
                "popups": 2
            },
            "password_manager_enabled": false,
            "credentials_enable_service": false
        },
        "browser": {
            "check_default_browser": false,
            "show_toolbar_button": false
        },
        "signin": {
            "allowed": false
        },
        "translate": {
            "enabled": false
        },
        "session": {
            "restore_on_startup": 1
        },
        "extensions": {
            "ui": {
                "developer_mode": true
            }
        }
    })
}

/// Recursively merge `overlay` into `base` in place.
pub fn deep_merge(base: &mut Value, overlay: &Value) {
    match (base, overlay) {
        (Value::Object(base_map), Value::Object(overlay_map)) => {
            for (key, value) in overlay_map {
                match base_map.get_mut(key) {
                    Some(existing) => deep_merge(existing, value),
                    None => {
                        base_map.insert(key.clone(), value.clone());
                    }
                }
            }
        }
        (base_slot, overlay_value) => {
            *base_slot = overlay_value.clone();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seed_writes_expected_preferences() {
        let dir = tempfile::tempdir().expect("tempdir");
        let editor = ProfileEditor::new(
            dir.path().join("profile"),
            vec!["aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_string()],
        );
        editor.seed().expect("seed");

        let raw = std::fs::read_to_string(editor.prefs_path()).expect("prefs");
        let prefs: Value = serde_json::from_str(&raw).expect("json");
        assert_eq!(
            prefs["profile"]["default_content_setting_values"]["notifications"],
            2
        );
        assert_eq!(
            prefs["profile"]["default_content_setting_values"]["popups"],
            2
        );
        assert_eq!(prefs["profile"]["password_manager_enabled"], false);
        assert_eq!(prefs["profile"]["credentials_enable_service"], false);
        assert_eq!(prefs["browser"]["check_default_browser"], false);
        assert_eq!(prefs["signin"]["allowed"], false);
        assert_eq!(prefs["translate"]["enabled"], false);
        assert_eq!(prefs["session"]["restore_on_startup"], 1);
        assert_eq!(prefs["extensions"]["ui"]["developer_mode"], true);
        assert_eq!(
            prefs["extensions"]["pinned_extensions"][0],
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
        );
        assert!(prefs["extensions"]["toolbar"].is_array());
        assert!(!editor.prefs_path().with_extension("tmp").exists());
    }

    #[test]
    fn seed_without_extensions_omits_pins() {
        let dir = tempfile::tempdir().expect("tempdir");
        let editor = ProfileEditor::new(dir.path().join("profile"), Vec::new());
        editor.seed().expect("seed");
        let prefs: Value =
            serde_json::from_str(&std::fs::read_to_string(editor.prefs_path()).expect("prefs"))
                .expect("json");
        assert!(prefs["extensions"].get("pinned_extensions").is_none());
        assert!(prefs["extensions"].get("toolbar").is_none());
    }

    #[test]
    fn seed_overwrites_stale_preferences() {
        let dir = tempfile::tempdir().expect("tempdir");
        let editor = ProfileEditor::new(dir.path().join("profile"), Vec::new());
        std::fs::create_dir_all(dir.path().join("profile/Default")).expect("mkdir");
        std::fs::write(editor.prefs_path(), "{\"stale\": true}").expect("stale");
        editor.seed().expect("seed");
        let prefs: Value =
            serde_json::from_str(&std::fs::read_to_string(editor.prefs_path()).expect("prefs"))
                .expect("json");
        assert!(prefs.get("stale").is_none());
        assert!(prefs.get("profile").is_some());
    }

    #[test]
    fn merge_prefs_deep_merges_nested_objects() {
        let dir = tempfile::tempdir().expect("tempdir");
        let editor = ProfileEditor::new(dir.path().join("profile"), Vec::new());
        editor.seed().expect("seed");

        let extra = json!({
            "profile": {
                "default_content_setting_values": {"geolocation": 2},
                "exit_type": "Normal"
            },
            "webrtc": {"ip_handling_policy": "disable_non_proxied_udp"}
        });
        assert!(ProfileEditor::merge_prefs(editor.profile_dir(), &extra).expect("merge"));

        let prefs: Value =
            serde_json::from_str(&std::fs::read_to_string(editor.prefs_path()).expect("prefs"))
                .expect("json");
        assert_eq!(
            prefs["profile"]["default_content_setting_values"]["geolocation"],
            2
        );
        assert_eq!(
            prefs["profile"]["default_content_setting_values"]["notifications"],
            2
        );
        assert_eq!(prefs["profile"]["exit_type"], "Normal");
        assert_eq!(
            prefs["webrtc"]["ip_handling_policy"],
            "disable_non_proxied_udp"
        );
    }

    #[test]
    fn merge_prefs_without_file_reports_false() {
        let dir = tempfile::tempdir().expect("tempdir");
        let merged =
            ProfileEditor::merge_prefs(dir.path().join("absent"), &json!({"a": 1})).expect("merge");
        assert!(!merged);
    }

    #[test]
    fn clear_removes_profile_directory() {
        let dir = tempfile::tempdir().expect("tempdir");
        let editor = ProfileEditor::new(dir.path().join("profile"), Vec::new());
        editor.seed().expect("seed");
        assert!(editor.profile_dir().exists());
        assert!(editor.clear());
        assert!(!editor.profile_dir().exists());
        assert!(editor.clear());
    }

    #[test]
    fn base_preferences_keep_python_key_order() {
        let prefs = base_preferences();
        let keys: Vec<&str> = prefs
            .as_object()
            .expect("object")
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(
            keys,
            vec![
                "profile",
                "browser",
                "signin",
                "translate",
                "session",
                "extensions"
            ]
        );
    }
}
