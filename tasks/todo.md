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
