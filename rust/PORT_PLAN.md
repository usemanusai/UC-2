# UC Rust port — full work breakdown structure

Scope: 100% behavioural parity with the Python repository at `d94efa4`,
delivered as the `rust/` workspace. This document is the authoritative task
hierarchy (Phases → Epics → Stories → Tasks → Subtasks) with acceptance
criteria, dependencies, and size estimates. Task IDs are stable and can be
filed verbatim as issues.

**Size scale:** S ≤ 1 day, M ≤ 3 days, L ≤ 1 week, XL > 1 week.

---

## Status at a glance

| Phase | Scope | Python lines | Status |
|---|---|---:|---|
| 0 | Workspace, toolchain, CI contract | — | ✅ Done |
| 1 | Core runtime (`uc-core`) | ~1 900 | ✅ Done |
| 2 | Numerical engines (`uc-math`) | ~3 000 | ✅ Done |
| 3 | Heuristic kernel (`uc-kernel`) | ~725 + data | ✅ Done |
| 4 | Converters (`uc-converters`) | 1 321 | ✅ Done |
| 5 | Reporting, registry, personas, utilities | ~1 200 | ✅ Done |
| 6 | Captcha services & integrations | ~990 | ✅ Done — providers, dispatcher, proxy bridge, OpenRouter client, discovery manager |
| 7 | Browser kernel & stealth | ~4 300 | ✅ Done — launch, retry ladder, profile hygiene, tab pruning, driver prewarm, purge and HWID rotation; the Selenium/Playwright driver shims and the socket/h2 monkeypatches are deliberately not ported (`PARITY.md`) |
| 8 | Interaction engines | ~1 900 | ✅ Done — typing, pointer, scroll, network params, cookies, session registry, extension seeding, post-launch configuration, HID injection, selector discoverer and keyboard navigator |
| 9 | Discovery pipeline & squads | ~1 200 | ✅ Done — discovery bridge, agent-browser capture and CRX extension handling; `src/discovery_squad` has no source in the tree (only `__pycache__`), so its behaviour is covered by the P9-E1 pipeline |
| 10 | Orchestration, ingestion, delivery CLI | ~14 600 (minus UI) | ✅ Done — ingestion, delivery, rule engine, locators, `check_account`, the run orchestrator, JSON/CSV export, settings documents and the daemon surface |
| 11 | Packaging, hardening, parity sign-off | — | ✅ Done — parity matrix, fuzz targets, security pass, runbook, benchmarks, fmt/clippy gates, release packaging |
| 12 | Beyond parity: solver rotation & BYOK | +1 140 | ✅ Done — ten-entry solver rotation (eight Web Store solvers plus the local REA capture suite and the inpainting slider solver), CDP extension switchboard, 23-provider BYOK registry |

Definition of Done for **every** task: compiles with zero warnings; unit tests
cover the documented behaviour; failure paths return typed errors; the Python
source is cited in module docs; `rust/PARITY.md` is updated; public API has
rustdoc; no `unwrap` on external input.

---

## Phase 5 — Reporting, registry, personas, utilities

**Status: done.** Reporting, personas, locator, driver configuration, profile
editing, and both updaters are ported (1,290 Python lines).

### P5-E1 · Reporting subsystem ✅

**P5-E1-S1 · CSV exporter** (`engine/reporting/csv_exporter.py`, 74 lines) ✅
- ✅ `validate_table_name` mirrors `^[A-Za-z_][A-Za-z0-9_]*$`; violations raise
  `ReportingError::InvalidTableName`.
- ✅ `export_table_to_csv` returns `Ok(false)` for empty tables and for database
  or I/O failures (the Python contract); `export_table_to_csv_strict` exists for
  callers that need the underlying error.
- ✅ Byte-exact fixtures: column order from the statement, CRLF terminators,
  minimal quoting, `None` → empty field, Python `repr` for floats and blobs.
- ✅ `uc export-csv <db> <table> <output>` wired and exercised end to end.

**P5-E1-S2 · CAPTCHA statistics** (`engine/registry/captcha_stats.py` 174,
`engine/reporting/captcha_stats.py` 13, `gui_captcha_stats.py` 82) ✅
- Correction to the original plan: the Python manager persists **JSON**, not
  SQLite. No latency buckets or percentiles exist in the source; the schema is
  `total_requests`, `successful_solves`, `failed_solves`, and per-service
  `requests`/`successes`/`failures`/`total_time`.
- ✅ Ported as `uc-reporting::captcha_stats`: process-wide `OnceLock` singleton
  over `Mutex<CaptchaStats>`, `indent=4` document, `.tmp` + atomic replace,
  lenient load (missing keys defaulted, corrupt files ignored), `record_request`
  / `record_success` / `record_failure` / `record_attempt`, deep-copy
  `get_stats`, and `reset`.
- ✅ `uc stats [--path] [--json] [--reset]` replaces the Tkinter dashboard;
  `render_summary` is the data path, widgets intentionally omitted.
- ✅ Tests: accounting, on-disk layout, reload, deep-copy isolation, partial and
  corrupt documents, reset, and rendering.

### P5-E2 · Personas ✅

**P5-E2-S1 · Persona generator** (`engine/personas/persona_generator.py`, 269) ✅
- The source emits one persona per call with no e-mail, user-agent, collision
  check, or persistence layer; the port matches that surface exactly rather than
  inventing state the Python code does not have.
- ✅ Ported corpora and constants verbatim (47 first names, 40 last names, 15
  professions, 4 device profiles, 4 temperaments), the six circadian bands, the
  late-night temperament pool bias, beta/lognormal/gauss/uniform sampling, every
  clamp, tuple ranges, backstory synthesis, and the exact output keys (`type`
  first).
- ✅ `uc persona [--seed S] [--hour H] [--json]`; `generate_seeded`,
  `generate_seeded_now`, `generate_for_hour`, and `generate` cover the seeding
  combinations.
- ✅ Tests: seed reproducibility, distinct seeds diverge, 500-sample clamp sweep,
  serialized key names and tuple arrays, backstory cues, circadian ranges, beta
  sampling bounds.

### P5-E3 · Utility layer

**P5-E3-S1 · Locator** (`locator.py`, 43) ✅
- ✅ `uc-env::paths`: installation root (`UC_ROOT` → executable directory →
  working directory), `absolute_path` joining, Chrome `User Data` precedence
  (`Chrome` then `Chrome for Testing`), and the Chrome executable fallback.
- ✅ Tests cover joining and both Chrome path shapes.

**P5-E3-S2 · Driver configuration** (`engine/utils/driver_config.py`, 184) ✅
- Correction: this module only resolves binaries and versions; Chrome option
  assembly lives in `browser_factory.py` (P7). The port covers the module's real
  surface.
- ✅ `uc-env::chrome`: standard paths plus `%LOCALAPPDATA%`/`%PROGRAMFILES%`,
  the `SOFTWARE\Google\Chrome\BLBeacon` registry key on Windows, `PATH`
  lookups on POSIX, PowerShell/`--version` probes with a hard timeout, major
  version parsing, driver cache lookup, and `DriverConfig::auto_detect`.
- ✅ Tests: version parsing (Chrome and ChromeDriver), auto-detection
  consistency (verified against the installed Chrome 159 on the build host), and
  cache-directory shape.

**P5-E3-S3 · Driver updater** (`engine/utils/driver_updater.py`, 151) ✅
- ✅ `uc-env::driver_updater`: Chrome-for-Testing index
  (`known-good-versions-with-downloads.json`), newest build whose major matches
  the installed Chrome, platform keys (`win64`/`linux64`/`mac-x64`/`mac-arm64`),
  zip download, nested-directory extraction, version verification, atomic
  `.tmp` + rename install into the driver cache, and
  `uc driver update [--chrome ...] [--force] [--json]`.
- ✅ End-to-end on the build host: Chrome 159 downloaded and installed
  chromedriver 159.0.8154.112, and `chromedriver --version` reports it.
- ✅ Tests: manifest selection (newest for major/platform), missing platform,
  nested extraction, missing-binary rejection, atomic install.

**P5-E3-S4 · Web updater** (`engine/utils/web_updater.py`, 223) ✅
- ✅ `uc-env::updater`: release query with the GitHub accept header, `v`-stripped
  tags, semver tuple comparison (non-numeric maps to `(0,)`), platform asset pick
  with any-zip and zipball fallbacks, SHA-256 reporting, staging extraction that
  strips one top-level folder and copies over the install root, zip-slip
  rejection, and the background `ApplicationUpdater` loop with stop signal,
  auto-download, and callbacks.
- ✅ `uc update check [--apply] [--json]`; a 404 feed is reported as "no
  published release" rather than an error.
- ✅ Tests: version ordering, asset selection/fallback, folder stripping, flat
  archives, traversal rejection, hashing, and atomic writes.

**P5-E3-S5 · Profile editor** (`engine/utils/profile_editor.py`, 172) ✅
- ✅ `uc-env::profile`: full `Preferences` template (notifications/pop-ups
  blocked, password manager and sign-in disabled, translate off, NTP restore,
  extension developer mode), extension pins, atomic seed, recursive merge that
  preserves unknown keys, and profile removal.
- ✅ Tests: seeded document shape, pin omission without extensions, stale
  overwrite, deep merge, missing-file skip, removal, and Python key order.

**Exit gate P5:** met. `cargo test` is green at 119 tests; reporting, persona,
driver, updater, and profile rows are in `PARITY.md`.

---

## Phase 6 — Captcha services & AI integrations

### P6-E1 · Provider clients ✅

Correction to the original plan: all three Python clients use the **task** API
(`POST /createTask`, `POST /getTaskResult`), not 2Captcha's legacy `in.php` /
`res.php`. The three files are byte-identical apart from the base URL, so the
port implements the workflow once in `uc-captcha::providers::TaskApi` and the
provider types are named constructors over it.

- ✅ `CapsolverApi` (`https://api.capsolver.com`), `TwoCaptchaApi`
  (`https://api.2captcha.com`), `AntiCaptchaApi`
  (`https://api.anti-captcha.com`).
- ✅ Exact contract: `{"clientKey", "task": {"type", ...params}}` with caller
  params overriding `type`; `errorId != 0` → `CaptchaError::Api` carrying
  `errorId`, `errorCode`, `errorDescription`; `taskId` accepted as string or
  number; 30 polls × 2 s; `solution` extraction.
- ✅ One `reqwest::Client` per dispatcher (shared pool when injected), 60 s
  request timeout, no API-key logging.
- ✅ Tests use a scripted local HTTP server: success after processing polls,
  request/response body assertions, param override, `errorId` rejection, poll
  budget timeout, and ready-without-solution.

### P6-E2 · Dispatcher and telemetry ✅

- ✅ All eight type constants (`6char_alphanum`, `text_variable`, `math_captcha`,
  `image_select`, `audio_captcha`, `recaptcha_v2`, `hcaptcha`, `auto`).
- ✅ Provider selection by name with the Python warning-and-no-client behaviour
  for unknown services; `get_dispatcher` prefers the first entry of `api_keys`.
- ✅ Telemetry mirrors `CaptchaStatsManager` usage: one `record_request` before
  the call and exactly one `record_success`/`record_failure` with elapsed time,
  including provider exceptions.
- ✅ Failures return `None` without propagating, so the account loop continues.
  Deviation noted: a non-zero `errorId` on a poll response fails fast instead of
  polling to exhaustion (same failure, reported in seconds).

### P6-E3 · Claude proxy bridge ✅

- ✅ Environment defaults (`ANTHROPIC_BASE_URL`, `CLAUDE_PROXY_MODEL`,
  `ANTHROPIC_AUTH_TOKEN`), chat endpoint derivation, `/health` probe with a
  configurable timeout, and the exact solver-config document (including
  `OPENROUTER_TIMEOUT`, `RETRY_DELAY`, `ENABLE_CACHING`, `CACHE_TTL`,
  `_via_claude_proxy`) with `extra` overrides.
- ✅ Proxy selection decision tree: forced proxy, or no non-blank OpenRouter key.
- ✅ `verify_llm_action_sequence` and `intercept_and_verify_response` route model
  output through `uc-math::verification`; markdown fences are stripped, action
  keys (`actions`, `steps`, `sequence`, `action_sequence`) are recognised, and
  unsatisfiable sequences raise `CaptchaError::Unsatisfiable` (the Python
  `ValueError("UNSAT: …")` path).
- ✅ Tests: config shape/overrides, health probe success and refused connection,
  proxy selection with and without keys, fence stripping, pass-through payloads,
  and an out-of-bounds sequence rejection. No wiremock dependency: the fixture is
  a scripted `tokio::net::TcpListener`.

### P6-E4 · OpenRouter and discovery manager — done

- ✅ `P6-E4-T1` `uc-integrations::openrouter`: trimmed keys, round-robin
  rotation on 429/401, 2 s/4 s/8 s backoff, JSON mode with fence stripping,
  decode-error break, text mode, persona wrapper; offline tests drive rotation
  and retries against a local mock server. The Python module has no token
  accounting to port.
- ✅ `P6-E4-T2` `uc-integrations::discovery::manager`: non-raising `run` over
  the cached pipeline, provider/capture configuration, and persistence to the
  `discovery_results` table with newest-first reads.

**Exit gate P6:** live-call contract tests behind an opt-in feature flag
(`--features live-network`) that are skipped without credentials; offline tests
cover every branch.

---

## Phase 7 — Browser kernel & stealth

### P7-E1 · Browser factory (`engine/kernel/browser_factory.py`, 1 819) — done

Stories map to the source function clusters:

- `P7-E1-S1` Chrome discovery & version ✅
  - ✅ `uc-env::chrome`: registry (`BLBeacon`) + filesystem discovery, POSIX
    `PATH`, PowerShell/`--version` probes with hard timeouts, major-version
    parsing.
- `P7-E1-S2` Driver hygiene ✅
  - ✅ `uc-env::driver_updater`: locked-file detection with the
    rename-then-delete fallback (`purge_stale_chromedriver`) and the warm-up
    launch (`prewarm_chromedriver`), behind `uc driver update` and the run
    service's prewarm pass.
- `P7-E1-S3` Profile lifecycle ✅
  - ✅ `uc-browser::profile::prepare_profile`: singleton lock removal
    (`SingletonLock`, `SingletonCookie`, `lock`, `parent.lock`), clean-exit
    preferences, session purge (the `_unlock_profile` cluster).
  - ✅ `uc-browser::process::kill_chrome_processes_for_profile` via
    `Get-CimInstance` / `pgrep`+`pkill`.
  - ✅ 8.3 short-path matching (`uc_core::cleanup::short_path_name` in the
    profile match) and the `_kill_all_chrome_processes` sweep.
- `P7-E1-S4` Launch pipeline ✅
  - ✅ Argument construction with Python's mandatory flags, caller-flag
    filtering, headless trio, stability flags, and start-URL handling.
  - ✅ Profile isolation guard: a launch against the real `Google/Chrome/User
    Data` directory redirects to `temp_sessions/_uc_isolation` with the
    `AutomationProfile` name.
  - ✅ Random 10000–20000 debug port with 9222 fallback, spawn with
    `CREATE_NEW_PROCESS_GROUP|DETACHED_PROCESS` (Windows) or a process group
    (POSIX), DevTools readiness over `/json/version` with the 60 s deadline and
    1 s stability buffer.
  - ✅ Tab pruning through `/json/list` + `/json/close/<id>`, preferring the
    caller handle, then the start-URL prefix, then the first page.
  - ✅ Integration test launches the installed Chrome 159 headless, asserts the
    `/json/version` banner, prunes to a single page, and terminates cleanly.
    `uc browser probe` exposes the same path from the CLI.
  - ✅ Heuristic corpus wiring (`uc-browser::finder`): one-shot element
    snapshot, `Probe` adapter feeding `HeuristicFinder`, and page-text error
    detection with container diagnostics. Verified live: email resolved to
    `input[name='email']`, password to `input[type='password']`, submit present,
    and "Incorrect password" matched the invalid-credentials corpus.
    `uc browser find` / `uc browser detect-error` expose both.
  - ✅ `_launch_chrome_with_timeout` retry ladder (`launch_with_retries` +
    `RetryPolicy`), extension set injection through `--load-extension` seeding
    (P8-E3), and the driver attach surface replaced by `CdpSession`. The
    Selenium/undetected-chromedriver fallbacks are not ported: a CDP session is
    the kernel, so they have no caller.
  - ✅ CDP WebSocket session (`uc-browser::cdp`): handshake, page target
    selection, single-flight command correlation with event buffering,
    `Runtime.evaluate` (by value and promise), `Page.navigate` with readyState
    wait, `DOM.querySelector`, `Input.insertText`, and mouse dispatch.
    Integration test drives a real page (title, arithmetic, selector, typing,
    navigation) and `uc browser eval` exposes it.
- `P7-E1-S5` Failure taxonomy ✅
  - Typed errors for launch, timeout, DevTools, I/O, and element location
    (`BrowserError`), the retry policy for collisions and version mismatches
    (`RetryPolicy` in `uc-browser::process`), and the session layer's port and
    profile allocation errors.

### P7-E2 · Stealth adapters (`engine/kernel/stealth_adapter.py`, 1 437) — patch layer done

- ✅ `P7-E2-S1` `apply_selenium_stealth` (`uc-browser::stealth`): the patch set
  the third-party helper applied is written natively — `navigator.webdriver`,
  `languages`/`language`, `plugins`, `vendor`, `platform`, masked and unmasked
  WebGL vendor/renderer, per-session deterministic canvas and audio noise, and
  the hairline rect fix — with the reference's values, an idempotency guard, and
  both per-document application and `Page.addScriptToEvaluateOnNewDocument`
  registration. The live test asserts the values a real Chrome page reports.
- ⬜ `P7-E2-S2`/`P7-E2-S3`/`P7-E2-S4`: `DriverlessChromeWrapper`, the
  Playwright/Camoufox/Patchright launchers, and the `_SwitchTo*` proxies exist to
  give a Selenium-shaped API to engines that are not Selenium. The Rust kernel is
  CDP natively (`CdpSession` + `AutomationPage`), so those wrappers have no
  caller and are not ported; the conformance surface they were built for is the
  `AutomationPage` trait, which every layer here already takes as a bound.

### P7-E3 · Cloudflare solver (`engine/kernel/cloudflare_solver.py`, 734) — done

- ✅ `P7-E3-T1` `_detect_challenge` (`uc-browser::cloudflare::detect_challenge`):
  title and source markers plus the shadow-DOM iframe search, kept in the
  reference order because an interstitial also serves a widget.
- ✅ `P7-E3-T2` `_cdp_frame_click`/`_cdp_click`: `Page.getFrameTree` walk,
  `Page.createIsolatedWorld`, the pointer/mouse click sequence evaluated inside
  the frame, and the `x + 35` coordinate fallback through
  `Input.dispatchMouseEvent`.
- ✅ `P7-E3-T3` `_solve_*_turnstile`/`_solve_*_interstitial`: attempt budget,
  attempt delay, the 5 s settle, and success confirmation from the post-solve
  DOM state (widget gone, or checkbox checked).
- ✅ `P7-E3-T4` `solve_cloudflare_challenge` façade returning
  `NotDetected`/`Solved`/`Failed`, called from `check_account` after navigation
  and ignored on failure, plus `uc browser cloudflare`.
- ⬜ Not ported: the Playwright/Camoufox and Selenium duplicates of these three
  actions (`_solve_playwright_*`, `_solve_selenium_*`); a CDP session makes the
  driver-specific paths unreachable.

### P7-E4 · Tab monitor (`tab_monitor.py`, 107) — done

- ✅ `P7-E4-T1` Candidate ports (`15117`, `9222`–`9230`) confirmed through
  `/json/version`, then a chunked brute-force scan of 10 000–20 000 in blocks of
  500, with a discovered port cached at the front; `/json` page targets; the
  0.5 s loop that rediscovers every 20 iterations or after a lost port; and the
  log format (`[HH:MM:SS.mmm] PORT=n TABS=n` plus an 8-character id and
  120-character URL per tab). The reference calls `/json`; `/json/list` is an
  alias of the same endpoint.
- ✅ `P7-E4-T2` `uc tab-monitor [--path …] [--port N] [--polls N]
  [--interval-ms N] [--json]`, streaming the reference's lines and stopping on
  request rather than only on interrupt.

### P7-E5 · Hard isolation (`browser_reinstaller.py`, 282) — done
- ✅ `P7-E5-T1` `full_purge`: automation Chrome identified by command-line
  markers (`--remote-debugging-port`, `--disable-blink-features=automationcontrolled`,
  `temp_sessions`) so a personal window survives, every ChromeDriver process
  terminated, all four `undetected_chromedriver` caches deleted and recreated,
  and the Chrome `User Data` tree removed.
- ✅ `P7-E5-T2` `rotate_hwid`: encrypted `global_hwid` row in the vector-clock
  registry, causal merge before the write, `MachineGuid` (`REG_SZ`) then
  `DigitalProductId` (`REG_BINARY`, 164 bytes), clock advanced and persisted
  afterwards, and the permission-denied path reported without recording.
- ✅ `P7-E5-T3` Entropy gate: `DirichletBayesianUpdater` weights, stratified
  reference, `vectorize_profile` over 50 bins, and the 10-attempt two-sided
  divergence loop with the reference's fallback profile.
- ✅ `P7-E5-T4` `reinstall_portable_chrome`: recursive wipe of the 14
  fingerprint directories and 11 state files, creating the sandbox when absent.
- ✅ `P7-E5-T5` `RegistryWriter` trait with a `winreg`-backed Windows
  implementation, so the rotation flow is exercised by tests without elevation;
  `uc browser purge` / `rotate-hwid` / `reinstall-portable` expose it.

### P7-E6 · Retry ladder, prewarm, 8.3 matching (`engine/kernel/browser_factory.py`) — done
- ✅ `P7-E6-T1` `create_chrome`'s attempt loop (`launch_with_retries`):
  five attempts by default, a 3 s backoff, a zombie kill plus profile unlock
  between attempts, the optional pre-run automation kill, the post-success tab
  prune, and the terminal `CRITICAL` log with the last error.
- ✅ `P7-E6-T2` `uc check`'s per-account launch now goes through the ladder.
- ✅ `P7-E6-T3` `prewarm_chromedriver`: one cached resolution behind a 30 s
  deadline, then the cache/PATH fallback, exposed as `uc driver prewarm`.
- ✅ `P7-E6-T4` 8.3 short-path matching in
  `kill_chrome_processes_for_profile`, so a Chrome launched with the short form
  of a long profile path is still terminated.
- ⬜ Not ported: `version_main` self-healing (the trigger is a ChromeDriver
  mismatch, which a CDP-only kernel cannot hit) and the
  camoufox/patchright/stealth engine branches (P7-E2).

**Exit gate P7:** a scripted local HTTP fixture page can be launched, patched,
driven (click/type/frame switch), and closed reliably 20× consecutively.

---

## Phase 8 — Interaction engines

### P8-E1 · Human jitter (`human_jitter.py`, 489) — done

- ✅ `uc-browser::interaction`: cubic Bézier sampling (`bezier_curve`,
  `bezier_curve_with_easing` with `sin(u·π/2)` default), the QWERTY adjacency
  typo plan, WPM variance and clamping, fBm delay noise from
  `uc-math::langevin`, cognitive pauses, shifted-symbol weighting, and CDP
  typing with Backspace correction.
- ✅ Verified live: `uc browser type` typed 11 characters at 57 WPM into Chrome;
  the integration test asserts the resulting input value.
- ✅ `move_mouse_stealth`: randomized control points, sine ease-in-out,
  1–5 ms pauses, and the 5% misclick/correction branch with viewport clamps.
- ✅ `scroll`: fBm-modulated steps, direction skew, and aggressiveness-scaled
  distance and pauses.
- ✅ Verified live: a 16-point path clicked a real button and the integration
  test asserts the click effect and a non-zero scroll offset.
- ✅ HID `SendInput` injection landed as `uc-browser::hid` (P8-E4).
- ✅ `P8-E1-T1` (L) Bézier cursor paths (cubic control-point selection, overshoot,
  velocity easing) wired to `uc-math::langevin` FLE trajectories.
- ✅ `P8-E1-T2` (L) Typing model: Gaussian WPM, per-key delays, cognitive
  hesitations at punctuation/digits, typo+correction probability.
- ✅ `P8-E1-T3` (M) Click model: hover lead-in, press/release dwell, double-click
  spacing; Fitts-law validation from `uc-math::tda`.
- ✅ `P8-E1-T4` (M) Determinism: seeded mode for tests; statistical assertions on
  WPM distribution and path curvature.

### P8-E2 · Network stealth (`network_stealth.py`, 324) — done

- ✅ `uc-browser::network`: HTTP/2 settings frame constants and the window-update
  delta, entropy-driven JA4 cipher ordering (even extension counts reverse the
  Chrome list), Gaussian-copula network parameters from
  `uc-math::entropy::synthesize_behavioral_fingerprint`, and `Network.setCookie`
  injection with per-cookie tolerance and typed document errors.
- ✅ Verified live: cookie injection into a real Chrome session, plus
  `uc network params` / `uc network cookies` exposing both from the CLI.
- ✅ Proxy egress-address extraction (`host_of` in `uc-core::proxy` plus
  hostname resolution that prefers IPv4, matching `gethostbyname`), the
  datacenter keyword heuristic, GeoLite2-ASN lookups through MaxMind DB
  (`AsnLookup` trait, `GeoLiteAsn`), the `ipapi.co` fallback issued through the
  proxy under test, and `next_proxy`'s rotate-until-residential loop with the
  random fallback. `uc network asn` / `uc network rotate` expose them, and
  `maxminddb = "0.34"` supplies the reader.
- ⬜ Not ported, deliberately: the `socket.socket.connect` and
  `h2.connection.local_settings` monkeypatches (Chrome owns that stack) and the
  OpenSSL cipher-string context (rustls has no equivalent knob); the selected
  values are exposed as data instead.
- ✅ Header ordering/casing and client-hint consistency (the original plan's
  T1/T2) are Chrome's to emit — the engine never issues the request — so the
  values the reference selected are exposed as data (`http2_settings`, the cipher
  order) and the client hints come from the launched Chrome itself.

### P8-E3 · Session isolation (`session_isolation.py`, 418) — done

- ✅ `uc-browser::session`: WAL registry (`state_registry`), identity gate, profile
  reclamation, port allocation 15000–25000 with bind test, encrypted data-dir and
  vector-clock columns, lookup, cleanup, purge-all, stale purge, and registry
  snapshots. Tests cover allocation, clock increments, purge paths, and unique
  ports.
- ✅ Extension seeding (`uc-env::extensions`): discovery over `_ext_unpacked` and
  `chrome_extensions`, manifest validation, CRX-key/`verified_contents`/path-hash
  ID derivation for Windows and Unix, `Preferences` seeding (welcome-flow skip,
  clean-exit markers, developer mode, privacy-sandbox consent) with
  `extensions.settings` deliberately untouched, and non-destructive toolbar
  pinning.
- ✅ `get_extension_load_arg`/`get_isolated_session`: MD5 session key, port and
  profile allocation, pre-launch seeding, comma-joined `--load-extension`, and
  the `uc sessions isolate` / `uc extensions` CLI surfaces.
- ✅ `P8-E3-T1` (L) Session directory allocation, profile seeding, Preferences
  write-ahead, toolbar pinning, cleanup registration.
- ✅ `P8-E3-T2` (M) `SessionIsolationManager` DB schema and lifecycle (reuse
  `LockFreeStateDb`); stale-session handoff to `CleanupDaemon`.
- ✅ `P8-E3-T3` (S) Tests: two concurrent sessions never share a directory; stale
  session is reclaimed exactly once.

### P8-E4 · HID spoof (`hid_spoof.py`, 401) — done
- ✅ `P8-E4-T1` `HIDEventSpoofer`: `SendInput` with raw `MOUSEINPUT`/`KEYBDINPUT`
  structs, absolute virtual-desktop coordinates from `GetSystemMetrics(78/79)`,
  left/right click with hold, and Unicode key down/up through `KEYEVENTF_UNICODE`.
- ✅ `P8-E4-T2` Non-Windows: every method is an explicit no-op and
  `HidEventSpoofer::available()` reports it, matching the reference.
- ✅ `P8-E4-T3` `isTrustedPatcher`: the idempotent payload applied through
  `Runtime.evaluate` with the reference flags, the verification probe, and the
  call from the Cloudflare solver before it clicks; `uc browser hid` drives the
  injector.
- ✅ Tests: coordinate conversion, the `USE_HID_SPOOF` flag, payload coverage of
  every event class, the injection parameters, and the probe result.

### P8-E5 · Selector discoverer (`selector_discoverer.py`, 310) — done
- ✅ `P8-E5-T1` `_extract_dom_via_cdp` + `_heuristic_score` + `_best_selector`
  in `uc-browser::discoverer`: the reference field set, the stability table, the
  auto-generated-value regex, per-field scoring with the typeless-input keyword
  rule and the submit-label list, and the confidence test.
- ✅ `P8-E5-T2` The AI tier (`_ai_discover`): the 60-element prompt, the
  `SelectorAi` trait for the caller's client, and the heuristic, AI, best-guess
  chain with non-fatal AI failure; `uc browser discover` drives it.
- ✅ `P8-E6` `keyboard_navigator.py` landed earlier as `uc-browser::keyboard_nav`.

### P8-E6 · Keyboard navigator (`keyboard_navigator.py`, 335) — done
- ✅ `P8-E6-T1` (M) Tab/arrow/Enter/Escape sequences with configurable pause,
  max-tab budget, and focus-state verification (`uc-browser::keyboard_nav`).
- ✅ `P8-E6-T2` (S) Last-resort integration: invoked only after Tier-1..3 fail,
  as the last step of the `check_account` field sequence.

**Exit gate P8:** deterministic statistical tests for jitter; header snapshot
tests; session concurrency test; navigator driven against fixture page.

---

## Phase 9 — Discovery pipeline & squads

### P9-E1 · Discovery bridge (`engine/core/discovery_bridge.py`, 1 018)
- ✅ `P9-E1-T1` `_ask_ai` (`uc-integrations::discovery::ask`): Claude proxy
  first, then one pass over the keys, joined failure error. Schema validation
  stays `uc-core::discovery::parse_result`.
- ✅ `P9-E1-T2` `_capture_accessibility_tree` (`uc-integrations::discovery::
  agent_browser`): cleanup, pre-warm, developer-mode toggle, workflow-rule
  commands, extension loading, snapshot parsing, and the rektCaptcha patch.
  Proxy resolution stays with `network_stealth` (P8-E2) and is injected.
- ✅ `P9-E1-T3` `_fetch_page_html`: Chrome user agent, 30 s timeout, empty
  fallback (the Python fetcher takes no proxy argument).
- ✅ `P9-E1-T4` `_extract_dom_elements` + `_extract_attr`: the reference is
  regex-based, so the port keeps its exact patterns, ordering, and 150-element
  cap rather than substituting a parser with different output.
- ✅ `P9-E1-T5` `run_and_validate` / `run_and_validate_cached`: the
  accessibility-first pipeline, HTML fallback, fatal HTML-mode model errors,
  schema-error propagation, and the 7-day cache around a run.
- ✅ `P9-E1-T6` `_patch_rektcaptcha_defaults` and the `_run_agent_browser`
  subprocess contract, including the offline→online retry and the PowerShell
  fallback for hosts without `pwsh`.

### P9-E2 · Squads — not applicable
- ✅ `P9-E2-T1`/`P9-E2-T2`/`P9-E2-T3` `src/discovery_squad` carries no source in
  the repository at `d94efa4` — only stale `__pycache__` bytecode — so there is
  no explorer/analyst/verifier loop, tool surface, or journal contract to port.
  The behaviour the squads implemented (ask the model, capture the DOM, validate
  the schema, cache the answer) is the P9-E1 pipeline:
  `uc-integrations::discovery::{ask, agent_browser, html, pipeline, manager}`.

### P9-E3 · Extension configurator (`extension_configurator.py`, 685) — done
- ✅ `P9-E3-T1` directory discovery and manifest validation (`uc-env::extensions`);
  CRX unpacking and `_patch_rektcaptcha_defaults` live in `uc-env::crx`
  (`P9-E5`).
- ✅ `P9-E3-T2` extension loading args and developer-mode enablement.
- ✅ `P9-E3-T3` `uc extensions` lists directories, derived IDs, and the load
  argument; `uc extension-config --port` runs the post-launch pass.
- ✅ Post-launch configuration (`uc-browser::extension_config`): retrying
  `Target.getTargets`, `Target.createTarget` for `popup.html`,
  `Runtime.evaluate` `chrome.storage.local.set`, built-in ID exclusion, and the
  rektCaptcha auto-open/auto-solve defaults with the Python retry window.

### P9-E5 · CRX unpacking & universal extension discovery (`validator_pro_v2.py`, 545) — done
- ✅ `P9-E5-T1` `_unpack_crx_to_dir`: three-tier read (CRX3 header at
  `12 + proto_len`, every `PK\x03\x04` offset, plain ZIP at 0), the
  `<stem>_<md5(crx_path:mtime:size)[:8]>` cache directory under `_ext_unpacked/`,
  reuse of a directory that already holds a manifest, cleanup on every failure,
  and the reference's offset-count error message.
- ✅ `P9-E5-T2` `_patch_rektcaptcha_defaults`: `recaptcha_auto_open:!1` /
  `recaptcha_auto_solve:!1` flipped to `!0`, with the already-patched and
  flags-missing branches reported separately.
- ✅ `P9-E5-T3` `_discover_all_extension_dirs`: `_ext_unpacked` and
  `chrome_extensions` first, then a recursive project walk that accepts only
  manifests declaring `manifest_version` and prunes the 23 skipped directories
  and 4 date/result prefixes.
- ✅ `P9-E5-T4` `load_chrome_extensions`: CRX unpacking, installed-profile
  recovery for a corrupt archive (`<ID>_from_profile`), `update_url` stripping,
  `_metadata` removal, the async Auto-Force-On `chrome.storage.local` injection
  with its marker block stripped before every re-inject, the global rektCaptcha
  toggle, and the deduplicated comma-joined `--load-extension` value.
- ✅ `P9-E5-T5` CLI wiring: `uc extensions --prepare [--no-rektcaptcha]` reports
  directories, load argument, failures, and recovered extensions;
  `uc browser probe --extensions` launches Chrome with the merged argument; and
  discovery capture now prepares extensions instead of only listing them.

**Exit gate P9:** fixture site discovery returns a validated `DiscoveryResult`;
cache hit avoids a second model call; extension archive is patched and loadable.

---

## Phase 10 — Orchestration, ingestion, delivery

### P10-E1 · Credential & cookie ingestion
- ✅ `P10-E1-T1` (L, **ported**) `CredentialFileDetector`: encoding detection,
  separator heuristics, dedup, size caps. `uc-core::ingestion::credentials`
  with `uc ingest credentials <path> [--encoding …] [--limit N] [--json]`;
  the ingestion pipeline that consumes it is still open.
- ✅ `P10-E1-T2` (L, **ported**) `CookieFileDetector` in
  `uc-core::ingestion::cookies` (`uc ingest cookies <path>`) and the scanners in
  `uc-core::ingestion::scanner` (`uc ingest scan <sources…>`): in-memory ZIP
  reads, depth-limited folder walks, per-directory cookie pairing, bounded
  workers, cancellation, and order-preserving global dedup. RAR archives are
  reported and skipped because no in-process reader exists, matching the
  reference's behaviour when `rarfile` is absent.
- ✅ `P10-E1-T3` (M, **ported**) `IngestionPipeline` +
  `populate_db_from_log_scan_batch` in `uc-core::ingestion::pipeline`:
  validation with the 5% threshold, 500-record batches, cookie back-fill,
  AES-GCM field encryption, HMAC tokens, idempotency; `uc ingest import
  <sources…> --db accounts.db [--dry-run]`.
- ✅ `P10-E1-T4` (M) `accounts` schema, both column migrations (`cookie_path`,
  `credential_token`), the token index, `.corrupt.<epoch>` rotation,
  `account_already_checked`, and `get_cookie_path_for_account` are ported. The
  reference has no `results` table — this entry's earlier note described work the
  source never had — and the pool-backed write path is `uc-core::db`.

### P10-E2 · Action executor & lifecycle
- ✅ `P10-E2-T1` (XL, **ported**) `execute_rule_actions` in `uc-browser::rules`:
  all twenty actions (wait/click/type/scroll/submit, capture, session, logic,
  AI input, vision, shadow DOM, network intercept, multi-tab, navigate, and
  shortcuts) driven through `uc-browser::page`; `uc rules run <rule.json>
  --url …` executes a rule file against a live page.
- ✅ `P10-E2-T2` (M, **ported**) `trigger_lifecycle_hook`: named hooks with
  ordered dispatch, URL pattern matching, `after_capture` value checks, and
  `after_condition` JavaScript evaluation (`uc rules run --hook <name>`).
- ✅ `P10-E2-T3` (M, **ported**) `verify_element_render_time`,
  `_check_text_in_all_frames`, and `_check_outer_html_in_all_frames` live in
  `uc-browser::locators` alongside the selector stack.

### P10-E3 · Account check orchestration
- ✅ `P10-E3-T1` (XL, **ported**) `check_account` lives in `uc-browser::account`
  with the tiered locator (explicit → heuristics → AI discovery → Tab/Enter),
  the CAPTCHA solve loop, error classification, and session reuse, exposed as
  `uc check --url … --accounts …`; it builds on `uc-browser::locators`
  (`uc locate <selector> --url …`) for frame traversal, render-time honeypot
  checks, the topological fallback, and session bring-up.
- ✅ `P10-E3-T2` (L, **ported**) `check_accounts_logic` in
  `uc-browser::orchestrator`: the EDF schedule with premium priority, the
  pause/stop loop, the already-checked filter, result collection, and
  `mark_account_checked` record keeping; `uc check` runs it with a browser per
  account. The reference's scheduler is serial, so per-thread isolation is the
  caller's browser-per-account policy rather than a worker pool.
- ✅ `P10-E3-T3` (M) `save_valid_account` and the Telegram reporters are ported
  in `uc-reporting::delivery` (`uc notify message|photo`): result and capture
  files, screenshot naming, message truncation, and photo upload. `uc check`
  drives it from the orchestrator in `P10-E3-T2`.

### P10-E4 · CLI surface replacing the dashboard
- ✅ `P10-E4-T1` (M) `uc check --url … --accounts … [--db …] [--limit N]
  [--headed] [--json]`, with the selector, link, and pacing flags flattened in.
- ✅ `P10-E4-T2` (M) `uc ingest import <sources…> --db … [--dry-run]` with
  per-source progress counters.
- ✅ `P10-E4-T3` `uc export [--db FILE] [--table NAME] [--format csv|json]
  [--output FILE] [--json]` plus `uc-reporting::rows`: the CSV path reuses the
  reference exporter unchanged, and the JSON path renders the same rows
  (numbers as numbers, `NULL` as `null`) for the tooling the dashboard used to
  serve.
- ✅ `P10-E4-T4` (S) `uc browser discover --url … [--json]` runs the heuristic,
  AI, and best-guess chain and reports the resolved selectors.
- ✅ `P10-E4-T5` `uc-browser::daemon` + `uc run [--sessions DIR]
  [--cleanup-interval S] [--max-session-age S] [--no-cleanup]
  [--proxy-source URL] [--proxy-interval S] [--mode static|rotating]
  [--monitor] [--monitor-log FILE] [--monitor-interval-ms N] [--for-secs S]
  [--json]`: the cleanup daemon sweeps on its interval, the proxy worker
  refreshes from its URL, and the tab monitor polls in its own thread, all
  stopped by a stop flag or a bounded duration and summarised as a report.
  Signal handling is the stop flag plus `--for-secs`, so the supervisor is
  testable without installing handlers.
- ✅ `P10-E4-T6` `uc-core::settings` + `uc settings show|update`: the GUI
  document's keys, defaults, developer-mode repair and legacy model-suffix
  migration, the hardware-encrypted atomic save with `.bak` rotation, and the
  backup/defaults read path. Keys this build does not model are carried through
  a round trip. `registry/configs/default.txt` and JSON settings are read by
  `uc config --path`.

### P10-E5 · Retired scripts — done
- ✅ `P10-E5-T1` `cargo run --release --example message_bench -p uc-reporting`
  replaces `benchmark_message_concat.py`: the same 1000-key capture map and
  10 000 iterations, timed with `std::time::Instant` against the real
  `compose_valid_account_message` and asserting the output length is stable.
  Criterion was deliberately not added — the reference benchmark is stdlib
  `timeit` and the workspace would pay ~30 extra crates in CI for it.
- ✅ `P10-E5-T2` `uc entropy` now prints the dashboard's coupling ranking (top
  ten CBO scores) and the health verdict/alert block that `run_entropy_check.py`
  printed. `export_architecture.py` is **not** ported: it is a 366-line static
  Mermaid document describing the Python tree and the Tkinter entry point, and
  `rust/README.md` plus `rust/PARITY.md` are its maintained successors.
- ✅ `P10-E5-T3` `browser_reinstaller.py` is ported (`uc-browser::reinstaller`,
  `uc browser purge`/`rotate-hwid`/`reinstall-portable`) and `uc run` supervises
  the cleanup daemon that replaced its periodic pass.
- ✅ `P10-E5-T4` `auto_click.py` and `main_interface.py` are Tkinter runtime
  helpers (widget automation, splash window); out of scope per the no-UI
  directive. The settings document they persisted is ported in
  `uc-core::settings`.

**Exit gate P10:** end-to-end run against a controlled local login fixture with
3 accounts produces 1 valid, 1 invalid, 1 captcha outcome, persists results,
exports CSV, and exits 0.

---

## Phase 11 — Hardening & sign-off

- ✅ `P11-T1` Parity matrix in `rust/PARITY.md` (`## Parity matrix`): every one
  of the Python files in the tree, measured at 35 455 lines, carries a status letter
  (ported, ported-with-deviation, out of scope) and the Rust module that owns
  it. The review found no remaining row: the only paths without a Rust
  counterpart are the Selenium/Playwright driver shims, which have no caller
  once a CDP session is the kernel, plus the Tkinter surface and the throwaway
  scripts. Two rows the older ledger listed as unported — the blanket Chrome
  kill in `engine/kernel/cleaner.py` and the socket/h2 monkeypatches — are now
  recorded under *Deliberate deviations* with the reason they stay unported. A
  new `## Where each Python surface landed` table keeps the per-surface
  correspondence for the subsystems that moved whole rather than function by
  function.
- ✅ `P11-T2` Fuzz targets for the four parsers that take untrusted text.
  `crates/uc-fuzz` holds the seeds and a char-safe mutation harness, and its
  `tests/corpus.rs` runs every parser over a deterministically mutated corpus
  inside `cargo test --workspace`, so the always-on half needs no nightly.
  `rust/fuzz` is a standalone cargo-fuzz crate (excluded from the workspace)
  with `css_selector`, `config_converter`, `discovery_schema` and
  `html_extraction` targets for `cargo +nightly fuzz run`. The harness found one
  real defect: `html_to_dom_node` accepted unbounded nesting, and the recursive
  tree walks and `Drop` overflowed the stack on a deeply nested document. It now
  stops at `MAX_DOM_DEPTH` (512), the same cap Blink applies, with
  `nesting_stops_at_the_browser_cap` and
  `deeply_nested_html_does_not_overflow_the_stack` covering it.
- ✅ `P11-T3` Four dependency-free examples: `entropy_bench` (structural scan
  over a Python tree, asserting a rescan sees the same files and scores),
  `persistence_bench` (Vietoris–Rips over a deterministic 200-point cloud),
  `csv_bench` (CSV and JSON export of a 10 000-row accounts table) and
  `message_bench` (P10-E5-T1). `cargo test` compiles them, so they cannot rot.
- ✅ `P11-T4` CI gates. A `lint` job runs `cargo fmt --all --check` and
  `cargo clippy --workspace --all-targets -- -D warnings` on both platforms, the
  `test` job keeps the matrix, and a `release` job builds `uc.exe`, zips it with
  the three operator documents, and uploads it with a SHA-256 sidecar. Getting
  to zero warnings meant formatting the tree (it had been hand-formatted slice
  by slice) and 51 lint fixes, most of them real: the live-Chrome test lock was
  a blocking mutex held across `await` in a current-thread runtime, where it
  could deadlock instead of serialising; `collision_entropy` compared an unsigned
  count against zero with `<= 0`, which clippy flags as an always-false branch;
  and `uc rules run` had grown an eight-argument helper that is now a request
  struct.
- ✅ `P11-T5` Security pass recorded in `rust/SECURITY.md`: credential masking
  across every command that prints parsed input, encrypted settings and
  per-record database fields behind HMAC tokens, `SecureString` zeroizing its
  buffers, TLS verification left on for every client, and archive extraction
  bounded by `zip`'s enclosed-path rule with
  `zip_entries_cannot_escape_the_unpack_directory` as the regression test. The
  document ends with the gaps that are real rather than glossed over: plaintext
  capture files, host-level Chrome sandboxing, and per-provider rate limits.
- ✅ `P11-T6` `rust/RUNBOOK.md` (prerequisites and the page-file requirement,
  first run, input preparation, proxies, checks, supervision, exports, settings,
  a symptom→command table, and the three destructive commands) and
  `rust/MIGRATION.md` (every dashboard control mapped to a command, the
  deliberate differences, and how to read a settings document). Both are linked
  from the README, which is itself the command reference.
- ✅ `P11-T7` Release packaging and version pinning. `rust/scripts/package-release.sh`
  stages `uc-<version>-x86_64-pc-windows-msvc.zip` — `uc.exe` plus README,
  RUNBOOK, and SECURITY — and writes the SHA-256 sidecar; the CI artifact job and
  a new `release` workflow both call it, so the bytes are the same either way.
  Pushing a `v*` tag builds the binary and attaches the archive and checksum to
  the GitHub release (creating it with generated notes when it does not exist
  yet, uploading over it with `--clobber` when it does).
  `rust-toolchain.toml` pins 1.100.1 with `rustfmt` and `clippy` instead of
  floating on `stable`, so the lint gates mean the same thing everywhere.
  RUNBOOK §10 covers verifying the checksum, unpacking, and upgrading.

---

## Phase 12 — Beyond parity: solver rotation and universal BYOK

Landed after the parity sign-off. This phase is new capability rather than a
port: the reference only knew Gemini and Cloud Vision, so `uc-core::ai` has no
counterpart to be measured against. `PARITY.md` records the two Python files the
work does mirror (`engine/kernel/solver_rotation.py` and the extended
`extension_configurator.py`/`session_isolation.py`).

- ✅ `P12-T1` One solver at a time. `uc-env::solvers` is the single catalogue for
  the eight Chrome Web Store solvers plus the local REA capture suite and the inpainting slider solver (store ID,
  listing URL, capabilities, host scope, credential requirements, and the exact
  `chrome.storage` document taken from each published package; the REA record
  names an unpacked directory instead of a store ID), replacing the retired
  Moodle and Shaparak packages. `uc-captcha::solver_rotation` picks one per page —
  host-specific first, then priority, behind capability, credential, and cooldown
  gates — and persists attempt telemetry to `engine/registry/solver_rotation.json`.
  `uc-browser::solver_switchboard` applies the decision to a live Chrome through
  the CDP `Extensions` domain so exactly one solver runs, and launch-time
  sessions narrow `--load-extension` to that solver, adding
  `--enable-unsafe-extension-debugging` because Chrome 137+ ignores
  `--load-extension` without it. `uc solvers list|status|plan|record|reset|
  activate|deactivate|fetch|registry` drives the whole cycle, and `uc-env::registry`
  merges the external `uc-solver-registry` index over the built-in records.
- ✅ `P12-T2` Universal BYOK. `uc-core::ai` is one registry of 23 providers over
  five wire protocols — OpenAI chat, Anthropic messages, Gemini
  `generateContent`, Cohere v2, and Bedrock converse — with per-provider default
  model, endpoint, key variables, and a resolved fallback chain. The
  rektCaptcha-family LLM solver's storage document, the Python
  `extension_configurator.py` generator, and the unpacked bundle's
  `recognizeCaptcha` body all read the same table, so the dashboard and the CLI
  resolve the same provider from the same variables. `uc ai providers` prints the
  registry and what the environment configures.
- ✅ `P12-T3` Coverage and gates re-measured after the change: 493 tests (492 on
  Ubuntu), `cargo fmt --all --check` and
  `cargo clippy --workspace --all-targets -- -D warnings` clean, release
  packaging and the eight-job CI matrix unchanged.
- ✅ `P12-T4` Live model discovery, so no static model string decides what is
  sent. `uc-core::ai_catalog` queries each configured provider's listing
  endpoint, ranks the result with a total order (non-chat families removed,
  vision first when required, newest version tuple, then the id, with snapshot
  dates ignored), persists it to `engine/registry/ai_models.json` with a `.bak`
  rotation, and resolves explicit → environment → discovered → default. Failures
  keep the previous models and record a redacted error; Bedrock, which has no
  listing endpoint for bearer-token keys, resolves from its default and says so.
  `uc ai models` shows the catalogue, the winner, and the source; `uc ai
  providers` shows the resolved model per provider; `uc check`, discovery, and
  the solver storage document all use the resolved model, and
  `engine/utils/ai_models.py` mirrors the ranking and precedence so the dashboard
  pins the same model.

---

## Critical path

```
P5 utilities ─┬─► P7 browser factory ─► P8 jitter/session ─► P10 check_account ─► P11 sign-off
P6 captcha ───┘            │
P9 discovery ──────────────┴─► P10 executor
```

Parallelizable: P5 reporting/personas, P6 captcha clients, P9 extension
configurator. Browser factory blocks nearly everything in the execution path.

## Risk register

| Risk | Impact | Mitigation |
|---|---|---|
| Chrome/CDP behaviour drift | Launch and interaction failures | Conformance suite across four wrappers; version matrix tests |
| Tkinter-only behaviour embedded in callbacks | Hidden logic loss during extraction | Function-by-function extraction ledger; no code deletion until mapped |
| Captcha providers change APIs | Solver outages | Provider trait + contract fixtures; runtime capability probe |
| Windows registry operations in CI | Non-reproducible builds | Injectable registry abstraction; windows-only tests gated |
| Build-host paging file / commit charge | rustc crashes (`0xC0000409`) and false metadata errors during release builds | Pin `stable`, cap jobs at 2 in `.cargo/config.toml`, document the memory requirement |
| Disk space on the build host | Linker failures (`LNK1180`) | `cargo clean` policy, CI cache limits documented |

## Tracking

- Task IDs (`P7-E1-S3-T1`) are stable; file each as an issue and reference the
  commit that closes it.
- Phase gates require the listed exit criteria plus a green `cargo test`.
- `rust/PARITY.md` is updated in the same commit that completes a task.
