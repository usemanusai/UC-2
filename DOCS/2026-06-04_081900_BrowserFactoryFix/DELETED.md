# DELETED.md — Browser Factory Critical Fix (2026-06-04 08:19)

## Summary
Refactored `engine/kernel/browser_factory.py` to fix 4 critical bugs causing browser launch failures (session-not-created, timeout, stale ports).

---

## Change 1: Reversed Chrome Binary Priority

### Why
`_find_chrome_binary()` prioritized **Playwright Chromium (v143)** over the user's **real Chrome (v148)**. This 5-major-version gap caused chromedriver version mismatches and `session not created: cannot connect to chrome` errors on every launch attempt.

### What Was Removed
```python
# OLD (line 92-104): Playwright Chromium was FIRST priority
# Strategy 0: Search for Playwright Chromium first (highly recommended...)
user_profile = os.environ.get("USERPROFILE")
if user_profile:
    playwright_pattern = os.path.join(user_profile, "AppData", "Local", "ms-playwright", "chromium-*", "chrome-win64", "chrome.exe")
    # ... returned immediately if found
```

### What Replaced It
Real Chrome (stable/dev/beta) is now FIRST priority. Playwright Chromium is LAST RESORT fallback only used if no real Chrome is found.

---

## Change 2: Removed Hardcoded Playwright Chromedriver Selection

### Why
When Playwright Chromium was detected, the code globbed the workspace root for `chromedriver[0-9]*.exe` and picked `chromedriver143.exe`. This v143 driver could NOT control Chrome v148, causing `session not created` errors.

### What Was Removed
```python
# OLD (lines 714-734): Special Playwright chromedriver glob
import glob as _glob, re as _re
_playwright_driver = None
if chrome_path and "ms-playwright" in chrome_path:
    _workspace_root = ...
    _cd_pattern = os.path.join(_workspace_root, "chromedriver[0-9]*.exe")
    _cd_candidates = _glob.glob(_cd_pattern)
    # ... sorted by version, picked highest
    _playwright_driver = _cd_candidates[0]
    _print_log(f"Playwright Chromium detected — using versioned driver: {_playwright_driver}")
if _playwright_driver:
    driver_exe = _playwright_driver
    _cached_chromedriver_path = driver_exe
```

### What Replaced It
Selenium Manager now auto-resolves the correct chromedriver matching the actual Chrome binary. The Selenium cache at `~/.cache/selenium/chromedriver/win64/148.*/chromedriver.exe` is checked first (instant hit, no network).

---

## Change 3: Workspace chromedriver.exe Version Validation

### Why
`chromedriver.exe` in the workspace root is v143.0.7499.4. The old code only checked it was a valid PE, then blindly cached and used it — even though Chrome is v148.

### What Was Changed
Added `--version` output parsing and major version comparison. The workspace driver is now ONLY used if its major version matches Chrome's major version.

---

## Change 4: Fixed Zombie Process Cleanup for Default Profile

### Why
The old code SKIPPED killing zombie Chrome processes when using the default `Chrome\User Data` directory. This meant failed browser factory attempts left Chrome processes alive, holding stale debugging ports (e.g. 16952). Subsequent attempts launched Chrome on new ports (e.g. 16292) but tried to attach chromedriver to the old stale port.

### What Was Changed
Now kills processes bound to the default profile IF they have `--remote-debugging-port` in their command line (i.e. automation-spawned). The user's manually-opened Chrome browser is NEVER killed.

---

## Files Modified
- `engine/kernel/browser_factory.py` — Lines 86-133, 396-459, 708-739, 747-790

## Restoration
All changes are additive in nature (priority reordering + version checks). To restore old Playwright-first behavior, reverse the `_find_chrome_binary()` order by moving the Playwright block before the candidate_dirs block.
