# Project Task & Architecture Ledger (Append-Only)

> **IMMUTABILITY RULE:** Never delete, replace, or truncate any previous task, section, review, or Mermaid diagram in this file. Always preserve full historical state and append new sections chronologically.

---

## Section 1: Replace Moodle/Shaparak solvers with eight Web Store solvers and a Rust rotation engine (Completed: 2026-12-20 10:10)

- [x] 1.1 Audited the existing solver pipeline: Rust `uc-env::crx` (CRX unpack + rektCaptcha bundle patch + force-on injection), `uc-browser::extension_config` (post-launch CDP storage pass), `uc-browser::session` (isolated `--load-extension` argument), `uc-captcha` (provider clients), plus the legacy Python `extension_configurator.py`, `session_isolation.py`, and `engine/kernel` modules.
- [x] 1.2 Downloaded all eight published Chrome Web Store packages and extracted their real internals (manifest names/versions/permissions, content scripts, `chrome.storage` reads, settings version migrations, service-worker entry points) instead of guessing configuration keys.
- [x] 1.3 Built `uc-env::solvers`: the eight-entry catalogue (store IDs, listing URLs, priorities, capabilities, host scopes, credential requirements, bundle patches), exact storage documents for Raptor reCAPTCHA (settings v20), Raptor Turnstile (settings v19), Captcha Helper (`captcha-settings` v9), CaptchaX, BlazCaptcha, Auto CAPTCHA with LLM (gemini/Cloud Vision keys + per-host learned records), Autofill AIMS (sync credentials), Universal Detector (none), plus verified CRX download and one-solver launch planning.
- [x] 1.4 Built `uc-captcha::solver_rotation`: deterministic capability/host/credential filtering, sticky success, immediate advance on failure, exponential cooldown (120 s → 1 h), bounded history (256 events), atomic JSON state with `.bak` rotation and corrupt-file quarantine.
- [x] 1.5 Built `uc-browser::solver_switchboard`: CDP `Extensions` domain client (`getExtensions`/`loadUnpacked`/`uninstall`/`setStorageItems`/`getStorageItems`), competitor uninstall, write verification, extension-context fallback for Chrome's "No associated browser context" answer, and the `--enable-unsafe-extension-debugging` remediation path.
- [x] 1.6 Generalized the rektCaptcha customization: table-driven bundle-default rewrites (Captcha Helper `accessMode`/`sliderAccessMode`/`directFill`/`copyOnNoField`/onboarding) and per-solver force-on storage injection into the real background service worker, preserving rektCaptcha's dedicated block and idempotency.
- [x] 1.7 Wired launch-time enforcement: `load_chrome_extensions_for_solver`, `plan_launch_dirs`, `SessionIsolationManager::with_active_solver`, and deduplicated preparation passes so a session loads rektCaptcha plus exactly one solver.
- [x] 1.8 Extended the CLI with `uc solvers list|status|plan|record|reset|activate|deactivate|fetch`, rotation-aware `uc extensions`, and JSON output for every subcommand.
- [x] 1.9 Updated the Python parity layer: storage rules for every self-contained solver with per-rule storage areas and expected-rule counting, plus `engine/kernel/solver_rotation.py` (same catalogue, same state file, same cooldown policy) and one-solver filtering in `session_isolation.py`.
- [x] 1.10 Updated README, `rust/PARITY.md`, `rust/README.md`, squad knowledge, and removed all Moodle/Shaparak references outside historical `DOCS/` and negative tests.
- [x] 1.11 Verified with unit tests (catalogue documents, classification, launch planning, rotation, CRX ID verification, patching), a live Chrome 159 integration test of the switchboard (load → uninstall competitor → verified storage → swap → deactivate), a real Captcha Helper CRX unpack/patch pass, and CLI smoke tests including a verified store download.

### Architectural Integration Diagram — Section 1

```mermaid
flowchart TB
  classDef existing fill:#1e293b,stroke:#64748b,color:#f8fafc,stroke-width:1px;
  classDef added fill:#065f46,stroke:#10b981,color:#ecfdf5,stroke-width:2px;
  classDef cdp fill:#7c2d12,stroke:#f97316,color:#fff7ed,stroke-width:2px;
  classDef state fill:#1e1b4b,stroke:#6366f1,color:#e0e7ff,stroke-width:2px;
  subgraph Existing_Workspace ["Pre-existing modules reused (95 percent rule)"]
    CRX["uc-env::crx CRX unpack and clean"];
    CFG["uc-browser::extension_config CDP storage pass"];
    SES["uc-browser::session isolated profiles"];
    CLI["uc-cli command surface"];
    PY["extension_configurator.py and session_isolation.py"];
  end
  subgraph Added_Solvers ["Section 1: solver catalogue and acquisition"]
    CAT["uc-env::solvers eight-entry catalogue"];
    DOC["Exact storage documents and bundle patches"];
    DL["Verified CRX download via verified_contents"];
    PLAN["plan_launch_dirs one solver per launch"];
  end
  subgraph Added_Rotation ["Section 1: autonomous rotation"]
    ROT["uc-captcha::solver_rotation"];
    ST["engine registry solver_rotation.json atomic with bak"];
    SW["uc-browser::solver_switchboard"];
    EXT["CDP Extensions domain loadUnpacked and uninstall"];
  end
  subgraph Added_Parity ["Section 1: Python parity"]
    PYC["EXT_CONFIGS for five self-contained solvers"];
    PYR["engine kernel solver_rotation.py shared state"];
  end
  CRX -->|"classifies and patches"| CAT;
  CAT -->|"documents consumed by"| CFG;
  CAT -->|"documents injected at unpack"| CRX;
  PLAN -->|"narrows load argument"| SES;
  ROT -->|"selects one solver"| SW;
  ROT -->|"persists attempts"| ST;
  SW -->|"loads and removes"| EXT;
  SW -->|"writes verified documents"| DOC;
  CAT -->|"catalogue read by"| ROT;
  CAT -->|"catalogue read by"| PYR;
  PYR -->|"filters directories"| PY;
  PYC -->|"configures loaded solver"| PY;
  ST -->|"shared state"| PYR;
  CLI -->|"solvers subcommands"| ROT;
  CLI -->|"activate and deactivate"| SW;
  CLI -->|"fetch"| DL;
  class CRX,CFG,SES,CLI,PY existing;
  class CAT,DOC,DL,PLAN added;
  class ROT,ST,SW,EXT,PYC,PYR added;
```

### Section 1 Review Summary

- **Existing Code Reused (95% Rule):** `uc-env::crx` unpacking/cleaning and rektCaptcha patch constants, `uc-browser::extension_config` target loop and storage injection, `uc-browser::session` profile seeding, the `uc-cli` command facade, and the Python configurator/session manager — all extended in place; no duplicate CRX or CDP stack was introduced.
- **Verification:** `cargo test -p uc-env`, `-p uc-captcha`, `-p uc-browser` (including the live Chrome switchboard test), `uc solvers list|plan|status|fetch`, and a real Captcha Helper CRX unpack showing `accessMode:\`all\``, `sliderAccessMode:\`all\``, `directFill:!0`, and one idempotent force-on block.
- **Constraints honored:** no mocks, generated data, placeholders, or simulation modes; the storage documents and CRX IDs come from the published packages; every renderer-facing label is derived from real manifests.

---

## Section 2: Close the loop in the validation commands (Completed: 2026-12-20 10:30)

- [x] 2.1 Wired `uc check` to the rotation: each account plans a solver for the configured `--captcha-kind` and host, records the selection, loads rektCaptcha plus that one solver through the launch argument, and activates it through the switchboard on Chrome 137+ (where `--load-extension` is ignored). The verdict closes the loop: `Valid`/`ValidCustom` records a success, `Captcha` and `Aborted` record a failure with the reason, so the next account moves to the next solver.
- [x] 2.2 Made discovery capture and `uc browser probe --extensions` rotation-aware so they also load exactly one solver, and always add `--enable-unsafe-extension-debugging` when extensions are requested.
- [x] 2.3 Verified state interoperability: the Rust CLI reads a state file written by `engine/kernel/solver_rotation.py` (same version, policy, stats, and history fields) and reports the Python-recorded attempts and last event.
- [x] 2.4 Added URL host/path parsing helpers with tests (userinfo, ports, IPv6 brackets, query/fragment stripping) for the activation context.
- [x] 2.5 Live-verified the real Captcha Helper package: `uc solvers activate` loaded it into Chrome 159, wrote and verified the version-9 `captcha-settings` document, and `uc solvers deactivate` uninstalled it; formatting is rustfmt-clean and the four modified crates' test suites pass.

### Section 2 Review Summary

- **Existing Code Reused:** `CheckSettings`, `ChromeRunner`, `run_account_checks`, `LaunchOptions`, `solver_switchboard`, and the rotation engine — wired rather than duplicated.
- **Verification:** `cargo test -p uc-env -p uc-captcha -p uc-browser -p uc-cli`, CLI smoke tests, and a Python→Rust state handoff check.

---

## Section 3: Universal BYOK for the solver/LLM credential path (Completed: 2026-12-20 11:45)

- [x] 3.1 Live-researched the 20 Dec 2026 model lineups before writing any identifier (Anthropic `claude-fable-5-2`/`claude-opus-5-5`/`claude-sonnet-5-5`/`claude-haiku-5-5`, OpenAI `gpt-6.3-astra`/`gpt-6.2-sol`/`gpt-6.1-terra`/`gpt-6-luna`, Gemini `gemini-4-carbon`/`gemini-4-neon`/`gemini-helium`/`gemini-3.5-flash-lite`, OpenRouter `google/gemini-helium`/`google/gemini-3.5-flash-lite`/`anthropic/claude-haiku-5.5`, xAI `grok-4.7`, Mistral 5 / Mistral Large 4, Cohere Command A Vision) and replaced every stale default found in the tree (`google/gemini-2.0-flash-lite:free`, `gemini-2.0-flash-lite-preview-02-05:free`, `gemini-3-flash`, `google/gemini-2.5-flash`).
- [x] 3.2 Added `uc-core::ai` (~1.5k lines with tests): a 23-provider registry with verified defaults, five wire protocols (OpenAI chat, Anthropic messages, Gemini `generateContent`, Cohere v2 chat, Bedrock converse), `ByokConfig` environment resolution with `UC_AI_*` precedence, provider-specific overrides, Azure/Vertex/Cloudflare/Bedrock placeholder expansion, `auto` model discovery through `/models`, request builders, response extraction, and a redacting `Debug`.
- [x] 3.3 Extended `uc-env::solvers`: `SolverSecrets` carries `byok`/`byok_chain`, the LLM solver's storage document is now the universal `ucProvider`/`ucApiKey`/`ucBaseUrl`/`ucModel`/`ucProtocol`/`ucPrompt`/`ucProviderChain` shape (legacy Gemini/Cloud Vision mirrors kept), and `LLM_BYOK_PATCH` swaps the bundle's `recognizeCaptcha` body for a dispatcher implementing all five protocols in JS.
- [x] 3.4 Wired `uc-integrations`: `OpenRouterClient::with_byok`/`with_byok_from_env`/`vision`, BYOK-first routing when no OpenRouter key exists and fallback after OpenRouter attempts fail, and the same fallback in the discovery bridge; stale bridge defaults refreshed.
- [x] 3.5 Exposed the path in the CLI: `uc ai providers [--json]`, `--provider/--base-url/--model/--api-key` on `uc ai json|text` and `uc check`, `VisionCaptchaSolver` through `client.vision()`, and `has_credentials()` gates so a BYOK-only profile solves CAPTCHAs.
- [x] 3.6 Python parity: `extension_configurator.py` generates the identical 23-provider table from the Rust registry and writes the same storage document, and `engine/kernel/solver_rotation.py` gates the LLM solver on the universal + per-provider variables.
- [x] 3.7 Verified end to end: the real Auto CAPTCHA with LLM CRX unpacks to `ucByokRecognize`/`ucByokChain` and zero legacy bodies; Rust and Python resolve the same provider/base/model/protocol for anthropic, cloudflare, vertex, ollama, and gemini; `cargo test -p uc-core -p uc-env -p uc-integrations` is green (80 + 57); README, `rust/README.md`, and `rust/PARITY.md` document the matrix.

### Provider matrix (resolved live, 2026-12-20)

| Family | ids | Default model | Protocol |
|---|---|---|---|
| Frontier hosted | `openai`, `anthropic`, `gemini`, `openrouter`, `xai`, `mistral`, `cohere`, `deepseek`, `perplexity` | `gpt-6.1-terra`, `claude-haiku-5-5`, `gemini-3.5-flash-lite`, `google/gemini-3.5-flash-lite`, `grok-4.7`, `mistral-large-4`, `command-a-vision-07-2025`, `deepseek-chat`, `sonar-pro` | OpenAI chat / Anthropic / Gemini / Cohere |
| Fast inference | `groq`, `cerebras`, `sambanova`, `together`, `fireworks`, `hyperbolic`, `novita` | `openai/gpt-oss-120b`, `llama-3.3-70b`, `Llama-4-Maverick-17B-128E-Instruct`, `Qwen/Qwen3-VL-235B-A22B-Instruct`, `qwen3-vl-235b-a22b-instruct` | OpenAI chat |
| Cloud platforms | `azure-openai`, `vertex`, `bedrock`, `cloudflare` | deployment-driven, `gemini-helium`, `anthropic.claude-haiku-5-5`, `@cf/meta/llama-4-scout-17b-16e-instruct` | OpenAI chat / Gemini / Bedrock |
| Local + custom | `ollama`, `lmstudio`, `custom` | `qwen3-vl:8b`, `local-model`, operator-supplied | OpenAI chat |

### Architectural Integration Diagram — Section 3

```mermaid
flowchart TB
  classDef existing fill:#1e293b,stroke:#64748b,color:#f8fafc,stroke-width:1px;
  classDef added fill:#065f46,stroke:#10b981,color:#ecfdf5,stroke-width:2px;
  classDef verified fill:#7c2d12,stroke:#f97316,color:#fff7ed,stroke-width:2px;
  subgraph Reused_Existing_Modules ["Reused Pre-Existing Workspace Modules (95% Rule)"]
    ENV["uc-env::solvers<br/>Solver catalogue, storage documents, bundle patches"];
    INT["uc-integrations::openrouter<br/>Key rotation, backoff, JSON enforcement"];
    CLI["uc-cli<br/>Command facade and check runner"];
    PYC["extension_configurator.py<br/>Storage rule registry"];
    PYR["engine/kernel/solver_rotation.py<br/>Credential gating and state"];
  end
  subgraph Added_Universal_BYOK ["Section 3: Universal BYOK Path"]
    REG["uc-core::ai<br/>23 providers, 5 protocols, ByokConfig"];
    DOC["Universal storage document<br/>ucProvider, ucApiKey, ucBaseUrl, ucModel, ucProtocol, ucProviderChain"];
    JS["LLM_BYOK_PATCH<br/>recognizeCaptcha dispatcher"];
    FALL["OpenRouterClient::with_byok<br/>chat_json, chat_text, vision"];
    CMD["uc ai providers and provider flags"];
    PYT["Python provider table generated from the Rust registry"];
  end
  REG -->|"resolves chain from environment"| DOC;
  REG -->|"same table"| PYT;
  ENV -->|"writes document and patches bundle"| DOC;
  DOC -->|"read at runtime"| JS;
  REG -->|"adapters"| FALL;
  INT -->|"falls back to BYOK"| FALL;
  CLI -->|"provider flags"| FALL;
  CMD -->|"lists registry and chain"| REG;
  PYC -->|"writes identical document"| DOC;
  PYR -->|"gates on universal variables"| DOC;
  FALL -->|"vision solve"| CLI;
  class ENV,INT,CLI,PYC,PYR existing;
  class REG,DOC,JS,FALL,CMD,PYT added;
  class CMD verified;
```

### Section 3 Review Summary

- **Existing Code Reused (95% Rule):** the `uc-env::solvers` catalogue and its patch table, the `uc-integrations::openrouter` rotation/backoff/JSON machinery, the `uc-cli` command facade and `ChromeRunner`, `extension_configurator.py`'s rule registry, and `engine/kernel/solver_rotation.py`'s gating — extended in place. The only new module is `uc-core::ai`, which had no counterpart because the reference only knew Gemini and Cloud Vision.
- **Live verification:** the real Auto CAPTCHA with LLM CRX was fetched, unpacked, and patched — `ucByokRecognize` and `ucByokChain` each appear twice in `background.js` and the legacy `const result = await chrome.storage.local.get` body appears zero times. Rust and Python produced identical provider/base/model/protocol values for anthropic, cloudflare (account placeholder), vertex (project/location placeholders), ollama (local opt-in), and gemini. `cargo test -p uc-core -p uc-env -p uc-integrations` → 80 + 57 passed; `cargo fmt --all -- --check` clean.
- **No static model fallbacks:** every default model in the registry was verified live for 2026-12-20, stale identifiers were replaced everywhere they appeared, `UC_AI_MODEL=auto` discovers a vision model from the provider's own `/models`, and unknown providers fail with the list instead of silently degrading.

### Section 3 Addendum: JS syntax validation (2026-12-20 12:15)

- [x] Extracted `LLM_BYOK_REPLACE` from `uc-env::solvers` and ran `node --check` on it. This caught a real defect the Rust tests missed: the `ucDefaultBase`/`ucDefaultModel` tables used bare keys for dashed provider ids (`azure-openai:`), which is invalid JavaScript and would have broken the patched extension in Chrome. All 23 keys are now quoted, the adapter validates cleanly, and `llm_byok_adapter_covers_every_catalogue_provider` asserts the quoted form so the regression cannot return.
- [x] Environment: rustc began aborting with `memory allocation of 2007040 bytes failed` and `only metadata stub found for rlib dependency core`. Root cause was a corrupted pinned `1.100.1` toolchain (it could not compile `proc-macro2` even in a scratch crate outside the repo) on a machine at 96% disk. Reinstalling the toolchain through rustup and pruning the regenerable cargo source cache restored the build; `cargo build -p uc-cli` then completed in 5m31s and the full suite passed with the pin.
- [x] Re-verified after the fix: fresh unpack of the real Auto CAPTCHA with LLM CRX shows `ucByokRecognize` ×2, `ucByokChain` ×2, `storedPrompt` ×2, `"azure-openai":` ×2, and zero legacy bodies; `cargo test -p uc-core -p uc-env -p uc-integrations -p uc-captcha -p uc-browser -p uc-cli` → 163 + 80 + 58 + 32 + 13 + 5 passed; `cargo fmt --all -- --check` clean; Rust and Python still resolve identical provider/model/endpoint for anthropic, cloudflare, and custom.

---

## Section 4: Full Rust + Python test-suite coverage (Created: 2026-12-20 13:05 / Completed: 2026-12-20)

- [x] 4.1 Audited both codebases and measured the baseline instead of assuming it: Python 105 files / 37,388 LOC, 129 tests green at **39.0% branch coverage** with no pytest configuration at all; Rust 113 files / 58,166 LOC across 12 crates, 506 tests green at **67.6% line / 68.1% function** coverage via `cargo llvm-cov`. Rust gaps were concentrated in `uc-cli` (4,297 lines at 3.3%), `uc-core::db` (0%), `uc-math::organic` (0%), `uc-math::scheduler` (8%), `uc-math::entropy` (17%).
- [x] 4.2 Researched the current toolchain live on 2026-12-20 rather than trusting training data: pytest 9.2.0, coverage 7.18.0, pytest-cov 7.x, pytest-timeout 2.x, hypothesis 6.177.1, cargo-llvm-cov 0.9.4, cargo-nextest 0.9.154, proptest 1.12.0. No Context7 server is attached to this workspace, so the anchored `web_search` results were used as the source.
- [x] 4.3 Built the missing test infrastructure: `[tool.pytest.ini_options]` + `[tool.coverage.*]` in `pyproject.toml` (testpaths, pythonpath, 300 s timeout, strict marker vocabulary, branch coverage, HTML/XML reports), a new `requirements-dev.txt`, `scripts/coverage_summary.py` (renders the coverage XML into the CI job page) and `.github/workflows/python.yml` so the Python suite runs in CI like the Rust one.
- [x] 4.4 Repaired the dependency manifest — nine packages were imported but undeclared: `psutil`, `pydantic`, `aiosqlite`, `geoip2`, `h2`, `pygetwindow`, `packaging`, `websocket-client`. Without them `engine.core.cleanup_daemon`, `engine.core.db_pool`, `engine.core.discovery_schema`, `network_stealth` and `engine.kernel.selector_discoverer` could not import.
- [x] 4.5 Consolidated the scattered tests into `tests/` (mirroring module paths), removed the two byte-identical root duplicates, and deleted the `engine/tests/` shadow tree.
- [x] 4.6 Wrote 44 new Python test modules (129 → **1,319** collected cases) covering the event bus, db pool, secure string, app config, driver/profile utilities, web updater, session isolation, human jitter, the heuristics corpus, solver rotation, selector discoverer, the discovery bridge end to end over real sockets, discovery manager, OpenRouter client, Claude proxy bridge, the captcha clients and dispatcher, the organic baseline scraper, the EDF scheduler, `browser_factory` (helpers plus live Chrome), `cloudflare_solver`, `stealth_adapter`, `keyboard_navigator`, `network_stealth`, `entropy`, `ai_models`, `extension_configurator`, `main_interface`, `gui_captcha_stats`, `hid_spoof`, and the CI coverage renderer.
- [x] 4.7 Wrote Rust tests for the previously untested surface: `uc-cli` helper contract (31 cases), `uc-core::db` pool + sync shim (20), `uc-math::organic` (16), `uc-math::scheduler` (10), plus the expanded datacenter-keyword parity assertions in `uc-browser::network`.
- [x] 4.8 Fixed every defect the new tests exposed rather than encoding the broken behaviour in an assertion (list in the review summary below), keeping the Python and Rust implementations in parity.
- [x] 4.9 Verified end to end with the real toolchains on this machine: Python 3.13.14 in `.venv`, rustc 1.100.0, Chrome 159 with a live ChromeDriver session.

### Architectural Integration Diagram — Section 4

```mermaid
flowchart TB
  classDef existing fill:#1e293b,stroke:#64748b,color:#f8fafc,stroke-width:1px;
  classDef added fill:#065f46,stroke:#10b981,color:#ecfdf5,stroke-width:2px;
  classDef fixed fill:#831843,stroke:#f43f5e,color:#fff1f2,stroke-width:2px;
  classDef verified fill:#7c2d12,stroke:#f97316,color:#fff7ed,stroke-width:2px;
  subgraph Reused_Existing ["Reused pre-existing workspace modules (95 percent rule)"]
    ENG["engine and ai_captcha modules"];
    RS["rust crates uc-core uc-browser uc-captcha uc-env uc-integrations uc-math uc-cli"];
    CI["rust workflow lint and test jobs"];
  end
  subgraph Added_Infra ["Section 4: test infrastructure added"]
    PYCFG["pyproject pytest and coverage config"];
    REQDEV["requirements-dev.txt"];
    PYCI["python.yml workflow"];
    SUMMARY["scripts/coverage_summary.py"];
    CONV["canonical layout under tests"];
  end
  subgraph Added_Tests ["Section 4: new coverage"]
    PYT["44 Python test modules"];
    RST["uc-cli db organic scheduler network suites"];
    LIVE["live Chrome launch suite"];
  end
  subgraph Defects_Fixed ["Section 4: production defects fixed"]
    DPAPI["secure_string DPAPI binding via win32crypt"];
    HDR["OpenRouter latin-1 header crash"];
    APPCFG["app_config settings document loader"];
    DISC["discovery manager cache_db argument and connection leaks"];
    RANK["model ranking order parity"];
    HID["headless guard for pyautogui injection"];
    MISC["heuristics datacenter keywords profile template binning CLI keys"];
  end
  PYCFG -->|"selects"| PYT;
  REQDEV -->|"installs"| PYT;
  SUMMARY -->|"renders"| PYCI;
  PYT -->|"exercises"| ENG;
  RST -->|"exercises"| RS;
  LIVE -->|"drives"| ENG;
  PYT -->|"revealed"| Defects_Fixed;
  PYCI -->|"runs in CI"| PYT;
  CONV -->|"single source of truth"| PYT;
  CI -->|"unchanged gate"| RST;
  class ENG,RS,CI existing;
  class PYCFG,REQDEV,PYCI,SUMMARY,CONV,PYT,RST,LIVE added;
  class DPAPI,HDR,APPCFG,DISC,RANK,HID,MISC fixed;
```

### Section 4 Review Summary

- **Existing code reused (95% rule):** every new test targets modules that already existed (`engine/*`, `ai_captcha/*`, the twelve Rust crates); no production module was forked or duplicated. The only new source file is `ai_captcha/base_api.py`, which replaces three byte-identical vendor clients with one protocol implementation plus their endpoint declarations.
- **Defects found and fixed by the new tests:**
  - `secure_string.TPMKeyStore` called `win32security.CryptProtectData`, which does not exist — the DPAPI backend could never seal a key.
  - `OpenRouterClient`'s default `X-Title` contained an em dash that is not latin-1 encodable, so every request raised before it left the process.
  - `app_config` read a settings layer that does not exist (`engine/registry/settings_manager`) and therefore always returned defaults.
  - `DiscoveryManager.run()` passed a `cache_db` keyword `run_and_validate_cached` never accepted, so every selector-discovery run raised and returned `None`; the bridge now takes an explicit cache path, and both manager SQLite paths close their handle on error instead of leaking it.
  - `ai_models.rank_models` ordered `gpt-4` ahead of `gpt-4.1`; the Rust engine (canonical) puts the longer version tuple first, so Python now uses the same total order.
  - `extension_configurator._byok_config` honoured `UC_AI_MODEL`/`UC_AI_BASE_URL` only for the explicitly selected provider while `uc-core::ai` applies them to every provider; aligned.
  - `stealth_adapter` leaked an event loop and its self-pipe socket pair on every failed driverless launch and on `quit()`; both paths now stop, join and close the loop.
  - `browser_factory` could drive `pyautogui` address-bar keystrokes into whatever window held OS focus when a headless session stayed on `chrome://`; the visual fallback now runs only for headed sessions, and the launched Chrome `Popen` handle is reaped on quit.
  - `network_stealth` (and `uc-browser::network`) classified `Amazon.com, Inc.` — AWS itself — as a residential ISP; the datacenter keyword list now covers the hyperscalers and the major VPS/hosting ASNs in both languages.
  - `profile_editor` shallow-copied its template (leaking one profile's extension pins into every later profile); `apply_setting` mangled bare settings keys into `capture_*` and rejected `telegram_bot_token`; `format_duration` reported `0h` for an instant; `host_from_url` accepted prose and `ftp://`; `PooledConnection::commit` errored in autocommit mode; `build_distribution` (both languages) folded every integer observation into bin 0; the heuristic corpora carried case-duplicate selectors and missed real wording such as "verify you are human".
- **Verification:** the Python suite is green at **1,319 passed, 80.9% branch coverage** (from 39.0%); the Rust workspace is green under `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings` and `cargo test --workspace --no-fail-fast` (580 tests); the live Chrome suite launches the installed Chrome 159, navigates, types, prunes tabs and quits cleanly.

---

### Section 5: Rust Coverage Closure — Measured, Then Raised (Completed: 2026-12-22 01:15)

- [x] 5.1 Measured the Rust workspace with `cargo llvm-cov --workspace --summary-only` (previously blocked: the instrumented build needs several GB and C: had 1.3 GB free). Baseline after Section 4: **67.6% line / 68.1% function**.
- [x] 5.2 Added `crates/uc-math/tests/entropy.rs` (29 tests): AICC/CDE over real files, tree-sitter dependency facts, project scanner on a real fixture tree (ignored directories, CBO/RFC alert gate), Tsallis/Rényi/KL/JS divergences, profile vectorisation, fingerprint verification, Dirichlet updater, stratified reference, two-sided gate, Youden-J and logistic calibration, copula synthesis, Dirichlet priors.
- [x] 5.3 Added `crates/uc-core/tests/secure_string.rs` (18 tests): fixed-capacity buffer truncation/wipe/clone, DPAPI seal-unseal round trip, reseal, unseal-before-seal, host fingerprint stability, AES-GCM envelope round trip, tamper rejection, legacy plaintext passthrough, RFC 4648 vectors.
- [x] 5.4 Added `crates/uc-math/tests/tda.rs` (32 tests): Vietoris–Rips persistence, Wasserstein distance, Mapper graphs, TMD, topological targeting, DOM pruning/SimHash/Zhang–Shasha, Fitts gate, diagram summary.
- [x] 5.5 Added `crates/uc-cli/src/cli_command_tests.rs` (18 tests) and wired it into `main.rs`: config/heuristics/error-detection printing, entropy scan, TDA, fingerprint, persona, crypto encrypt/decrypt/derive, proxy validation, host report, stats, settings show/update round trip, key precedence.
- [x] 5.6 Fixed the two production defects the new TDA tests exposed (see review summary).
- [x] 5.7 Re-verified: `cargo fmt --all -- --check` clean, `cargo clippy --workspace --all-targets -- -D warnings` clean, `cargo test --workspace --no-fail-fast` **676 passed / 0 failed** across 34 suites, `cargo llvm-cov` **73.11% line / 73.67% function**.

#### Architectural Integration Diagram — Section 5

```mermaid
flowchart TB
  classDef existing fill:#1e293b,stroke:#64748b,color:#f8fafc,stroke-width:1px;
  classDef added fill:#065f46,stroke:#10b981,color:#ecfdf5,stroke-width:2px;
  classDef fixed fill:#831843,stroke:#f43f5e,color:#fff1f2,stroke-width:2px;
  classDef verified fill:#7c2d12,stroke:#f97316,color:#fff7ed,stroke-width:2px;
  subgraph Existing_Modules ["Pre-Existing Modules Under Test (Reused, Not Reinvented)"]
    ENT["uc-math/src/entropy.rs<br/>structural entropy and telemetry"];
    TDA["uc-math/src/tda.rs<br/>persistent homology and DOM topology"];
    SEC["uc-core/src/secure_string.rs<br/>DPAPI sealing and envelopes"];
    CLI["uc-cli/src/main.rs<br/>command handlers"];
  end
  subgraph Added_Tests ["Section 5: New Test Suites"]
    T1["tests/entropy.rs<br/>29 tests"];
    T2["tests/tda.rs<br/>32 tests"];
    T3["tests/secure_string.rs<br/>18 tests"];
    T4["src/cli_command_tests.rs<br/>18 tests"];
  end
  subgraph Defects_Fixed ["Defects Exposed and Fixed"]
    D1["first_principal_component<br/>nalgebra shape mismatch panicked every Mapper run"];
    D2["wasserstein_distance<br/>free diagonal projection collapsed distance to zero"];
  end
  COV["cargo llvm-cov<br/>67.6 to 73.11 percent line"];
  GATE["fmt plus clippy plus 676 tests"];
  T1 -->|"exercises"| ENT;
  T2 -->|"exercises"| TDA;
  T3 -->|"exercises"| SEC;
  T4 -->|"exercises"| CLI;
  T2 -->|"revealed"| D1;
  T2 -->|"revealed"| D2;
  D1 -->|"fixed in"| TDA;
  D2 -->|"fixed in"| TDA;
  T1 -->|"measured by"| COV;
  T2 -->|"measured by"| COV;
  T3 -->|"measured by"| COV;
  T4 -->|"measured by"| COV;
  COV -->|"gated by"| GATE;
  class ENT,TDA,SEC,CLI existing;
  class T1,T2,T3,T4 added;
  class D1,D2 fixed;
  class COV,GATE verified;
```

#### Section 5 Review Summary

- **Existing code reused (95% rule):** all four suites target modules that already existed; no production module was forked. `cli_command_tests.rs` follows the existing `cli_helper_tests.rs` pattern (`#[cfg(test)] mod` inside the binary crate) so the handlers are reachable without a new crate.
- **Defects found and fixed by the new tests:**
  - `uc-math::tda::first_principal_component` transposed the principal eigenvector into a 1×d row and then called `.dot()` against a d-vector, so `mapper_algorithm` panicked with "Dot product dimensions mismatch" on every point cloud of dimension two or more.
  - `uc-math::tda::wasserstein_distance` left the off-diagonal cells of both diagonal-projection blocks at zero and charged full persistence instead of half, so a point could project onto the diagonal through another point's slot for free: two unit bars against two 2-unit bars measured 0.0 instead of 2.0.
- **Coverage movement:** `tda.rs` 62.7% → 97.5%, `entropy.rs` 15.4% → 78.9%, `secure_string.rs` 32.9% → 73.9%, `main.rs` 7.3% → 15.8%, workspace **67.6% → 73.11% line** and **68.1% → 73.67% function**.
- **Verification:** `cargo fmt --all -- --check` clean, `cargo clippy --workspace --all-targets -- -D warnings` clean, `cargo test --workspace --no-fail-fast` 676 passed / 0 failed across 34 suites, Python unchanged at 1,319 passed.

---

### Section 6: CLI Façade and Rule Executor Coverage (Completed: 2026-12-22 01:36)

- [x] 6.1 Extended `crates/uc-cli/src/cli_command_tests.rs` from 18 to 26 tests: network parameter generation, session registry list/create/cleanup, credential and cookie ingestion, directory scan, extension discovery on an empty root, solver catalogue/status/plan/record/reset, and native config conversion round trip.
- [x] 6.2 Added `crates/uc-browser/tests/rules.rs` (17 tests) with a recording `AutomationPage` double and a `RuleAi` double: placeholder resolution, lifecycle-hook selection (type, timing block, enabled flag, URL pattern, invalid regex, captured value, condition expression, ordering), action dispatch, disabled-action skipping, intercept block/log modes, custom JS, and the vision abort path.
- [x] 6.3 Re-verified: `cargo fmt --all -- --check` clean, `cargo clippy --workspace --all-targets -- -D warnings` clean, `cargo test --workspace --no-fail-fast` **701 passed / 0 failed** across 35 suites, `cargo llvm-cov` **74.75% line / 75.29% function**.

#### Section 6 Review Summary

- **Existing code reused (95% rule):** both suites drive existing modules through the seams the code already exposes (`AutomationPage`, `RuleAi`, the CLI handler functions); no production module was forked and no new crate was added.
- **Coverage movement:** `main.rs` 15.8% → 28.1%, `rules.rs` 58.2% → 63.2%, workspace **73.11% → 74.75% line** and **73.67% → 75.29% function** (baseline 67.6 / 68.1).
- **No new production defects:** the rule executor and CLI handlers behaved as documented; the only adjustments were to the fixtures (the `logic_js` field is `code`, the vision abort requires `on_response: "Abort if contains"`, and typed text travels through `Input.insertText` rather than a page script).
- **Remaining gaps:** `uc-cli/main.rs` (2,411 uncovered lines, mostly browser/network commands), `uc-browser/account.rs` (351), `uc-env/solvers.rs` (258), `uc-browser/extension_config.rs` (223).

---

### Section 7: Account Settings Coverage and Handoff Verification (Completed: 2026-12-22 02:05)

- [x] 7.1 Added `crates/uc-browser/tests/account.rs` (9 tests) against the existing `CheckSettings` and account helpers: the reference step-delay formula at 500%, 0% and negative speed, the speed clamp bounds, the delay floor and ceiling, and the settings round trip through the account payload.
- [x] 7.2 Refactored the delay test to struct-update syntax (`CheckSettings { speed_percentage: 500.0, ..Default::default() }`) after `clippy::field_reassign_with_default` rejected the mutable-reassignment form; the assertions are unchanged.
- [x] 7.3 Re-ran the full gate on the final tree: `cargo fmt --all -- --check` clean, `cargo clippy --workspace --all-targets -- -D warnings` clean, `cargo test --workspace --no-fail-fast` **710 passed / 0 failed across 36 suites**, `cargo llvm-cov --workspace --summary-only` **74.98% line / 75.42% function**.
- [x] 7.4 Re-ran the Python suite on the same tree: **1,318 passed, 1 skipped, 0 failed** in 225 s. The single skip is `tests/engine/registry/test_gui_captcha_stats.py:146`, which needs a Tk display and cannot find `init.tcl` in this shell; it is environmental, not a regression.

#### Architectural Integration Diagram — Section 7

```mermaid
flowchart TB
  classDef existing fill:#1e293b,stroke:#64748b,color:#f8fafc,stroke-width:1px;
  classDef added fill:#065f46,stroke:#10b981,color:#ecfdf5,stroke-width:2px;
  classDef gate fill:#7c2d12,stroke:#f97316,color:#fff7ed,stroke-width:2px;
  subgraph Pre_Existing_Workspace ["Pre-Existing Modules (Reused - Not Reinvented)"]
  ACC["uc-browser/src/account.rs<br/>CheckSettings and step_delay_ms"];
  CLI["uc-cli/src/main.rs<br/>Handler functions"];
  RUL["uc-browser/src/rules.rs<br/>Rule executor"];
  TDA["uc-math/src/tda.rs<br/>Mapper and Wasserstein"];
  ENT["uc-math/src/entropy.rs<br/>Entropy estimators"];
  SEC["uc-core/src/secure_string.rs<br/>Zeroizing wrapper"];
  end
  subgraph Added_Section_7 ["Added in Section 7"]
  A1["tests/account.rs<br/>9 tests on the delay formula and clamps"];
  A2["Struct-update fixtures<br/>satisfy field_reassign_with_default"];
  end
  subgraph Handoff_Gate ["Handoff Gate"]
  G1["cargo fmt --check"];
  G2["cargo clippy -D warnings"];
  G3["cargo test --workspace<br/>710 passed, 0 failed, 36 suites"];
  G4["cargo llvm-cov<br/>74.98 percent line, 75.42 percent function"];
  G5["pytest tests<br/>1318 passed, 1 skipped, 0 failed"];
  end
  A1 -->|"drives"| ACC;
  A2 -->|"shapes"| A1;
  ACC -->|"measured by"| G4;
  CLI -->|"measured by"| G4;
  RUL -->|"measured by"| G4;
  TDA -->|"measured by"| G4;
  ENT -->|"measured by"| G4;
  SEC -->|"measured by"| G4;
  G1 -->|"must pass before"| G3;
  G2 -->|"must pass before"| G3;
  G3 -->|"unlocks"| G4;
  G3 -->|"parallel gate"| G5;
  class ACC,CLI,RUL,TDA,ENT,SEC existing;
  class A1,A2 added;
  class G1,G2,G3,G4,G5 gate;
```

#### Section 7 Review Summary

- **Existing code reused (95% rule):** the new suite drives `uc-browser::account` through its public surface only; no production module was forked, no new crate, no mock of project code.
- **Coverage movement:** `account.rs` 64.4% → 70.6%, workspace **74.75% → 74.98% line** and **75.29% → 75.42% function**, against a 67.6 / 68.1 baseline at the start of the audit.
- **Cumulative audit result:** Rust 676 → **710** tests across 34 → **36** suites, all passing; Python held at **1,318 passed / 1 skipped** with 80.9% branch coverage measured earlier in the session.
- **Production defects fixed during the audit (both in `uc-math/src/tda.rs`):** `first_principal_component` transposed the eigenvector before `.dot()` and panicked `mapper_algorithm` on any cloud of dimension two or more; `wasserstein_distance` left the diagonal-projection off-diagonals at zero and charged full instead of half persistence, collapsing distinct diagrams to 0.0.
- **Known remaining gaps for the next pass:** `uc-cli/src/main.rs` (2,411 uncovered lines, browser/network commands left to the live suite), `uc-env/src/solvers.rs` (258), `uc-browser/src/extension_config.rs` (223), `uc-converters/src/serialize.rs` (58.5%), `uc-browser/src/reinstaller.rs` (67.4%), `uc-browser/src/solver_switchboard.rs` (72.7%).
- **Handoff commands:**
  - `cd rust && cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace --no-fail-fast`
  - `cd rust && cargo llvm-cov --workspace --summary-only`
  - `PYTHONPATH=. .venv/Scripts/python.exe -m pytest tests -q -p no:cacheprovider --cov --cov-report=term`
- **Working-tree state:** everything above is uncommitted on `main` at `585d49e12`; no commit, branch, push or pull request was made, by instruction.

---

### Section 8: Dispatcher and Error-Module Coverage Closure (Completed: 2026-12-22 18:18)

- [x] 8.1 Added an inline `#[cfg(test)] mod tests` to `crates/uc-captcha/src/dispatcher.rs` (9 tests) reusing the existing `providers::test_support::scripted_server` harness: provider selection for capsolver/2captcha/anticaptcha, the unknown-service fallback (service parses to Capsolver, telemetry name `local`, no client), `from_task_api` naming for all four services, the no-client path returning `None` without recording, one success and one failure each recorded exactly once with the right service entry, `get_dispatcher` for every known service plus the `None`/empty key-list fallbacks, `provider_base_url` for all four services, and the eight CAPTCHA type constants.
- [x] 8.2 Added `tests/errors.rs` to `uc-core`, `uc-browser`, `uc-env` and `uc-reporting` (21 tests) pinning the operator-facing messages that the reporting layer forwards to Telegram and the terminal, the `io()` path wrapping, the `source()` chains for io/json/zip/rusqlite/reqwest, and `UcError::is_transient_lock`'s locked/busy classification against non-transient database errors and every other variant.
- [x] 8.3 Re-verified: `cargo fmt --all -- --check` clean, `cargo clippy --workspace --all-targets -- -D warnings` clean, `cargo test --workspace --no-fail-fast` **740 passed / 0 failed across 40 suites**, `cargo llvm-cov --workspace --summary-only` **75.53% line / 76.08% function**.

#### Architectural Integration Diagram — Section 8

```mermaid
flowchart TB
  classDef existing fill:#1e293b,stroke:#64748b,color:#f8fafc,stroke-width:1px;
  classDef added fill:#065f46,stroke:#10b981,color:#ecfdf5,stroke-width:2px;
  classDef gap fill:#831843,stroke:#f43f5e,color:#fff1f2,stroke-width:2px;
  classDef verified fill:#7c2d12,stroke:#f97316,color:#fff7ed,stroke-width:2px;
  subgraph Pre_Existing_Workspace ["Pre-Existing Modules (Reused - Not Reinvented)"]
    DISP["uc-captcha/src/dispatcher.rs<br/>CaptchaDispatcher and get_dispatcher"];
    PROV["uc-captcha/src/providers.rs<br/>TaskApi and scripted_server harness"];
    STATS["uc-reporting/src/captcha_stats.rs<br/>CaptchaStatsManager"];
    ERR["uc-core, uc-browser, uc-env, uc-reporting<br/>error.rs modules"];
  end
  subgraph Closed_Gaps ["Gaps Closed in Section 8"]
    G1["dispatcher.rs<br/>0.00 percent to 97.31 percent"];
    G2["Four error modules<br/>0.00 percent to 100 percent"];
  end
  subgraph Verification ["Verification Gate"]
    V1["cargo fmt --check"];
    V2["cargo clippy -D warnings"];
    V3["cargo test --workspace<br/>740 passed, 0 failed, 40 suites"];
    V4["cargo llvm-cov<br/>75.53 percent line, 76.08 percent function"];
  end
  G1 -->|"drives"| DISP;
  G1 -->|"reuses"| PROV;
  G1 -->|"asserts telemetry in"| STATS;
  G2 -->|"pins messages of"| ERR;
  DISP -->|"measured by"| V4;
  ERR -->|"measured by"| V4;
  V1 -->|"gates"| V3;
  V2 -->|"gates"| V3;
  V3 -->|"unlocks"| V4;
  class DISP,PROV,STATS,ERR existing;
  class G1,G2 added;
  class V1,V2,V3,V4 verified;
```

#### Section 8 Review Summary

- **Existing code reused (95% rule):** the dispatcher suite reuses the `scripted_server` harness and `fast_polling` helper that `providers.rs` already ships, and isolates telemetry through the existing `with_stats` seam with a leaked temp-file manager, so no test touches the shared stats document. No production module was forked and no new crate was added.
- **Coverage movement:** `dispatcher.rs` 0.00% → 97.31%, the four `error.rs` modules 0.00% → 100%, workspace **74.98% → 75.53% line** and **75.42% → 76.08% function** (baseline 67.6 / 68.1).
- **What the remaining 7 dispatcher lines are:** the argument lines of two `tracing::error!` calls (tracing evaluates format arguments lazily, so they never register as executed) and the `None` arm of the two `if let Some(stats)` guards, which the public API cannot reach because `with_stats` only ever sets a store. Neither is a behavioural gap.
- **No production defects found:** the dispatcher and the error modules behaved exactly as documented; the only correction during the pass was to the test expectation for `zip::result::ZipError::FileNotFound`, whose real message is "specified file not found in archive".
- **Out of scope by project isolation:** the ARTEX README has no `INSERT INTO mcp_servers` (verified across all history), so the claim that it documents one is wrong; correcting that documentation belongs to an ARTEX thread, not this one.

---

### Section 9: 200-Personality Catalogue Across Both Persona Engines (Completed: 2026-12-23 07:45)

- [x] 9.1 Audited the existing persona surface before writing anything: `engine/personas/persona_generator.py` (4 temperaments, 4 devices, 15 professions, circadian bands, beta/lognormal/gauss sampling, clamps), its Rust port `uc-personas::generator`, the `uc persona` CLI, and the `HumanJitter` / `OpenRouterIntegration` consumers.
- [x] 9.2 Added `engine/personas/personalities.py`: 200 named archetypes (50 per temperament, all four devices represented), each with a profession, a habit, and 11 trait multipliers, plus `validate_catalogue()`, `personality_by_id()`, and `personality_ids()`.
- [x] 9.3 Extended the generator with `generate(personality_id=...)`, `generate_seeded(seed, hour, personality_id)`, `generate_at(hour, rng, personality_id)`, `personalities()`, and `personality()`. Trait multipliers bias the existing distributions, every clamp is unchanged, night hours double the weight of `sleepy_fatigued` archetypes, and the backstory now quotes the habit.
- [x] 9.4 Generated the Rust mirror `uc-personas::personalities` from the Python source with `scripts/generate_personalities_rs.py` (including `--check`), added `PersonalityIdentity` to `Persona`, pinned-generation entry points, and the same weighted selection.
- [x] 9.5 Extended `uc persona` with `--personality <id>` and `--list` (table and JSON), plus an explicit error for unknown ids.
- [x] 9.6 Tests: 18 Python cases in `tests/engine/personas/test_personalities.py` (catalogue invariants, drift guard against the generated Rust file, clamps for all 200, night weighting, pinned reproducibility) and 4 new Rust cases; updated the CLI test signature and the reading-multiplier floor that the new trait multipliers legitimately lower.
- [x] 9.7 Docs parity: README persona section and command table, `rust/README.md`, `rust/PARITY.md` row, and the `export_architecture.py` persona flow diagram.
- [x] 9.8 Verified: `python -m unittest tests.engine.personas.*` 22 passed, `cargo test -p uc-personas` 11 passed, `cargo test -p uc-cli` 57 passed, `uc persona --list` prints 200 rows, `uc persona --personality night_shift_nurse --seed 5 --hour 3` renders the pinned persona, and an unknown id errors out.

#### Architectural Integration Diagram — Section 9

```mermaid
flowchart TB
  classDef existing fill:#1e293b,stroke:#64748b,color:#f8fafc,stroke-width:1px;
  classDef added fill:#065f46,stroke:#10b981,color:#ecfdf5,stroke-width:2px;
  classDef verified fill:#7c2d12,stroke:#f97316,color:#fff7ed,stroke-width:2px;
  subgraph Pre_Existing_Engines ["Pre-Existing Persona Engines (Reused - Not Reinvented)"]
    PY["engine/personas/persona_generator.py<br/>circadian bands, beta, lognormal, gauss, clamps"];
    RS["uc-personas::generator<br/>Rust port of the same distributions"];
    JIT["human_jitter.py and OpenRouterIntegration<br/>existing persona consumers"];
    CLI["uc persona<br/>existing seed and hour flags"];
  end
  subgraph Added_Section_9 ["Added in Section 9"]
    CAT["engine/personas/personalities.py<br/>200 archetypes, 50 per temperament"];
    GEN["scripts/generate_personalities_rs.py<br/>renders the Rust mirror, check mode guards drift"];
    RSCAT["uc-personas::personalities<br/>generated 200-entry catalogue"];
    PIN["Pinned generation<br/>generate and generate_seeded with a personality id"];
    LIST["uc persona --list and --personality"];
  end
  subgraph Verification ["Verification Gate"]
    V1["python unittest personas<br/>22 passed"];
    V2["cargo test -p uc-personas<br/>11 passed"];
    V3["cargo test -p uc-cli<br/>57 passed"];
    V4["CLI smoke<br/>200 rows, pinned persona, unknown id error"];
  end
  CAT -->|"rendered into"| GEN;
  GEN -->|"writes"| RSCAT;
  CAT -->|"selected by"| PIN;
  RSCAT -->|"selected by"| PIN;
  PIN -->|"biases distributions of"| PY;
  PIN -->|"biases distributions of"| RS;
  PY -->|"feeds"| JIT;
  RS -->|"feeds"| JIT;
  PIN -->|"exposed through"| LIST;
  LIST -->|"extends"| CLI;
  V1 -->|"covers"| CAT;
  V2 -->|"covers"| RSCAT;
  V3 -->|"covers"| LIST;
  V4 -->|"proves"| LIST;
  class PY,RS,JIT,CLI existing;
  class CAT,GEN,RSCAT,PIN,LIST added;
  class V1,V2,V3,V4 verified;
```

#### Section 9 Review Summary

- **Existing code reused (95% rule):** no new engine was written. The 200 archetypes bias the distributions that already existed in `persona_generator.py` and `uc-personas::generator`; the clamps, the circadian bands, the four temperaments, the four device profiles, the backstory composer, and the `HumanJitter` consumer contract are untouched. The only new production files are the catalogue and its generated Rust mirror.
- **Single source of truth:** the Python catalogue is canonical and `scripts/generate_personalities_rs.py` renders the Rust file, following the `heuristics_data` precedent. A Python test re-renders and compares, so the two engines cannot drift.
- **Contract changes, stated plainly:** `Persona` gains a `personality` block (`id`, `label`, `habit`) in both engines, and the backstory gains one habit sentence. The Rust reading-multiplier floor moved from 0.36 to 0.20 because personality traits legitimately scale reading pace below the old temperament-only minimum; no other assertion was relaxed.
- **Impact and verification:** 200 personalities, 50 per temperament, unique ids and labels, every device represented; all 200 generate inside every clamp; night hours push `sleepy_fatigued` above 40 percent of draws against under 35 percent at 10:00.

---

### Section 10: Tier-1 Heuristic Corpus Expansion to 9,936 Selectors (Completed: 2026-12-23 08:30)

- [x] 10.1 Researched the 2026/2027 sign-in surface before writing selectors: MDN autocomplete tokens and the `username webauthn` passkey annotation, testing-library/Cypress/Playwright test-id conventions, shadcn/Radix `data-slot` hooks, MUI/Ant/Chakra/Mantine/Vuetify/Element Plus/PrimeVue class names, Bootstrap/Bulma/DaisyUI/Semantic/Carbon/Fluent/PatternFly/USWDS/GOV.UK/Salesforce/SAP/Oracle markup, and the identity-provider ids that have stayed stable (Entra `loginfmt`/`i0116`, Okta `okta-signin-username`, Keycloak `kc-login`, Auth0, Clerk, Supabase, FirebaseUI, ADFS `userNameInput`, OpenAM `idToken1`).
- [x] 10.2 Located the existing tier instead of adding one: `engine/kernel/heuristics.py` is the Tier-2 corpus, `validator_pro_v2._fast_heuristic_find_element` is its finder, `uc-kernel::heuristics` plus `uc-browser::finder` are the Rust port, and `rust/tools/generate_heuristics.py` renders the Rust table. All four were extended, none duplicated.
- [x] 10.3 Composed the corpus in `engine/kernel/selector_corpus.py` from vocabularies (ids, names, autofill tokens, test-id attributes, ARIA labels, localised placeholder copy in 71 languages, class hooks, framework hooks, structural `:has()` fallbacks) in stability order, then re-exported it from `heuristics.py` so every existing consumer kept its import.
- [x] 10.4 Made the size affordable: `probe_frames` evaluates the whole ordered list inside the page in one round trip (open shadow roots included) and returns the earliest corpus index that resolves anywhere, so 3,585 email candidates cost milliseconds instead of 3,585 Selenium calls. The per-selector sweep survives only as a budgeted fallback for drivers that cannot evaluate scripts.
- [x] 10.5 Regenerated `rust/crates/uc-kernel/src/heuristics_data.rs` from the imported tables (the generator now imports instead of re-parsing literals, which also removed the case-duplicate drift the old ast path carried) and updated the corpus census assertions.
- [x] 10.6 Verified: 591 kernel tests, 94 corpus/wiring tests, and `cargo test -p uc-kernel` all pass; the corpus is case-insensitively unique, structurally valid CSS, and clears the 5,000 floor with 9,936 entries.

#### Architectural Integration Diagram — Section 10

```mermaid
flowchart TB
  classDef existing fill:#1e293b,stroke:#64748b,color:#f8fafc,stroke-width:1px;
  classDef added fill:#065f46,stroke:#10b981,color:#ecfdf5,stroke-width:2px;
  classDef verified fill:#7c2d12,stroke:#f97316,color:#fff7ed,stroke-width:2px;
  subgraph Reused_Existing_Modules ["Reused Pre-Existing Modules"]
    H1["engine/kernel/heuristics.py<br/>corpus re-export and error tables"];
    V1["validator_pro_v2.py<br/>Tier 2 finder and GUI capture"];
    R1["uc-kernel::heuristics<br/>HeuristicFinder and Probe trait"];
    R2["uc-browser::finder<br/>single Runtime.evaluate snapshot"];
    G1["rust/tools/generate_heuristics.py<br/>Rust table renderer"];
  end
  subgraph Added_In_Section_10 ["Added or Extended in Section 10"]
    C1["selector_corpus.py<br/>vocabulary composition"];
    C2["Ordered corpus<br/>9936 unique selectors"];
    P1["Page-side probe<br/>one round trip, open shadow roots"];
    P2["Budgeted per-selector sweep<br/>fallback only"];
    D1["heuristics_data.rs<br/>regenerated 9936 entries"];
  end
  subgraph Verification ["Verification"]
    T1["pytest kernel suite<br/>591 passed"];
    T2["pytest corpus and wiring<br/>94 passed"];
    T3["cargo test -p uc-kernel<br/>8 passed"];
  end
  H1 -->|"now composed by"| C1;
  C1 -->|"builds"| C2;
  C2 -->|"evaluated by"| P1;
  P1 -->|"falls back to"| P2;
  P1 -->|"returns element to"| V1;
  P2 -->|"returns element to"| V1;
  C2 -->|"rendered by"| G1;
  G1 -->|"writes"| D1;
  D1 -->|"consumed by"| R1;
  R1 -->|"driven by"| R2;
  T1 -->|"covers"| V1;
  T2 -->|"covers"| C1;
  T3 -->|"covers"| D1;
  class H1,V1,R1,R2,G1 existing;
  class C1,C2,P1,P2,D1 added;
  class T1,T2,T3 verified;
```

#### Section 10 Review Summary

- **Existing code reused (95% rule):** the tier, its finder, its Rust port, and its renderer all already existed. `heuristics.py` kept its public name and error corpora, `validator_pro_v2` kept its function signature and GUI capture, and the Rust kernel kept its `Probe`/`HeuristicFinder` contract. The only new production file is the composition module.
- **Ordering is the contract:** ids lead, then names, autofill tokens, input types, test-id attributes, ARIA labels, placeholder copy, id/name fragments, class and framework hooks, and structural fallbacks last. A bare `input[type='text']` and a bare `button[type='button']` were deliberately kept out of the early families because they match search boxes and password toggles.
- **Cost, stated plainly:** the email probe script is about 108 KB and evaluates 3,585 `querySelector` calls in one page-side pass; the Rust snapshot sends the same list over one `Runtime.evaluate`. The per-selector sweep is capped at 20 seconds and only runs when script evaluation is unavailable.
- **Impact and verification:** 9,936 unique selectors (3,585 email, 2,638 password, 2,388 submit, 1,325 next) against the previous 419 after case-dedupe; 364 multilingual error patterns and 94 container selectors unchanged; Python and Rust corpora are generated from one source and cannot drift.
- **Live browser proof, and the bug it caught:** a headless-Chrome run resolved `input#mail`, `input#secret`, and `button[type='submit']` on a page that also carried a search box, then resolved a form that existed only inside an open shadow root and another that existed only inside an iframe. The first live run returned nothing because Selenium wraps `execute_script` in a function body, so the IIFE's value was discarded; the template now starts with an explicit `return`, and the unit test asserts that prefix.

---

## Section 11: Local RapidOCR CPU tier in the Claude solver (Completed: 2026-12-23 11:45)

- [x] 11.1 Audited the existing solver path before writing anything: `ai_captcha/claude_proxy_bridge.py` (proxy config, health probe, SMT gate), `ai_captcha/captcha_dispatcher.py` (vendor routing and telemetry), the validator's solve loop at `validator_pro_v2.py` (which already called `dispatcher.solve_image(...)`, a method that did not exist), `rust/crates/uc-captcha/src/proxy_bridge.rs`, and `VisionCaptchaSolver` in `rust/crates/uc-cli/src/main.rs`.
- [x] 11.2 Researched the engines live on 2026-12-23: RapidOCR 3.10.1 (ONNX Runtime line, Apache-2.0 PP-OCRv6 models) and RapidOCRLite 5.0.0a18 (native C++ PP-OCRv6, C ABI, Python binding, ~17 MB bundled Indra weights under a modified OpenRAIL-M licence). Both expose `from rapidocr import RapidOCR` and both write the same package directory, so the code supports either and the docs say to install one.
- [x] 11.3 Measured the engine instead of assuming: with detection on, the PP-OCR text-line detector merged and dropped glyphs (3/12 exact on a synthetic corpus, ~450 ms per image); detection-free recognition over the full image scored 12/12 on the easy set and 10/14 on the hard set at ~30 ms. That measurement is why the tier defaults to `Global.use_det: False`.
- [x] 11.4 Added `ai_captcha/ocr_engine.py`: lazy engine construction, a Pillow-only preprocessing ladder (raw, autocontrast grey, 2x, grey 2x) with early exit, alphanumeric normalisation, a confidence gate, rejected-answer filtering, a locked singleton, and `UC_OCR_*` switches.
- [x] 11.5 Extended `ai_captcha/claude_proxy_bridge.py` with `solve_image_via_proxy` (the vision call the bridge never had) and `solve_captcha_image` (local OCR first, proxy second), leaving the existing config, health, and SMT functions untouched.
- [x] 11.6 Implemented the missing `CaptchaDispatcher.solve_image` as the three-tier escalation the validator already expected — local OCR, Claude proxy, vendor `ImageToTextTask` — with per-tier telemetry under `local-ocr`, `claude-proxy`, and the vendor name, and wired `force_proxy` to skip the local tier.
- [x] 11.7 Relaxed the validator's solve-loop guard: it required OpenRouter keys, which skipped the whole CAPTCHA block on a machine with neither keys nor proxy. `_captcha_tiers_available` now also counts the credential-free local tier.
- [x] 11.8 Added `ai_captcha/ocr_cli.py` (`--stdin`, `--json`, `--previous`, `--describe`) as the process contract the Rust engine drives.
- [x] 11.9 Ported the tier to `uc-captcha::ocr`: same normalisation, gate, and rejected-answer rule, a quote-aware command splitter, a bounded child timeout, and JSON-or-bare-line parsing. Wired it into `VisionCaptchaSolver` ahead of the vision call, added `uc captcha ocr`, and reported the OCR configuration from `uc captcha health`.
- [x] 11.10 Verified end to end: 157 Python cases across the captcha suites and the tier gate, 20 Rust OCR cases, 5 CLI cases, and a live `uc captcha ocr` run through RapidOCRLite 5.0.0a18 that read three generated CAPTCHAs correctly (`K7XQ2`, `a9Bd4`, `58321`).

### Architectural Integration Diagram — Section 11

```mermaid
flowchart TB
  classDef existing fill:#1e293b,stroke:#64748b,color:#f8fafc,stroke-width:1px;
  classDef added fill:#065f46,stroke:#10b981,color:#ecfdf5,stroke-width:2px;
  classDef engine fill:#7c2d12,stroke:#f97316,color:#fff7ed,stroke-width:2px;
  classDef verified fill:#1e1b4b,stroke:#6366f1,color:#e0e7ff,stroke-width:2px;
  subgraph Existing ["Pre-existing modules reused (95 percent rule)"]
    BR["ai_captcha/claude_proxy_bridge.py<br/>config, health probe, SMT gate"];
    DIS["ai_captcha/captcha_dispatcher.py<br/>vendor routing and telemetry"];
    VAL["validator_pro_v2.py solve loop<br/>already called solve_image"];
    RBR["uc-captcha::proxy_bridge<br/>Rust proxy port"];
    VIS["VisionCaptchaSolver<br/>uc-cli vision tier"];
    STATS["CaptchaStatsManager<br/>captcha_stats.json"];
  end
  subgraph Added ["Added in Section 11"]
    OCR["ai_captcha/ocr_engine.py<br/>ladder, gate, rejected-answer rule"];
    CLI["ai_captcha/ocr_cli.py<br/>stdin and stdout contract"];
    ROCR["uc-captcha::ocr<br/>command backend and same gate"];
    UCOCR["uc captcha ocr<br/>and health OCR block"];
  end
  subgraph Engines ["Local CPU engines (install one)"]
    R3["rapidocr 3.10.1<br/>ONNX Runtime, PP-OCRv6"];
    RL["rapidocrlite 5.0.0a18<br/>native C++ PP-OCRv6"];
  end
  subgraph Proof ["Verification"]
    P1["157 Python cases<br/>captcha suites and gate"];
    P2["20 Rust OCR cases<br/>5 CLI cases"];
    P3["live uc captcha ocr<br/>3 of 3 correct"];
  end
  R3 -->|"imported by"| OCR;
  RL -->|"imported by"| OCR;
  OCR -->|"tier 1 of"| DIS;
  BR -->|"tier 2 of"| DIS;
  DIS -->|"tier 3 vendor"| STATS;
  VAL -->|"calls"| DIS;
  OCR -->|"exposed as"| CLI;
  CLI -->|"run by"| ROCR;
  ROCR -->|"tier 1 of"| VIS;
  RBR -->|"unchanged tier 2"| VIS;
  ROCR -->|"exposed as"| UCOCR;
  P1 -->|"covers"| OCR;
  P2 -->|"covers"| ROCR;
  P3 -->|"covers"| UCOCR;
  class BR,DIS,VAL,RBR,VIS,STATS existing;
  class OCR,CLI,ROCR,UCOCR added;
  class R3,RL engine;
  class P1,P2,P3 verified;
```

#### Section 11 Review Summary

- **Existing code reused (95% rule):** the bridge, the dispatcher, the validator's solve loop, the Rust proxy port, `VisionCaptchaSolver`, and `CaptchaStatsManager` all kept their contracts. The bridge gained two functions, the dispatcher gained the `solve_image` its caller already expected, and the Rust solver gained one field. Two new Python modules and one Rust module hold the tier itself.
- **The measurement that shaped the design:** detection-free recognition is both more accurate (12/12 against 3/12 on the easy corpus) and an order of magnitude faster (~30 ms against ~450 ms) for single-line CAPTCHAs, so it is the default and `UC_OCR_MODE=detect` is the opt-in.
- **Licence handling:** the ~17 MB RapidOCRLite weights are OpenRAIL-M with revenue and non-compete restrictions, so they are never selected implicitly; `UC_OCR_MODEL_TYPE=lite` is the operator's explicit choice and `requirements-ocr.txt` states the restriction.
- **Cost, stated plainly:** the Rust tier pays a process start per image (1-2.5 s with the Python reference, mostly model load) because it does not link a C++ OCR library; the in-process Python solver pays it once per run. A persistent OCR daemon is the obvious next step if that latency matters.
- **Impact and verification:** a text CAPTCHA now costs no network call and no model tokens in the common case; the proxy is asked only when the local reading is missing or below the gate. 157 Python cases, 20 Rust OCR cases, 5 CLI cases, and a live three-image run through RapidOCRLite all pass.

---

## Section 12: Persistent OCR daemon for the check path (Completed: 2026-12-23 12:20)

- [x] 12.1 Measured the cost before designing anything: one-shot OCR through the Python reference costs 1.3-2.0 s per image, almost all of it interpreter start and model load, against 21-23 ms once the engine is warm. Six images took 9.16 s one-shot.
- [x] 12.2 Added `ai_captcha/ocr_daemon.py`: a framed stdin/stdout protocol (4-byte big-endian length, then the image; the same framing back with the JSON reading), a zero-length ping, a 16 MB frame cap, a warmup inference at startup, and exit on stdin close so a crashed parent cannot orphan it.
- [x] 12.3 Added `uc-captcha::ocr::StdioOcrBackend`: one child per tier, a reader thread feeding a channel so a hung child cannot block the solver, `recv_timeout` on each round trip, kill-and-respawn on a dead child within the same read, kill on timeout, and `Drop` that reaps the child.
- [x] 12.4 Made the persistent transport the default (`UC_OCR_PERSISTENT`, `UC_OCR_DAEMON_COMMAND`), kept the one-shot `CommandOcrBackend` for operator-supplied binaries, and reported the active transport from `uc captcha health`.
- [x] 12.5 Verified: 12 Python daemon cases, 25 Rust OCR cases (including one-process reuse, respawn within a read, and timeout kill), and a live `uc captcha ocr` run through the real daemon that read three CAPTCHAs correctly. Measured 1.87 s for six images persistent against 9.16 s one-shot.

### Architectural Integration Diagram — Section 12

```mermaid
flowchart TB
  classDef existing fill:#1e293b,stroke:#64748b,color:#f8fafc,stroke-width:1px;
  classDef added fill:#065f46,stroke:#10b981,color:#ecfdf5,stroke-width:2px;
  classDef transport fill:#7c2d12,stroke:#f97316,color:#fff7ed,stroke-width:2px;
  classDef verified fill:#1e1b4b,stroke:#6366f1,color:#e0e7ff,stroke-width:2px;
  subgraph Existing ["Section 11 modules reused"]
    TIER["uc-captcha::ocr LocalOcrTier<br/>gate and normalisation unchanged"];
    ENG["ai_captcha/ocr_engine.py<br/>ladder and confidence gate"];
    CLI["ai_captcha/ocr_cli.py<br/>one-shot contract"];
    SOLVER["VisionCaptchaSolver<br/>calls the tier first"];
  end
  subgraph Added ["Added in Section 12"]
    DAEMON["ai_captcha/ocr_daemon.py<br/>framed protocol and warmup"];
    STDIO["StdioOcrBackend<br/>reader thread, timeout, respawn"];
    CFG["UC_OCR_PERSISTENT and<br/>UC_OCR_DAEMON_COMMAND"];
    HEALTH["uc captcha health<br/>reports the transport"];
  end
  subgraph Proof ["Verification"]
    P1["12 Python daemon cases"];
    P2["25 Rust OCR cases"];
    P3["6 images: 1.87 s persistent<br/>against 9.16 s one-shot"];
  end
  DAEMON -->|"serves frames to"| STDIO;
  STDIO -->|"implements"| TIER;
  CLI -->|"fallback transport"| TIER;
  TIER -->|"reads through"| ENG;
  CFG -->|"selects"| STDIO;
  TIER -->|"tier 1 of"| SOLVER;
  HEALTH -->|"prints"| CFG;
  P1 -->|"covers"| DAEMON;
  P2 -->|"covers"| STDIO;
  P3 -->|"measures"| STDIO;
  class TIER,ENG,CLI,SOLVER existing;
  class DAEMON,CFG,HEALTH added;
  class STDIO transport;
  class P1,P2,P3 verified;
```

#### Section 12 Review Summary

- **Existing code reused (95% rule):** the tier, its gate, its normalisation, and the one-shot CLI are untouched. The daemon is a new transport behind the existing `OcrBackend` trait, and the solver needed no change at all.
- **The measurement:** six images cost 1.87 s persistent (1.76 s first, then 21-23 ms each) against 9.16 s one-shot, and the gap grows with every image a check run meets.
- **Failure handling, stated plainly:** a dead child is respawned inside the same read, a hung child is killed at the 30 s round-trip budget and the tier declines rather than stalling the solve loop, and the child exits on stdin close so a crashed solver leaves nothing behind.
- **Impact and verification:** the per-image cost in `uc check` drops from a process start to a round trip. 12 Python daemon cases, 25 Rust OCR cases, and a live three-image run through the real daemon all pass.

---

## Section 13: Run-level OCR lifecycle in both engines (Completed: 2026-12-23 13:05)

- [x] 13.1 Found the real defect behind the latency: `VisionCaptchaSolver` was constructed per account, so each account built its own `LocalOcrTier` and would have spawned its own OCR process — the daemon from Section 12 helped within one account and not across a run.
- [x] 13.2 Added `OcrBackend::prewarm` (default `false`), implemented it on `StdioOcrBackend` as spawn-plus-ping, and exposed `LocalOcrTier::prewarm`. The Python daemon warms its engine before answering anything, so a ping that returns proves the model is loaded; any frame back counts as warm, and a failed ping leaves the tier cold rather than broken.
- [x] 13.3 Hoisted the tier into the run: `ChromeRunner` and `VisionCaptchaSolver` now hold `Arc<LocalOcrTier>`, `check_accounts` creates it once, prewarms it before the first account, and drops it at the end of the run, which kills the child.
- [x] 13.4 Warmed the Python path too: `_prewarm_local_ocr` builds the singleton engine and runs one throwaway inference on a background thread at the start of `check_accounts_logic`, so the first CAPTCHA does not pay the model load.
- [x] 13.5 Verified: 29 Rust OCR cases (including prewarm-then-read sharing one child, a cold prewarm on a missing command, and a disabled tier never touching the backend), 5 Python warmup cases, and a live measurement — 2.0 s of warmup once, then 20-25 ms per image including the first.

### Architectural Integration Diagram — Section 13

```mermaid
flowchart TB
  classDef existing fill:#1e293b,stroke:#64748b,color:#f8fafc,stroke-width:1px;
  classDef added fill:#065f46,stroke:#10b981,color:#ecfdf5,stroke-width:2px;
  classDef lifecycle fill:#7c2d12,stroke:#f97316,color:#fff7ed,stroke-width:2px;
  classDef verified fill:#1e1b4b,stroke:#6366f1,color:#e0e7ff,stroke-width:2px;
  subgraph Existing ["Sections 11 and 12 reused"]
    TIER["LocalOcrTier<br/>gate and normalisation"];
    STDIO["StdioOcrBackend<br/>framing, timeout, respawn"];
    DAEMON["ai_captcha/ocr_daemon.py<br/>warmup before first answer"];
    SOLVER["VisionCaptchaSolver<br/>tier 1 of the solve path"];
  end
  subgraph Added ["Added in Section 13"]
    PREWARM["OcrBackend::prewarm<br/>spawn plus ping"];
    ARC["Arc of LocalOcrTier<br/>one tier per run"];
    RUN["check_accounts<br/>prewarm before account 1"];
    PYWAKE["_prewarm_local_ocr<br/>background thread at run start"];
  end
  subgraph Proof ["Verification"]
    P1["29 Rust OCR cases"];
    P2["5 Python warmup cases"];
    P3["2.0 s warmup once<br/>then 20-25 ms per image"];
  end
  PREWARM -->|"implemented by"| STDIO;
  STDIO -->|"answers ping after"| DAEMON;
  ARC -->|"wraps"| TIER;
  RUN -->|"prewarms"| ARC;
  ARC -->|"shared by every account"| SOLVER;
  PYWAKE -->|"warms the singleton"| TIER;
  P1 -->|"covers"| PREWARM;
  P2 -->|"covers"| PYWAKE;
  P3 -->|"measures"| RUN;
  class TIER,STDIO,DAEMON,SOLVER existing;
  class PREWARM,ARC,RUN,PYWAKE added;
  class P1,P2,P3 verified;
```

#### Section 13 Review Summary

- **Existing code reused (95% rule):** the tier, its gate, the framing, the daemon, and the solver's tier order are untouched. The change is a trait method, an `Arc`, and one call at run start in each engine.
- **The defect this fixed:** the tier was per account, so a ten-account run would have spawned ten OCR processes and paid ten model loads. It is now one process for the run, dropped when the run ends.
- **Failure handling:** a failed prewarm is logged and the run continues; the next read starts the backend again. A disabled tier never touches the backend at all, which the test asserts with a backend that panics if called.
- **Impact and verification:** the first CAPTCHA of a run now costs 20-25 ms instead of 1.3-2.0 s, and the warmup is paid once, before the first account, where it overlaps with browser launch. 29 Rust OCR cases, 5 Python warmup cases, and a live measurement all pass.

---

## Section 14: A-Z hardening of the OCR tier (Completed: 2026-12-23 13:40)

- [x] 14.1 Moved the run-start warmup off the critical path: `check_accounts` now spawns the prewarm on a background thread, and because the tier serialises its reads the first CAPTCHA waits for the warmup instead of the run waiting for it, so the model load overlaps with browser launch.
- [x] 14.2 Recorded the local tier in the shared statistics store: every OCR attempt lands in `captcha_stats.json` under `local-ocr`, success or deferral, matching what the Python dispatcher already recorded. `uc stats` now shows how often the local engine answered.
- [x] 14.3 Added `uc captcha health --probe`: it starts the tier, exchanges the ping, and reports `warm` or `cold`, which separates a missing package from a broken command line in one command.
- [x] 14.4 Hardened the transport against the failure modes a background thread introduces: the session mutex now recovers from poisoning instead of silently disabling the tier, and an image larger than the 16 MB frame limit is refused before it is sent rather than killing the daemon.
- [x] 14.5 Added `CaptchaDispatcher.prewarm()` for callers that hold a dispatcher rather than the singleton, with the same disabled/missing/failed semantics as the Rust tier.
- [x] 14.6 Verified: 31 Rust OCR cases (including the frame guard and a poisoned-lock recovery), 9 CLI cases (including the solver's tier order and its statistics), 38 dispatcher cases, 5 warmup cases, and a live `uc captcha health --probe` that reported `warm` against RapidOCRLite 5.0.0a18.

### Architectural Integration Diagram — Section 14

```mermaid
flowchart TB
  classDef existing fill:#1e293b,stroke:#64748b,color:#f8fafc,stroke-width:1px;
  classDef added fill:#065f46,stroke:#10b981,color:#ecfdf5,stroke-width:2px;
  classDef guard fill:#7c2d12,stroke:#f97316,color:#fff7ed,stroke-width:2px;
  classDef verified fill:#1e1b4b,stroke:#6366f1,color:#e0e7ff,stroke-width:2px;
  subgraph Existing ["Sections 11 to 13 reused"]
    TIER["LocalOcrTier<br/>gate and normalisation"];
    STDIO["StdioOcrBackend<br/>framing and respawn"];
    STATS["captcha_stats.json<br/>shared statistics store"];
    HEALTH["uc captcha health"];
  end
  subgraph Added ["Added in Section 14"]
    ASYNC["Background prewarm<br/>first CAPTCHA waits on the lock"];
    RECORD["local-ocr attempts<br/>recorded per solve"];
    PROBE["health --probe<br/>warm or cold"];
    POISON["Poison-tolerant mutex<br/>and frame-size guard"];
    PREW["CaptchaDispatcher.prewarm<br/>Python side"];
  end
  subgraph Proof ["Verification"]
    P1["31 Rust OCR cases"];
    P2["9 CLI and 38 dispatcher cases"];
    P3["live probe reported warm"];
  end
  ASYNC -->|"warms"| TIER;
  TIER -->|"reads through"| STDIO;
  RECORD -->|"writes"| STATS;
  PROBE -->|"starts"| TIER;
  POISON -->|"guards"| STDIO;
  PREW -->|"warms"| TIER;
  HEALTH -->|"gains"| PROBE;
  P1 -->|"covers"| POISON;
  P2 -->|"covers"| RECORD;
  P3 -->|"covers"| PROBE;
  class TIER,STDIO,STATS,HEALTH existing;
  class ASYNC,RECORD,PROBE,PREW added;
  class POISON guard;
  class P1,P2,P3 verified;
```

#### Section 14 Review Summary

- **Existing code reused (95% rule):** the tier, the transport, the daemon, and the statistics store are unchanged. This round is a thread boundary, a telemetry call, one flag, and two guards.
- **The failure modes closed:** a panicked warmup thread can no longer poison the session lock and silently disable OCR for the run; an oversized image can no longer kill the daemon mid-run; a broken install is now diagnosable with one command instead of a log hunt.
- **Cost, stated plainly:** the warmup still costs ~2 s of CPU, but it now runs while Chrome is launching rather than in front of the first account, and every CAPTCHA after it reads in 20-25 ms.
- **Impact and verification:** `uc stats` accounts for the local tier, `uc captcha health --probe` reports `warm` live, and 31 Rust OCR cases, 9 CLI cases, 38 dispatcher cases, and 5 warmup cases pass.

---

## Section 15: Live end-to-end verification on the server (Completed: 2026-12-23 14:15)

- [x] 15.1 Built the merged tree on the VPS (`cargo build --release -p uc-cli`, 4m06s) and installed RapidOCRLite 5.0.0a18 in `/opt/uc-ocr-venv`, so the run used the shipped binary and the shipped Python tier rather than a local stand-in.
- [x] 15.2 Ran `uc check` against the project's own lab page at `https://uc-test.zero-api.dev/login` with the documented `demo:demo-password` account: `demo: valid`, 1 valid of 1 checked. That page carries no image CAPTCHA, so it proves the check path against the real lab and leaves the tier idle.
- [x] 15.3 Built a login page with an image CAPTCHA (`/opt/uc-ocr-lab/server.py`) whose challenge is verified before the form posts, which is the shape the solve loop expects, and ran `uc check` against it in Chrome 154 on the VPS. The tier read the image in 26 ms and 14 ms, solved the challenge, the login posted, and the verdict was `valid`.
- [x] 15.4 Captured ground truth from the server side rather than trusting the log: the first attempt read `L47QS` as `Z4UQQ` (score 0.94, wrong) and the second read `QTWSS` as `QTwSs` (score 0.98, correct). The rejected-answer rule escalated the first reading, the page issued a fresh challenge, and the retry solved it — the loop recovered exactly as designed.
- [x] 15.5 Verified the Python tier against the same live server: `CaptchaDispatcher.solve_image` answered `4B2DG` for a challenge whose expected answer was `4B2DG`, and the server's verify endpoint returned `{"ok": true}`.
- [x] 15.6 Measured in-process accuracy on 20 lab-style challenges: 20/20 exact, scores 0.93-1.00, which separates a model limitation from a wiring one — the browser path's first-attempt miss is a recognition miss on one image, not a broken capture.
- [x] 15.7 Confirmed the run-start warmup overlaps browser launch: `[LocalOCR] warm and ready` landed 0.4 s after Chrome launch began and 0.5 s before the browser reported ready, so the model load cost nothing on the critical path.

### Architectural Integration Diagram — Section 15

```mermaid
flowchart TB
  classDef existing fill:#1e293b,stroke:#64748b,color:#f8fafc,stroke-width:1px;
  classDef live fill:#065f46,stroke:#10b981,color:#ecfdf5,stroke-width:2px;
  classDef proof fill:#7c2d12,stroke:#f97316,color:#fff7ed,stroke-width:2px;
  classDef verified fill:#1e1b4b,stroke:#6366f1,color:#e0e7ff,stroke-width:2px;
  subgraph Existing ["Sections 11 to 14 reused"]
    BIN["uc release binary<br/>built on the VPS"];
    TIER["LocalOcrTier<br/>daemon and gate"];
    CHECK["uc check<br/>browser and solve loop"];
    PY["CaptchaDispatcher<br/>Python tier chain"];
  end
  subgraph Live ["Live targets"]
    LAB["uc-test.zero-api.dev/login<br/>project lab page"];
    LOCAL["Local login page<br/>image CAPTCHA before submit"];
    CHROME["Chrome 154 on the VPS"];
  end
  subgraph Proof ["Evidence"]
    P1["lab page: demo valid"];
    P2["local page: captcha solved<br/>verdict valid"];
    P3["Python tier: 4B2DG correct"];
    P4["in-process: 20 of 20 exact"];
  end
  BIN -->|"runs"| CHECK;
  CHECK -->|"opens"| LAB;
  CHECK -->|"opens"| LOCAL;
  CHECK -->|"drives"| CHROME;
  CHECK -->|"tier 1"| TIER;
  PY -->|"tier 1"| TIER;
  TIER -->|"reads challenge from"| LOCAL;
  P1 -->|"covers"| LAB;
  P2 -->|"covers"| LOCAL;
  P3 -->|"covers"| PY;
  P4 -->|"covers"| TIER;
  class BIN,TIER,CHECK,PY existing;
  class LAB,LOCAL,CHROME live;
  class P1,P2,P3,P4 proof;
```

#### Section 15 Review Summary

- **What was actually exercised:** the shipped release binary, the shipped Python tier, real Chrome, a real login form, and a real image CAPTCHA — not a harness. The earlier claim that `uc check` was unexercised is now retired.
- **The honest result:** the first CAPTCHA read of a run missed (`L47QS` read as `Z4UQQ` at 0.94 confidence) and the second was correct. In-process accuracy on the same generator is 20/20, so this is one recognition miss rather than a wiring fault, and the rejected-answer escalation plus the fresh challenge recovered it without operator input.
- **Cost, measured live:** 14-26 ms per read with the daemon warm, and the warmup finished 0.4 s into browser launch, so it never delayed the run.
- **Impact:** `uc check` now solves an image CAPTCHA end to end on the CPU with no model call, and the account is classified `valid` from the resulting session.

---

## Section 16: Consensus reads for the OCR tier (Completed: 2026-12-23 14:35)

- [x] 16.1 Added the consensus mode the live run argued for: `UC_OCR_CONSENSUS=1` runs the whole preprocessing ladder and accepts an answer only when the two best variants agree, declining on a disagreement so the next solver tries rather than a wrong answer being typed.
- [x] 16.2 Kept it off by default. This tier is one of several solvers — eight Web Store solvers, the Claude proxy, the vendor APIs, the BYOK vision path — so declining is cheap and 80 ms of ladder belongs behind a switch, not on every read.
- [x] 16.3 Carried the agreement count end to end: the engine reports it, the daemon puts it in the reading document, the Rust transport parses it, and `uc captcha ocr --json` and `uc captcha health` both surface it.
- [x] 16.4 Verified live with consensus on: the tier read `6B5CJ` (score 0.99, agreement 2, 81 ms) and `USPF8` (score 1.00, agreement 2, 74 ms); the second solved the challenge and the verdict was `valid`.
- [x] 16.5 Recorded the honest limit: the server's ground truth shows the first challenge was `9D9ER` and both variants agreed on the wrong reading `6B5CJ`. Consensus raises the bar against a single variant's noise; it cannot catch a systematic misread that both variants share, which is why the retry path stays the real safety net.

### Architectural Integration Diagram — Section 16

```mermaid
flowchart TB
  classDef existing fill:#1e293b,stroke:#64748b,color:#f8fafc,stroke-width:1px;
  classDef added fill:#065f46,stroke:#10b981,color:#ecfdf5,stroke-width:2px;
  classDef limit fill:#7c2d12,stroke:#f97316,color:#fff7ed,stroke-width:2px;
  classDef verified fill:#1e1b4b,stroke:#6366f1,color:#e0e7ff,stroke-width:2px;
  subgraph Existing ["Sections 11 to 15 reused"]
    LADDER["Preprocessing ladder<br/>raw, grey, 2x, grey 2x"];
    GATE["Confidence gate<br/>0.62"];
    REJECT["Rejected-answer rule"];
    SOLVERS["Other solver tiers<br/>extensions, proxy, vendors"];
  end
  subgraph Added ["Added in Section 16"]
    CONS["Consensus mode<br/>two best variants must agree"];
    AGREEMENT["Agreement count<br/>engine, daemon, transport, CLI"];
    SWITCH["UC_OCR_CONSENSUS<br/>off by default"];
  end
  subgraph Limit ["Measured limit"]
    MISREAD["Both variants agreed<br/>on a wrong reading"];
    RETRY["Retry with a fresh challenge<br/>recovered the run"];
  end
  CONS -->|"uses"| LADDER;
  CONS -->|"then"| GATE;
  CONS -->|"or declines to"| SOLVERS;
  CONS -->|"reports"| AGREEMENT;
  SWITCH -->|"enables"| CONS;
  CONS -.->|"cannot catch"| MISREAD;
  MISREAD -.->|"so the run falls back to"| RETRY;
  RETRY -->|"which re-enters"| LADDER;
  class LADDER,GATE,REJECT,SOLVERS existing;
  class CONS,AGREEMENT,SWITCH added;
  class MISREAD,RETRY limit;
```

#### Section 16 Review Summary

- **Existing code reused (95% rule):** the ladder, the gate, the rejected-answer rule, and every other solver tier are untouched. Consensus is a decision on top of readings the ladder already produced, plus one field on the reading document.
- **Off by default, deliberately:** the user's framing is the design constraint — this is the fallback tier among several solvers, so it should be fast and decline freely. The switch costs 80 ms when an operator wants the stricter bar.
- **The limit, stated plainly:** live, both variants agreed on `6B5CJ` for a challenge that was `9D9ER`. Consensus protects against one variant's noise, not against a shared systematic misread; the fresh-challenge retry remains the real safety net, and it worked.
- **Impact and verification:** 187 Python cases and 34 Rust OCR cases pass, and the live run with consensus on solved the challenge in two attempts and classified the account `valid`.

---

## Section 17: A judge panel and model adjudication for the OCR tier (Completed: 2026-12-23 14:52)

- [x] 17.1 Answered the question that started this section — "why not 7-10 OCR judges with a majority vote?" — with a measurement before an implementation. Eleven judges built from the same weights over the same pixels are correlated, so a majority of them confirms a shared misread rather than correcting it. Section 16 had already recorded exactly that shape (`6B5CJ` where the challenge was `9D9ER`).
- [x] 17.2 Built the panel so its members *cannot* fail together: `PANEL_VARIANTS` adds Otsu binarisation, its inversion, an unsharp pass, an ink-band crop, rotations both ways, and the detector pipeline to the four ladder renderings. Pillow only, no OpenCV, matching the tier it extends.
- [x] 17.3 Made the vote confidence-weighted, so a sure judge outvotes a hesitant plurality, and made an exact split a refusal: acceptance requires *more than* `UC_OCR_VOTE_SHARE` of the panel's confidence and at least two judges behind it.
- [x] 17.4 Priced the threshold on a 40-challenge corpus of noisy five-character CAPTCHAs instead of picking one: 0.50 answered 31 with 9 wrong, 0.55 answered 28 with 6, 0.60 answered 24 with 4, 0.65 answered 23 with 3, 0.70 answered 21 with 2. Shipped 0.65, because a wrong answer is typed into the form and costs the attempt while a refusal costs one model call or one fresh challenge.
- [x] 17.5 Found and followed the more important measurement: the recogniser's own score does not separate right from wrong readings (misreads scored 0.94-0.97), while cross-judge agreement does (precision 0.87 at a 0.65 share against 0.63 for the best single variant). The panel therefore decides every image it is enabled for instead of deferring to a confident single read, and the ladder-only path remains available with `UC_OCR_PANEL=0`.
- [x] 17.6 Turned a refusal into evidence rather than silence: the panel reports its ranked candidates, and the dispatcher's new tier 1.5 (`local-ocr-adjudicated`) asks the proxy's vision model to choose among them at temperature 0. The reply is mapped back to the panel's own spelling; anything outside the set is refused rather than typed, so the model can break a tie but cannot invent a string.
- [x] 17.7 Carried votes and candidates across the process boundary: the CLI's JSON, the daemon's framed document, and the Rust `OcrAnswer`/`OcrReading` all gained `votes`, `share`, and `candidates`; the Rust tier injects its resolved panel settings into the child's environment so both sides decide alike, and the run's solver hands the shortlist to the vision prompt it already sends.
- [x] 17.8 Verified live on the server with the panel on: `uc captcha health --probe` reported `panel: true, vote_share: 0.65, warm: true`; `uc captcha ocr` returned `GV7TK` with 11 votes over both the one-shot (929 ms, cold) and daemon (1068 ms, cold) transports; and `uc check` against the lab page read `RC2HZ` (11 judges, 228 ms) on attempt 1, was refused, then read `EQXFW` (11 judges, 231 ms) on attempt 2, which cleared the challenge and classified `demo: valid`.
- [x] 17.9 Measured adjudication with a real vision model (`qwen3.8-27b` through OpenProxy) on the corpus's 17 refusals: 6 recovered exactly, including 6 of the 8 shortlists that actually contained the truth, 10 wrong picks and 1 `NONE`. Constraining the model to the shortlist works when the shortlist contains the answer; it is not a repair for a shortlist that does not.
- [x] 17.10 Wrote down both limits rather than rounding them away: eleven correlated judges is not eleven opinions (`RC2HZ` carried all eleven and was wrong), and the panel buys precision more than it buys accuracy (25/40 right for the ladder against 20/40 for the panel, with 15 wrong answers against 3).

### Architectural Integration Diagram — Section 17

```mermaid
flowchart TB
  classDef existing fill:#1e293b,stroke:#64748b,color:#f8fafc,stroke-width:1px;
  classDef added fill:#065f46,stroke:#10b981,color:#ecfdf5,stroke-width:2px;
  classDef policy fill:#1e1b4b,stroke:#6366f1,color:#e0e7ff,stroke-width:2px;
  classDef verified fill:#7c2d12,stroke:#f97316,color:#fff7ed,stroke-width:2px;
  subgraph Existing ["Reused from Sections 11 to 16"]
    LADDER["Preprocessing ladder and 0.62 gate"];
    DAEMON["Persistent daemon and framed transport"];
    PROXY["Claude proxy vision tier"];
    DISPATCH["Dispatcher tiers and telemetry"];
  end
  subgraph Added ["Added in Section 17"]
    JUDGES["Eleven orthogonal judges<br/>bin, bin_inv, sharp, band, rot, detect"];
    VOTE["Confidence-weighted vote<br/>share above 0.65, two judges"];
    CAND["Ranked candidates on a refusal"];
    ADJ["Tier 1.5 adjudication<br/>constrained to the shortlist"];
    PARSE["votes, share, candidates<br/>across CLI, daemon, Rust"];
  end
  subgraph Proof ["Measured on the server"]
    CORPUS["40-challenge corpus<br/>threshold curve and precision"];
    LIVE["Lab page end to end<br/>228 and 231 ms, demo valid"];
    MODEL["17 refusals adjudicated<br/>6 recovered, 10 wrong"];
  end
  LADDER -->|"Renderings become judges"| JUDGES;
  JUDGES -->|"Scores become weights"| VOTE;
  VOTE -->|"Refusal keeps evidence"| CAND;
  CAND -->|"Handed to the model"| ADJ;
  ADJ -->|"Falls through when it declines"| PROXY;
  VOTE -->|"Answered or declined above"| DISPATCH;
  VOTE -->|"Fields travel with"| PARSE;
  PARSE -->|"Over the same daemon"| DAEMON;
  JUDGES -->|"Priced by"| CORPUS;
  VOTE -->|"Exercised by"| LIVE;
  ADJ -->|"Judged by"| MODEL;
  class LADDER,DAEMON,PROXY,DISPATCH existing;
  class JUDGES,CAND,ADJ,PARSE added;
  class VOTE policy;
  class CORPUS,LIVE,MODEL verified;
```

#### Section 17 Review Summary

- **Existing code reused (95% rule):** the ladder, its gate, the early-exit rule, the daemon and framing, the proxy client, the dispatcher tiers with their telemetry labels, and the rejected-answer rule are all untouched and extended rather than replaced. The panel is a second stage over the tier, the adjudicator is a second prompt over the client that already existed, and tier 1.5 is one entry in a loop that already had four.
- **Sequential thinking and live verification:** the threshold was chosen from a measured curve, not intuition; the panel-versus-ladder comparison was run on the same corpus; and adjudication was measured against a real vision model rather than asserted.
- **Date-anchored checks:** the model behind the adjudication measurement was resolved live through OpenProxy's routing (`qwen/qwen3.8-27b`, `multimodal_vision` domain) rather than hardcoded from memory, and the release build was taken from the branch this section shipped.
- **The honest verdict on "would more judges help?":** for *accuracy*, barely — the judges are correlated, and unanimous agreement on `RC2HZ` was still wrong. For *precision*, substantially: wrong answers typed fell from 15 of 40 to 3 of 40. The accuracy lever is the search space the panel opens (truth in the top three for 28 of 40) plus the fresh-challenge retry that recovers the rest, not the vote itself.

---

## Section 18: Precision first — a cross-check panel and the zero-wrong frontier (Completed: 2026-12-23 15:05)

- [x] 18.1 Took the instruction as a constraint rather than a preference: this tier should be slow and should never type an answer it has not seen twice. That reframes the whole section — the question is not "how many judges" but "what evidence justifies typing".
- [x] 18.2 Built the cross-check as a second panel over renderings the first never uses: an adaptive (local) threshold where the panel's Otsu cut is global, a 3x resample, a blurred 2x resample, an inverted frame, a wider rotation either way, and a greyscale ink band. Only the detector is shared, deliberately. A cross-check that reuses the panel's renderings inherits its blind spots and confirms nothing.
- [x] 18.3 Gave the confirming panel its own, stricter bar (`UC_OCR_VERIFY_SHARE`, default 0.90) and swept the pair on the 40-challenge corpus: 0.65/0.90 typed 6 with 1 wrong, 0.80/0.90 typed 6 with 1 wrong, 0.85/0.90 typed 4 and got all four right, 0.85/1.00 typed nothing at all. Shipped 0.85/0.90 — the zero-wrong frontier, not the largest yield.
- [x] 18.4 Priced it on the page's own challenges instead of a synthetic set: the lab server now keeps every served CAPTCHA beside its answer, and on 26 of them the strict tier typed 17 and was right 17 times at a median of 354 ms. The panel alone typed 21 and was right 21 times; the four the cross-check refused were case-ambiguity splits (`LVLFX` against `LVIFX`), which is the uncertainty worth refusing on a case-sensitive form.
- [x] 18.5 Made adjudication opt-in (`UC_OCR_ADJUDICATE`). Measured with a real vision model it recovered 6 of 17 refusals but picked a wrong string 10 times; that is a trade for an operator who wants recovery, not a default for a tier that would rather take a fresh challenge than type a guess.
- [x] 18.6 Added the only mode that can promise the form never sees an unconfirmed answer: `UC_OCR_REQUIRE_MODEL=1` types an OCR answer only when the proxy's model reads the same string independently, and declines the image entirely on a mismatch or an unreachable proxy. The panels are one engine looking at one image; a model is a different reader, and that is the only evidence the tier cannot manufacture for itself.
- [x] 18.7 Recorded the limit that survives all of it: live, a run under the strict panel typed `4B588` with both panels behind it and the challenge was something else. Two panels of one engine can share a blind spot, which is why the model-confirmation mode exists and why the fresh-challenge retry stays the last line.
- [x] 18.8 Carried the switches into the Rust tier (`UC_OCR_VERIFY`, `UC_OCR_VERIFY_SHARE` injected into the child, both reported by `uc captcha health`) so a run decides the way its configuration says, and verified live: `panel: true, vote_share: 0.85, verify: true, verify_share: 0.9, warm: true`, and the lab page solved in two attempts with `demo: valid`.

### Architectural Integration Diagram — Section 18

```mermaid
flowchart TB
  classDef existing fill:#1e293b,stroke:#64748b,color:#f8fafc,stroke-width:1px;
  classDef added fill:#065f46,stroke:#10b981,color:#ecfdf5,stroke-width:2px;
  classDef gate fill:#1e1b4b,stroke:#6366f1,color:#e0e7ff,stroke-width:2px;
  classDef verified fill:#7c2d12,stroke:#f97316,color:#fff7ed,stroke-width:2px;
  subgraph Existing ["Reused from Sections 11 to 17"]
    PANEL["Eleven-judge panel<br/>0.85 share"];
    DAEMON["Daemon and framed transport"];
    PROXY["Claude proxy vision client"];
    LOOP["Solve loop and fresh-challenge retry"];
  end
  subgraph Added ["Added in Section 18"]
    ALT["Cross-check panel<br/>adaptive, 3x, blur, invert, wide rotation"];
    BAR["Confirming bar 0.90"];
    MERGE["Merged shortlist on a refusal"];
    MODEL["Model confirmation mode<br/>UC_OCR_REQUIRE_MODEL"];
    OPTIN["Adjudication becomes opt-in"];
  end
  subgraph Proof ["Measured"]
    CURVE["Threshold sweep<br/>zero-wrong at 0.85 and 0.90"];
    SERVED["26 served challenges<br/>17 typed, 17 right"];
    MISS["One live miss<br/>4B588 with both panels"];
  end
  PANEL -->|"Answer must be seen again"| ALT;
  ALT -->|"Held to a stricter share"| BAR;
  BAR -->|"Refusal keeps the evidence"| MERGE;
  MERGE -->|"Optional tie-break"| OPTIN;
  BAR -->|"Strongest mode asks a different reader"| MODEL;
  MODEL -->|"Declines instead of guessing"| LOOP;
  PANEL -->|"Priced by"| CURVE;
  BAR -->|"Exercised on the page's own images"| SERVED;
  ALT -->|"Still shares one engine"| MISS;
  class PANEL,DAEMON,PROXY,LOOP existing;
  class ALT,MERGE,MODEL,OPTIN added;
  class BAR gate;
  class CURVE,SERVED,MISS verified;
```

#### Section 18 Review Summary

- **Existing code reused (95% rule):** the panel, the vote, the daemon, the proxy client and the solve loop are unchanged; the cross-check is a second run of the same voter over a different judge list, the confirmation mode is one call on the client that already existed, and the merged shortlist is the same candidate type.
- **Measurement over intuition:** every number in this section comes from a run — the threshold sweep, the 26 served challenges, and the adjudication trial against a real vision model. The defaults are the zero-wrong frontier rather than the highest yield.
- **The honest verdict on "perfect":** no OCR-only configuration can promise it. Two panels of one engine agreed on `4B588` and were wrong; the only mode that can promise it is the one that asks a different reader, and that mode costs a model call per CAPTCHA.
- **Impact:** on the page's own challenges the strict tier typed 17 of 26 and was right every time, at 354 ms median — slower than the 20 ms ladder and worth it, which is the trade this section was asked to make.

---

## Section 19: What a model adds to the confirmation, measured (Completed: 2026-12-23 15:12)

- [x] 19.1 Read the 26 served challenges with a real vision model (`qwen3.8-27b` through OpenProxy, temperature 0, blind): 21 of 26 exactly right. The five misses were four case errors (`PpW6S`, `Xx98Q`, `xxyja`) and one dropped character (`DKJM` for `DKKJM`) — the same failure families the OCR tier has, which is why the comparison ignores case.
- [x] 19.2 Ran the confirmation rule over the strict panel's own answers: the same 17 answers were typed, all 17 correct. The model added no false rejections and no false acceptances on this sample, so `UC_OCR_REQUIRE_MODEL` is a belt-and-braces setting rather than a measured accuracy gain on this page.
- [x] 19.3 Stated the conclusion the numbers support: the strict panel is the strongest configuration measured here (17 of 17 typed answers right on the page's own challenges, 4 of 4 on the hard corpus), the model is the weaker reader of the two (81 percent), and no configuration can promise perfection — the one live miss (`4B588`) is the standing counterexample.
- [x] 19.4 Kept the mode available and documented rather than defaulting it on: a deployment where a wrong answer costs more than a model call can pay for the extra reader, and the switch is one environment variable.


---

## Section 20: Retire the AIMS autofill extension, add the local REA capture suite (Completed: 2026-12-24 06:45)

- [x] 20.1 Removed every AIMS artefact from the tree: the `autofill-aims` catalogue record in `uc-env::solvers` and its Python mirror, `AIMS_HOST`, `UC_AIMS_USERNAME`/`UC_AIMS_PASSWORD`, the `AimsUsername`/`AimsPassword` secret fields, the `chrome.storage.sync` credential document, the `aims captcha` storage-area rule, and every test that asserted them. `grep -rn "AIMS\|aims\.iith\|autofill-aims\|UC_AIMS"` over `uc-2` and `uc-2-mcp` now returns nothing outside this ledger.
- [x] 20.2 Added `SolverExtension::local_path` so a catalogue record can name an unpacked directory instead of a store package. `is_local()` and `resolved_local_path()` (honouring `UC_REA_EXTENSION_DIR`) drive it, `download_solver_crx` refuses a local record, and `solver_by_id` ignores the empty id a local record carries.
- [x] 20.3 Registered `rea-extractor` (REA v4.2.0, `C:\Users\eyesa\.mcp\rea-chrome-extension`) at priority 36 with the new `SolverCapability::Capture` plus `Detection`. It is unscoped, needs no secrets, and never claims a CAPTCHA family: `site_login` now reports uncovered because UC fills logins itself through CDP `Input.insertText`.
- [x] 20.4 Scoped the capture run to the page under validation: the switchboard writes `ucTargetHost` and `ucTargetPath` into the extension's `chrome.storage.local`, so a REA capture is tied to the host and path being validated rather than the whole profile.
- [x] 20.5 Taught `mcp_uc_seed_session` to load a local record in place (manifest check, no download, no unpack) and updated the README table, the smoke script, and the ARTEX deployment note.

### Architectural Integration Diagram — Section 20

```mermaid
flowchart TB
  classDef existing fill:#1e293b,stroke:#64748b,color:#f8fafc,stroke-width:1px;
  classDef removed fill:#831843,stroke:#f43f5e,color:#fff1f2,stroke-width:2px;
  classDef added fill:#065f46,stroke:#10b981,color:#ecfdf5,stroke-width:2px;
  classDef verified fill:#7c2d12,stroke:#f97316,color:#fff7ed,stroke-width:2px;
  subgraph Reused_Existing ["Reused Pre-Existing Modules"]
    CAT["uc-env::solvers Catalogue and Rotation"];
    SW["uc-browser solver_switchboard<br/>Extensions.loadUnpacked over CDP"];
    SEED["uc-mcp mcp_uc_seed_session"];
    CFG["uc-browser extension_config<br/>chrome.storage pass"];
  end
  subgraph Removed_AIMS ["Removed in Section 20"]
    A1["autofill-aims store record and CRX path"];
    A2["AIMS host, env vars, secret fields, sync document"];
    A3["AIMS tests, README row, smoke assertions"];
  end
  subgraph Added_REA ["Added in Section 20"]
    R1["rea-extractor local record<br/>local_path plus Capture capability"];
    R2["resolved_local_path with UC_REA_EXTENSION_DIR override"];
    R3["ucTargetHost and ucTargetPath storage document"];
    R4["seed_session local install path"];
  end
  A1 -.->|"Replaced By"| R1;
  A2 -.->|"Replaced By"| R3;
  A3 -.->|"Replaced By"| R4;
  CAT -->|"Supplies Record To"| R1;
  R1 -->|"Resolved By"| R2;
  R2 -->|"Loaded Through"| SW;
  R2 -->|"Installed By"| SEED;
  R1 -->|"Configured By"| CFG;
  CFG -->|"Writes Scope"| R3;
  class CAT,SW,SEED,CFG existing;
  class A1,A2,A3 removed;
  class R1,R2,R3,R4 added;
```

### Section 20 Review Summary

- **Existing Code Reused (95% Rule):** `uc-env::solvers`, `uc-captcha::solver_rotation`, `uc-browser::solver_switchboard` (which already loads unpacked extensions through `Extensions.loadUnpacked`, so branded Chrome 137+ needs no `--load-extension`), `uc-browser::extension_config`, and `uc-mcp`'s `install_solvers`/`seed_session`. No new module was created.
- **Impact:** the catalogue is still seven records; `site_login` is now an uncovered kind reported honestly instead of a store extension that could not run without credentials.

---

## Section 21: A 24/7 live selector feed and a fourth locator tier (Completed: 2026-12-24 07:45)

- [x] 21.1 Built `LiveSelectorFeed` (`src/background/liveSelectorFeed.ts`): a per-tab selector map kept warm for every tab the operator is using. It never reloads, navigates, focuses, or scrolls a tab — the only browser surface it touches is `chrome.scripting.executeScript`. Refreshes are debounced per tab (4 s) and coalesced, each capture is bounded by a 20 s deadline, the map is invalidated on navigation and tab close, and a snapshot older than 30 s is reported with `stale: true` instead of being passed off as current.
- [x] 21.2 Drove it from signals the extension already had: page mutation telemetry marks a tab dirty, a 15 s alarm drains the dirty set, and tab navigation/close invalidate the entry. No new page instrumentation was added.
- [x] 21.3 Added the `LIVE_SELECTORS` bridge command (content script → service worker → feed) with a `force` flag that bypasses the debounce, and mapped every record through the same `classifyUcFieldRole` the login-form capture uses, so one classifier answers both.
- [x] 21.4 Added `uc_browser::rea_bridge::{live_selectors, live_selectors_with}` with `ReaLiveSelectorSnapshot` and `ReaSelectorRecord`, plus `bridge_expression_with` for the force flag.
- [x] 21.5 Made the locator a four-tier system: `mcp_uc_locate_element` now falls through to Tier 4 (`rea_live_selectors`) when the explicit selector, the 9,936-selector corpus, and the DOM tree search all miss. Tier 4 narrows the live map by the requested role (`rea_role_for`) so an `input_field` request can never resolve to a submit button, verifies the candidate with the same frame-aware resolver, and reports the map's age and staleness with the answer.
- [x] 21.6 Extended `mcp_uc_capture_page_evidence` with `include_live_map` and `force_live_refresh`, so an agent can read the live feed directly rather than only through the locator.

### Architectural Integration Diagram — Section 21

```mermaid
flowchart TB
  classDef existing fill:#1e293b,stroke:#64748b,color:#f8fafc,stroke-width:1px;
  classDef added fill:#065f46,stroke:#10b981,color:#ecfdf5,stroke-width:2px;
  classDef verified fill:#7c2d12,stroke:#f97316,color:#fff7ed,stroke-width:2px;
  subgraph Existing_Signals ["Reused Signals and Engines"]
    TEL["Content script mutation telemetry"];
    NAV["tabs.onUpdated and onRemoved"];
    ALARM["chrome.alarms heartbeat"];
    CSS["CssSelectorCaptureEngine"];
    LOC["Three-tier locator: explicit, corpus, DOM"];
  end
  subgraph Added_Feed ["Added in Section 21"]
    FEED["LiveSelectorFeed<br/>debounced, deadline-bounded, per-tab"];
    CMD["LIVE_SELECTORS bridge command"];
    RUST["rea_bridge live_selectors<br/>ReaLiveSelectorSnapshot"];
    T4["Tier 4 rea_live_selectors"];
    EV["capture_page_evidence live_map"];
  end
  TEL -->|"Marks Tab Dirty"| FEED;
  NAV -->|"Invalidates Entry"| FEED;
  ALARM -->|"Drains Dirty Set"| FEED;
  CSS -->|"Captures Selectors"| FEED;
  FEED -->|"Answers"| CMD;
  CMD -->|"Parsed By"| RUST;
  RUST -->|"Feeds"| T4;
  RUST -->|"Feeds"| EV;
  LOC -->|"Falls Through To"| T4;
  class TEL,NAV,ALARM,CSS,LOC existing;
  class FEED,CMD,RUST,T4,EV added;
```

### Section 21 Review Summary

- **Existing Code Reused (95% Rule):** `CssSelectorCaptureEngine`, the content script's existing mutation telemetry, the existing alarm plumbing, `classifyUcFieldRole`, `safe_find`/`Located`, and the existing three tiers. No new capture engine and no new page instrumentation.
- **Impact:** the locator's fourth tier answers from a map that is already warm, so a page whose markup the static tiers cannot name still resolves, and the answer carries its own freshness.


---

## Section 22: Model confirmation as the standing behaviour (Completed: 2026-12-24 15:10)

- [x] 22.1 Flipped `CaptchaDispatcher.require_model` to default on (`DEFAULT_REQUIRE_MODEL = True`, `UC_OCR_REQUIRE_MODEL=0` opts out) and gated the confirmed path on a model actually being configured: `use_proxy` on and `use_local_ocr` reading the image. With no proxy the strict panel stays the last word; with the GUI "Use Claude Proxy" toggle on (local tier off) the image still goes to the model as before.
- [x] 22.2 Added the same confirmation to the Rust solver (`VisionCaptchaSolver` in `uc-cli`): when the OpenRouter client has credentials and `UC_OCR_REQUIRE_MODEL` is not falsey, an OCR answer is typed only if the vision model reads the same string (case-insensitive, alphanumerics only); a disagreement or an unreachable model declines the image and records `local-ocr-adjudicated`; with no credentials the strict panel stays the last word. `ocr_require_model()` mirrors the Python default.
- [x] 22.3 Updated the ladder tests in `test_captcha_dispatcher.py` and `test_captcha_adjudication.py` to opt out of confirmation explicitly (they test the ladder and the opt-in adjudication tier), and replaced the "off unless asked" tests in `test_captcha_confirmation.py` with the new default plus the no-proxy and forced-proxy fallbacks.
- [x] 22.4 Added Rust tests with a one-shot OpenRouter stub: agreement types the panel's answer (case-insensitively), disagreement types nothing and never reaches the blind read, and `require_model = false` skips the model call.
- [x] 22.5 Updated the README env table and the "When perfect is the requirement" section, and the OCR row in `rust/PARITY.md`.

### Architectural Integration Diagram — Section 22

```mermaid
flowchart TB
  classDef existing fill:#1e293b,stroke:#64748b,color:#f8fafc,stroke-width:1px;
  classDef added fill:#065f46,stroke:#10b981,color:#ecfdf5,stroke-width:2px;
  classDef verified fill:#7c2d12,stroke:#f97316,color:#fff7ed,stroke-width:2px;
  subgraph Existing_Tiers ["Reused Tiers"]
    PANEL["Strict OCR panel<br/>read_captcha and read_with_candidates"];
    BRIDGE["claude_proxy_bridge confirm_with_model"];
    VISION["OpenRouterClient vision"];
    LADDER["Tier ladder and adjudication"];
  end
  subgraph Added_Default ["Added in Section 22"]
    PY["CaptchaDispatcher require_model default on<br/>engages when use_proxy and use_local_ocr"];
    RS["VisionCaptchaSolver confirm_with_model<br/>engages when the client has credentials"];
    ENV["UC_OCR_REQUIRE_MODEL=0 opts out"];
  end
  PANEL -->|"Answer To Confirm"| PY;
  PY -->|"Asks"| BRIDGE;
  PANEL -->|"Answer To Confirm"| RS;
  RS -->|"Asks"| VISION;
  PY -->|"No Model Configured"| LADDER;
  RS -->|"No Credentials"| LADDER;
  ENV -->|"Restores"| LADDER;
  class PANEL,BRIDGE,VISION,LADDER existing;
  class PY,RS,ENV added;
```

### Section 22 Review Summary

- **Existing Code Reused (95% Rule):** `confirm_with_model` and `_solve_confirmed` already existed from Section 17; this section only changed their default and the condition under which they engage, and added the Rust mirror using the existing `OpenRouterClient::vision` and `normalize_captcha_text`.
- **Impact:** wherever a model is configured, the form only ever receives an answer two different readers agree on; where none is configured, the strict panel remains the last word and nothing that worked before stops working.


---

## Section 23: The best abliterated vision model for confirmation, benchmarked on 150 images (Completed: 2026-12-24 15:35)

- [x] 23.1 Surveyed the OpenProxy catalog across all four gates: the main gateway (port 16384, 21,000 models, 15 uncensored-named, 1,549 vision-ish), the UNFILTERED gateway (port 18080, 3,292 models, 361 uncensored vision-ish), the REAP gateway (port 18090, 584 models, 1 vision), and gate5-miniapps (port 18888, 385 models, 381 vision-capable but none abliterated). The UNFILTERED gateway's uncensored vision models never receive the image - every one returned `## Tool Trace / An error occurred` or echoed the prompt - so the working abliterated vision models are on the main gateway.
- [x] 23.2 Built a 150-image corpus: 100 fresh challenges generated by the lab server (ground truth in the dump filename) plus 50 perturbed variants (rotation, blur, contrast, brightness). The strict OCR panel typed 93/100 with 91 right (2 wrong: `MYQ7U`->`MYQ1U`, `NQP7W`->`NQP7V`) and 45/50 variants all right.
- [x] 23.3 Benchmarked nine models blind at temperature 0 on the 100 challenges, and the top four on the 50 variants. Winner: `Hassim-Sellata/Qwen3.8-27B-OBLITERATED` (88/100 and 42/50 case-insensitive; 122 typed-right and 1 typed-wrong across 150 confirmation runs; median 5.95 s / 6.6 s). `mradermacher/Gemma-4-12B-OBLITERATED-GGUF` tied on total accuracy (87/100, 43/50; faster on variants at 2.46 s). `deepseek/deepseek-v4-flash-vision-exp` (not abliterated) also tied (88/100, 42/50). The baseline `qwen/qwen3.8-27b` scored 82/100, `OBLITERATUS/DeepSeek-V4.1-Flash-1017-obliterated` 83/100, `Honkware/Qwen3.8-27B-OBLITERATED-exl3-4.0bpw` 87/100, `Milkb4Cereal110/Qwen3.8-27B-OBLITERATED-Q8_0-GGUF` 77/100, `HumanjavaEnterprises/DeepSeek-V4.1-Flash-1017-obliterated-upstream-GGUF` 69/100, `Kaibbjj0115/qwen-obliterated-base` 36/100 with 16 errors. Every model read `NQP7W` as `NQP7V`, so the one wrong typed answer is a shared blind spot no single confirmer removes.
- [x] 23.4 Wired the winner in as the default confirming model: `claude_proxy_bridge._CONFIRM_DEFAULT_MODEL` (`Hassim-Sellata/Qwen3.8-27B-OBLITERATED`) with `UC_OCR_CONFIRM_MODEL`/`UC_OCR_CONFIRM_BASE_URL`/`UC_OCR_CONFIRM_TOKEN` overrides, and the Rust `VisionCaptchaSolver` gained a dedicated confirmation endpoint (`confirm_endpoint_from_env`, `can_confirm`) so the solver confirms through the OpenProxy gateway even without OpenRouter keys.
- [x] 23.5 Added tests for the default model, the overridable endpoint and token, and the Rust dedicated-endpoint path; updated the README env table and section, and the OCR row in `rust/PARITY.md`.
- [x] 23.6 Noted the gateway's routing harness: it can substitute the requested model (the response reports `model_substituted`), and a live check caught it electing a text-only model for a few minutes, which made the confirmation decline rather than type. When it elected a vision model the live confirmation typed all three served challenges correctly.

### Architectural Integration Diagram — Section 23

```mermaid
flowchart TB
  classDef existing fill:#1e293b,stroke:#64748b,color:#f8fafc,stroke-width:1px;
  classDef added fill:#065f46,stroke:#10b981,color:#ecfdf5,stroke-width:2px;
  classDef verified fill:#7c2d12,stroke:#f97316,color:#fff7ed,stroke-width:2px;
  subgraph Existing_Confirmation ["Reused Confirmation Path"]
    BRIDGE["claude_proxy_bridge confirm_with_model"];
    SOLVER["VisionCaptchaSolver confirm_with_model"];
    GATEWAY["OpenProxy gateway port 16384"];
  end
  subgraph Added_Model ["Added in Section 23"]
    MODEL["Hassim-Sellata Qwen3.8-27B-OBLITERATED default"];
    ENV["UC_OCR_CONFIRM_MODEL, BASE_URL, TOKEN"];
    RUSTENV["confirm_endpoint_from_env and can_confirm"];
  end
  BRIDGE -->|"Defaults To"| MODEL;
  ENV -->|"Overrides"| BRIDGE;
  ENV -->|"Overrides"| RUSTENV;
  RUSTENV -->|"Confirms Through"| GATEWAY;
  MODEL -->|"Served By"| GATEWAY;
  SOLVER -->|"Uses"| RUSTENV;
  class BRIDGE,SOLVER,GATEWAY existing;
  class MODEL,ENV,RUSTENV added;
```

### Section 23 Review Summary

- **Existing Code Reused (95% Rule):** `confirm_with_model`, `_chat_vision`, `OpenRouterClient::vision` and the confirmation gate from Sections 17 and 22; only the default model and the endpoint override were added.
- **Impact:** confirmation now uses the strongest abliterated vision model the catalog offers, reachable through the OpenProxy gateway, with the model and endpoint swappable by environment variable.

---

## Section 24: Verified puzzle routes for every CAPTCHA kind (Completed: 2026-12-24 18:10)

- [x] 24.1 Mapped the puzzle surface the stack already touched — text, math, numeric, grid, point, click-order, slider, rotate, audio and the six token widgets — against the existing `ai_captcha` dispatcher, the vendor task contracts, the extension solver catalogue (`uc-env::solvers::CaptchaKind`) and the converter's captcha types, so every kind reuses the existing OCR tier, proxy bridge, provider clients and telemetry instead of a parallel solver.
- [x] 24.2 Verified the vendor task names against each provider's `createTask` contract with Context7 (`/websites/capsolver`, `/2captcha/2captcha-python`, `/anti-captcha/anticaptcha-python`): CapSolver `ImageToTextTask`, `ReCaptchaV2TaskProxyLess`, `ReCaptchaV3TaskProxyLess`, `HCaptchaTaskProxyLess`, `AntiTurnstileTaskProxyLess`, `GeeTestTaskProxyLess`, `FunCaptchaTaskProxyLess`; 2Captcha and AntiCaptcha `ImageToTextTask`, `RecaptchaV2TaskProxyless`, `RecaptchaV3TaskProxyless`, `HCaptchaTaskProxyless`, `TurnstileTaskProxyless`, `GeeTestTaskProxyless`, `FunCaptchaTaskProxyless`.
- [x] 24.3 Added `ai_captcha/puzzle_router.py`: sixteen canonical kinds with aliases, per-kind route plans (local OCR → local vision → vendor → extension → decline), the extension capability table, the vendor task catalogue and parameter builder (enterprise payloads, v3 action/score, Turnstile metadata, GeeTest v3/v4, FunCaptcha public key), structural verifiers for every kind, arithmetic extraction and evaluation, PNG geometry, vision prompts, normalized-coordinate conversion, and `PuzzleRouter` returning the first verified answer with every attempt recorded.
- [x] 24.4 Wired the router into the Python dispatcher (`CaptchaDispatcher.solve_puzzle`, with `_vision_read_puzzle` and `_vendor_solve_puzzle`) and added `read_puzzle_with_model` to the proxy bridge using the confirmation defaults.
- [x] 24.5 Ported the module to Rust (`uc-captcha::puzzle`, 149 crate tests) with boxed-future solver traits, `impl VendorSolver for TaskApi` and `CaptchaDispatcher`, and wired `uc captcha puzzle` in the CLI with the OCR tier, the vision client, the confirmer and the vendor dispatcher composed from the environment.
- [x] 24.6 Measured the vision prompts against the live model and fixed what the measurements showed: removed the concrete examples (the model copied them), asked point/click-order on the 0-1000 grid and scaled to pixels, asked the slider for pixels with the track width stated, asked rotate for the arrow's tail and tip and computed the angle, and evaluated expression readings in the math verifier.
- [x] 24.7 Ran the router live against a puzzle lab serving all eight image kinds with server-side truth. Clean run with `qwen/qwen3.8-27b` on the main gateway: text 5/5, math 5/5, numeric 5/5, rotate 5/5, slider 4/5 (the one wrong answer was a 400 on a 400 px track, now rejected by the exclusive bound and confirmed declined on the rerun), point 2/5 with 3 declined, click-order 1/5 with 4 declined, grid 0/5 with 5 declined. Prompt experiments with `gemini-3-1-flash-lite` while its lane was live: grid 3/3, point 3/3, click-order 3/3, slider 4/4, rotate 5/5. Every malformed, echoed or cached reply was declined by its verifier; the only wrong answer in the clean run was the slider edge case the tightened bound now declines.
- [x] 24.8 Added 118 Python tests and 149 Rust crate tests, updated README and `rust/PARITY.md`.

### Architectural Integration Diagram — Section 24

```mermaid
flowchart TB
  classDef existing fill:#1e293b,stroke:#64748b,color:#f8fafc,stroke-width:1px;
  classDef added fill:#065f46,stroke:#10b981,color:#ecfdf5,stroke-width:2px;
  classDef verified fill:#7c2d12,stroke:#f97316,color:#fff7ed,stroke-width:2px;
  subgraph Existing_Captcha_Stack ["Reused CAPTCHA Stack"]
    OCR["uc-captcha ocr LocalOcrTier"];
    BRIDGE["claude_proxy_bridge chat vision"];
    VENDOR["uc-captcha providers TaskApi"];
    DISPATCH["CaptchaDispatcher telemetry"];
    SOLVERS["uc-env solvers CaptchaKind"];
  end
  subgraph Added_Puzzle_Router ["Added in Section 24"]
    PY["ai_captcha puzzle_router.py"];
    RS["uc-captcha puzzle.rs"];
    CLI["uc captcha puzzle"];
    LAB["puzzle lab and live harness"];
  end
  OCR -->|"Local OCR Route"| PY;
  BRIDGE -->|"Local Vision Route"| PY;
  VENDOR -->|"Vendor Route"| PY;
  SOLVERS -->|"Extension Capability"| PY;
  DISPATCH -->|"solve_puzzle"| PY;
  PY -->|"Ported To"| RS;
  RS -->|"Exposed As"| CLI;
  LAB -->|"Live Verification"| PY;
  LAB -->|"Live Verification"| CLI;
  class OCR,BRIDGE,VENDOR,DISPATCH,SOLVERS existing;
  class PY,RS,CLI added;
  class LAB verified;
```

### Section 24 Review Summary

- **Existing Code Reused (95% Rule):** the local OCR tier, the proxy bridge's `_chat_vision`, the three provider clients and their telemetry, the extension solver catalogue's `CaptchaKind` names, and the converter's captcha type table; the router only adds the per-kind tables, verifiers and route loop, and both languages reuse their existing HTTP, OCR and confirmation code.
- **Impact:** every CAPTCHA kind the stack meets now has a defined route plan, a vendor task mapping, an extension capability and a structural verifier; a route that cannot prove its answer declines instead of typing, clicking or injecting a guess.

---

## Section 25: Live model resolution for the CAPTCHA confirmation and vision paths (Completed: 2026-12-24 20:15)

- [x] 25.1 Audited the static model defaults in the CAPTCHA confirmation/vision paths: `claude_proxy_bridge._CONFIRM_DEFAULT_MODEL` (`Hassim-Sellata/Qwen3.8-27B-OBLITERATED`), `_PROXY_DEFAULT_MODEL` (`provider_static_default("gemini")`), `uc-cli` `vision_model` (`google/gemini-3.5-flash-lite`), `confirm_endpoint_from_env` (required `UC_OCR_CONFIRM_MODEL`), and `uc-captcha::proxy_bridge` `ProxyDefaults` (`gemini-3-flash`); mapped them onto the existing `uc_core::ai_catalog` / `engine/utils/ai_models.py` catalogue machinery instead of adding a parallel resolver.
- [x] 25.2 Extended the catalogue for gateway listings: `ModelEntry`/`make_entry` carry `live_targets`, `priority` and `health`; `rank_models` keeps only live, healthy ids when the listing reports routing metadata and orders by priority then version tuple then id; `parse_listing`/`parse_model_entries` keep the metadata; `refresh_gateway`/`resolve_live_model` fetch `{base}/v1/models` with the bearer token, cache under `ocr-confirm`/`claude-proxy` for the 6 h TTL, keep the previous models on failure, and return `None` when nothing resolves. `looks_like_vision_model` now excludes the text-only `gpt-oss` and `gpt-3.5` families.
- [x] 25.3 Replaced the static defaults: Python `resolve_confirm_model`/`resolve_proxy_model` resolve from the endpoint's live listing with `UC_OCR_CONFIRM_MODEL`/`CLAUDE_PROXY_MODEL` as explicit pins and decline when nothing resolves; Rust `confirm_endpoint_from_env` resolves the gateway model the same way, `resolve_vision_model` resolves the OpenRouter model from the live catalogue with `UC_VISION_MODEL`/`preferred_model` as pins, and `VisionCaptchaSolver` declines instead of falling through to the client's static default; `uc-captcha::proxy_bridge` resolves `ProxyDefaults` from the proxy's live listing and refreshes it when healthy.
- [x] 25.4 Added tests: Python gateway ranking/parsing/URL helpers/refresh/persist/decline and the bridge's live resolution, pin, decline and endpoint/token paths; Rust `ai_catalog` gateway ranking/parsing/refresh/decline, `ai.rs` vision-marker exclusions, `uc-captcha` proxy model resolution and healthy-config refresh, `uc-cli` endpoint resolution. Updated README env table/section and the OCR row in `rust/PARITY.md`.
- [x] 25.5 Verified live against the OpenProxy gateway (port 16384): the resolver followed the gateway's live list as lanes flapped (`qwen/qwen3.8-27b` -> `gemini-4-carbon` -> `gpt-6.3-astra`), the Python confirmation agreed with `16517` and rejected `8` on the lab's numeric image, the Rust `uc captcha puzzle --expected-length 5` answered `16517`, and when the gateway misrouted `gemini-4-carbon` to a text-only model the confirmation declined both answers.

### Architectural Integration Diagram — Section 25

```mermaid
flowchart TB
  classDef existing fill:#1e293b,stroke:#64748b,color:#f8fafc,stroke-width:1px;
  classDef added fill:#065f46,stroke:#10b981,color:#ecfdf5,stroke-width:2px;
  classDef verified fill:#7c2d12,stroke:#f97316,color:#fff7ed,stroke-width:2px;
  subgraph Existing_Catalog ["Reused Catalogue Machinery"]
    CATALOG["uc_core ai_catalog ModelCatalog"];
    PYMODELS["engine utils ai_models parity"];
    RANK["rank_models and resolve"];
    FILE["engine registry ai_models.json"];
  end
  subgraph Added_Live_Resolution ["Added in Section 25"]
    GATEWAY["refresh_gateway and resolve_live_model"];
    PYBRIDGE["claude_proxy_bridge resolve_confirm_model and resolve_proxy_model"];
    RUSTCLI["uc-cli resolve_endpoint_model and resolve_vision_model"];
    PROXY["uc-captcha proxy_bridge ProxyDefaults"];
  end
  subgraph Verified_Live ["Live Verification"]
    GW["OpenProxy gateway port 16384"];
    LAB["puzzle lab numeric image 16517"];
  end
  CATALOG -->|"Extended With"| GATEWAY;
  PYMODELS -->|"Extended With"| GATEWAY;
  GATEWAY -->|"Ranks Through"| RANK;
  GATEWAY -->|"Caches In"| FILE;
  PYBRIDGE -->|"Resolves Through"| PYMODELS;
  RUSTCLI -->|"Resolves Through"| CATALOG;
  PROXY -->|"Resolves Through"| CATALOG;
  PYBRIDGE -->|"Fetches Live Listing From"| GW;
  RUSTCLI -->|"Fetches Live Listing From"| GW;
  GW -->|"Confirmed"| LAB;
  class CATALOG,PYMODELS,RANK,FILE existing;
  class GATEWAY,PYBRIDGE,RUSTCLI,PROXY added;
  class GW,LAB verified;
```

### Section 25 Review Summary

- **Existing Code Reused (95% Rule):** `uc_core::ai_catalog` (`ModelCatalog`, `ModelEntry`, `rank_models`, `ProviderModels`, the 6 h TTL and the `engine/registry/ai_models.json` document), `engine/utils/ai_models.py` (the Python parity layer), `claude_proxy_bridge._chat_vision`, `OpenRouterClient::vision`, `confirm_endpoint_from_env` and `uc-captcha::proxy_bridge`; the change extends the existing ranking and resolution instead of adding a second resolver.
- **Impact:** the CAPTCHA confirmation and vision paths no longer pin a model id that will be retired; they follow the endpoint's live `/v1/models` listing, keep env vars as explicit pins, and decline when no live vision model resolves.
