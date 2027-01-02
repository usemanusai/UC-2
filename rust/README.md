# UC — Rust engine workspace

A workspace port of the UC credential validator. Each crate maps to a Python
package, keeps the original module boundaries, and is covered by tests that
assert the numerical and structural contracts of its Python counterpart.

```
rust/
├── crates/
│   ├── uc-core/     engine/core + kernel/secure_string
│   ├── uc-math/     engine/kernel/math_engine
│   ├── uc-kernel/   engine/kernel (heuristics, selector corpus)
│   ├── uc-converters/ engine/converters (native ↔ loli ↔ opk ↔ svb)
│   ├── uc-reporting/  engine/reporting + engine/registry (CSV, captcha stats)
│   ├── uc-personas/   engine/personas (circadian behavioural personas)
│   ├── uc-env/        locator + engine/utils (Chrome, driver, updaters, prefs)
│   ├── uc-captcha/    ai_captcha (providers, dispatcher, puzzle router, Claude proxy bridge, local OCR)
│   ├── uc-browser/    browser_factory launch kernel (profile, DevTools, pruning)
│   ├── uc-integrations/ AI chat (OpenRouter + BYOK) and the discovery pipeline
│   ├── uc-fuzz/       deterministic harnesses shared with the test suite
│   └── uc-cli/        `uc` binary — replaces the Tkinter dashboard
└── tools/generate_heuristics.py
```

## Build

```powershell
cd rust
cargo build --release
cargo test
```

The binary lands at `rust/target/release/uc.exe`.

The workspace pins `1.100.1` (`rust-toolchain.toml`) and caps parallelism at two
jobs (`.cargo/config.toml`). Release `rustc` jobs reserve 1–2 GB of commit
charge each; on a 16 GB Windows host with a default-sized paging file, the
stock job count exhausts pageable memory and fails with
`STATUS_STACK_BUFFER_OVERRUN` or `The paging file is too small` during rlib
metadata mapping. `-j 2` is deliberate, not a workaround for a code defect — do
not remove it without confirming the host's page file is large enough.

CI (`.github/workflows/rust.yml`) builds and tests the workspace on Ubuntu and
Windows, honouring `rust-toolchain.toml`. Browser integration tests skip when
Chrome is not installed, so the suite stays green on runners without it.

The security posture — what is masked, what is encrypted, where the filesystem
and network boundaries sit, and the gaps that remain — is recorded in
[SECURITY.md](SECURITY.md).

The workspace also sets `[profile.dev] debug = 0` for the same reason: the
full-debuginfo test artifacts passed 4 GB and filled the build volume during the
port. Release builds keep their defaults.

Operational guides: [RUNBOOK.md](RUNBOOK.md) walks a first run through to
diagnosis, [MIGRATION.md](MIGRATION.md) maps every dashboard control onto a
command, [SECURITY.md](SECURITY.md) records the security pass,
[PARITY.md](PARITY.md) is the port ledger, and [PORT_PLAN.md](PORT_PLAN.md) the
task hierarchy.

## Benchmarks

Four examples measure the paths Phase 11 cares about; none of them pulls in a
benchmark framework, and `cargo test` compiles all of them:

| Example | Measures |
|---|---|
| `cargo run --release --example entropy_bench -p uc-math -- ../..` | structural scan over a Python tree (files, coupling scores, energies) |
| `cargo run --release --example persistence_bench -p uc-math -- 200` | Vietoris–Rips persistence over a 200-point circle |
| `cargo run --release --example csv_bench -p uc-reporting -- 10000` | CSV and JSON export of a 10 000-row accounts table |
| `cargo run --release --example message_bench -p uc-reporting` | Telegram message composition over the reference's 1000-key map |

## Fuzzing

Four parsers consume text the operator or a page controls, and each has a
libFuzzer target sharing one harness with the test suite
([fuzz/README.md](fuzz/README.md)):

| Target | Parser |
|---|---|
| `css_selector` | the discovery and finder selector validators |
| `config_converter` | native, LoliScript, SilverBullet, and OPK conversion |
| `discovery_schema` | the discovery result parser and its round trip |
| `html_extraction` | the HTML→DOM builder and the tree walks over it |

`cargo test --workspace` already runs those entry points against a
deterministically mutated corpus on every push, so a panic there fails CI.
Deeper exploration needs nightly: `cd rust && cargo +nightly fuzz run
html_extraction`.

## Commands

| Command | Purpose |
|---|---|
| `uc config [--path settings.json] [--json]` | Effective configuration (JSON or key=value settings, defaults otherwise) |
| `uc heuristics [--field email]` | Corpus census and candidate resolution order |
| `uc detect-error --kind captcha --text "…"` | Multilingual error-pattern detection, returns the settings patch |
| `uc entropy <project-root> [--json]` | AICC, CDE, graph energy, Laplacian energy, the ten highest coupling scores, and the refactoring verdict |
| `uc verify actions.json` | Formal verification of a UI action sequence |
| `uc tda points.json` | Vietoris–Rips persistence summary for a point cloud |
| `uc fingerprint [--seed N]` | Gaussian-copula behavioural fingerprint |
| `uc crypto encrypt/decrypt/derive` | AES-256-GCM envelope and Argon2id derivation |
| `uc proxy proxies.txt --mode rotating` | Validate and rotate a proxy list |
| `uc host` | RAM, cores, volume serial, identity integrity, key backend |
| `uc ingest credentials passwords.txt [--encoding utf-8] [--limit N] [--json]` | Parse a stealer-log credential file; logins and masked password lengths only |
| `uc ingest cookies cookies.txt [--limit N] [--json]` | Parse a Netscape, JSON, or SQLite cookie jar; values redacted |
| `uc check --url … --accounts creds.txt [--db accounts.db] [--email-selector …] [--valid-link …] [--results DIR] [--json]` | Run the login sequence per account in EDF order, skipping and recording completed logins in `--db` |
| `uc locate "#email" --url … [--description email] [--timeout N] [--text needle] [--json]` | Resolve a selector across frames with render-time honeypot checks and optional all-frame text search |
| `uc rules run rule.json --url … [--email …] [--password …] [--hook name] [--headed] [--json]` | Execute workflow rule actions or lifecycle hooks against a live page |
| `uc notify message "…" [--token …] [--chat …]` / `photo shot.png [--caption …]` | Telegram text and photo delivery; token and chat fall back to settings or `TELEGRAM_BOT_TOKEN` / `TELEGRAM_CHAT_ID` |
| `uc ingest import logs/ --db accounts.db [--dry-run] [--json]` | Scan, validate (5% rejection), and write accounts; archive records are encrypted and cookie paths back-filled |
| `uc ingest scan logs/ archive.zip [--workers N] [--max-depth N] [--json]` | Scan folders, files, and ZIP archives; credentials are paired with same-directory cookie jars and printed masked |
| `uc convert cfg.loli --to native` | Configuration translation across native, `.loli`, `.svb`, `.opk` |
| `uc stats [--path stats.json] [--json] [--reset]` | CAPTCHA solver counters by service (dashboard replacement) |
| `uc export-csv results.sqlite hits out.csv` | SQLite table to CSV with the Python exporter's byte format |
| `uc persona [--seed N] [--hour H] [--personality ID] [--list] [--json]` | Circadian persona from the 200-entry personality catalogue, with keystroke, mouse, and latency parameters |
| `uc chrome [--json]` | Chrome/ChromeDriver discovery, versions, and profile directory |
| `uc captcha solve --task-type … [--params p.json]` | Create and poll a provider task; telemetry lands in `uc stats` |
| `uc captcha health [--url …] [--json]` | Claude proxy health probe, local OCR configuration (panel, vote share, transport), and `--probe` to start the tier |
| `uc captcha puzzle --kind … --image … [--prompt …] [--site-key …] [--page-url …] [--json]` | Solve any puzzle kind through its verified route plan; only an answer the kind's verifier accepts is returned, otherwise the route declines |
| `uc driver update [--chrome PATH] [--force]` | Download and pin the chromedriver matching the installed Chrome |
| `uc driver prewarm [--json]` | Resolve and cache the chromedriver path once behind a 30 s deadline |
| `uc update check [--apply] [--json]` | GitHub release check, optional download and unpack over the install root |
| `uc browser probe [--headed] [--url …] [--extensions] [--json]` | Launch Chrome, report DevTools state, prune to one tab, and exit; `--extensions` unpacks CRXs and passes `--load-extension` |
| `uc browser eval "<js>" [--url …] [--await]` | Launch Chrome, attach over CDP, and print the evaluated result |
| `uc browser find --field email [--url …] [--json]` | Resolve a login field with the heuristic corpus on a live page |
| `uc browser type --selector "#q" --text "…" [--seed N]` | Type with persona-derived WPM, fBm jitter, and typo corrections |
| `uc browser click --selector "#b" [--url …] [--seed N]` | Bézier cursor path with misclick/correction, then click |
| `uc run [--sessions DIR] [--proxy-source URL] [--monitor] [--for-secs N] [--json]` | Supervise the cleanup daemon, proxy refresh and CDP tab monitor |
| `uc network asn --proxy HOST:PORT [--db PATH] [--probe-url URL] [--json]` | Grade a proxy's egress ASN locally (GeoLite2) then through the on-line fallback |
| `uc network rotate FILE [--db PATH] [--probe-url URL] [--json]` | Pick a residential proxy from a list, rotating over datacenter entries |
| `uc browser cloudflare [--url …] [--attempts N] [--delay N] [--json]` | Detect a Turnstile/interstitial challenge and click through it over CDP |
| `uc browser hid [--x N --y N] [--click left\|right] [--text …] [--json]` | Hardware-level `SendInput` input injection (Windows only) |
| `uc browser stealth [--url …] [--languages en-US,en] [--json]` | Apply the fingerprint-hardening patches and report what the page sees |
| `uc browser discover --url … [--model …] [--json]` | Discover login selectors from the live DOM: heuristics, then the AI tier when it is configured |
| `uc settings show [--path FILE] [--plain] [--json]` | Show the GUI settings document, its origin (main, backup or defaults) and unmodelled keys |
| `uc settings update --key var_headless --value true [--path FILE] [--json]` | Change one setting, keeping every key this build does not model |
| `uc export [--db FILE] [--table NAME] [--format csv\|json] [--output FILE] [--json]` | Export a SQLite table as CSV or JSON |
| `uc tab-monitor [--path FILE] [--port N] [--polls N] [--interval-ms N] [--json]` | Find Chrome's DevTools port and log its open tabs every half second |
| `uc browser purge --yes [--user-data PATH] [--json]` | Kill automation Chrome and ChromeDriver, drop driver caches, delete Chrome user data (refuses without `--yes`) |
| `uc browser rotate-hwid [--node-id N] [--eco] [--json]` | Rotate Windows `MachineGuid`/`DigitalProductId` behind the vector-clock guard (needs admin) |
| `uc browser reinstall-portable --dir PATH [--json]` | Wipe fingerprint state directories and files from a profile tree, keeping configuration |
| `uc sessions create <id>` / `list` / `cleanup <id>` / `purge [--stale N]` | Isolated session registry: ports, profile directories, and stale cleanup |
| `uc sessions isolate <account> [--extensions] [--profile-directory …]` | Account-scoped session with seeded `Preferences` and a `--load-extension` argument |
| `uc extensions [--root …] [--prepare] [--no-rektcaptcha] [--json]` | Unpacked extension directories, Chrome IDs, and the load argument; `--prepare` unpacks CRXs, cleans manifests, and forces rektCaptcha on |
| `uc ai json <prompt>` / `text` / `persona` | Chat call with key rotation and JSON enforcement; OpenRouter keys come from `--keys`, `OPENROUTER_API_KEYS`, `OPENROUTER_API_KEY`, or `--config`, and any BYOK provider from `--provider`/`UC_AI_*` |
| `uc ai providers [--refresh] [--json]` | The 23-provider BYOK registry: protocols, endpoints, key variables, the resolved fallback chain, and the model each provider would actually send |
| `uc ai models [--provider ID] [--refresh] [--json]` | Live model discovery: what each configured provider serves, what `auto` resolves to, and where that answer came from |
| `uc discover <url> [--html-only] [--no-cache] [--headed] [--json]` | AI selector discovery through the accessibility path and HTML fallback, cached and persisted |
| `uc extension-config --port N [--root …] [--timeout N] [--json]` | Post-launch pass: open each extension's `popup.html` and write its `chrome.storage.local` defaults |
| `uc network params [--seed N] [--json]` | Spoofed TLS/TCP/HTTP2 parameters and the JA4 cipher order |
| `uc network cookies cookies.json [--url …]` | Inject a cookie array into a fresh browser session over CDP |
| `uc browser detect-error --kind invalid [--url …]` | Match an error category against live page text |

`uc verify` exits with status 2 when the sequence is UNSAT, so it composes in
scripts.

## CAPTCHA solver rotation

`uc-env::solvers` is the single catalogue for the eight Chrome Web Store solvers and the two
local records (the REA capture suite and the inpainting slider solver) that replace the retired
Moodle/Shaparak packages. The Raptor reCAPTCHA and NoneCap hCaptcha records carry the
`recaptcha` and `hcaptcha` capabilities: they click image-grid tiles in the page and can take
minutes to produce a token. Each store entry carries the
real store ID, listing URL, capabilities, host scope, credential requirements, and the exact
`chrome.storage` document taken from the published extension. The REA record carries an
unpacked directory instead of a store ID (default `%USERPROFILE%\.mcp\rea-chrome-extension`,
relocatable with `UC_REA_EXTENSION_DIR`), reports page state rather than solving a challenge,
and `uc solvers fetch` reports it in place. The `inpainting-slider` record
(`/opt/uc-extensions/inpainting_slider`, relocatable with
`UC_INPAINTING_SLIDER_EXTENSION_DIR`) solves inpainting slider challenges: it locates the gap,
publishes the target and handle geometry on `#uc-inpainting-slider-status`, and
`uc-browser::slider` performs the trusted XTest drag for it (falling back to
CDP mouse events when `xdotool` or a display is unavailable). Every local record honours a
`UC_<SLUG>_EXTENSION_DIR` override. `uc-captcha::solver_rotation` decides which one a
page gets (host-specific first, then priority; capability, credential, and cooldown gates) and
persists attempt telemetry to `engine/registry/solver_rotation.json`.
`uc-browser::solver_switchboard` applies that decision to a live Chrome through the CDP
`Extensions` domain, unloading every other solver so exactly one runs at a time.

```bash
uc solvers fetch                       # merge the registry, then download store CRXs and pinned artifacts
uc solvers list                        # catalogue, capabilities, credential requirements
uc solvers registry --dry-run          # load, validate, and merge the external registry
uc solvers plan --kind recaptcha --host example.com
uc solvers status
uc solvers activate --port 9222 --solver captcha-helper --host example.com
```

The built-in catalogue is compiled in; `uc-env::registry` also reads the external
[uc-solver-registry](https://github.com/usemanusai/uc-solver-registry) index and merges it over
the built-in records, so an extension can be added, updated, or removed by a pull request there
instead of a rebuild. A registry record replaces a built-in record with the same slug and names
one of three sources: `store`, a Chrome Web Store ID; `artifact`, a direct HTTPS URL with a
pinned SHA-256; or `local`, an unpacked directory with `%USERPROFILE%` and `~` expanded at
resolve time. `uc solvers fetch` merges the registry first, downloads a store CRX or a hosted
artifact, and refuses artifact bytes unless they hash to the pinned digest. The REA capture
suite ships this way from the `rea-v4.4.0` release. The index is re-validated here, and a
registry that is unreachable or invalid is reported while the built-in catalogue stays in
place. `UC_SOLVER_REGISTRY` names the index (an HTTPS URL or a path) and
`UC_SOLVER_REGISTRY_OFFLINE=1` skips the network.

Runtime switching needs Chrome started with `--enable-unsafe-extension-debugging`; without it the
launch-time planner still narrows `--load-extension` to a single solver. The Python dashboard uses
the same catalogue through `engine/kernel/solver_rotation.py` and the same state file.

## Universal BYOK

`uc-core::ai` is the single provider registry: 23 providers (OpenAI, Anthropic, Gemini, OpenRouter,
xAI, Azure OpenAI, Vertex, Bedrock, Groq, Mistral, Cohere, DeepSeek, Together, Fireworks, Perplexity,
Cerebras, SambaNova, Hyperbolic, Novita, Cloudflare Workers AI, Ollama, LM Studio, and a custom
OpenAI-compatible endpoint) across five wire protocols — OpenAI chat, Anthropic messages, Gemini
`generateContent`, Cohere v2 chat, and Bedrock converse. Each entry carries the verified default
model, the endpoint (with `{account_id}`/`{region}`/`{project}`/`{location}`/`{model}`
placeholders), the conventional key/model/base variables, and whether the provider accepts images.

`ByokConfig` resolves one provider from the environment (`UC_AI_PROVIDER`, `UC_AI_API_KEY`,
`UC_AI_BASE_URL`, `UC_AI_MODEL` first, then the provider's own variables), refuses to invent a
configuration when a required account/project/region is missing, and keeps local runtimes out of
auto-detection unless they are selected or have a base URL. `ByokConfig::chain_from_env` returns the
whole configured chain, selected provider first, for fallback. `uc ai providers` prints it; the
Debug impl redacts keys.

**Models are discovered, not assumed.** `uc-core::ai_catalog` asks each configured provider's
listing endpoint (`/models`, Anthropic's `/v1/models`, Gemini's `models`, Cohere's `/v1/models`),
ranks the answer, and writes `engine/registry/ai_models.json` — shared with the Python dashboard
through `engine/utils/ai_models.py`. The ranking is a total order, so the same catalogue always
yields the same winner: non-chat families (embeddings, speech, image generation, moderation,
reranking) are dropped, vision-capable entries come first when the caller needs vision, then the
newest version tuple, then the id. Snapshot suffixes (`0827`, `20240613`) are ignored so a pinned
build cannot outrank its family. Resolution order is explicit model → provider environment override →
fresh catalogue entry → the static default, and the static table is now exactly that: a fallback.
Entries are trusted for six hours; a failed refresh keeps the previous models and records the error
(a 401, say) with the key redacted, and Bedrock — which has no listing endpoint for bearer-token keys
— always resolves from its default. `uc ai models` shows the resolved model and the source for each
provider; `uc ai providers` shows it as a column. Setting `UC_AI_MODEL` (or a provider's own model
variable) still wins over discovery, and `UC_AI_MODEL=auto` is what asks the catalogue to choose.

`uc-integrations::openrouter` keeps OpenRouter's rotation and backoff, then falls back to the BYOK
chain — `chat_json`, `chat_text`, `chat_messages`, and a new `vision()` that takes raw base64 PNG
data — so a BYOK-only setup needs no OpenRouter account. `uc check` and the discovery bridge use the
same path. `uc-env::solvers` writes the resolved provider into the LLM solver's storage document and
patches the bundle (`LLM_BYOK_PATCH`) with the dispatcher that implements all five protocols inside
the extension.

## Design notes

- **No Python interpreter dependency.** Structural entropy parses Python with
  tree-sitter, so `uc entropy` analyses the original project directly.
- **Native numerical stack.** Cholesky/eigen decompositions use `nalgebra`;
  persistence homology, the Hungarian assignment, Mapper, TDA, and Zhang–Shasha
  distance are implemented in-tree, replacing Gudhi/SciPy/scikit-learn/UMAP.
- **Formal verification without Z3.** The Python model built ground equalities
  for every coordinate and asked Z3 for satisfiability; the Rust checker
  evaluates the same conjunction and reports failing step indices, which is the
  information the unsat-core path recovered.
- **Deterministic tests.** RNG-driven engines accept a seed so trajectories,
  bootstrap intervals, and fingerprints are reproducible.
- **Per-profile device identity.** `uc-browser::DeviceFingerprint` persists
  `uc-device-fingerprint.json` in each profile, derives a coherent identity from
  the seed and Chrome major version, applies native CDP overrides before
  navigation, and registers the stealth payload for new documents;
  `UC_FINGERPRINT_*` variables and per-call overrides gate the patches.
- **Statistics stay JSON.** The Python captcha statistics manager persists a
  JSON document with a `.tmp` + atomic replace; the Rust port keeps that format
  instead of introducing a database, so existing `captcha_stats.json` files load
  unchanged.

See [PARITY.md](PARITY.md) for the module-by-module ledger and
[PORT_PLAN.md](PORT_PLAN.md) for the full phased work breakdown (epics, stories,
tasks, acceptance criteria, critical path).
