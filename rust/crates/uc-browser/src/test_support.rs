//! Test-only helpers shared by the browser smoke tests.

use std::sync::{Mutex, MutexGuard, OnceLock};

/// Serialise tests that launch a real Chrome.
///
/// Each of these tests spawns a full browser; running them concurrently on a
/// loaded host makes page-load and DevTools handshakes miss their deadlines and
/// fail spuriously. The guard keeps one browser test at a time in this crate.
pub fn chrome_test_lock() -> MutexGuard<'static, ()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}
