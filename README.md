# UC — undetected credential validator

> A Rust engine and composable `uc` command line for multi-account credential
> validation against bot-protected login forms, with CDP-driven Chrome control,
> one-at-a-time CAPTCHA solver rotation, and a formal action verifier.

UC was a Python project wrapped in a Tkinter dashboard. The engine now lives in
`rust/` as a workspace of twelve crates behind a single binary, and the dashboard
is retired: every control it hosted has a command ([MIGRATION.md](rust/MIGRATION.md)).
The Python modules stay in the tree as the behavioural reference and as the
oracle the Rust tests are written against.

---

## At a glance

| | |
|---|---|
| **Version** | 2.0.0 (`rust/Cargo.toml`) |
| **Binary** | `uc` (Windows: `uc.exe`), built from `uc-cli` |
| **Toolchain** | Rust 1.100.1, pinned in `rust/rust-toolchain.toml` |
| **Platform** | Windows 10/11 x64 is the primary target; the workspace builds and tests on Linux |
| **Ported surface** | 18,914 of 37,281 Python lines (50.7%), or 83.3% of the 22,701 lines outside the 14,580-line Tkinter monolith |
| **Rust tests** | 506 (`cargo test --workspace`) |
| **Reference tests** | 81 (pytest over `tests/`) |
| **Chrome** | 120+; the engine attaches over DevTools and does not require chromedriver for launch |

Out of scope, by directive: the Tkinter dashboard (`validator_pro_v2.py`,
`main_interface.py`), Selenium/undetected-chromedriver driver shims, and the
scripts that were never part of the engine. [PARITY.md](rust/PARITY.md) accounts
for every Python file, ported or not.

---

## What it does

| Area | Capability |
|---|---|
| **Browser kernel** | Launches physical Chrome with a randomized remote-debugging port, attaches over CDP, prunes duplicate tabs, sweeps zombies between retries, and unlocks stale profile singletons |
| **Login checks** | Per-account runs with selector fallback, human typing rhythm, rule hooks, result classification into `valid.txt` / `custom.txt` / diagnostics, and resumable `accounts.db` state |
| **Selector resolution** | 510-entry heuristic corpus (212 email, 124 password, 119 submit, 55 next), explicit-override tier, and AI discovery over the accessibility tree with an HTML fallback |
| **Stealth** | Parametric Bézier cursor paths, fBm-modulated typing, Gaussian-copula network fingerprint parameters, Win32 `SendInput` injection, Cloudflare Turnstile click-through |
| **CAPTCHA** | Eight Chrome Web Store solvers under a single-at-a-time rotation with cooldown gates, plus provider APIs (2Captcha, CapSolver, AntiCaptcha), the OCR Claude proxy bridge, and a local BYOK vision path |
| **AI** | 23-provider BYOK registry over five wire protocols, OpenRouter key rotation with backoff, and live model discovery so `auto` resolves to what a provider serves today |
| **Verification** | Formal checks over action sequences — coordinate bounds, click cooldowns, navigation order, text budgets, field-tag match — with failing step indices |
| **Computation** | Structural entropy scan, persistence homology and Mapper, fractional-Langevin motion, EDF scheduling, M/G/1 queue modelling, vector clocks, Argon2id/AES-GCM crypto |
| **Data** | Stealer-log ingestion with cookie pairing and a 5% rejection gate, SQLite export to CSV/JSON, native ↔ `.loli` ↔ `.svb` ↔ `.opk` conversion |
| **Operations** | Cleanup daemon, proxy list refresh, CDP tab monitor, Telegram notifications, solver statistics, self-update from GitHub releases |

---

## Install

### Release archive

Tagged releases publish `uc-2.0.0-x86_64-pc-windows-msvc.zip` with a `.sha256`
sidecar; ordinary builds leave the same archive as a CI artifact
(`uc-release-windows`). Verify before unpacking, then put `uc.exe` on `PATH`.

```powershell
Get-FileHash .\uc-2.0.0-x86_64-pc-windows-msvc.zip -Algorithm SHA256
# compare with the .sha256 sidecar
Expand-Archive .\uc-2.0.0-x86_64-pc-windows-msvc.zip -DestinationPath C:\Tools\uc
C:\Tools\uc\uc.exe --version
```

`uc update check --apply` performs the same download and unpack from a running
binary.

### From source

```bash
git clone https://github.com/usemanusai/UC-2.git
cd UC-2/rust
cargo build --release -p uc-cli
./target/release/uc --help
```

The workspace pins `1.100.1` and caps cargo at two jobs
(`.cargo/config.toml`). Both are deliberate: release `rustc` jobs reserve 1–2 GB
of commit charge each, and the stock job count exhausts pageable memory on a
16 GB Windows host (`STATUS_STACK_BUFFER_OVERRUN`, "paging file is too small").

---

## Quick start

```bash
uc config --json                      # effective settings: defaults plus engine/registry/settings.json
uc chrome --json                      # Chrome, ChromeDriver, versions, profile directory
uc host                               # RAM, cores, volume serial, key backend

uc check --url https://app.example/login \
         --accounts creds.txt \
         --valid-link dashboard \
         --results results/
```

`creds.txt` holds `login:password` lines. `uc check` writes `valid.txt`,
`custom.txt`, and per-account diagnostics into the results directory, and
`--db accounts.db` makes a run resumable.

Selector discovery and validation before a full run:

```bash
uc discover https://app.example/login --json            # accessibility tree, then HTML fallback
uc browser find --field email --url https://app.example/login
cat > actions.json <<'JSON'
[
  {"type": "click", "x": 100, "y": 120, "width": 300, "height": 40, "timestamp": 0},
  {"type": "type",  "x": 100, "y": 200, "width": 300, "height": 40, "timestamp": 150, "text": "secret"},
  {"type": "submit","x": 100, "y": 260, "width": 120, "height": 40, "timestamp": 300}
]
JSON
uc verify actions.json                 # exits 2 when the sequence is UNSAT
```

---

## Command reference

`uc --help` lists every surface; these tables are the same set grouped by job.
Every command speaks `--json` where a machine-readable answer is useful.

### Diagnostics and configuration

| Command | Purpose |
|---|---|
| `uc config [--path FILE] [--json]` | Effective configuration and where each value came from |
| `uc settings show [--path FILE] [--plain] [--json]` | The settings document, its origin (main, backup, defaults), and unmodelled keys |
| `uc settings update --key var_headless --value true` | Change one key, preserving every key this build does not model |
| `uc chrome [--headless] [--debug-port N] [--json]` | Chrome/ChromeDriver discovery, versions, profile directory |
| `uc host` | RAM, cores, volume serial, identity integrity, key backend |
| `uc stats [--path FILE] [--json] [--reset]` | CAPTCHA solver counters (replaces the dashboard panel) |
| `uc heuristics [--field email]` | Corpus census and candidate resolution order |

### Validation and page automation

| Command | Purpose |
|---|---|
| `uc check --url … --accounts …` | Run the login sequence per account; `--valid-link`, `--db`, `--limit`, `--headed`, `--json` |
| `uc locate <selector> --url … [--text needle]` | Resolve a selector across frames with render-time honeypot checks |
| `uc rules run rule.json --url …` | Execute workflow rule actions or lifecycle hooks against a live page |
| `uc browser probe [--headed] [--url …] [--extensions]` | Launch, report DevTools state, prune to one tab, exit |
| `uc browser eval "<js>" [--url …] [--await]` | Attach over CDP and print the evaluated result |
| `uc browser find --field email [--url …]` | Resolve a login field with the heuristic corpus |
| `uc browser type --selector "#q" --text "…"` | Type with persona WPM, fBm jitter, and typo corrections |
| `uc browser click --selector "#b"` | Bézier cursor path with misclick and correction, then click |
| `uc browser detect-error --kind invalid [--url …]` | Match an error category against live page text |
| `uc detect-error --kind captcha --text "…"` | Offline detection over supplied text; returns the settings patch |

### Verification and analysis

| Command | Purpose |
|---|---|
| `uc verify actions.json [--width N] [--height N]` | Formal action-sequence verification; exit 2 on UNSAT |
| `uc tda points.json` | Vietoris–Rips persistence summary for a point cloud |
| `uc entropy <project-root> [--json]` | AICC, CDE, graph/Laplacian energy, coupling scores, refactoring verdict |
| `uc fingerprint [--seed N]` | Gaussian-copula behavioural fingerprint |
| `uc persona [--seed N] [--hour H]` | Circadian persona: keystroke, mouse, latency parameters |
| `uc crypto encrypt\|decrypt\|derive` | AES-256-GCM envelope and Argon2id derivation |

### Selector and model discovery

| Command | Purpose |
|---|---|
| `uc discover <url> [--html-only] [--no-cache] [--headed]` | AI selector discovery, cached in `discovery_cache` |
| `uc browser discover --url …` | Heuristic-first discovery on a live DOM, AI tier when configured |
| `uc ai json\|text\|persona <prompt>` | Chat call with key rotation and JSON enforcement |
| `uc ai providers [--refresh]` | The 23-provider BYOK registry and the resolved fallback chain |
| `uc ai models [--provider ID] [--refresh]` | Live model discovery: what each provider serves and what `auto` resolves to |

### CAPTCHA and solvers

| Command | Purpose |
|---|---|
| `uc solvers list\|status\|plan\|record\|reset` | Catalogue, rotation state, cooldowns, attempt telemetry |
| `uc solvers fetch` | Download the eight solver CRXs, verified against `verified_contents` |
| `uc solvers activate --port 9222 --solver captcha-helper` | Activate exactly one solver in a running Chrome |
| `uc captcha solve --task-type … [--params p.json]` | Create and poll a provider task |
| `uc captcha health [--url …]` | Claude proxy health probe and resulting solver config |

### Browser kernel and stealth

| Command | Purpose |
|---|---|
| `uc browser stealth [--url …] [--languages …]` | Apply fingerprint-hardening patches and report what the page sees |
| `uc browser hid [--x N --y N] [--click left] [--text …]` | Win32 `SendInput` injection (Windows only) |
| `uc browser cloudflare [--url …] [--attempts N]` | Detect and click through a Turnstile or interstitial challenge |
| `uc network params [--seed N]` | Spoofed TLS/TCP/HTTP2 parameters and JA4 cipher order |
| `uc network cookies cookies.json [--url …]` | Inject a cookie array into a fresh session over CDP |
| `uc extension-config --port N` | Post-launch pass writing each extension's `chrome.storage.local` defaults |

### Sessions, extensions and profiles

| Command | Purpose |
|---|---|
| `uc sessions create\|list\|cleanup\|purge\|isolate` | Isolated session registry: ports, profile directories, stale cleanup |
| `uc extensions [--root …] [--prepare] [--json]` | Unpacked directories, Chrome IDs, the `--load-extension` argument |
| `uc browser reinstall-portable --dir PATH` | Wipe fingerprint-bearing state, keep configuration |
| `uc browser purge --yes` | Kill automation Chrome, drop driver caches, delete user data (refuses without `--yes`) |
| `uc browser rotate-hwid` | Rotate Windows `MachineGuid`/`DigitalProductId` behind the vector-clock guard (needs admin) |

### Data: ingestion, conversion, export

| Command | Purpose |
|---|---|
| `uc ingest credentials FILE [--limit N]` | Logins with masked password lengths |
| `uc ingest cookies FILE` | Netscape, JSON, or SQLite jars with values redacted |
| `uc ingest scan PATH … [--workers N] [--max-depth N]` | Folders, files, and ZIPs; pairs credentials with same-directory cookies |
| `uc ingest import PATH … --db accounts.db [--dry-run]` | Validate (5% rejection), encrypt archive records, write accounts |
| `uc convert cfg.loli --to native` | native ↔ `.loli` ↔ `.svb` ↔ `.opk` |
| `uc export --db FILE --table NAME --format csv\|json` | Export a table |
| `uc export-csv results.sqlite hits out.csv` | CSV with the reference exporter's byte format |

### Proxies, daemons and maintenance

| Command | Purpose |
|---|---|
| `uc proxy proxies.txt --mode rotating` | Validate and rotate a proxy list (`host:port`, `host:port:user:pass`, `socks5://…`) |
| `uc network asn --proxy HOST:PORT` | Grade a proxy's egress ASN locally (GeoLite2), then on-line |
| `uc network rotate FILE` | Pick a residential proxy, rotating over datacenter entries |
| `uc run [--sessions DIR] [--proxy-source URL] [--monitor] [--for-secs N]` | Supervise cleanup, proxy refresh, and the tab monitor |
| `uc tab-monitor [--port N] [--polls N] [--interval-ms N]` | Log Chrome's open tabs every half second |
| `uc notify message\|photo` | Telegram delivery; token and chat fall back to settings or `TELEGRAM_BOT_TOKEN` / `TELEGRAM_CHAT_ID` |
| `uc driver update\|prewarm` | Pin the chromedriver matching the installed Chrome; cache its path |
| `uc update check [--apply]` | GitHub release check, optional download and unpack |

---

## Architecture

```
rust/
├── crates/
│   ├── uc-cli/          the `uc` binary: argument surface, JSON reporting, wiring
│   ├── uc-core/         config, event bus, SQLite pool, proxy rotation and refresh,
│   │                    cleanup daemon, discovery schema, secure buffers, AI registry
│   │                    and model catalogue
│   ├── uc-math/         entropy, TDA, verification, Langevin motion, scheduling,
│   │                    vector clocks, Argon2id/AES crypto, organic baselines
│   ├── uc-kernel/       the 510-selector heuristic corpus and its resolver/detector
│   ├── uc-converters/   native ↔ .loli ↔ .svb ↔ .opk, KEYSELECT/KEYCHECK/PARSE mapping
│   ├── uc-reporting/    CSV/JSON export, CAPTCHA statistics, Telegram composition
│   ├── uc-personas/     circadian behavioural personas
│   ├── uc-env/          Chrome and driver discovery, settings, overlays, solver catalogue
│   ├── uc-captcha/      provider clients, dispatcher, Claude proxy bridge, rotation
│   ├── uc-browser/      launch kernel, CDP session, interaction, sessions, stealth,
│   │                    profile seeding, tab monitor, solver switchboard
│   ├── uc-integrations/ OpenRouter and BYOK chat, the discovery pipeline
│   └── uc-fuzz/         deterministic mutation harnesses shared with the test suite
├── scripts/             cli-smoke.sh, package-release.sh
├── crates/*/examples/   entropy, persistence, CSV, and message benchmarks
└── fuzz/                libFuzzer targets (nightly, outside the workspace)
```

| Python source | Rust crate |
|---|---|
| `engine/core/*` | `uc-core` |
| `engine/kernel/secure_string.py` | `uc-core::secure_string` |
| `engine/kernel/math_engine/*` | `uc-math` |
| `engine/kernel/heuristics.py` | `uc-kernel` |
| `engine/converters/config_converter.py` | `uc-converters` |
| `engine/reporting/*`, `engine/registry/captcha_stats.py` | `uc-reporting` |
| `engine/personas/*` | `uc-personas` |
| `locator.py`, `engine/utils/*` | `uc-env` |
| `ai_captcha/*` | `uc-captcha` |
| `browser_factory.py`, `human_jitter.py`, `session_isolation.py`, `network_stealth.py`, `tab_monitor.py`, `browser_reinstaller.py` | `uc-browser` |
| `engine/core/discovery_bridge.py`, `discovery_squad/`, `agent-browser/` | `uc-integrations::discovery` |
| `validator_pro_v2.py`, `main_interface.py` | not ported — dashboard surface |

---

## State and configuration files

| Path | Contents |
|---|---|
| `engine/registry/settings.json` (+ `.bak`) | Settings document: AES-GCM encrypted, DPAPI/safe-storage backed, atomic `.tmp` replace. Keys this build does not model are preserved on write |
| `engine/registry/ai_models.json` | Discovered model catalogue, six-hour TTL, `.bak` rotation |
| `engine/registry/solver_rotation.json` | Solver rotation state, attempt history, cooldowns |
| `engine/registry/discovery_results.db` | `discovery_cache(url PRIMARY KEY, result_json, created_at)` |
| `engine/registry/captcha_stats.json` | CAPTCHA counters, same JSON format as the dashboard |
| `accounts.db` | Accounts table written by `uc ingest import`, read by `uc check` |

Paths default to the project tree and can be redirected with `--path`, `--db`,
or `--root` on the relevant command.

---

## Documentation

| Document | Covers |
|---|---|
| [rust/RUNBOOK.md](rust/RUNBOOK.md) | Operator walkthrough: prerequisites, first run, inputs, proxies, supervision, results, settings, diagnostics, release install, destructive commands |
| [rust/MIGRATION.md](rust/MIGRATION.md) | Every dashboard control mapped to a command, and where behaviour deliberately differs |
| [rust/PARITY.md](rust/PARITY.md) | Port ledger: module-by-module status, test counts, deviations |
| [rust/PORT_PLAN.md](rust/PORT_PLAN.md) | Phased work breakdown, epics through acceptance criteria |
| [rust/SECURITY.md](rust/SECURITY.md) | What is masked, what is encrypted, filesystem and network boundaries, residual gaps |
| [rust/README.md](rust/README.md) | Workspace-level build, command details, BYOK and solver internals |
| [rust/fuzz/README.md](rust/fuzz/README.md) | libFuzzer targets and how to run them |

---

## Development

```bash
cd rust
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
bash scripts/cli-smoke.sh ./target/debug/uc      # 25 Chrome-free commands, ~15 s
```

CI (`.github/workflows/rust.yml`) runs the lint and test jobs on Ubuntu and
Windows, then packages the release binary. Browser integration tests skip when
Chrome is absent, so runners without it stay green. `release.yml` publishes the
archive and checksum when a `v*` tag is pushed.

`scripts/cli-smoke.sh` drives the binary the way an operator does — convert a
config, verify an action sequence, import and export credentials, list solvers
and providers — in a temporary workspace, printing a pass/fail line each. Paths
are handed over in Windows form when `cygpath` exists, because a native Windows
binary does not resolve a POSIX path.

Fuzzing needs nightly and an explicit run:

```bash
cd rust && cargo +nightly fuzz run config_converter
```

Benchmarks are plain examples, so `cargo test` compiles them:
`entropy_bench`, `persistence_bench`, `csv_bench`, `message_bench`.

**Mandate.** Zero software cost, self-hosted first: no paid service and no
cloud-only feature. Dependencies are judged against `requirements.txt` and the
Rust manifest rather than added casually.

---

## The Python reference

The Python tree remains as the specification the Rust tests are written
against — every numerical and structural contract in `PARITY.md` was taken from
it. It is not the product: `validator_pro_v2.py` still opens the Tkinter
dashboard if its dependencies are installed, but that surface is unsupported and
frozen.

Running the reference suites (Python 3.12+; verified on 3.14):

```bash
python -m pip install numpy scipy scikit-learn z3-solver pytest cryptography \
    argon2-cffi psutil pywin32 httpx undetected-chromedriver setuptools
python -m pytest tests -q
```

81 tests cover the math engines, the config converter, both discovery bridges,
the browser factory, the cleaner, the locator, the proxy worker, and the legacy
launcher. `test_persistence_homology` only exercises a stub when `gudhi` is
missing, and `gudhi` has no wheel for current CPython, so that assertion is
satisfied by the fallback rather than the real complex; the Rust side computes
Vietoris–Rips persistence, Hungarian Wasserstein, and Mapper natively.

---

## Deliberate deviations

Each is recorded with its rationale in [PARITY.md](rust/PARITY.md):

- Clicks and typing go through CDP and Win32 `SendInput` instead of `pyautogui`/Selenium.
- Frames are addressed by path, not by mutating driver state.
- The Z3 model became a direct constraint evaluation that reports failing step indices.
- Screenshot failures are reported instead of silently substituted.
- Ingested archive records stay flagged and encrypted rather than being written in the clear.
- Unknown settings keys are preserved instead of dropped.
- `taskkill chrome` is not used outside automation-scoped and profile-scoped kills.
- `version_main` driver self-healing is absent: the launch path never uses chromedriver.
- The BYOK registry and live model discovery are Rust additions with no Python counterpart.

---

## Security

- API keys and passwords are redacted in logs, JSON output, and `Debug` impls; ingestion reports logins and masked password lengths only.
- Settings and archive records are encrypted (AES-256-GCM) behind DPAPI or a locked key map; Argon2id derives keys from hardware-bound material.
- Browser data stays in per-session profile directories; `uc browser purge` refuses to run without `--yes`.
- Cookies and credential values are never printed by `uc ingest`.
- Details and residual gaps: [rust/SECURITY.md](rust/SECURITY.md).

---

## Requirements and known limitations

- **Windows 10/11 x64** for the full surface: HWID rotation, `SendInput`, registry and DPAPI paths are Windows-specific. Linux builds run the portable subset and pass the test suite.
- **Google Chrome 120+** installed at a standard path; `uc chrome` reports what was found.
- **RAM**: 4 GB minimum, 8 GB recommended; each Chrome instance uses roughly 300 MB.
- **Invisible reCAPTCHA** can still fail on sites that detect automation.
- **Cloudflare**: the turnstile click-through handles interstitials, not every managed challenge.
- **Solver switching** needs Chrome launched with `--enable-unsafe-extension-debugging`; without it the launch-time planner still narrows `--load-extension` to one solver.
- **Live model discovery** trusts a six-hour cache; a provider that changes its listing endpoint falls back to the static default with the error recorded.

---

## License

Private repository — all rights reserved.
