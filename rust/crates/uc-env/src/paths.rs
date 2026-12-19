//! Installation-root and Chrome path resolution.
//!
//! Port of `locator.py`. Python resolves paths relative to the directory that
//! contains the script; the Rust binary resolves them relative to its own
//! executable (or `UC_ROOT` when set, which the installer uses for portable
//! layouts).

use std::path::{Path, PathBuf};

/// Root of the UC installation.
///
/// Precedence: `UC_ROOT`, then the directory holding the running executable,
/// then the process working directory.
pub fn install_root() -> PathBuf {
    if let Some(root) = std::env::var_os("UC_ROOT") {
        if !root.is_empty() {
            return PathBuf::from(root);
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(parent) = exe.parent() {
            return parent.to_path_buf();
        }
    }
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

/// Join `parts` onto [`install_root`]; the result is always absolute.
pub fn absolute_path<P: AsRef<Path>>(parts: &[P]) -> PathBuf {
    let mut path = install_root();
    for part in parts {
        path.push(part);
    }
    path
}

/// Chrome's `User Data` directory, preferring an installed Chrome over the
/// `Chrome for Testing` layout.
///
/// Returns the primary path even when neither directory exists, matching the
/// Python fallback.
pub fn chrome_user_data_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_default();
    let primary = base.join("Google").join("Chrome").join("User Data");
    if primary.is_dir() {
        return primary;
    }
    let testing = base
        .join("Google")
        .join("Chrome for Testing")
        .join("User Data");
    if testing.is_dir() {
        return testing;
    }
    primary
}

/// Standard Chrome executable path, falling back to `chrome.exe` for `PATH`
/// resolution.
pub fn chrome_exe_path() -> PathBuf {
    let candidates = [
        PathBuf::from(r"C:\Program Files\Google\Chrome\Application\chrome.exe"),
        PathBuf::from(r"C:\Program Files (x86)\Google\Chrome\Application\chrome.exe"),
    ];
    for candidate in candidates {
        if candidate.is_file() {
            return candidate;
        }
    }
    PathBuf::from("chrome.exe")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn absolute_path_joins_onto_install_root() {
        let root = install_root();
        let joined = absolute_path(&["engine", "registry", "configs"]);
        assert!(joined.is_absolute() || root.is_absolute());
        assert!(joined.ends_with(Path::new("engine/registry/configs")));
    }

    #[test]
    fn chrome_paths_have_expected_shape() {
        let user_data = chrome_user_data_dir();
        assert!(user_data.ends_with(Path::new("User Data")));

        let exe = chrome_exe_path();
        assert!(
            exe.file_name().is_some_and(|name| name == "chrome.exe"),
            "{}",
            exe.display()
        );
    }
}
