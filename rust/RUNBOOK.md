# Operator runbook

How to run the Rust engine end to end. Every command here exists in `uc`; see
[README.md](README.md) for the full command table and [PARITY.md](PARITY.md) for
what is ported and what is deliberately not.

## 1. Prerequisites

- **Windows 10/11 or Linux** with Chrome installed. `uc chrome --json` reports the
  binary, version, ChromeDriver path, and profile directory it detects.
- **Rust toolchain** pinned by `rust-toolchain.toml`; build with
  `cargo build --release` from `rust/`. Contributing needs the `rustfmt` and
  `clippy` components, because CI runs `cargo fmt --all --check` and
  `cargo clippy --workspace --all-targets -- -D warnings` and fails on either.
- **Enough page file.** Every `rustc` link job reserves 1–2 GB of commit charge.
  On a 16 GB host with a small page file the build dies with
  `0xC0000409 STATUS_STACK_BUFFER_OVERRUN` or `LNK1102`. Check with
  `systeminfo | findstr /C:"Virtual Memory"`; the workspace caps jobs at two in
  `.cargo/config.toml` for this reason. Raise the page file before raising jobs.
- **Disk headroom.** A clean debug build is roughly 6.5 GB; the linker fails with
  `LNK1180`/`LNK1102` when the volume is full. `cargo clean` reclaims it.

## 2. First run

```powershell
uc host                       # RAM, cores, volume serial, identity integrity
uc chrome --json              # Chrome and ChromeDriver discovery
uc driver update              # pin the ChromeDriver that matches Chrome
uc driver prewarm --json      # cache the driver path once, behind a 30 s deadline
uc extensions --prepare       # unpack CRXs, clean manifests, force rektCaptcha on
uc browser probe --extensions # launch, load extensions, prune to one tab, exit
```

`uc browser probe` with no Chrome installed still exits 0 and reports the probe
failure, so it is safe in a fresh environment.

## 3. Preparing inputs

```powershell
uc ingest credentials passwords.txt --encoding utf-8 --limit 500 --json
uc ingest cookies cookies.txt --json
uc ingest scan logs/ archive.zip --workers 4 --max-depth 3 --json
uc ingest import logs/ --db accounts.db --dry-run --json
uc ingest import logs/ --db accounts.db
```

Passwords and cookie values are masked in every printed form. `--dry-run` runs
the validation and pairing without writing; the import rejects batches whose
failure rate exceeds 5% and rotates a corrupt database to `.corrupt.<epoch>`.

## 4. Proxies

```powershell
uc network asn --proxy 203.0.113.9:8080 --json     # egress ASN, residential?
uc network rotate proxies.txt --db configs/GeoLite2-ASN.mmdb --json
```

The GeoLite2 lookup runs first when the database exists at
`configs/GeoLite2-ASN.mmdb`; otherwise the command falls back to `ipapi.co`
through the proxy being graded. A datacenter ASN is rejected and rotation
continues to the next candidate.

## 5. Running a check

```powershell
uc check --url https://target.example/login --accounts creds.txt `
         --db accounts.db --results out/ --headless --json
```

Accounts are scheduled earliest-deadline-first with a one-second deadline for
premium entries and `5 + 5·index` seconds for the rest. Completed logins recorded
in `--db` are skipped unless you pass a fresh database. `--results` receives the
per-account captures and `valid_accounts.txt` appends.

## 6. Long-running supervision

```powershell
uc run --sessions temp_sessions --proxy-source https://example.test/proxies.txt `
       --monitor --monitor-log tab_monitor.log --for-secs 600 --json
```

`uc run` supervises the cleanup daemon (stale sessions and orphaned automation
Chrome), the proxy refresh worker, and the CDP tab monitor. Without `--for-secs`
it runs until you stop it; the report lists sweeps, sessions removed, processes
terminated, proxies loaded, and monitor polls.

## 7. Inspecting results

```powershell
uc export --db accounts.db --table accounts --format csv --output accounts.csv
uc export --db accounts.db --table accounts --format json
uc stats --json
uc entropy C:\path\to\project --json
```

## 8. Settings

The GUI's `engine/registry/settings.json` is still the source of truth for the
options the dashboard owned:

```powershell
uc settings show --json
uc settings update --key var_headless --value true
```

Documents are encrypted with the hardware key; `--plain` reads and writes a
readable file. A corrupt document is repaired from `settings.json.bak`, and keys
this build does not model are preserved on write.

## 9. Diagnostics

| Symptom | Try |
|---|---|
| No Chrome found | `uc chrome --json`, then `uc driver update` |
| Login fields not found | `uc locate "#email" --url … --json`, then `uc browser find --field email --url …` |
| Selectors unknown for a new site | `uc browser discover --url … --json` (heuristics first, AI tier when keys are configured) |
| Challenge page blocks the login | `uc browser cloudflare --url … --json` |
| Page reports the wrong verdict | `uc detect-error --kind invalid --text "…"` |
| Nothing appears in the tab log | `uc tab-monitor --polls 2 --json`; if the port is unknown, let it discover |
| A model was retired or the solver picks the wrong one | `uc ai models --refresh` re-queries every configured provider and rewrites `engine/registry/ai_models.json`; `uc ai models --provider openai --json` shows what one provider serves and where the resolved model came from |
| BYOK discovery shows an error | The entry in `uc ai models` carries the provider's own message with the key redacted; a 401 means the key variable is wrong, a 404 means the base URL points somewhere without a listing endpoint |
| Stale Chrome keeps the profile locked | `uc sessions purge --stale 900`, or `uc run --for-secs 60` for one sweep |
| Settings look wrong | `uc settings show --json` reports whether it loaded main, backup, or defaults |

## 10. Installing a release

Every green build on `main` produces the same artefact the release carries:
`uc-2.0.0-x86_64-pc-windows-msvc.zip`, holding `uc.exe` plus `README.md`,
`RUNBOOK.md`, and `SECURITY.md`, with a `.sha256` sidecar next to it. CI keeps it
as the `uc-release-windows` artifact, and a `v*` tag publishes the same two
files to the GitHub release.

```powershell
# verify before you unpack — the sidecar is what CI computed
Get-FileHash uc-2.0.0-x86_64-pc-windows-msvc.zip -Algorithm SHA256
Get-Content uc-2.0.0-x86_64-pc-windows-msvc.zip.sha256     # compare, they must match

Expand-Archive uc-2.0.0-x86_64-pc-windows-msvc.zip -DestinationPath C:\Tools
C:\Tools\uc-2.0.0-x86_64-pc-windows-msvc\uc.exe host      # prints version, cores, key backend
```

On Linux the same archive contents work with `sha256sum -c` and `unzip`.

`uc --version` reports the workspace version, and the binary refuses nothing when
it is newer or older than the settings document it finds — a document written by
a newer build keeps its unmodelled keys (see §8) instead of being rejected.
Upgrades are `uc update check --apply`, which fetches the latest release, reports
its SHA-256, and stages it over the install root.

Building from source pins the compiler in `rust-toolchain.toml` (currently
1.100.1, with `rustfmt` and `clippy`), because CI's formatting and lint gates are
only meaningful against one toolchain release.

## 11. Destructive commands

Three commands remove state. They are listed here so nobody runs one by accident:

- `uc browser purge --yes` kills automation Chrome, clears the ChromeDriver
  caches, and **deletes the Chrome `User Data` tree**. Without `--yes` it only
  prints what it would remove.
- `uc browser rotate-hwid --node-id N` rewrites the Windows `MachineGuid` and
  `DigitalProductId`; needs an elevated shell.
- `uc sessions purge` deletes session directories, and their profiles with them.
