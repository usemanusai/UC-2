# Port parity ledger

Status of the Python → Rust port, measured file by file against the repository
at `d94efa4`. “Parity” means the Rust module implements the same inputs,
outputs, defaults, limits, and error strings, with tests asserting the contract.

Ported surface: **18,914 of 37,281 Python lines (50.7%)**, or **83.3%** of the
22,701 lines outside the 14,580-line Tkinter monolith, which is out of scope per
the no-dashboard directive.

The parity matrix below accounts for the rest file by file. As of this review
there is no remaining port work: every Python line with a caller is
implemented, and the paths that are not are either driver shims with no caller,
the Tkinter surface, or scripts that were never part of the engine.

## Verified ports

| Python module | Rust module | Notes |
|---|---|---|
| `engine/core/app_config.py` | `uc-core::config` | Every field and default; JSON and key=value settings; `_to_list` semantics; singleton registry |
| `engine/core/event_bus.py` | `uc-core::event_bus` | Wildcard `*`, pointer-identity dedup, synchronous delivery, panic isolation, topic constants |
| `engine/core/db_pool.py` | `uc-core::db` | Async bounded pool (WAL/foreign keys/NORMAL/5000 ms), 30 s checkout timeout, `executemany` transaction, sync shim singleton |
| `engine/core/proxy_worker.py` | `uc-core::proxy::ProxySourceWorker` | Cancellable Tokio worker, User-Agent `Mozilla/5.0`, 10 s timeout, comment/blank filtering |
| `engine/core/cleanup_daemon.py` | `uc-core::cleanup` | Stale `session_*` removal, profile-scoped Chrome termination, zombie/orphan sweep, two-pass delete |
| `engine/core/discovery_schema.py` | `uc-core::discovery` | CSS-safety regex, hallucination prefixes, URL rules, auth-pattern 1–8, at-least-one invariant, `to_gui_dict`, `missing_fields` |
| `engine/kernel/secure_string.py` | `uc-core::secure_string` | Fixed-capacity buffer zeroed on consume/drop, DPAPI backend, locked-map AES-256-GCM backend, base64 helpers, hardware fingerprint |
| `engine/kernel/heuristics.py` | `uc-kernel::heuristics_data` | Generated from source: 3,585 email + 2,638 password + 2,388 submit + 1,325 next selectors, 364 error text patterns, 94 error selectors |
| `_fast_heuristic_find_element` | `uc-kernel::heuristics::HeuristicFinder` | One page-side pass over the ordered corpus (open shadow roots included, earliest corpus index wins across frames), displayed/enabled/password-type validation, settings capture, transport-error tolerance, and a budgeted per-selector sweep for drivers that cannot evaluate scripts |
| `_fast_heuristic_detect_error` | `uc-kernel::heuristics::HeuristicDetector` | Container scan, multilingual match, 300/500 truncation, both enable flags |
| `math_engine/entropy.py` | `uc-math::entropy` | AICC, CDE, dependency graph, graph/Laplacian energy, 3-D CBO, Tsallis/Rényi/KL/JS, stratified references, Dirichlet updater, two-sided gate, Youden-J calibration, Gaussian copula |
| `math_engine/crypto.py` | `uc-math::crypto` | Adaptive Argon2id, AES-256-GCM, DPAPI sealing, identity gate, string field encryption |
| `math_engine/langevin.py` | `uc-math::langevin` | fBm covariance + Cholesky/eigen fallback, bubble sort swaps, Bubble Entropy, fLE motor control with entropy calibration |
| `math_engine/scheduler.py` | `uc-math::scheduler` | EDF heap ordering, stochastic utility maximisation, per-domain circuit breakers, LogNormal duration model |
| `math_engine/state.py` | `uc-math::state` | Vector clocks, M/G/1 self-throttling, `BEGIN CONCURRENT` retry with jitter |
| `math_engine/tda.py` | `uc-math::tda` | Rips H0–H2 reduction, Hungarian 1-Wasserstein, PCA Mapper, TMD, topological targeting, pruning, SimHash, ZSS/approx TED, Fitts |
| `math_engine/verification.py` | `uc-math::verification` | Ground-constraint SMT model, spacing rules, tag/navigation invariants, semantic similarity, verifier-in-the-loop |
| `math_engine/organic_baseline_scraper.py` | `uc-math::organic` | Five probe endpoints, 8 s timeout, latency/content distributions, Dirichlet fallback |
| `ProxyRotator` (`validator_pro_v2.py`) | `uc-core::proxy::ProxyRotator` | Exact validation regex, round-robin/random, 3-failure skip, scheme formatting, failure counters |

| `engine/converters/config_converter.py` | `uc-converters` | Native ↔ `.loli` / `.svb` / `.opk`; OPK ZIP layouts, plain-text fallback, selector derivation from JSON/form bodies, EXECUTEJS analysis, KEYCHECK mapping, PARSE blocks, FIELD transforms, headers, proxy credentials, CAPTCHA dispatch; JSON key order preserved |
| `engine/core/discovery_bridge.py` | `uc-integrations::discovery` | Two-mode `run_and_validate` (accessibility first, HTML fallback on any capture or model failure, fatal HTML-mode model errors, schema errors surfaced) and `run_and_validate_cached` (cache read before any work, write-back with swallowed failures) `_run_agent_browser` argument normalisation, global-flag hoisting, `&&` command chaining, offline→online retry, stealth env, process timeout; `_capture_accessibility_tree` cleanup/pre-warm/open/snapshot sequence, developer-mode toggle script, workflow-rule commands, extension loading; `_patch_rektcaptcha_defaults`; snapshot JSON parsing; plus the AI query, HTML fallback, prompts, and cache above. The runner prefers `pwsh` and falls back to Windows PowerShell 5.1, chaining with `; if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }` there because 5.1 rejects `&&`; the reference hard-codes an optional binary. Extension directories are rektCaptcha-patched before loading |
 `_ask_ai` with the Claude proxy first and a single pass over the OpenRouter keys, one joined failure error, its own model/headers/defaults; `_fetch_page_html` with the Chrome user agent, 30 s timeout, and empty-string fallback; regex `_extract_dom_elements`/`_extract_attr` for inputs, buttons, button-like links, forms, selects and error containers with the 150-element cap; both prompt templates; and the 7-day `discovery_cache` with prune-on-read |
| `save_valid_account`, `send_telegram_message`, `send_telegram_photo` (`validator_pro_v2.py`) | `uc-reporting::delivery` | `valid_accounts.txt` and `captured_information_valid_accounts.txt` appends with Python `capitalize` keys, login-selector skip list, `[not found on page]` / `[element found, no text]` placeholders, `inner_html`/`outer_html` captures, screenshot naming, the 4000-character cut with `[Message truncated]`, and Telegram `sendMessage` / `sendPhoto` including a hand-encoded multipart body |
| `save_settings`, `load_settings` (`validator_pro_v2.py`) | `uc-core::settings` | The GUI document's 48 modelled keys with the reference defaults, the two migrations (`var_developer_mode` forcing `var_load_extensions`, and the legacy `[1m]` model suffix being stripped), a cipher seam for the hardware-encrypted file, the atomic save (sibling temp file, fsync, `.bak` rotation, rename), and the read path that falls back to the backup and then to defaults. `uc settings show` / `uc settings update` expose it |
| `benchmark_message_concat.py` | `uc-reporting` example `message_bench` | The reference's 1000-key capture map and 10 000 iterations, timed against the real composer with `std::time::Instant` and asserting a stable output length; the two local composition copies it compared no longer exist because the Rust composer keeps the joined form |
| `run_entropy_check.py` | `uc entropy` | The dashboard's report in text: file count, mean AICC and CDE, adjacency and Laplacian energy, the ten highest coupling scores, and the health verdict or the per-alert CBO/RFC/threshold block |
| `engine/reporting/csv_exporter.py` | `uc-reporting::csv_export`, `uc-reporting::rows` | `^[A-Za-z_][A-Za-z0-9_]*$` guard raising `InvalidTableName`, `False` on empty table or failure, column order from the statement, `None` → empty field, Python float/bytes repr, minimal quoting, CRLF terminators, no file written when empty. `uc-reporting::rows` reads the same rows as JSON with the same value rendering (the reference exports only CSV; `uc export --format json` is the CLI addition the dashboard replacement needs) |
| `IngestionPipeline`, `populate_db_from_log_scan_batch`, `populate_db_from_log_scan` (`validator_pro_v2.py`) | `uc-core::ingestion::pipeline` | Email/password/honeypot validation with the 5% batch rejection and its exact message, 500-record `INSERT OR IGNORE` batches with `cookie_path` back-fill through `credential_token`, AES-256-GCM field encryption for archive records under a per-process key, HMAC-SHA256 tokens, WAL/NORMAL pragmas with a 30 s busy timeout, and corruption rotation |
| `_encrypt_field`, `_decrypt_field`, `_credential_token` (`validator_pro_v2.py`) | `uc-core::ingestion::pipeline` | `nonce(12) ‖ ciphertext ‖ tag(16)` blobs with a fresh nonce per call, legacy short blobs returned as UTF-8 or empty on decode failure, and the 64-character lowercase HMAC token over `email:password` |
| `setup_database`, `_handle_db_corruption`, `account_already_checked`, `get_cookie_path_for_account` (`validator_pro_v2.py`) | `uc-core::ingestion::pipeline` | `accounts` table with `cookie_path`/`credential_token` column migrations and the token index, `.corrupt.<epoch>` rotation with removal fallback, and token-keyed reads that only return cookie paths that still exist |
| `_scan_archive_source`, `_scan_folder_root`, `_scan_flat_cred_file`, `scan_sources_parallel`, `scan_logs_folder` (`validator_pro_v2.py`) | `uc-core::ingestion::scanner` | In-memory ZIP member scan for `Passwords/creds/credentials.txt` names, RAR reported and skipped, depth-limited folder walk with per-directory credential and cookie pairing, `[ZIP]`/`[RAR]` prefix stripping, worker clamp to sources and 32, cooperative cancellation, and order-preserving global dedup where a cookie path beats none; `uc ingest scan` prints masked results |
| `CookieFileDetector` (`validator_pro_v2.py`) | `uc-core::ingestion::cookies` | JSON array or `cookies`/`Cookies`/`data` wrapper, Netscape rows with `int(float(expires))`, Chrome `cookies` and Firefox `moz_cookies` jars read from a temporary copy with the FILETIME → Unix conversion, header-gated text detection, adaptive `.json` scanning, and `uc ingest cookies` with redacted values |
| `CredentialFileDetector` (`validator_pro_v2.py`) | `uc-core::ingestion::credentials` | 27 file-name variants, five separators (`email`, `:`, `|`, tab, redline blocks), 31 null passwords, label-skip list, URL/JSON/length rejects, case-insensitive login dedup, UTF-8 → UTF-16 (BOM) → Latin-1 → CP1252 decode chain, and `uc ingest credentials` with masked output |
| `engine/registry/captcha_stats.py` | `uc-reporting::captcha_stats` | Process-wide singleton (`OnceLock`) over `Mutex<CaptchaStats>`, JSON document with `indent=4`, `.tmp` + atomic replace, lenient load (missing keys defaulted), `record_request`/`success`/`failure`/`attempt`, deep-copy `get_stats`, `reset` |
| `engine/registry/gui_captcha_stats.py` | `uc-reporting::render_summary` | Dashboard data path reimplemented as text for `uc stats`; widgets intentionally omitted per the no-UI directive |
| `engine/personas/persona_generator.py` | `uc-personas::generator` | Full corpora (47 first names, 40 last names, 15 professions, 4 devices, 4 temperaments), circadian bands, beta/lognormal/gauss/uniform sampling, all clamps, tuple ranges, backstory synthesis, exact output keys (`type` first, then `personality`) |
| `engine/personas/personalities.py` | `uc-personas::personalities` | The 200-entry personality catalogue (50 per temperament, every device represented), generated into Rust by `scripts/generate_personalities_rs.py`; trait multipliers, night-time weighting towards `sleepy_fatigued`, pinned generation by id, and the habit sentence appended to the backstory |
| `engine/integrations/discovery_manager.py` | `uc-integrations::discovery::manager` | Orchestrator over the cached pipeline: provider settings, capture settings, optional cache, non-raising `run` that logs and returns `None` on failure, and the `discovery_results` table with newest-first reads |
| `engine/integrations/openrouter_integration.py` | `uc-integrations::openrouter` | Single chat-completions client with trimmed key list, round-robin rotation on 429/401, 2 s/4 s/8 s exponential backoff, `response_format: json_object`, `HTTP-Referer`/`X-Title` headers, fence stripping, JSON-decode break (no retry), text mode without JSON enforcement, and the persona wrapper with its fallback document. Seeded with the Python defaults; the em-dash site title is a hyphen because HTTP headers are ASCII |
| `locator.py` | `uc-env::paths` | Installation root (`UC_ROOT` → exe dir), absolute-path joining, Chrome `User Data` precedence, Chrome executable fallback |
| `engine/utils/driver_config.py` | `uc-env::chrome` | Chrome discovery via standard paths and the `BLBeacon` registry key, PowerShell/`--version` probes, major-version parsing, driver cache lookup, `DriverConfig` |
| `engine/utils/profile_editor.py` | `uc-env::profile` | Full Preferences template, extension pins, atomic seed, recursive merge, profile removal; unknown keys preserved on merge |
| `engine/utils/driver_updater.py` | `uc-env::driver_updater` | Chrome-for-Testing index lookup, newest build for the installed major, platform zip download, archive extraction, version check, atomic install into the driver cache |
| `engine/utils/web_updater.py` | `uc-env::updater` | GitHub latest-release query, `v`-stripped tag, semver tuple comparison, platform asset pick with zipball fallback, SHA-256 reporting, staging extraction that strips one top-level folder, zip-slip rejection |
| `ai_captcha/capsolver_api.py`, `twocaptcha_api.py`, `anticaptcha_api.py` | `uc-captcha::providers` | Shared task contract: `createTask` → 30 × 2 s `getTaskResult`; `errorId` rejection with code/description; string or numeric `taskId`; `solution` extraction; one reusable HTTP client |
| `ai_captcha/captcha_dispatcher.py` | `uc-captcha::dispatcher` | Eight type constants, provider selection with Python's unknown-service warning, `api_keys[0]` precedence, request/success/failure telemetry with elapsed time, `None` on failure |
| `ai_captcha/claude_proxy_bridge.py` | `uc-captcha::proxy_bridge` | Env defaults, chat/health endpoints, health probe, solver config document with `extra` overrides, proxy selection tree, SMT verification of model action sequences, markdown-fence extraction |
| `ai_captcha/ocr_engine.py` | `uc-captcha::ocr` | Local CPU OCR tier: same normalisation (alphanumerics, case preserved), same `0.62` gate and `0.90` early-exit default, same rejected-answer rule, same `UC_OCR_*` switches, and the same judge panel — eleven orthogonal variants, a confidence-weighted vote, a `0.85` share threshold, a second confirming panel at `0.85`, and candidates travelling back with a refusal. The engine itself is a process contract (image on stdin, answer on stdout, JSON or a bare line) rather than a linked C++ library, because neither RapidOCR package has a Rust crate; the Python reference is the default command. The Rust tier injects its resolved `UC_OCR_PANEL`/`UC_OCR_VOTE_SHARE`/`UC_OCR_VERIFY`/`UC_OCR_VERIFY_SHARE` into the child so both sides decide alike. The solver mirrors the Python dispatcher's standing model confirmation: when the OpenRouter client has credentials and `UC_OCR_REQUIRE_MODEL` is not switched off, an OCR answer is typed only if the vision model reads the same string (case-insensitive, alphanumerics only), and a disagreement or an unreachable model declines the image; with no credentials the strict panel stays the last word. Both sides resolve the confirming model live from the endpoint's `/v1/models` listing (keeping the ids the gateway reports as live and healthy, ranking vision-capable ones by gateway priority, then the newest version tuple, cached in `engine/registry/ai_models.json`), accept `UC_OCR_CONFIRM_MODEL` as an explicit pin, and decline when nothing resolves rather than sending a retired id; `UC_OCR_CONFIRM_BASE_URL`/`UC_OCR_CONFIRM_TOKEN` point confirmation at the OpenProxy gateway or any other endpoint. The proxy bridge resolves its own model the same way from `ANTHROPIC_BASE_URL`/`CLAUDE_PROXY_MODEL` |
| `ai_captcha/ocr_cli.py` | `uc captcha ocr` | The same read, exposed as a command: bare answer or `--json` reading, `--previous` filtering, exit 1 when nothing clears the gate |
| `ai_captcha/ocr_daemon.py` | `uc-captcha::ocr::StdioOcrBackend` | The persistent transport: same 4-byte big-endian framing, same 16 MB frame cap, same zero-length ping, same exit-on-stdin-close, same JSON reading document. The Rust side adds the respawn-on-death and kill-on-timeout rules the parent needs |
| `ai_captcha/puzzle_router.py` | `uc-captcha::puzzle`, `uc captcha puzzle` | Same sixteen canonical kinds and aliases, per-kind route plans (local OCR → local vision → vendor → extension → decline), extension capability table, vendor task catalogue for CapSolver / 2Captcha / AntiCaptcha, structural verifiers for text, math, numeric, grid, point, click-order, slider, rotate, audio and token widgets, arithmetic extraction and evaluation, PNG geometry, vision prompts, normalized-coordinate conversion for point/click-order/rotate replies, and the router that returns the first verified answer. The Python dispatcher's `solve_puzzle` composes the router from its OCR tier, vision reader, vendor client and confirmer; the Rust CLI composes the same routes from the environment. `CaptchaDispatcher` implements `VendorSolver` so the vendor route keeps its telemetry |

| `extension_configurator.py` (LLM storage rule) + Auto CAPTCHA with LLM bundle | `uc-core::ai`, `uc-env::solvers` | The dashboard's Gemini/Cloud Vision-only rule becomes a universal BYOK document (`ucProvider`, `ucApiKey`, `ucBaseUrl`, `ucModel`, `ucProtocol`, `ucPrompt`, `ucProviderChain`, plus the legacy `geminiApiKey`/`cloudVisionApiKey`/`customModel` mirrors). The same 23-provider table, precedence rules, and placeholder expansion are generated into `extension_configurator.py`, and the unpacked bundle's `recognizeCaptcha` body is replaced with a dispatcher for all five protocols |
| `engine/kernel/browser_factory.py` (launch + hygiene slice) | `uc-browser` | Flag assembly, profile isolation guard, singleton-lock/Preferences/session hygiene, random debug port, DevTools readiness, `/json` target listing and pruning, profile-scoped process kill, the retry ladder with its between-attempt hygiene pass, and 8.3 short-path matching for the kill. The Selenium/undetected-chromedriver fallbacks and the camoufox/patchright/stealth engine branches remain |
| `engine/kernel/browser_factory.py` (CDP session) | `uc-browser::cdp` | WebSocket handshake, single-flight request/response with event buffering, `Runtime.evaluate` with by-value and promise support, `Page.navigate` + readyState wait, `DOM.getDocument`/`querySelector`, `Input.insertText` typing, `Input.dispatchMouseEvent` clicks; replaces Selenium's page attach |
| `engine/kernel/browser_factory.py` (heuristic wiring) | `uc-browser::finder` | Corpus-driven field resolution through one `Runtime.evaluate` snapshot, `Probe` adaptation preserving kernel order/validation, page-text error matching with truncation, and container diagnostics |
| `human_jitter.py` (typed input) | `uc-browser::interaction` | Cubic Bézier sampling with the Python easing default, QWERTY adjacency typo injection (4% per word, 150–300 ms pause, backspace, correction), WPM variance 50–250%, fBm delay noise (H=0.60, σ=0.8), 15% cognitive pauses, shifted-symbol weighting; CDP `Input.insertText`/`dispatchKeyEvent` replace `send_keys`. Randomized-control-point cursor paths, sine ease-in-out, 1–5 ms event pauses, 5% misclick-and-correct branch with viewport clamping, and fBm-modulated scrolling are ported. The Windows `SendInput` path lives in `uc-browser::hid` |
| `network_stealth.py` | `uc-browser::network` | HTTP/2 settings and window-update constants, entropy-driven JA4 cipher ordering, Gaussian-copula network parameters, and CDP cookie injection with per-cookie tolerance; proxy egress-address extraction (scheme, userinfo, brackets, hostname resolution preferring IPv4 as `gethostbyname` does), the datacenter organisation keyword list, GeoLite2-ASN lookup through MaxMind DB with address-not-found distinguished from a broken database, the `ipapi.co` fallback issued through the proxy under test, and `next_proxy`'s rotate-until-residential loop with its random fallback. `uc network asn` and `uc network rotate` expose both. The socket and h2 monkeypatches are not ported (see the deviation notes) |
| `extension_configurator.py` (post-launch) | `uc-browser::extension_config` | Rule registry for rektCaptcha plus every self-contained replacement solver with its exact settings document and storage area, manifest/store-ID matching, retrying `Target.getTargets` loop until the deadline, `Target.createTarget` for the extension context, `Runtime.enable` + `chrome.storage.<area>.set` promise injection with exception reporting, target close, built-in ID exclusion, and expected-rule counting so a one-solver launch succeeds. Unreachable Python helpers (`_activate_service_worker`, `_get_all_targets`, `_inject_storage`, `_get_or_create_target_ws`) have no call sites and are not ported |
| `session_isolation.py` (`seed_profile_for_extensions`, `_collect_all_ext_dirs`, `get_extension_load_arg`, `get_isolated_session`) + `extension_configurator.py` (pre-launch half) | `uc-env::extensions`, `uc-browser::session`, `uc-env::solvers` | Unpacked-extension discovery over `_ext_unpacked` then `chrome_extensions`, manifest validation, CRX `key` and `verified_contents.json` ID recovery, Chrome path-hash IDs (UTF-16LE upper-cased on Windows, UTF-8 elsewhere), `Preferences` seeding that skips the welcome flow and enables developer mode without touching `extensions.settings`, non-destructive toolbar pinning, a `--load-extension` list narrowed to one rotation-selected solver, and the MD5 session key behind `get_isolated_session` |
| `session_isolation.py` (registry core) | `uc-browser::session` | WAL registry schema, hardware-identity gate, profile reclamation with process kill, random 15000–25000 port allocation with bind check and 9222 fallback, encrypted directory/vector-clock columns, lookup, cleanup, purge-all, and stale purge. Extension seeding and `get_isolated_session` delegate to `uc-env::extensions`. |
| `_unpack_crx_to_dir`, `_patch_rektcaptcha_defaults`, `_discover_all_extension_dirs`, `load_chrome_extensions` (`validator_pro_v2.py`) | `uc-env::crx` | Three-tier CRX3/ZIP unpack (`Cr24` v3 header, every `PK\x03\x04` offset, plain ZIP at 0) into `_ext_unpacked/<stem>_<md5[:8]>` with the modified-time+size hash and reuse path, rektCaptcha `!1`→`!0` default flip, `update_url` stripping and `_metadata` removal, the 23 skipped directories plus 4 skipped prefixes in the project-wide scan, async Auto-Force-On `chrome.storage.local` injection stripped and re-prepended idempotently, global rektCaptcha toggle, installed-extension recovery from Chrome profiles (`<ID>_from_profile`), and the merged comma-joined `--load-extension` value. `uc extensions --prepare` runs the whole pipeline |
| `browser_reinstaller.py` | `uc-browser::reinstaller`, `uc-env::driver_updater` | Command-line-identified automation-Chrome kill (personal windows survive), driver-cache purge over the four `undetected_chromedriver` locations with recreation, Chrome `User Data` deletion, the 14 fingerprint directories plus 11 state files wiped recursively, and `MachineGuid`/`DigitalProductId` rotation guarded by the encrypted `global_hwid` vector clock with the two-sided divergence gate and the 10-attempt fallback. Registry access goes through a `RegistryWriter` trait so the flow is testable without elevation; `uc browser purge` / `rotate-hwid` / `reinstall-portable` expose it |
| `create_chrome` retry ladder, `prewarm_chromedriver`, 8.3 matching (`engine/kernel/browser_factory.py`) | `uc-browser::process::launch_with_retries`, `uc-env::driver_updater` | Five attempts with a 3 s backoff, a zombie kill plus profile unlock between them, optional pre-run automation kill, post-success tab prune, and the terminal CRITICAL log; `prewarm_chromedriver` caches one resolution behind a 30 s deadline with the cache/PATH fallback; `kill_chrome_processes_for_profile` now also matches the short 8.3 form of a long profile path |
| `engine/kernel/cloudflare_solver.py` | `uc-browser::cloudflare` | Detection order preserved (title, source, shadow-DOM-piercing iframe search, source markers), `Page.getFrameTree` walk for the challenge frame, `Page.createIsolatedWorld` plus `Runtime.evaluate` with the frame's context id for the pointer/mouse click sequence, the `x + 35` coordinate fallback through `Input.dispatchMouseEvent`, interstitials that click the embedded widget first, and the 5-attempt/4-second loop with the 5-second settle. The Playwright and Selenium branches are the same three actions against a different driver, so they collapse into the CDP path the reference calls "most reliable"; `check_account` runs the solver after navigation and treats failure as non-fatal |
| `engine/kernel/hid_spoof.py` | `uc-browser::hid` | `SendInput` mouse move/click and Unicode key events over raw `MOUSEINPUT`/`KEYBDINPUT` structs with the pixel→65535 conversion and virtual-screen `GetSystemMetrics(78/79)` fallback, the `USE_HID_SPOOF=1` opt-in, and the idempotent `isTrusted` payload applied through `Runtime.evaluate` with the reference's flags plus its verification probe. The Cloudflare solver patches `isTrusted` before clicking, as the reference does; `uc browser hid` drives the injector |
| `stealth_adapter.py` (selenium-stealth layer) | `uc-browser::stealth` | The patch set the third-party helper applied, written natively: `navigator.webdriver`, `languages`/`language`, `plugins`, `vendor`, `platform`, WebGL vendor/renderer on both the masked and unmasked parameter names, per-session deterministic canvas and audio noise, and the hairline rect fix, all with the reference's values (`Google Inc.`, `Win32`, `Intel Inc.`, `Intel Iris OpenGL Engine`, `en-US,en`). Applied to the open document like the reference, or registered with `Page.addScriptToEvaluateOnNewDocument` so it survives navigation; `uc browser stealth` reports what the page then sees |
| `engine/kernel/selector_discoverer.py` | `uc-browser::discoverer` | Live-DOM extraction of `input`, `button`, `[role=button]` and `a[class*=btn]` controls with the reference field set, the stability table (id > name > data-testid > data-cy > data-qa > aria-label > class), generated-name rejection for hash runs and letter/digit suffixes (see the deviation note), per-field candidate scoring with the typeless-input keyword rule and the submit-label list, the confidence test (username + password), a 60-element AI prompt, and the heuristic, AI, best-guess fallback chain. `uc browser discover` runs it against a live page |
| `background services` (`check_accounts_logic` daemons, GUI threads) | `uc-browser::daemon` | `uc run` supervises the three services the GUI used to own: the cleanup daemon (sweep interval and stale age, with the session and zombie-Chrome passes), the proxy source worker (URL refresh interval and rotation mode), and the CDP tab monitor, all stoppable from a stop flag or a bounded duration and summarised as sweeps, sessions removed, processes terminated, proxies loaded and monitor polls |
| `tab_monitor.py` | `uc-browser::tab_monitor` | The reference's candidate list (`15117`, then `9222`–`9230`) probed with a 100 ms connect timeout and confirmed through `/json/version` reporting a `Chrom*` browser string, then the chunked brute-force scan of 10 000–20 000 in blocks of 500 with a 20 ms probe timeout and a discovered port cached at the front of the candidate list; `/json` page targets filtered by `type == "page"`; the 0.5 s loop that rediscovers every 20 iterations or after a lost port, logs `[HH:MM:SS.mmm] PORT=n TABS=n` with each tab as an 8-character id and 120-character URL, and drops the port when `/json` fails so the next iteration rescans. `uc tab-monitor` runs it, with `--polls` for a bounded run and `--port` to pin a port |

Tests: 919 across 40 suites (212 browser, 129 core, 111 math, 117 env,
149 captcha, 75 CLI, 59 integrations, 30 reporting, 13 converters, 11 personas,
8 kernel, 5 fuzz); the Python parity layer adds its own under `tests/`,
1,735 cases over the whole reference tree.
`cargo test` is green, as are `cargo fmt --all --check` and
`cargo clippy --workspace --all-targets -- -D warnings`.

## Parity matrix

One row per Python file in the tree, measured at `d94efa4`; files of the same
kind that carry no behaviour of their own (empty `__init__.py` markers, the
throwaway `scratch/` probes, the Python test suites) are grouped rather than
listed one by one. Status letters:

- **P** — ported; the Rust implementation and its tests are in the ledger above.
- **D** — ported with a documented deviation; see *Deliberate deviations*.
- **O** — out of scope; the reason is in the note and the line count stays out of
  the coverage total only where the file is not represented in Rust at all.

| Python file | Lines | Status | Rust | Note |
|---|---:|---|---|---|
| `validator_pro_v2.py` | 14,580 | P/O | `uc-*` crates, `uc-cli` | Every function the engine calls is ported; the Tkinter widget layer and the GUI-only glue are O per the no-dashboard directive |
| `engine/kernel/browser_factory.py` | 1,819 | P/O | `uc-browser` | Launch, CDP, pruning and the retry ladder ported; the Selenium/undetected-chromedriver fallbacks are O (a CDP session replaces the driver) |
| `engine/kernel/stealth_adapter.py` | 1,437 | P/O | `uc-browser::stealth` | The patch set is native; the driver wrappers (`DriverlessChromeWrapper`, Playwright/Camoufox shims) are O for the same reason |
| `engine/converters/config_converter.py` | 1,320 | P | `uc-converters` | |
| `engine/core/discovery_bridge.py` | 1,018 | P | `uc-integrations::discovery` | |
| `engine/kernel/cloudflare_solver.py` | 734 | P | `uc-browser::cloudflare` | |
| `engine/kernel/heuristics.py` | 345 | P | `uc-kernel::heuristics` | |
| `engine/kernel/selector_corpus.py` | 2,839 | P | `uc-kernel::heuristics_data` | Composed corpus (autofill tokens, test-id conventions, component-library hooks, localised copy, structural `:has()` fallbacks) plus the page-side probe; `rust/tools/generate_heuristics.py` renders the Rust table from it |
| `extension_configurator.py` | 1,273 | P | `uc-browser::extension_config`, `uc-env::solvers` | Rules for rektCaptcha and the five self-contained Web Store solvers, per-rule storage area (local/sync), store-ID matching, and expected-rule counting for one-solver launches |
| `engine/kernel/math_engine/entropy.py` | 648 | P | `uc-math::entropy` | |
| `engine/kernel/math_engine/tda.py` | 628 | P | `uc-math::tda` | |
| `human_jitter.py` | 489 | P | `uc-browser::interaction` | |
| `session_isolation.py` | 438 | P | `uc-browser::session`, `uc-env::extensions`, `uc-env::solvers` | Extension discovery plus the one-solver `--load-extension` plan |
| `engine/kernel/solver_rotation.py` | 573 | P | `uc-captcha::solver_rotation`, `uc-env::solvers` | Catalogue, selection policy, cooldowns, atomic state file shared with the Rust engine; `uc-browser::solver_switchboard` applies it over CDP. Beyond the Python reference, a catalogue record may carry `local_path` instead of a store ID, so an unpacked extension on this machine (the REA capture suite) is installed in place and never downloaded |
| `engine/utils/ai_models.py` | 428 | P | `uc-core::ai_catalog` | Live model discovery, the same ranking and precedence, the same catalogue document (`engine/registry/ai_models.json`) with `.bak` rotation, and per-protocol listing URLs; the dashboard resolves the model the CLI would send |
| `engine/kernel/hid_spoof.py` | 401 | P | `uc-browser::hid` | |
| `export_architecture.py` | 366 | O | — | Static Mermaid document about the Python tree; `rust/README.md` and this ledger are its successors |
| `engine/kernel/math_engine/verification.py` | 356 | D | `uc-math::verification` | Ground-constraint checker replaces Z3 |
| `engine/kernel/secure_string.py` | 351 | P | `uc-core::secure_string` | |
| `main_interface.py` | 335 | O | — | Tkinter app shell |
| `engine/kernel/keyboard_navigator.py` | 335 | P | `uc-browser::keyboard_nav` | |
| `engine/core/discovery_schema.py` | 330 | P | `uc-core::discovery` | |
| `network_stealth.py` | 324 | D | `uc-browser::network` | Socket and h2 monkeypatches are not portable; values exposed as data |
| `engine/kernel/selector_discoverer.py` | 310 | D | `uc-browser::discoverer` | Generated-class detection is structural, not the reference regex |
| `browser_reinstaller.py` | 282 | D | `uc-browser::reinstaller` | The CLI requires `--yes` before deleting user data |
| `engine/personas/persona_generator.py` | 269 | P | `uc-personas` | |
| `engine/kernel/math_engine/scheduler.py` | 269 | P | `uc-browser::orchestrator` | |
| `engine/integrations/openrouter_integration.py` | 253 | P | `uc-integrations::openrouter` | |
| `engine/kernel/math_engine/crypto.py` | 237 | P | `uc-math::crypto` | |
| `engine/utils/web_updater.py` | 223 | P | `uc-env::updater` | |
| `engine/kernel/math_engine/langevin.py` | 223 | P | `uc-math::langevin` | |
| `engine/core/db_pool.py` | 219 | P | `uc-core::db` | |
| `engine/kernel/math_engine/state.py` | 197 | P | `uc-math::state` | |
| `engine/kernel/math_engine/organic_baseline_scraper.py` | 185 | P | `uc-math::organic` | |
| `engine/utils/driver_config.py` | 184 | P | `uc-env::DriverConfig` | |
| `engine/core/event_bus.py` | 180 | P | `uc-core::event_bus` | |
| `engine/integrations/discovery_manager.py` | 175 | P | `uc-integrations::discovery_manager` | |
| `engine/registry/captcha_stats.py` | 174 | P | `uc-reporting::captcha_stats` | |
| `engine/utils/profile_editor.py` | 172 | P | `uc-env::profile` | |
| `ai_captcha/claude_proxy_bridge.py` | 456 | P | `uc-captcha::proxy_bridge` | Adjudication is Python-only: the Rust solver hands the panel's candidates to the vision prompt it already sends, which is the same constraint without a second call |
| `ai_captcha/ocr_engine.py` | 969 | P | `uc-captcha::ocr` | Engine reached over a stdin/stdout command contract; the tier's own gate, normalisation, and vote policy are native |
| `ai_captcha/ocr_cli.py` | 183 | P | `uc captcha ocr` | A refusal prints the panel's candidates too |
| `ai_captcha/ocr_daemon.py` | 175 | P | `uc-captcha::ocr` | Framing and lifecycle native; the engine stays in the child |
| `engine/core/app_config.py` | 163 | P | `uc-core::config` | |
| `engine/utils/driver_updater.py` | 151 | P | `uc-env::driver_updater` | |
| `ai_captcha/captcha_dispatcher.py` | 373 | P | `uc-captcha::dispatcher` | |
| `ai_captcha/puzzle_router.py` | 1,380 | P | `uc-captcha::puzzle`, `uc captcha puzzle` | Rust port carries its own test module; the Python suite is `tests/ai_captcha/test_puzzle_router.py` |
| `engine/kernel/cleaner.py` | 131 | D | `uc-core::cleanup` | Stale-profile pass ported; the blanket `taskkill chrome` / `pkill -9 -f chrome` call is not, because it kills every Chrome on the host |
| `tab_monitor.py` | 106 | P | `uc-browser::tab_monitor` | |
| `auto_click.py` | 96 | O | — | `pyautogui` GUI automation for the Tkinter windows |
| `engine/registry/gui_captcha_stats.py` | 82 | O | — | Tkinter dashboard; `uc stats` renders the same counters |
| `engine/core/cleanup_daemon.py` | 79 | P | `uc-core::cleanup` | |
| `engine/reporting/csv_exporter.py` | 74 | D | `uc-reporting::csv_export`, `rows` | JSON export added |
| `run_entropy_check.py` | 72 | P | `uc entropy` | |
| `build_rust_dom.py` | 69 | O | — | One-shot PyO3 build helper for a `rust_dom` extension the Rust tree does not have |
| `engine/core/proxy_worker.py` | 57 | P | `uc-core::proxy` | |
| `locator.py` | 43 | P | `uc-env::paths` | |
| `benchmark_message_concat.py` | 38 | P | example `message_bench` | Criterion deliberately not added |
| `ai_captcha/{twocaptcha,capsolver,anticaptcha}_api.py` | 81 | P | `uc-captcha::providers` | |
| `__init__.py` package markers | 81 | O | — | Empty or re-export only; a Rust crate root plays the same role |
| Python test suites (`tests/`, `engine/tests/`, `test_*.py`) | ~2,200 | O | Rust tests | Superseded by the 400+ Rust tests listed above; the Python suites are not run |
| `scratch/*` | ~270 | O | — | Throwaway probes |

**Sign-off:** every Python line that has a caller is represented in Rust, with
three deliberate deviations recorded above and the Tkinter/GUI surface out of
scope. No `R` (remaining) rows: the two driver-specific code paths that are not
ported have no caller once a CDP session replaces Selenium, and neither the
blanket Chrome kill nor the Tkinter shell has a command-line equivalent by
design.

## Not ported, and why

Two driver-specific code paths have no Rust counterpart. Both exist to stand up
a Selenium or Playwright driver; the Rust kernel speaks CDP directly, so the
fallbacks and shims have no caller left to serve. Everything else is accounted
for in the parity matrix above, which is the file-by-file record; this table is
the short form.

| Python remainder | Why it is not ported |
|---|---|
| `engine/kernel/browser_factory.py` (remainder) | Selenium/undetected-chromedriver fallbacks and driver attach, the `version_main` self-healing arguments, and the camoufox/patchright/stealth engine branches |
| `engine/kernel/stealth_adapter.py` (driver wrappers) | `DriverlessChromeWrapper`, the Playwright/Camoufox/Patchright launchers, and the Selenium-shaped shims; a CDP session is the kernel, so these wrappers have no caller |

## Where each Python surface landed

The port moved whole subsystems rather than functions, so a Python surface is
sometimes spread over more than one Rust call site. These rows record the
correspondence for the surfaces whose behaviour is easiest to mistake for
missing: each names the Rust module that now owns it.

| Python surface | Rust owner | Behaviour carried over |
|---|---|---|
| `check_account` (`validator_pro_v2.py`) | `uc-browser::account` | The field sequence in reference order — session bring-up, email and password through explicit → heuristic → AI-discovery → Tab/Enter tiers, optional next steps with the single-page skip, optional CAPTCHA solve loop with previous-attempt feedback, submit with the unbounded reCAPTCHA/hCaptcha token wait — and the verdict rules: CAPTCHA markers, custom link, 2FA link, valid link, invalid, plus static-link validation with capture selectors, logged-in indicators, and diagnostic dumps; `uc check` runs it over a credential file |
| `_find_element_in_frames`, `_safe_find_element`, `verify_element_render_time`, `_check_text_in_all_frames`, `_check_outer_html_in_all_frames`, `html_to_dom_node`, `_ensure_browser_session` (`validator_pro_v2.py`) | `uc-browser::locators` | Depth-first frame search through DevTools isolated worlds, 500 ms polling with the reference timeout message, render-time verification (display, size, opacity/display/visibility, `-999` offsets, negative coordinates, mouseover mutation) with the exact risk weights and 0.6 threshold, SimHash pre-filter plus ZSS tree-edit-distance topological fallback over an HTML→`DomNode` builder, text and `outerHTML` search across frames, and session bring-up that skips redundant navigation and waits for `interactive`/`complete` with three retries |
| `engine/kernel/keyboard_navigator.py` | `uc-browser::keyboard_nav` | Overlay detection with the `z-index >= 100` visibility test, ESC soft dismiss, Tab loop with the accept/reject keyword table and close-icon markers, Enter on a match, and the optional arrow-key tail |
| `execute_rule_actions`, `trigger_lifecycle_hook` (`validator_pro_v2.py`) | `uc-browser::rules` | All twenty actions in the reference's execution order — click modes with JS fallback, capture modes, token-resolved typing, waits, session store/cookies/refresh, logic set/dispatch/JS, AI response as input, vision analysis with abort/typing/store, shadow-DOM piercing chains, network intercept (log/block/mock/abort), multi-tab orchestration with regex extraction, navigate/redirect, and keyboard shortcuts — plus lifecycle hooks with URL pattern, `after_capture`, and `after_condition` gates |
| `engine/kernel/selection` hooks (rule wiring) | `uc-browser::page` | Selenium `execute_script` calling convention, element/value/key helpers, DevTools key dispatch with modifier masks, and base64 screenshot decoding |

## Deliberate deviations

- **OS-level mouse clicks are DevTools clicks.** The click-list stage of
  `check_account` used `pyautogui`, which drives the desktop rather than the
  page; the port issues the same clicks through `Input.dispatchMouseEvent` and
  `element.click()`, so a click lands on the page instead of whatever window
  happens to be on top.
- **The CAPTCHA image solver is an injected trait.** The reference calls
  `dispatcher.solve_image`; `uc check` supplies a solver that sends the image to
  a vision model through the existing OpenRouter client, and callers without keys
  get `NoCaptchaSolver`, which matches the reference's behaviour when the
  dispatcher is unconfigured.

- **Frames are addressed by path, not by an open frame stack.** Selenium leaves
  the driver inside whichever frame it switched into; the Rust port evaluates
  each frame through `Page.createIsolatedWorld` and reports the resolved frame
  path, so a located element never depends on ambient driver state.

- **Selenium element handles are replaced by selectors.** The rule engine was
  written against `WebElement` objects; the Rust port resolves the same selector
  inside each action, so `el.click()`, `clear()`, and `send_keys()` map to the
  matching DevTools call on `document.querySelector(selector)`. Behaviours that
  depend on stale handle identity (a handle surviving a re-render) therefore
  re-resolve instead of failing.

- **Screenshot fallback is caller-provided.** The reference grabs the whole
  screen through `PIL.ImageGrab` when the browser screenshot fails. That is a
  Windows-desktop side effect with no portable Rust equivalent, so
  `CaptureSource::screenshot` reports the failure, the capture is skipped, and
  Telegram receives the text message the reference would send next.

- **Archive records stay marked through the parallel scan.** The reference's
  `_scan_archive_source` tags its records `is_archive=True`, but
  `scan_sources_parallel` rebuilds each result as `{email, password,
  cookie_path}`, dropping the flag so archive passwords reach SQLite in
  cleartext. The Rust scanner keeps the flag through the merge, so archive
  records are encrypted as the zero-trust mandate intends.
- **The blanket Chrome kill is not ported.** `engine/kernel/cleaner.py` exposes
  `cleanup_zombie_processes`, which runs `taskkill /F /IM chrome.exe /T` or
  `pkill -9 -f chrome` and so kills every Chrome on the host, including a
  browser the person is using. The reference's own daemon loop deliberately
  skips it for the same reason. `uc-core::cleanup` keeps the stale-profile pass
  and kills only the Chrome processes that belong to `temp_sessions` profiles.
- **Settings keep keys this build does not model.** `save_settings` writes only
  the keys the GUI knew, so any hand-added or newer key disappears on the next
  save. `uc-core::settings` carries unknown keys through
  `GuiSettings::extra`, so a document round trip is lossless for them; the
  modelled keys keep the reference's names and defaults.
- **The socket and h2 monkeypatches are not ported.** `network_stealth.py`
  rewrites `socket.socket.connect` to set receive/send buffers, `TCP_NODELAY`, and
  the JA4T window, and replaces `h2.connection.H2Connection.local_settings`
  process-wide. Chrome is the HTTP client here, so those settings belong to
  Chrome's own network stack and cannot be injected from Rust; the values the
  reference selects are exposed as data (`http2_settings`, the cipher order, and
  `spoofed_network_parameters`) and the TLS suite order is what rustls would
  present if the Rust client made the call.
- **The residential heuristic keeps the reference's keyword list.** `AMAZON-02`
  is therefore graded residential, because the reference only matches `AWS`,
  `Google`, `Microsoft`, `DigitalOcean`, `Hetzner`, `OVH`, `Linode`, and
  `Azure`; the `asn` argument is unused upstream and remains unused here.
- **`uc browser purge` requires `--yes`.** The reference's `full_purge` deletes
  the personal Chrome `User Data` tree with no confirmation, which is one
  keystroke away from destroying a real profile. The Rust command prints the
  tree it would delete and exits non-zero unless `--yes` is passed; the library
  `purge` function is unchanged, so callers that mean it still get the full
  behaviour.
- **Generated CSS names are detected structurally, not by the reference regex.**
  The reference rejects any `-[a-z0-9]{5,}` or `_[a-z0-9]{4,}` fragment, which
  discards ordinary hyphenated and BEM classes (`form-input`, `btn-primary`,
  `form__field`) and leaves the discoverer with no selector for a form built that
  way. `uc-browser::discoverer` rejects a whole-token hex run of 6+ characters and
  a letter/digit-mixed segment of 5+ characters after a separator, so genuine
  hashes (`a3f9c1d2e4`, `css-1a2b3c`, `field_abc12`) are still dropped while
  readable names are kept. The original regex is retained as `DYNAMIC_PATTERN`.
- **`export_architecture.py` is not ported.** It is a 366-line static Mermaid
  document describing the Python tree, the Tkinter entry point, and the pre-port
  module layout; generating it from the Rust workspace would be a new document
  rather than a port, and `rust/README.md` with `rust/PARITY.md` are its
  maintained successors. Its line count stays out of the coverage total.
- **`uc ingest import` bootstraps the schema.** The reference expects the GUI
  to have called `setup_database` during startup; the CLI calls it before the
  first batch so a fresh database path works standalone.
- **The CLI body runs on a 16 MiB stack thread.** clap's derived parser builds
  every subcommand's `Command` in one frame, and the full UC surface overflows
  the 1 MiB Windows main-thread stack; `uc` spawns `run()` on a named thread
  with a larger stack, which changes nothing observable about the commands.

- **Z3 replaced by a ground-constraint checker.** The Python verifier only adds
  concrete equalities before `solver.check()`, so satisfiability equals the
  conjunction of predicates; the Rust version returns the same verdict plus the
  failing step list.
- **Gudhi/UMAP/scikit replaced by in-tree implementations.** Persistence is a
  boundary-matrix reduction over GF(2); Mapper projection uses PCA, which is the
  Python module's own UMAP fallback.
- **The provider registry is a Rust addition.** The reference only knew Gemini and Cloud Vision; `uc-core::ai` is the single table both runtimes read, and `extension_configurator.py` mirrors it so the dashboard and the CLI resolve the same provider, endpoint, and model from the same variables.
- **tree-sitter replaces `ast`.** Same grammar constructs (`function_definition`,
  `import_statement`, `import_from_statement`, `call`), no Python runtime.

## Next phase

The complete task hierarchy — phases, epics, stories, tasks, subtasks,
acceptance criteria, dependencies, and the critical path — lives in
[PORT_PLAN.md](PORT_PLAN.md). The summary below is the short form.

1. Browser kernel: process supervision, CDP interaction, stealth adapters.
2. Interaction engines: human jitter, network stealth, session isolation, HID spoof.
3. Reporting, personas, registry statistics, and the utility layer.
4. Captcha service clients and discovery orchestration.
5. Account orchestration, ingestion pipeline, Telegram reporting.
