//! Profile hygiene before a launch.
//!
//! Port of `_unlock_profile`: remove stale singleton locks from crashed
//! sessions, normalise the crash-exit preferences so Chrome does not show a
//! restore bubble, and purge persisted session state so launches start with a
//! single tab.

use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use crate::error::BrowserResult;

/// Summary of the hygiene pass.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfileOutcome {
    /// Profile directory that was cleaned.
    pub profile_path: PathBuf,
    /// Lock files removed.
    pub locks_removed: usize,
    /// Whether `Preferences` was rewritten with a clean exit state.
    pub preferences_standardized: bool,
    /// Session directories removed.
    pub sessions_purged: usize,
}

const LOCK_FILES: [&str; 4] = ["SingletonLock", "SingletonCookie", "lock", "parent.lock"];
const SESSION_DIRS: [&str; 2] = ["Sessions", "Session Storage"];

/// Clean `user_data_dir`/`profile_directory` before Chrome opens it.
///
/// All failures are logged and skipped, matching the Python helper's tolerance:
/// a locked or read-only file must not abort the launch.
pub fn prepare_profile(
    user_data_dir: impl AsRef<Path>,
    profile_directory: &str,
) -> BrowserResult<ProfileOutcome> {
    let user_data_dir = user_data_dir.as_ref();
    let mut profile_path = user_data_dir.join(if profile_directory.is_empty() {
        "Default"
    } else {
        profile_directory
    });
    if !profile_path.is_dir() {
        profile_path = user_data_dir.to_path_buf();
    }

    let mut locks_removed = 0usize;
    for name in LOCK_FILES {
        let lock_path = profile_path.join(name);
        let metadata = match std::fs::symlink_metadata(&lock_path) {
            Ok(metadata) => metadata,
            Err(_) => continue,
        };
        if metadata.is_dir() {
            continue;
        }
        match std::fs::remove_file(&lock_path) {
            Ok(()) => {
                locks_removed += 1;
                tracing::info!(
                    "[BrowserFactory] Removed profile lock: {}",
                    lock_path.display()
                );
            }
            Err(error) => tracing::warn!(
                "[BrowserFactory] Failed to remove lock {name}: {error}"
            ),
        }
    }
    if locks_removed > 0 {
        tracing::info!(
            "[BrowserFactory] Unlocked profile with {locks_removed} file(s) removed."
        );
    }

    let preferences_standardized = standardize_exit_preferences(&profile_path);

    let mut sessions_purged = 0usize;
    for name in SESSION_DIRS {
        let session_path = profile_path.join(name);
        if !session_path.is_dir() {
            continue;
        }
        match std::fs::remove_dir_all(&session_path) {
            Ok(()) => {
                sessions_purged += 1;
                tracing::info!(
                    "[BrowserFactory] Purged stale session directory: {}",
                    session_path.display()
                );
            }
            Err(error) => tracing::warn!(
                "[BrowserFactory] Failed to purge session directory {name}: {error}"
            ),
        }
    }

    Ok(ProfileOutcome {
        profile_path,
        locks_removed,
        preferences_standardized,
        sessions_purged,
    })
}

fn standardize_exit_preferences(profile_path: &Path) -> bool {
    let prefs_path = profile_path.join("Preferences");
    let mut document: Value = match std::fs::read_to_string(&prefs_path) {
        Ok(raw) => serde_json::from_str(&raw).unwrap_or_else(|error| {
            tracing::warn!(
                "[BrowserFactory] Preferences at {} were not JSON ({error}); rebuilding.",
                prefs_path.display()
            );
            json!({})
        }),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => json!({}),
        Err(error) => {
            tracing::warn!(
                "[BrowserFactory] Failed to read {}: {error}",
                prefs_path.display()
            );
            return false;
        }
    };

    let Some(object) = document.as_object_mut() else {
        tracing::warn!(
            "[BrowserFactory] Preferences at {} are not an object; skipping.",
            prefs_path.display()
        );
        return false;
    };
    let profile = object
        .entry("profile")
        .or_insert_with(|| json!({}));
    if !profile.is_object() {
        *profile = json!({});
    }
    let profile = profile.as_object_mut().expect("profile is an object");
    profile.insert("exit_type".to_string(), json!("Normal"));
    profile.insert("exited_cleanly".to_string(), json!(true));

    if let Some(parent) = prefs_path.parent() {
        if let Err(error) = std::fs::create_dir_all(parent) {
            tracing::warn!(
                "[BrowserFactory] Failed to create {}: {error}",
                parent.display()
            );
            return false;
        }
    }
    let rendered = match serde_json::to_vec_pretty(&document) {
        Ok(rendered) => rendered,
        Err(error) => {
            tracing::warn!("[BrowserFactory] Failed to serialize Preferences: {error}");
            return false;
        }
    };
    match uc_env::updater::write_atomic(&prefs_path, &rendered) {
        Ok(()) => {
            tracing::info!(
                "[BrowserFactory] Standardized crash exit preferences in {}",
                prefs_path.display()
            );
            true
        }
        Err(error) => {
            tracing::warn!(
                "[BrowserFactory] Failed to update crash exit preferences in {}: {error}",
                prefs_path.display()
            );
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn removes_locks_and_purges_sessions() {
        let dir = tempfile::tempdir().expect("tempdir");
        let profile = dir.path().join("Profile 1");
        std::fs::create_dir_all(&profile).expect("mkdir");
        for name in LOCK_FILES {
            std::fs::write(profile.join(name), b"lock").expect("lock");
        }
        std::fs::create_dir_all(profile.join("Sessions")).expect("sessions");
        std::fs::write(profile.join("Sessions/state"), b"x").expect("session file");
        std::fs::create_dir_all(profile.join("Session Storage")).expect("storage");

        let outcome = prepare_profile(dir.path(), "Profile 1").expect("prepare");
        assert_eq!(outcome.profile_path, profile);
        assert_eq!(outcome.locks_removed, LOCK_FILES.len());
        assert_eq!(outcome.sessions_purged, 2);
        assert!(outcome.preferences_standardized);
        for name in LOCK_FILES {
            assert!(!profile.join(name).exists(), "{name}");
        }
        assert!(!profile.join("Sessions").exists());
    }

    #[test]
    fn writes_clean_exit_preferences() {
        let dir = tempfile::tempdir().expect("tempdir");
        let profile = dir.path().join("Default");
        std::fs::create_dir_all(&profile).expect("mkdir");
        std::fs::write(
            profile.join("Preferences"),
            br#"{"profile": {"exit_type": "Crashed"}, "browser": {"x": 1}}"#,
        )
        .expect("prefs");

        let outcome = prepare_profile(dir.path(), "Default").expect("prepare");
        assert!(outcome.preferences_standardized);
        let document: Value = serde_json::from_str(
            &std::fs::read_to_string(profile.join("Preferences")).expect("read"),
        )
        .expect("json");
        assert_eq!(document["profile"]["exit_type"], "Normal");
        assert_eq!(document["profile"]["exited_cleanly"], true);
        assert_eq!(document["browser"]["x"], 1);
    }

    #[test]
    fn recreates_non_object_profile_key() {
        let dir = tempfile::tempdir().expect("tempdir");
        let profile = dir.path().join("Default");
        std::fs::create_dir_all(&profile).expect("mkdir");
        std::fs::write(profile.join("Preferences"), br#"{"profile": 7}"#).expect("prefs");

        prepare_profile(dir.path(), "Default").expect("prepare");
        let document: Value = serde_json::from_str(
            &std::fs::read_to_string(profile.join("Preferences")).expect("read"),
        )
        .expect("json");
        assert_eq!(document["profile"]["exit_type"], "Normal");
    }

    #[test]
    fn missing_profile_falls_back_to_user_data_dir() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(dir.path().join("SingletonLock"), b"lock").expect("lock");
        let outcome = prepare_profile(dir.path(), "DoesNotExist").expect("prepare");
        assert_eq!(outcome.profile_path, dir.path());
        assert_eq!(outcome.locks_removed, 1);
        assert!(dir.path().join("Preferences").is_file());
    }
}
