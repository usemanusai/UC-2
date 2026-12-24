//! Command-line entry point for the Rust UC validator.
//!
//! Replaces the Tkinter dashboard with composable commands. Every command is a
//! thin façade over the ported engine crates; no behaviour lives here that the
//! modules do not already own.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{bail, Context, Result};
use clap::{Args, Parser, Subcommand};
use rand::SeedableRng;
use tracing::info;

use uc_browser::account::{
    record_verdict, run_account_check, Account, CheckReport, CheckSettings, NoDiscovery, NoHooks,
    ResultSink, SelectorSet, Verdict,
};
use uc_browser::locators::{ensure_session, safe_find, text_in_all_frames};
use uc_browser::orchestrator::{
    run_account_checks, AccountRunner, OrchestrationSettings, ProgressReporter, RunControl,
    ScheduledAccount,
};
use uc_browser::rules::{execute_rule_actions, trigger_lifecycle_hook, RuleAi, RuleContext};
use uc_browser::solver_switchboard::SolverSwitchboard;
use uc_browser::{launch, launch_with_retries, CdpSession, LaunchOptions, RetryPolicy};
use uc_captcha::dispatcher::CaptchaDispatcher;
use uc_captcha::proxy_bridge::{build_proxy_config, is_proxy_healthy_at, proxy_defaults};
use uc_captcha::solver_rotation::{now_ms, SolverRotation};
use uc_converters::{
    from_opk_bytes, parse_loli_or_svb, parse_native, serialize_loli, serialize_native,
    serialize_opk, serialize_svb, ConfigFormat, ConversionPayload,
};
use uc_core::config::{get_config, AppConfig};
use uc_core::ingestion::cookies::{Cookie, CookieFileDetector};
use uc_core::ingestion::credentials::{mask_password, CredentialFileDetector, CredentialPair};
use uc_core::ingestion::pipeline::{
    populate_db_from_log_scan_batch, setup_database, IngestionPipeline, ScannedRecord,
};
use uc_core::ingestion::scanner::{
    scan_sources_parallel, ScanCallbacks, ScanDelta, ScanHit, ScanOptions,
};
use uc_core::proxy::{validate_proxy, ProxyRotator, RotationMode};
use uc_env::driver_updater::ChromeDriverUpdater;
use uc_env::solvers as solver_catalogue;
use uc_env::{chrome_major_version, chrome_user_data_dir, prewarm_chromedriver, DriverConfig};
use uc_integrations::discovery::agent_browser::{AgentBrowserRunner, CaptureOptions};
use uc_integrations::discovery::ask::AiSettings;
use uc_integrations::discovery::cache::{default_cache_path, DiscoveryCache};
use uc_integrations::discovery::DiscoveryManager;
use uc_integrations::openrouter::{mask_key, OpenRouterClient, OpenRouterIntegration};
use uc_kernel::heuristics::{
    corpus_counts, error_patterns_for, selectors_for, ErrorKind, FieldKind, HeuristicDetector,
    HeuristicFinder, Probe, ProbedElement,
};
use uc_kernel::KernelError;
use uc_math::crypto::{decrypt_string, derive_key_argon2id, encrypt_string};
use uc_math::entropy::{
    load_telemetry_distributions, synthesize_behavioral_fingerprint, CalibrationMode,
    StructuralEntropyMonitor,
};
use uc_math::tda::{compute_persistence_homology, diagram_summary};
use uc_math::verification::{ActionVerifier, UiAction};
use uc_personas::StealthPersonaGenerator;
use uc_reporting::delivery::{truncate_message, TelegramClient, TelegramTransport};
use uc_reporting::{
    export_table_to_csv, global_stats, read_table_rows, render_summary, rows_to_json,
    CaptchaStatsManager,
};

/// UC validator command line.
#[derive(Debug, Parser)]
#[command(
    name = "uc",
    about = "UC — undetected credential validator (Rust engine)",
    version
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

// `Check` carries the whole login-form surface (selectors, links, pacing) and so
// is much larger than the other variants. The enum is built by clap and matched
// once at startup, never stored in a collection, so the size difference costs
// nothing worth the indirection a box would add.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Subcommand)]
enum Command {
    /// Print the effective configuration (defaults plus an optional settings file).
    Config {
        /// Settings JSON or key=value file.
        #[arg(long)]
        path: Option<PathBuf>,
        /// Emit JSON instead of a table.
        #[arg(long)]
        json: bool,
    },
    /// Inspect the heuristic selector corpus.
    Heuristics {
        /// Field role whose candidate order should be printed.
        #[arg(long)]
        field: Option<String>,
    },
    /// Detect an error category in already-extracted page text.
    DetectError {
        /// `invalid` or `captcha`.
        #[arg(long)]
        kind: String,
        /// Text to scan (multilingual patterns).
        #[arg(long)]
        text: String,
    },
    /// Structural entropy scan of a Python project.
    Entropy {
        /// Project root.
        path: PathBuf,
        /// Emit JSON.
        #[arg(long)]
        json: bool,
    },
    /// Formal verification of a UI action sequence.
    Verify {
        /// JSON array of actions.
        actions: PathBuf,
        /// Viewport width.
        #[arg(long, default_value_t = 1920)]
        width: i64,
        /// Viewport height.
        #[arg(long, default_value_t = 1080)]
        height: i64,
    },
    /// Persistence homology summary for a 2-D point cloud.
    Tda {
        /// JSON array of points.
        points: PathBuf,
        /// Maximum Rips edge length.
        #[arg(long, default_value_t = 1000.0)]
        max_edge_length: f64,
    },
    /// Synthesise a Gaussian-copula behavioural fingerprint.
    Fingerprint {
        /// Seed for reproducible output.
        #[arg(long)]
        seed: Option<u64>,
    },
    /// Encrypt or decrypt a value with the hardware-bound key.
    Crypto {
        #[command(subcommand)]
        action: CryptoAction,
    },
    /// Validate a proxy list file.
    Proxy {
        /// File containing proxies (comments and blanks allowed).
        path: PathBuf,
        /// Rotation mode used for selection.
        #[arg(long, default_value = "static")]
        mode: String,
    },
    /// Report host capability and security backend status.
    Host,
    /// Supervise the background services: cleanup, proxy refresh, tab monitor.
    Run(RunArgs),
    /// CAPTCHA solver statistics (replaces the Tkinter dashboard).
    Stats {
        /// Statistics document; defaults to the per-user data directory.
        #[arg(long)]
        path: Option<PathBuf>,
        /// Emit the raw JSON document.
        #[arg(long)]
        json: bool,
        /// Zero every counter before reporting.
        #[arg(long)]
        reset: bool,
    },
    /// Export a SQLite table to CSV.
    ExportCsv {
        /// SQLite database file.
        db: PathBuf,
        /// Table to export (validated identifier).
        table: String,
        /// Destination CSV path.
        output: PathBuf,
    },
    /// Read or update the GUI settings document.
    Settings {
        #[command(subcommand)]
        action: SettingsAction,
    },
    /// Export a SQLite table as CSV or JSON.
    Export {
        /// SQLite database file.
        #[arg(long, default_value = "accounts.db")]
        db: PathBuf,
        /// Table to export (validated identifier).
        #[arg(long, default_value = "accounts")]
        table: String,
        /// Output format: csv or json.
        #[arg(long, default_value = "csv")]
        format: String,
        /// Destination file; prints JSON to stdout when omitted.
        #[arg(long)]
        output: Option<PathBuf>,
        /// Emit a JSON summary of the export.
        #[arg(long)]
        json: bool,
    },
    /// Synthesise a stealth persona.
    Persona {
        /// Seed for reproducible output.
        #[arg(long)]
        seed: Option<u64>,
        /// Local hour (0-23) driving circadian alertness; defaults to now.
        #[arg(long)]
        hour: Option<u32>,
        /// Personality id from the catalogue; see --list.
        #[arg(long)]
        personality: Option<String>,
        /// List the personality catalogue instead of generating one.
        #[arg(long)]
        list: bool,
        /// Emit JSON instead of a summary.
        #[arg(long)]
        json: bool,
    },
    /// Network fingerprint parameters and cookie warm-up.
    Network {
        #[command(subcommand)]
        action: NetworkAction,
    },
    /// Isolated session registry.
    Sessions {
        #[command(subcommand)]
        action: SessionsAction,
    },
    /// Inspect unpacked Chrome extensions and the IDs Chrome assigns them.
    Extensions {
        /// Project root holding `_ext_unpacked` and `chrome_extensions`.
        #[arg(long)]
        root: Option<PathBuf>,
        /// Extension preparation flags.
        #[command(flatten)]
        prepare: ExtensionPrepareArgs,
        /// Emit JSON.
        #[arg(long)]
        json: bool,
    },
    /// Discover login selectors for a page with the AI pipeline.
    Discover {
        /// Login page URL.
        url: String,
        /// Settings file with keys, model, and Claude proxy configuration.
        #[arg(long)]
        config: Option<PathBuf>,
        /// Comma-separated API keys; overrides the settings file.
        #[arg(long)]
        keys: Option<String>,
        /// Model override.
        #[arg(long)]
        model: Option<String>,
        /// Skip the accessibility capture and use the HTML fallback.
        #[arg(long)]
        html_only: bool,
        /// Keep the browser window visible during capture.
        #[arg(long)]
        headed: bool,
        /// Skip the SQLite result cache.
        #[arg(long)]
        no_cache: bool,
        /// Project root for extension discovery and the default cache path.
        #[arg(long)]
        root: Option<PathBuf>,
        /// Emit the validated result as JSON.
        #[arg(long)]
        json: bool,
    },
    /// AI integration calls through OpenRouter.
    Ai {
        #[command(subcommand)]
        action: AiAction,
    },
    /// Configure extension storage on a running Chrome (post-launch pass).
    ExtensionConfig {
        /// Chrome debugging port of the running instance.
        #[arg(long)]
        port: u16,
        /// Project root holding the extension directories.
        #[arg(long)]
        root: Option<PathBuf>,
        /// Seconds to wait for extension targets.
        #[arg(long, default_value_t = 20)]
        timeout: u64,
        /// Emit JSON.
        #[arg(long)]
        json: bool,
    },
    /// Chrome process kernel diagnostics.
    Browser {
        #[command(subcommand)]
        action: BrowserAction,
    },
    /// Watch Chrome's DevTools endpoint and log the open tabs (CDP tab monitor).
    TabMonitor {
        /// Log file; defaults to tab_monitor.log in the current directory.
        #[arg(long)]
        path: Option<PathBuf>,
        /// Poll a fixed port instead of discovering Chrome.
        #[arg(long)]
        port: Option<u16>,
        /// Number of polls before exiting; runs until interrupted when omitted.
        #[arg(long)]
        polls: Option<usize>,
        /// Poll interval in milliseconds.
        #[arg(long, default_value_t = 500)]
        interval_ms: u64,
        /// Emit the collected lines as JSON instead of streaming them.
        #[arg(long)]
        json: bool,
    },
    /// Application self-update against GitHub releases.
    Update {
        #[command(subcommand)]
        action: UpdateAction,
    },
    /// Managed ChromeDriver installation.
    Driver {
        #[command(subcommand)]
        action: DriverAction,
    },
    /// CAPTCHA solving and proxy health.
    Captcha {
        #[command(subcommand)]
        action: CaptchaAction,
    },
    /// Inspect and drive the one-at-a-time solver extension rotation.
    Solvers {
        #[command(subcommand)]
        action: SolversAction,
    },
    /// Inspect Chrome, ChromeDriver, and profile discovery.
    Chrome {
        /// Resolve the configuration as if launching headless.
        #[arg(long)]
        headless: bool,
        /// Remote debugging port to attach to.
        #[arg(long, default_value_t = 0)]
        debug_port: u16,
        /// Emit JSON.
        #[arg(long)]
        json: bool,
    },
    /// Convert configuration files between native, .loli, .opk, and .svb.
    Convert {
        /// Input configuration file.
        input: PathBuf,
        /// Source format (inferred from the extension when omitted).
        #[arg(long)]
        from: Option<String>,
        /// Target format: native, loli, opk, or svb.
        #[arg(long, default_value = "loli")]
        to: String,
        /// Configuration name embedded in exported metadata.
        #[arg(long, default_value = "ConvertedConfig")]
        name: String,
        /// Output path; stdout when omitted for text formats.
        #[arg(long)]
        output: Option<PathBuf>,
    },
    /// Check accounts against a login page.
    Check {
        /// Login page URL.
        #[arg(long)]
        url: String,
        /// Credential file holding `login:password` lines.
        #[arg(long)]
        accounts: PathBuf,
        /// Directory receiving `valid.txt`, `custom.txt`, and diagnostics.
        #[arg(long, default_value = "results")]
        results: PathBuf,
        /// Selectors for the login form.
        #[command(flatten)]
        selectors: CheckSelectorArgs,
        /// URL patterns that classify the outcome.
        #[command(flatten)]
        links: CheckLinkArgs,
        /// Pacing and last-resort options.
        #[command(flatten)]
        pacing: CheckPacingArgs,
        /// Accounts database used to skip completed logins and record new ones.
        #[arg(long)]
        db: Option<PathBuf>,
        /// Only check the first N accounts.
        #[arg(long)]
        limit: Option<usize>,
        /// Keep the browser window visible.
        #[arg(long)]
        headed: bool,
        /// Emit one JSON object per account.
        #[arg(long)]
        json: bool,
        /// Project root holding the solver extensions.
        #[arg(long)]
        root: Option<PathBuf>,
        /// Do not load any Chrome extension for the check.
        #[arg(long)]
        no_extensions: bool,
        /// Challenge family for the rotation plan.
        #[arg(long, default_value = "recaptcha")]
        captcha_kind: String,
        /// Force one solver slug instead of the rotation plan.
        #[arg(long)]
        solver: Option<String>,
        /// Provider selection for the universal BYOK vision path.
        #[command(flatten)]
        ai: AiProviderArgs,
    },
    /// Resolve selectors on a live page with frame traversal and render checks.
    Locate {
        /// Selector to resolve.
        selector: String,
        /// Page to open first.
        #[arg(long)]
        url: Option<String>,
        /// Human label used in logs and failure messages.
        #[arg(long, default_value = "element")]
        description: String,
        /// Seconds to keep polling before giving up.
        #[arg(long, default_value_t = 10)]
        timeout: u64,
        /// Also report whether this text appears in any frame.
        #[arg(long)]
        text: Option<String>,
        /// Keep the browser window visible.
        #[arg(long)]
        headed: bool,
        /// Emit JSON.
        #[arg(long)]
        json: bool,
    },
    /// Run workflow rule actions against a live page.
    Rules {
        #[command(subcommand)]
        action: RulesAction,
    },
    /// Send Telegram notifications.
    Notify {
        #[command(subcommand)]
        action: NotifyAction,
    },
    /// Read credential dumps from stealer logs.
    Ingest {
        #[command(subcommand)]
        action: IngestAction,
    },
}

#[derive(Debug, Subcommand)]
enum RulesAction {
    /// Execute a rule file (one rule object or an array of rules).
    Run {
        /// Rule JSON file.
        file: PathBuf,
        /// Page to open before running the actions.
        #[arg(long)]
        url: String,
        /// Account login for `{email}` placeholders.
        #[arg(long)]
        email: Option<String>,
        /// Account password for `{password}` placeholders.
        #[arg(long)]
        password: Option<String>,
        /// Run lifecycle hooks for this timing name instead of the actions.
        #[arg(long)]
        hook: Option<String>,
        /// Configuration file supplying OpenRouter keys for the AI actions.
        #[arg(long)]
        config: Option<PathBuf>,
        /// Keep the browser window visible.
        #[arg(long)]
        headed: bool,
        /// Emit JSON.
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Subcommand)]
enum NotifyAction {
    /// Send a text message.
    Message {
        /// Message text.
        text: String,
        /// Bot token; falls back to settings or TELEGRAM_BOT_TOKEN.
        #[arg(long)]
        token: Option<String>,
        /// Chat id; falls back to settings or TELEGRAM_CHAT_ID.
        #[arg(long)]
        chat: Option<String>,
    },
    /// Send a photo with an optional caption.
    Photo {
        /// Image to send.
        path: PathBuf,
        /// Caption shown under the photo.
        #[arg(long)]
        caption: Option<String>,
        /// Bot token; falls back to settings or TELEGRAM_BOT_TOKEN.
        #[arg(long)]
        token: Option<String>,
        /// Chat id; falls back to settings or TELEGRAM_CHAT_ID.
        #[arg(long)]
        chat: Option<String>,
    },
}

#[derive(Debug, Subcommand)]
enum IngestAction {
    /// Parse a credential file and list logins with masked passwords.
    Credentials {
        /// Credential file to parse.
        path: PathBuf,
        /// Encoding to try first (`auto` walks UTF-8, UTF-16, Latin-1, CP1252).
        #[arg(long, default_value = "auto")]
        encoding: String,
        /// Emit JSON.
        #[arg(long)]
        json: bool,
        /// Stop after this many distinct credentials.
        #[arg(long)]
        limit: Option<usize>,
    },
    /// Parse a Netscape, JSON, or SQLite cookie jar and list its cookies.
    Cookies {
        /// Cookie file to parse.
        path: PathBuf,
        /// Emit JSON.
        #[arg(long)]
        json: bool,
        /// Stop after this many cookies.
        #[arg(long)]
        limit: Option<usize>,
    },
    /// Scan folders, files, and ZIP archives for credentials and cookies.
    Scan {
        /// Folders, credential files, or `.zip` archives; `[ZIP] ` and `[RAR] `
        /// display prefixes are accepted.
        sources: Vec<String>,
        /// Concurrent source workers.
        #[arg(long, default_value_t = 4)]
        workers: usize,
        /// Recurse at most this many directory levels.
        #[arg(long)]
        max_depth: Option<usize>,
        /// Encoding to try first for credential files.
        #[arg(long, default_value = "auto")]
        encoding: String,
        /// Emit JSON.
        #[arg(long)]
        json: bool,
        /// Stop after this many distinct credentials.
        #[arg(long)]
        limit: Option<usize>,
    },
    /// Scan sources, validate the batch, and write it into an accounts database.
    Import {
        /// Folders, credential files, or `.zip` archives.
        sources: Vec<String>,
        /// SQLite database receiving the accounts.
        #[arg(long)]
        db: PathBuf,
        /// Concurrent source workers.
        #[arg(long, default_value_t = 4)]
        workers: usize,
        /// Recurse at most this many directory levels.
        #[arg(long)]
        max_depth: Option<usize>,
        /// Encoding to try first for credential files.
        #[arg(long, default_value = "auto")]
        encoding: String,
        /// Validate the batch without writing to the database.
        #[arg(long)]
        dry_run: bool,
        /// Emit JSON.
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Subcommand)]
enum NetworkAction {
    /// Print the spoofed network parameters and cipher order.
    Params {
        /// Seed for reproducible parameters.
        #[arg(long)]
        seed: Option<u64>,
        /// Emit JSON.
        #[arg(long)]
        json: bool,
    },
    /// Inject a cookie JSON array into a fresh browser session.
    Cookies {
        /// JSON array of cookie objects.
        file: PathBuf,
        /// Page to open before injecting.
        #[arg(long)]
        url: Option<String>,
        /// Keep the browser window visible.
        #[arg(long)]
        headed: bool,
    },
    /// Grade one proxy: GeoLite2 ASN first, then the on-line fallback.
    Asn {
        /// Proxy to grade (`host:port`, optionally with scheme and credentials).
        #[arg(long)]
        proxy: String,
        /// GeoLite2-ASN database; defaults to configs/GeoLite2-ASN.mmdb.
        #[arg(long)]
        db: Option<PathBuf>,
        /// On-line fallback endpoint.
        #[arg(long)]
        probe_url: Option<String>,
        /// Emit JSON.
        #[arg(long)]
        json: bool,
    },
    /// Pick a residential proxy from a list, rotating over datacenter entries.
    Rotate {
        /// File containing proxies (comments and blanks allowed).
        file: PathBuf,
        /// GeoLite2-ASN database; defaults to configs/GeoLite2-ASN.mmdb.
        #[arg(long)]
        db: Option<PathBuf>,
        /// On-line fallback endpoint.
        #[arg(long)]
        probe_url: Option<String>,
        /// Emit JSON.
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Subcommand)]
enum SessionsAction {
    /// List registered sessions.
    List {
        /// Session root; defaults to <install>/temp_sessions.
        #[arg(long)]
        base: Option<PathBuf>,
        /// Emit JSON.
        #[arg(long)]
        json: bool,
    },
    /// Allocate a session with its port and profile directory.
    Create {
        /// Session identifier.
        id: String,
        /// Session root; defaults to <install>/temp_sessions.
        #[arg(long)]
        base: Option<PathBuf>,
    },
    /// Remove a single session.
    Cleanup {
        /// Session identifier.
        id: String,
        #[arg(long)]
        base: Option<PathBuf>,
    },
    /// Purge every session, or those older than --stale seconds.
    Purge {
        /// Only remove sessions older than this many seconds.
        #[arg(long)]
        stale: Option<u64>,
        #[arg(long)]
        base: Option<PathBuf>,
    },
    /// Allocate an account's isolated session, optionally seeding extensions.
    Isolate {
        /// Account identifier hashed into the session key.
        account: String,
        /// Session root; defaults to <install>/temp_sessions.
        #[arg(long)]
        base: Option<PathBuf>,
        /// Project root holding the extension directories.
        #[arg(long)]
        root: Option<PathBuf>,
        /// Seed the profile and build --load-extension for discovered extensions.
        #[arg(long)]
        extensions: bool,
        /// Chrome profile directory inside the session.
        #[arg(long, default_value = "Profile 1")]
        profile_directory: String,
        /// Emit JSON.
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Subcommand)]
enum AiAction {
    /// Send a prompt and print the parsed JSON reply.
    Json {
        /// Prompt text.
        prompt: String,
        /// Model identifier; overrides the settings file.
        #[arg(long)]
        model: Option<String>,
        /// Sampling temperature.
        #[arg(long, default_value_t = 0.1)]
        temperature: f64,
        /// Attempts before giving up.
        #[arg(long, default_value_t = 3)]
        retries: usize,
        /// Comma-separated API keys; falls back to `OPENROUTER_API_KEYS`, then `OPENROUTER_API_KEY`.
        #[arg(long)]
        keys: Option<String>,
        /// Settings file to read keys and the preferred model from.
        #[arg(long)]
        config: Option<PathBuf>,
        /// Provider id for the universal BYOK path; `uc ai providers` lists them.
        #[arg(long)]
        provider: Option<String>,
        /// Override the provider endpoint.
        #[arg(long)]
        base_url: Option<String>,
        /// API key for the selected provider.
        #[arg(long)]
        api_key: Option<String>,
    },
    /// Send a prompt and print the raw text reply.
    Text {
        /// Prompt text.
        prompt: String,
        /// Model identifier; overrides the settings file.
        #[arg(long)]
        model: Option<String>,
        /// Sampling temperature.
        #[arg(long, default_value_t = 0.3)]
        temperature: f64,
        /// Attempts before giving up.
        #[arg(long, default_value_t = 3)]
        retries: usize,
        /// Comma-separated API keys; falls back to `OPENROUTER_API_KEYS`, then `OPENROUTER_API_KEY`.
        #[arg(long)]
        keys: Option<String>,
        /// Settings file to read keys and the preferred model from.
        #[arg(long)]
        config: Option<PathBuf>,
        /// Provider id for the universal BYOK path; `uc ai providers` lists them.
        #[arg(long)]
        provider: Option<String>,
        /// Override the provider endpoint.
        #[arg(long)]
        base_url: Option<String>,
        /// API key for the selected provider.
        #[arg(long)]
        api_key: Option<String>,
    },
    /// Print a generated stealth persona (no network call).
    Persona {
        /// Emit JSON instead of a summary.
        #[arg(long)]
        json: bool,
    },
    /// List every supported AI provider and what the environment configures.
    Providers {
        /// Emit JSON instead of a table.
        #[arg(long)]
        json: bool,
        /// Re-query each configured provider's catalogue before printing.
        #[arg(long)]
        refresh: bool,
    },
    /// Discover the models each provider serves and show what `auto` resolves to.
    Models {
        /// Limit discovery and output to one provider id.
        #[arg(long)]
        provider: Option<String>,
        /// Re-query the provider catalogue even when the cached copy is fresh.
        #[arg(long)]
        refresh: bool,
        /// Emit JSON instead of a table.
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Subcommand)]
enum BrowserAction {
    /// Move the cursor along a Bézier path and click an element.
    Click {
        /// CSS selector of the target element.
        #[arg(long)]
        selector: String,
        /// Page to open; defaults to about:blank.
        #[arg(long)]
        url: Option<String>,
        /// Keep the browser window visible.
        #[arg(long)]
        headed: bool,
        /// Seed for the path and misclick decision.
        #[arg(long)]
        seed: Option<u64>,
    },
    /// Focus an element and type with persona-derived timing.
    Type {
        /// CSS selector of the target input.
        #[arg(long)]
        selector: String,
        /// Text to type.
        #[arg(long)]
        text: String,
        /// Page to open; defaults to about:blank.
        #[arg(long)]
        url: Option<String>,
        /// Keep the browser window visible.
        #[arg(long)]
        headed: bool,
        /// Persona seed; a default persona is generated when omitted.
        #[arg(long)]
        seed: Option<u64>,
    },
    /// Resolve a login field against the heuristic corpus on a live page.
    Find {
        /// email, password, submit, or next.
        #[arg(long)]
        field: String,
        /// Page to inspect.
        #[arg(long)]
        url: Option<String>,
        /// Keep the browser window visible.
        #[arg(long)]
        headed: bool,
        /// Emit JSON.
        #[arg(long)]
        json: bool,
    },
    /// Match an error category against a live page's text.
    DetectError {
        /// invalid or captcha.
        #[arg(long)]
        kind: String,
        /// Page to inspect.
        #[arg(long)]
        url: Option<String>,
        /// Keep the browser window visible.
        #[arg(long)]
        headed: bool,
    },
    /// Attach over CDP, evaluate a script against a page, and exit.
    Eval {
        /// JavaScript expression; promises are awaited with --await.
        script: String,
        /// Page to open and evaluate in.
        #[arg(long)]
        url: Option<String>,
        /// Keep the browser window visible.
        #[arg(long)]
        headed: bool,
        /// Await the expression when it returns a promise.
        #[arg(long)]
        await_promise: bool,
    },
    /// Launch Chrome, report DevTools state, prune tabs, and exit.
    Probe {
        /// Keep the browser window visible.
        #[arg(long)]
        headed: bool,
        /// Page to open; defaults to about:blank.
        #[arg(long)]
        url: Option<String>,
        /// Profile directory; a throwaway path is used when omitted.
        #[arg(long)]
        profile: Option<PathBuf>,
        /// Extension loading flags.
        #[command(flatten)]
        extension_load: ProbeExtensionArgs,
        /// Emit JSON.
        #[arg(long)]
        json: bool,
    },
    /// Discover login selectors from the live DOM (heuristics, then AI).
    Discover {
        /// Page to inspect.
        #[arg(long)]
        url: String,
        /// Model for the AI tier; enables escalation when set.
        #[arg(long)]
        model: Option<String>,
        /// OpenRouter keys for the AI tier.
        #[arg(long)]
        keys: Option<String>,
        /// Settings file with keys and model.
        #[arg(long)]
        config: Option<PathBuf>,
        /// Keep the browser window visible.
        #[arg(long)]
        headed: bool,
        /// Emit JSON.
        #[arg(long)]
        json: bool,
    },
    /// Apply the fingerprint-hardening patches and report what the page sees.
    Stealth {
        /// Page to open; defaults to about:blank.
        #[arg(long)]
        url: Option<String>,
        /// Languages to spoof, most preferred first.
        #[arg(long, value_delimiter = ',')]
        languages: Option<Vec<String>>,
        /// Keep the browser window visible.
        #[arg(long)]
        headed: bool,
        /// Emit JSON.
        #[arg(long)]
        json: bool,
    },
    /// Inject hardware-level input through Win32 SendInput (Windows only).
    Hid {
        /// Absolute screen X for the cursor move.
        #[arg(long)]
        x: Option<i64>,
        /// Absolute screen Y for the cursor move.
        #[arg(long)]
        y: Option<i64>,
        /// Click after moving: left, right, or none.
        #[arg(long, default_value = "none")]
        click: String,
        /// Text typed as Unicode key events.
        #[arg(long)]
        text: Option<String>,
        /// Emit JSON.
        #[arg(long)]
        json: bool,
    },
    /// Detect and click through a Cloudflare Turnstile or interstitial challenge.
    Cloudflare {
        /// Page to load; defaults to about:blank.
        #[arg(long)]
        url: Option<String>,
        /// Solve attempts before giving up.
        #[arg(long, default_value_t = 5)]
        attempts: usize,
        /// Seconds between attempts.
        #[arg(long, default_value_t = 4)]
        delay: u64,
        /// Keep the browser window visible.
        #[arg(long)]
        headed: bool,
        /// Emit JSON.
        #[arg(long)]
        json: bool,
    },
    /// Kill automation Chrome, drop driver caches, and delete Chrome user data.
    Purge {
        /// Chrome user-data tree; defaults to the detected system profile.
        #[arg(long)]
        user_data: Option<PathBuf>,
        /// Confirm the deletion; without it the command only reports its plan.
        #[arg(long)]
        yes: bool,
        /// Emit JSON.
        #[arg(long)]
        json: bool,
    },
    /// Rotate the Windows MachineGuid and DigitalProductId (requires admin).
    RotateHwid {
        /// Vector-clock node identity; derived from the host and pid when omitted.
        #[arg(long)]
        node_id: Option<String>,
        /// Skip the entropy gate.
        #[arg(long)]
        eco: bool,
        /// Emit JSON.
        #[arg(long)]
        json: bool,
    },
    /// Wipe fingerprint-bearing state from an existing Chrome profile tree.
    ReinstallPortable {
        /// Profile tree to clean; created when missing.
        #[arg(long)]
        dir: PathBuf,
        /// Emit JSON.
        #[arg(long)]
        json: bool,
    },
}

/// Extension preparation flags for `uc extensions`.
#[derive(Debug, Clone, Args)]
struct ExtensionPrepareArgs {
    /// Unpack CRX archives, clean manifests, and force rektCaptcha on.
    #[arg(long)]
    prepare: bool,
    /// Leave rektCaptcha's defaults untouched while preparing.
    #[arg(long)]
    no_rektcaptcha: bool,
}

/// Extension loading flags for `uc browser probe`.
#[derive(Debug, Clone, Args)]
struct ProbeExtensionArgs {
    /// Load the project's extensions through `--load-extension`.
    #[arg(long)]
    extensions: bool,
    /// Project root holding the extension directories.
    #[arg(long)]
    root: Option<PathBuf>,
}

#[derive(Debug, Subcommand)]
enum UpdateAction {
    /// Query the latest release and optionally apply it.
    Check {
        /// Download and unpack the release over the installation root.
        #[arg(long)]
        apply: bool,
        /// Emit JSON.
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Subcommand)]
enum DriverAction {
    /// Ensure the cached chromedriver matches the installed Chrome.
    Update {
        /// Chrome binary to match; auto-detected when omitted.
        #[arg(long)]
        chrome: Option<PathBuf>,
        /// Re-download even when the cached driver already matches.
        #[arg(long)]
        force: bool,
        /// Emit JSON.
        #[arg(long)]
        json: bool,
    },
    /// Resolve and cache the chromedriver path once (30 s deadline).
    Prewarm {
        /// Emit JSON.
        #[arg(long)]
        json: bool,
    },
}

// `Puzzle` carries the whole puzzle surface (images, geometry, vendor
// parameters) and so is much larger than the other variants. The enum is
// built by clap and matched once at startup, never stored in a collection, so
// the size difference costs nothing worth the indirection a box would add.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Subcommand)]
enum CaptchaAction {
    /// Create a provider task and poll until it is ready.
    Solve {
        /// capsolver, 2captcha, or anticaptcha.
        #[arg(long, default_value = "capsolver")]
        service: String,
        /// Provider task type (for example ReCaptchaV2TaskProxyLess).
        #[arg(long)]
        task_type: String,
        /// JSON object merged into the task payload.
        #[arg(long)]
        params: Option<PathBuf>,
        /// API key; falls back to CAPSOLVER_API_KEY / TWOCAPTCHA_API_KEY /
        /// ANTICAPTCHA_API_KEY.
        #[arg(long)]
        api_key: Option<String>,
    },
    /// Probe the Claude proxy health endpoint.
    Health {
        /// Proxy base URL; defaults to ANTHROPIC_BASE_URL or localhost:8080.
        #[arg(long)]
        url: Option<String>,
        /// Emit JSON, including the solver configuration when healthy.
        #[arg(long)]
        json: bool,
        /// Start the local OCR tier and report whether it came up warm.
        #[arg(long)]
        probe: bool,
    },
    /// Read an image CAPTCHA with the local CPU OCR tier.
    Ocr {
        /// Image file to read.
        image: PathBuf,
        /// Emit JSON instead of the bare answer.
        #[arg(long)]
        json: bool,
        /// An answer the form already rejected (repeatable).
        #[arg(long = "previous")]
        previous: Vec<String>,
    },
    /// Solve any puzzle kind through its verified route plan.
    Puzzle {
        /// Puzzle kind: text_image, math_captcha, numeric_text, image_grid,
        /// image_point, click_order, slider, rotate, audio_captcha,
        /// recaptcha_v2, recaptcha_v3, hcaptcha, turnstile, geetest,
        /// funcaptcha, or auto.
        #[arg(long, default_value = "auto")]
        kind: String,
        /// Challenge image file (repeatable).
        #[arg(long = "image")]
        images: Vec<PathBuf>,
        /// Audio challenge file.
        #[arg(long)]
        audio: Option<PathBuf>,
        /// The instruction shown to the user.
        #[arg(long)]
        prompt: Option<String>,
        /// Widget site key.
        #[arg(long)]
        site_key: Option<String>,
        /// Page URL the widget lives on.
        #[arg(long)]
        page_url: Option<String>,
        /// Widget action (login, submit, ...).
        #[arg(long)]
        action: Option<String>,
        /// Minimum score for reCAPTCHA v3.
        #[arg(long)]
        min_score: Option<f64>,
        /// Enterprise widget flag.
        #[arg(long)]
        enterprise: bool,
        /// Grid geometry as ROWSxCOLS.
        #[arg(long)]
        grid: Option<String>,
        /// Index of the top-left tile (0 or 1).
        #[arg(long, default_value_t = 0)]
        grid_base: u32,
        /// How many tiles, points, or clicks the puzzle expects.
        #[arg(long, default_value_t = 0)]
        expected_count: usize,
        /// Slider track width in pixels.
        #[arg(long, default_value_t = 0)]
        track_width: u32,
        /// Widget kind a grid or point puzzle belongs to.
        #[arg(long)]
        widget: Option<String>,
        /// Vendor metadata entry as KEY=VALUE (repeatable).
        #[arg(long = "metadata")]
        metadata: Vec<String>,
        /// An answer the form already rejected (repeatable).
        #[arg(long = "previous")]
        previous: Vec<String>,
        /// Expected text length.
        #[arg(long, default_value_t = 0)]
        expected_length: usize,
        /// Allowed characters.
        #[arg(long)]
        charset: Option<String>,
        /// Vendor service: capsolver, 2captcha, or anticaptcha.
        #[arg(long, default_value = "capsolver")]
        service: String,
        /// Vendor API key; falls back to the service's environment variable.
        #[arg(long)]
        api_key: Option<String>,
        /// Require model confirmation for text readings.
        #[arg(long)]
        require_model: bool,
        /// Skip model confirmation for text readings.
        #[arg(long)]
        no_require_model: bool,
        /// Emit JSON.
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Subcommand)]
enum SolversAction {
    /// List the solver extension catalogue.
    List {
        /// Emit JSON.
        #[arg(long)]
        json: bool,
    },
    /// Show rotation state, attempt statistics, and cooldowns.
    Status {
        /// Project root holding `engine/registry`.
        #[arg(long)]
        root: Option<PathBuf>,
        /// Emit JSON.
        #[arg(long)]
        json: bool,
    },
    /// Plan the next solver for a challenge family and host.
    Plan {
        /// Challenge family: recaptcha, turnstile, hcaptcha, image_text,
        /// image_grid, numeric_text, slider, site_login.
        #[arg(long, default_value = "image_text")]
        kind: String,
        /// Page host, for host-scoped solvers.
        #[arg(long)]
        host: Option<String>,
        /// Project root holding `engine/registry`.
        #[arg(long)]
        root: Option<PathBuf>,
        /// Emit JSON.
        #[arg(long)]
        json: bool,
    },
    /// Record one attempt outcome and persist the rotation.
    Record {
        /// Solver slug.
        #[arg(long)]
        solver: String,
        /// Outcome: success, failure, or selected.
        #[arg(long)]
        outcome: String,
        /// Attempt latency in milliseconds.
        #[arg(long, default_value_t = 0)]
        latency_ms: u64,
        /// Failure reason or note.
        #[arg(long)]
        detail: Option<String>,
        /// Project root holding `engine/registry`.
        #[arg(long)]
        root: Option<PathBuf>,
        /// Emit JSON.
        #[arg(long)]
        json: bool,
    },
    /// Clear rotation statistics and history.
    Reset {
        /// Project root holding `engine/registry`.
        #[arg(long)]
        root: Option<PathBuf>,
        /// Emit JSON.
        #[arg(long)]
        json: bool,
    },
    /// Activate exactly one solver in a running Chrome.
    Activate {
        /// Chrome debugging port.
        #[arg(long)]
        port: u16,
        /// Solver slug.
        #[arg(long)]
        solver: String,
        /// Solver directory; defaults to the discovered directory for the slug.
        #[arg(long)]
        dir: Option<PathBuf>,
        /// Page host, used for host-scoped solvers and learned records.
        #[arg(long)]
        host: Option<String>,
        /// Login page path for learned records.
        #[arg(long)]
        pathname: Option<String>,
        /// CSS selector of the CAPTCHA image for learned records.
        #[arg(long)]
        captcha_selector: Option<String>,
        /// CSS selector of the verification-code input for learned records.
        #[arg(long)]
        input_selector: Option<String>,
        /// Project root holding `engine/registry`.
        #[arg(long)]
        root: Option<PathBuf>,
        /// Emit JSON.
        #[arg(long)]
        json: bool,
    },
    /// Uninstall every replacement solver from a running Chrome.
    Deactivate {
        /// Chrome debugging port.
        #[arg(long)]
        port: u16,
        /// Emit JSON.
        #[arg(long)]
        json: bool,
    },
    /// Download the solver CRX packages from the Chrome Web Store.
    Fetch {
        /// Project root whose `chrome_extensions` directory receives the CRXs.
        #[arg(long)]
        root: Option<PathBuf>,
        /// Destination directory; defaults to `<root>/chrome_extensions`.
        #[arg(long)]
        dest: Option<PathBuf>,
        /// Download only one solver (slug or store ID).
        #[arg(long)]
        only: Option<String>,
        /// Per-download timeout in seconds.
        #[arg(long, default_value_t = 120)]
        timeout: u64,
        /// Emit JSON.
        #[arg(long)]
        json: bool,
    },
    /// Load the external registry and merge it over the built-in catalogue.
    Registry {
        /// Index to load: an HTTPS URL or a path. Defaults to `UC_SOLVER_REGISTRY`,
        /// then the published catalogue.
        #[arg(long)]
        source: Option<String>,
        /// Validate and report without installing.
        #[arg(long)]
        dry_run: bool,
        /// Emit JSON.
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Subcommand)]
enum CryptoAction {
    /// Encrypt UTF-8 text and print the base64 envelope.
    Encrypt {
        #[arg(long)]
        text: String,
    },
    /// Decrypt a base64 envelope, or echo plain input unchanged.
    Decrypt {
        #[arg(long)]
        text: String,
    },
    /// Derive a 32-byte Argon2id key (base64) from password and salt.
    Derive {
        #[arg(long)]
        password: String,
        #[arg(long)]
        salt: String,
    },
}

/// Stack reserved for the command tree.
///
/// clap's derived parser builds every subcommand's `Command` in one frame, and
/// the full UC surface exceeds the 1 MiB Windows main-thread stack.
const MAIN_STACK_BYTES: usize = 16 * 1024 * 1024;

fn main() -> Result<()> {
    let worker = std::thread::Builder::new()
        .name("uc".to_string())
        .stack_size(MAIN_STACK_BYTES)
        .spawn(run)?;
    match worker.join() {
        Ok(result) => result,
        Err(panic) => std::panic::resume_unwind(panic),
    }
}

fn run() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .with_target(false)
        .with_writer(std::io::stderr)
        .init();

    let cli = Cli::parse();
    match cli.command {
        Command::Config { path, json } => print_config(path, json),
        Command::Heuristics { field } => print_heuristics(field),
        Command::DetectError { kind, text } => detect_error(kind, text),
        Command::Entropy { path, json } => entropy_scan(path, json),
        Command::Verify {
            actions,
            width,
            height,
        } => verify(actions, width, height),
        Command::Tda {
            points,
            max_edge_length,
        } => tda(points, max_edge_length),
        Command::Fingerprint { seed } => fingerprint(seed),
        Command::Crypto { action } => crypto(action),
        Command::Proxy { path, mode } => proxy(path, mode),
        Command::Host => host_report(),
        Command::Run(args) => run_services(args),
        Command::Stats { path, json, reset } => stats(path, json, reset),
        Command::ExportCsv { db, table, output } => export_csv(db, table, output),
        Command::Export {
            db,
            table,
            format,
            output,
            json,
        } => export_table(db, table, format, output, json),
        Command::Settings { action } => settings(action),
        Command::Persona {
            seed,
            hour,
            personality,
            list,
            json,
        } => persona(seed, hour, personality, list, json),
        Command::Network { action } => network(action),
        Command::Sessions { action } => sessions(action),
        Command::Extensions {
            root,
            prepare,
            json,
        } => extensions(root, prepare.prepare, prepare.no_rektcaptcha, json),
        Command::Ai { action } => ai(action),

        Command::Discover {
            url,
            config,
            keys,
            model,
            html_only,
            headed,
            no_cache,
            root,
            json,
        } => discover(DiscoverOptions {
            url,
            config,
            keys,
            model,
            html_only,
            headed,
            no_cache,
            root,
            json,
        }),
        Command::ExtensionConfig {
            port,
            root,
            timeout,
            json,
        } => extension_config(port, root, timeout, json),
        Command::Browser { action } => browser(action),
        Command::TabMonitor {
            path,
            port,
            polls,
            interval_ms,
            json,
        } => tab_monitor(path, port, polls, interval_ms, json),
        Command::Update { action } => update(action),
        Command::Driver { action } => driver(action),
        Command::Captcha { action } => captcha(action),
        Command::Solvers { action } => solvers_command(action),
        Command::Chrome {
            headless,
            debug_port,
            json,
        } => chrome(headless, debug_port, json),
        Command::Convert {
            input,
            from,
            to,
            name,
            output,
        } => convert(input, from, to, name, output),
        Command::Check {
            url,
            accounts,
            results,
            selectors,
            links,
            pacing,
            db,
            limit,
            headed,
            json,
            root,
            no_extensions,
            captcha_kind,
            solver,
            ai: ai_flags,
        } => check_accounts(CheckArgs {
            url,
            accounts,
            results,
            selectors,
            links,
            pacing,
            db,
            limit,
            headed,
            json,
            root,
            no_extensions,
            captcha_kind,
            solver,
            ai: ai_flags,
        }),
        Command::Locate {
            selector,
            url,
            description,
            timeout,
            text,
            headed,
            json,
        } => locate(&selector, url, &description, timeout, text, headed, json),
        Command::Rules { action } => rules(action),
        Command::Notify { action } => notify(action),
        Command::Ingest { action } => ingest(action),
    }
}

fn print_config(path: Option<PathBuf>, json: bool) -> Result<()> {
    let config = match path {
        Some(path) => AppConfig::from_file(&path)
            .with_context(|| format!("loading settings from {}", path.display()))?,
        None => get_config().as_ref().clone(),
    };
    if json {
        let mut document = serde_json::to_value(&config)?;
        if let Some(keys) = document
            .get_mut("openrouter_keys")
            .and_then(serde_json::Value::as_array_mut)
        {
            for key in keys.iter_mut() {
                if let Some(raw) = key.as_str() {
                    *key = serde_json::Value::String(mask_key(raw));
                }
            }
        }
        println!("{}", serde_json::to_string_pretty(&document)?);
    } else {
        println!(
            "openrouter_keys      : {} key(s)",
            config.openrouter_keys.len()
        );
        println!("preferred_model      : {}", config.preferred_model);
        println!("claude_proxy_enabled : {}", config.claude_proxy_enabled);
        println!("claude_proxy_url     : {}", config.claude_proxy_url);
        println!("headless             : {}", config.headless);
        println!("thread_count         : {}", config.thread_count);
        println!("debug_port_base      : {}", config.debug_port_base);
        println!("chrome_binary        : {:?}", config.chrome_binary);
        println!("user_agent           : {}", config.user_agent);
        println!("extensions_dir       : {}", config.extensions_dir);
        println!("captcha_service      : {:?}", config.captcha_service);
        println!("use_rekt_captcha     : {}", config.use_rekt_captcha);
        println!("proxy_mode           : {:?}", config.proxy_mode);
        println!("proxy_list           : {} entries", config.proxy_list.len());
        println!("temp_sessions_dir    : {}", config.temp_sessions_dir);
        println!("session_max_age      : {}s", config.session_max_age);
        println!(
            "telegram_enabled     : {}",
            !config.telegram_bot_token.is_empty()
        );
        println!("output_dir           : {}", config.output_dir);
    }
    Ok(())
}

fn print_heuristics(field: Option<String>) -> Result<()> {
    let counts = corpus_counts();
    println!("{}", serde_json::to_string_pretty(&counts)?);
    if let Some(field) = field {
        let kind =
            FieldKind::parse(&field).with_context(|| format!("unknown field role '{field}'"))?;
        let selectors = selectors_for(kind);
        println!(
            "\ncandidate order for '{}' ({} selectors):",
            kind.key(),
            selectors.len()
        );
        for (index, selector) in selectors.iter().enumerate() {
            println!("{:>3}. {}", index + 1, selector);
        }
    }
    Ok(())
}

fn detect_error(kind: String, text: String) -> Result<()> {
    let category =
        ErrorKind::parse(&kind).with_context(|| format!("unknown error category '{kind}'"))?;
    let mut detector = HeuristicDetector::new();
    match detector.match_text(category, &text) {
        Some(pattern) => {
            println!("detected: {}", pattern);
            let settings = detector.settings();
            println!("{}", serde_json::to_string_pretty(settings)?);
        }
        None => {
            println!("no '{}' pattern matched", category.key());
            let patterns = error_patterns_for(category);
            println!("checked {} multilingual patterns", patterns.len());
        }
    }
    Ok(())
}

fn entropy_scan(path: PathBuf, json: bool) -> Result<()> {
    let root = Path::new(&path);
    if !root.exists() {
        bail!("project root does not exist: {}", root.display());
    }
    let monitor = StructuralEntropyMonitor::new(root);
    let scan = monitor.scan_project();
    if json {
        println!("{}", serde_json::to_string_pretty(&scan)?);
        return Ok(());
    }
    println!("files analysed     : {}", scan.files_count);
    println!("graph energy       : {:.6}", scan.graph_energy);
    println!("laplacian energy   : {:.6}", scan.laplacian_energy);
    println!("mean AICC          : {:.6}", scan.mean_aicc);
    println!("mean CDE           : {:.6}", scan.mean_cde);
    println!("refactoring alerts : {}", scan.refactoring_alerts.len());

    println!();
    println!("highest coupling between objects (CBO)");
    let mut coupling: Vec<(&String, &f64)> = scan.cbo_scores.iter().collect();
    coupling.sort_by(|left, right| right.1.total_cmp(left.1));
    for (path, score) in coupling.iter().take(10) {
        println!("CBO: {score:6.2} | {path}");
    }
    if coupling.is_empty() {
        println!("  <no coupling scores>");
    }

    println!();
    if scan.refactoring_alerts.is_empty() {
        println!("SUCCESS: CODEBASE HEALTH OK: No refactoring alerts triggered.");
    } else {
        println!(
            "WARNING: REFACTORING ALERTS TRIGGERED ({} items)",
            scan.refactoring_alerts.len()
        );
        for alert in &scan.refactoring_alerts {
            println!();
            println!("[ALERT] File: {}", alert.file);
            println!(
                "  * Coupling Between Objects (CBO) : {:.2} (Threshold > 10.0)",
                alert.cbo
            );
            println!(
                "  * Response For Class (RFC)       : {} (Threshold > 20)",
                alert.rfc
            );
            println!("  * Action Recommendation          : {}", alert.reason);
        }
    }
    Ok(())
}

fn verify(path: PathBuf, width: i64, height: i64) -> Result<()> {
    let actions: Vec<UiAction> = serde_json::from_str(
        &std::fs::read_to_string(&path)
            .with_context(|| format!("reading actions from {}", path.display()))?,
    )
    .with_context(|| format!("parsing actions JSON from {}", path.display()))?;
    let verifier = ActionVerifier::new(width, height);
    let report = verifier.verify_sequence(&actions);
    println!("{}", serde_json::to_string_pretty(&report)?);
    if !report.is_valid {
        std::process::exit(2);
    }
    Ok(())
}

fn tda(path: PathBuf, max_edge_length: f64) -> Result<()> {
    let points: Vec<Vec<f64>> = serde_json::from_str(
        &std::fs::read_to_string(&path)
            .with_context(|| format!("reading points from {}", path.display()))?,
    )
    .with_context(|| format!("parsing points JSON from {}", path.display()))?;
    let pairs = compute_persistence_homology(&points, max_edge_length)?;
    let summary = diagram_summary(&pairs);
    println!("{}", serde_json::to_string_pretty(&summary)?);
    println!("{}", serde_json::to_string_pretty(&pairs)?);
    Ok(())
}

fn fingerprint(seed: Option<u64>) -> Result<()> {
    let fingerprint = synthesize_behavioral_fingerprint(None, seed);
    println!("{}", serde_json::to_string_pretty(&fingerprint)?);
    Ok(())
}

fn crypto(action: CryptoAction) -> Result<()> {
    match action {
        CryptoAction::Encrypt { text } => {
            println!("{}", encrypt_string(&text)?);
        }
        CryptoAction::Decrypt { text } => {
            println!("{}", decrypt_string(&text)?);
        }
        CryptoAction::Derive { password, salt } => {
            let key = derive_key_argon2id(password.as_bytes(), salt.as_bytes())?;
            println!("{}", uc_core::secure_string::base64_encode(&key));
        }
    }
    Ok(())
}

fn proxy(path: PathBuf, mode: String) -> Result<()> {
    let text = std::fs::read_to_string(&path)
        .with_context(|| format!("reading proxy list {}", path.display()))?;
    let raw: Vec<String> = text.lines().map(str::to_string).collect();
    let rotation = RotationMode::parse(&mode);
    let rotator = ProxyRotator::new();
    let accepted = rotator.load(&raw, rotation);
    let rejected = raw
        .iter()
        .filter(|line| !line.trim().is_empty() && !line.trim().starts_with('#'))
        .filter(|line| validate_proxy(line).is_none())
        .count();
    println!("mode        : {}", rotation.as_str());
    println!("accepted    : {}", accepted);
    println!("rejected    : {}", rejected);
    for proxy_type in ["HTTP", "SOCKS5"] {
        match rotator.get_next(proxy_type) {
            Some(next) => println!("next {proxy_type:<6}: {}", next),
            None => println!("next {proxy_type:<6}: <none>"),
        }
    }
    Ok(())
}

fn host_report() -> Result<()> {
    let (available_kb, cores) = uc_math::crypto::audit_host_capabilities();
    let store = uc_core::secure_string::TpmKeyStore::new();
    let distribution = load_telemetry_distributions(
        &std::env::current_dir()?,
        CalibrationMode::ThreatMimicry,
        50,
    );
    let report = serde_json::json!({
        "available_ram_kib": available_kb,
        "cores": cores,
        "total_ram_mib": uc_math::crypto::get_total_ram_mib(),
        "volume_serial": uc_math::crypto::get_volume_serial(),
        "identity_integrity": uc_math::crypto::verify_identity_integrity(),
        "key_backend": store.backend().to_string(),
        "telemetry_bins": {
            "d1": distribution.d1.len(),
            "d2": distribution.d2.len(),
            "d3": distribution.d3.len(),
            "d4": distribution.d4.len(),
        },
        "config_thread_count": get_config().thread_count,
        "browser": {
            "chrome_binary": uc_env::find_chrome_binary(),
            "chrome_version": uc_env::find_chrome_binary()
                .as_deref()
                .and_then(chrome_major_version),
            "chromedriver": uc_env::find_existing_chromedriver(),
            "chromedriver_version": uc_env::find_existing_chromedriver()
                .as_deref()
                .and_then(uc_env::chrome::chromedriver_major_version),
            "session_root": uc_env::install_root().join("temp_sessions"),
        },
    });
    println!("{}", serde_json::to_string_pretty(&report)?);
    info!("host report complete");
    Ok(())
}

fn stats(path: Option<PathBuf>, json: bool, reset: bool) -> Result<()> {
    let path = path.unwrap_or_else(|| global_stats().filepath().to_path_buf());
    let manager = CaptchaStatsManager::new(path);
    if reset {
        manager.reset();
    }
    let snapshot = manager.get_stats();
    if json {
        println!("{}", serde_json::to_string_pretty(&snapshot)?);
    } else {
        println!("document: {}", manager.filepath().display());
        print!("{}", render_summary(&snapshot));
    }
    Ok(())
}

#[derive(Debug, Subcommand)]
enum SettingsAction {
    /// Show the GUI settings document and where it came from.
    Show {
        /// Document path; defaults to <install>/engine/registry/settings.json.
        #[arg(long)]
        path: Option<PathBuf>,
        /// Read and write the document without the hardware cipher.
        #[arg(long)]
        plain: bool,
        /// Emit JSON instead of a summary.
        #[arg(long)]
        json: bool,
    },
    /// Update one setting, keeping every key this build does not model.
    Update {
        /// Setting name, with or without the var_/entry_ prefix.
        #[arg(long)]
        key: String,
        /// New value: true/false for switches, text or a number otherwise.
        #[arg(long)]
        value: String,
        /// Document path; defaults to <install>/engine/registry/settings.json.
        #[arg(long)]
        path: Option<PathBuf>,
        /// Read and write the document without the hardware cipher.
        #[arg(long)]
        plain: bool,
        /// Emit JSON.
        #[arg(long)]
        json: bool,
    },
}

/// Cipher backed by the hardware-bound key.
struct HardwareCipher;

impl uc_core::SettingsCipher for HardwareCipher {
    fn encrypt(&self, plain: &str) -> Result<String, String> {
        uc_math::crypto::encrypt_string(plain).map_err(|error| error.to_string())
    }

    fn decrypt(&self, stored: &str) -> Result<String, String> {
        uc_math::crypto::decrypt_string(stored).map_err(|error| error.to_string())
    }
}

fn settings_document_path(path: Option<PathBuf>) -> PathBuf {
    path.unwrap_or_else(|| uc_env::install_root().join(uc_core::SETTINGS_RELATIVE))
}

fn settings_cipher(plain: bool) -> &'static dyn uc_core::SettingsCipher {
    if plain {
        &uc_core::PlainCipher
    } else {
        &HardwareCipher
    }
}

fn settings(action: SettingsAction) -> Result<()> {
    match action {
        SettingsAction::Show { path, plain, json } => {
            let document_path = settings_document_path(path);
            let loaded = uc_core::load_document(&document_path, settings_cipher(plain))?;
            let parsed = uc_core::GuiSettings::from_document(&loaded.document);
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "path": document_path.display().to_string(),
                        "origin": settings_origin_name(loaded.origin),
                        "keys": loaded.document.len(),
                        "unmodelled_keys": parsed.extra.len(),
                        "settings": serde_json::Value::Object(parsed.to_document()),
                    }))?
                );
                return Ok(());
            }
            println!("document : {}", document_path.display());
            println!("origin   : {}", settings_origin_name(loaded.origin));
            println!("keys     : {}", loaded.document.len());
            println!("unmodelled: {}", parsed.extra.len());
            println!("headless : {}", parsed.headless);
            println!("isolation: {}", parsed.isolation);
            println!("telegram : {}", parsed.telegram_enabled);
            println!("database : {}", parsed.use_database);
            println!("driver   : {}", parsed.driver_mode);
            println!("model    : {}", parsed.openrouter_model);
            Ok(())
        }
        SettingsAction::Update {
            key,
            value,
            path,
            plain,
            json,
        } => {
            let document_path = settings_document_path(path);
            let loaded = uc_core::load_document(&document_path, settings_cipher(plain))?;
            let origin = loaded.origin;
            let mut parsed = uc_core::GuiSettings::from_document(&loaded.document);
            let applied = apply_setting(&mut parsed, &key, &value)?;
            let document = parsed.to_document();
            uc_core::save_document(&document_path, &document, settings_cipher(plain))?;
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "path": document_path.display().to_string(),
                        "origin": settings_origin_name(origin),
                        "key": applied,
                        "value": value,
                        "keys": document.len(),
                    }))?
                );
                return Ok(());
            }
            println!("updated {applied} = {value} in {}", document_path.display());
            Ok(())
        }
    }
}

fn settings_origin_name(origin: uc_core::SettingsOrigin) -> &'static str {
    match origin {
        uc_core::SettingsOrigin::Main => "main",
        uc_core::SettingsOrigin::Backup => "backup",
        uc_core::SettingsOrigin::Defaults => "defaults",
    }
}

fn apply_setting(settings: &mut uc_core::GuiSettings, key: &str, value: &str) -> Result<String> {
    // Already-qualified keys are used verbatim; a bare key is qualified here.
    // The two Telegram credentials live under `capture_` in the settings
    // document, so they are the only bare keys that do not become `var_`.
    let name =
        if key.starts_with("var_") || key.starts_with("entry_") || key.starts_with("capture_") {
            key.to_string()
        } else {
            match key {
                "telegram_bot_token" => "capture_telegram_bot_token".to_string(),
                "telegram_chat_id" => "capture_telegram_chat_id".to_string(),
                other => format!("var_{other}"),
            }
        };

    let flag = || -> Result<bool> {
        Ok(matches!(
            value.trim().to_ascii_lowercase().as_str(),
            "true" | "1" | "yes" | "on"
        ))
    };
    let number = || -> Result<i64> {
        value
            .trim()
            .parse::<i64>()
            .with_context(|| format!("{name} expects a number, got {value:?}"))
    };
    match name.as_str() {
        "var_inner_html_capture" => settings.inner_html_capture = flag()?,
        "var_outer_html_capture" => settings.outer_html_capture = flag()?,
        "var_cleanup_enabled" => settings.cleanup_enabled = flag()?,
        "var_telegram_enabled" => settings.telegram_enabled = flag()?,
        "capture_telegram_bot_token" => settings.telegram_bot_token = value.to_string(),
        "capture_telegram_chat_id" => settings.telegram_chat_id = value.to_string(),
        "var_proxy_enabled" => settings.proxy_enabled = flag()?,
        "var_dynamic_proxy_enabled" => settings.dynamic_proxy_enabled = flag()?,
        "var_proxy_source_url" => settings.proxy_source_url = value.to_string(),
        "var_proxy_fetch_interval" => settings.proxy_fetch_interval = number()?,
        "var_load_extensions" => settings.load_extensions = flag()?,
        "var_disable_notifications" => settings.disable_notifications = flag()?,
        "var_disable_infobars" => settings.disable_infobars = flag()?,
        "var_start_maximized" => settings.start_maximized = flag()?,
        "var_disable_extensions_option" => settings.disable_extensions_option = flag()?,
        "var_headless" => settings.headless = flag()?,
        "var_custom_user_agents" => settings.custom_user_agents = flag()?,
        "var_enable_mouse_clicks" => settings.enable_mouse_clicks = flag()?,
        "var_incognito_mode" => settings.incognito_mode = flag()?,
        "var_tab_nav_enabled" => settings.tab_nav_enabled = flag()?,
        "var_tab_nav_max_tabs" => settings.tab_nav_max_tabs = number()?,
        "var_tab_nav_pause_ms" => settings.tab_nav_pause_ms = number()?,
        "var_tab_nav_arrow_keys" => settings.tab_nav_arrow_keys = flag()?,
        "var_tab_nav_esc_first" => settings.tab_nav_esc_first = flag()?,
        "var_invalid_account_enabled" => settings.invalid_account_enabled = flag()?,
        "var_captcha_wrong_enabled" => settings.captcha_wrong_enabled = flag()?,
        "var_heuristic_invalid_enabled" => settings.heuristic_invalid_enabled = flag()?,
        "var_heuristic_captcha_enabled" => settings.heuristic_captcha_enabled = flag()?,
        "var_heuristic_valid_enabled" => settings.heuristic_valid_enabled = flag()?,
        "var_static_link_validation" => settings.static_link_validation = flag()?,
        "var_use_database" => settings.use_database = flag()?,
        "var_capture_screenshot" => settings.capture_screenshot = flag()?,
        "var_use_same_session" => settings.use_same_session = flag()?,
        "var_openrouter_keys" => settings.openrouter_keys = value.to_string(),
        "var_openrouter_model" => settings.openrouter_model = value.to_string(),
        "var_claude_proxy_enabled" => settings.claude_proxy_enabled = flag()?,
        "var_claude_proxy_url" => settings.claude_proxy_url = value.to_string(),
        "var_claude_proxy_model" => settings.claude_proxy_model = value.to_string(),
        "var_proxy_list_path" => settings.proxy_list_path = value.to_string(),
        "var_cookie_list_path" => settings.cookie_list_path = value.to_string(),
        "var_isolation" => settings.isolation = flag()?,
        "var_developer_mode" => settings.developer_mode = flag()?,
        "var_jitter" => settings.jitter = flag()?,
        "var_reinstall" => settings.reinstall = flag()?,
        "var_hwid_spoof" => settings.hwid_spoof = flag()?,
        "var_rektcaptcha_enabled" => settings.rektcaptcha_enabled = flag()?,
        "var_driver_mode" => settings.driver_mode = value.to_string(),
        "var_log_ingestion_enabled" => settings.log_ingestion_enabled = flag()?,
        "var_log_ingestion_isolate" => settings.log_ingestion_isolate = flag()?,
        other => bail!("unknown setting {other:?}"),
    }
    Ok(name)
}

fn export_table(
    db: PathBuf,
    table: String,
    format: String,
    output: Option<PathBuf>,
    json: bool,
) -> Result<()> {
    match format.trim().to_ascii_lowercase().as_str() {
        "csv" => {
            let destination = output.unwrap_or_else(|| PathBuf::from(format!("{table}.csv")));
            let written = export_table_to_csv(&db, &table, &destination)?;
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "table": table,
                        "format": "csv",
                        "database": db.display().to_string(),
                        "output": destination.display().to_string(),
                        "exported": written,
                    }))?
                );
                return Ok(());
            }
            if written {
                println!("exported table '{table}' to {}", destination.display());
                Ok(())
            } else {
                bail!("export produced no rows (see log output for the failure detail)")
            }
        }
        "json" => {
            let rows = read_table_rows(&db, &table)?;
            let document = rows_to_json(&rows);
            match output {
                Some(destination) => {
                    let mut text = serde_json::to_string_pretty(&document)?;
                    text.push('\n');
                    std::fs::write(&destination, text)
                        .with_context(|| format!("writing {}", destination.display()))?;
                    if json {
                        println!(
                            "{}",
                            serde_json::to_string_pretty(&serde_json::json!({
                                "table": table,
                                "format": "json",
                                "database": db.display().to_string(),
                                "output": destination.display().to_string(),
                                "rows": rows.len(),
                            }))?
                        );
                    } else {
                        println!(
                            "exported {} row(s) from '{table}' to {}",
                            rows.len(),
                            destination.display()
                        );
                    }
                }
                None => println!("{}", serde_json::to_string_pretty(&document)?),
            }
            Ok(())
        }
        other => bail!("unknown export format {other:?}; use csv or json"),
    }
}

fn export_csv(db: PathBuf, table: String, output: PathBuf) -> Result<()> {
    let exported = export_table_to_csv(&db, &table, &output)?;
    if exported {
        println!("exported table '{table}' to {}", output.display());
        Ok(())
    } else {
        bail!("export produced no rows (see log output for the failure detail)")
    }
}

fn persona(
    seed: Option<u64>,
    hour: Option<u32>,
    personality: Option<String>,
    list: bool,
    json: bool,
) -> Result<()> {
    if list {
        return persona_catalogue(json);
    }
    let persona = match (seed, hour, personality.as_deref()) {
        (Some(seed), Some(hour), Some(id)) => {
            StealthPersonaGenerator::generate_seeded_with_personality(seed, hour, id)
        }
        (Some(seed), None, Some(id)) => {
            StealthPersonaGenerator::generate_seeded_now_with_personality(seed, id)
        }
        (None, Some(hour), Some(id)) => {
            StealthPersonaGenerator::generate_for_hour_with_personality(hour, id)
        }
        (None, None, Some(id)) => StealthPersonaGenerator::generate_with_personality(id),
        (Some(seed), Some(hour), None) => {
            Some(StealthPersonaGenerator::generate_seeded(seed, hour))
        }
        (Some(seed), None, None) => Some(StealthPersonaGenerator::generate_seeded_now(seed)),
        (None, Some(hour), None) => Some(StealthPersonaGenerator::generate_for_hour(hour)),
        (None, None, None) => Some(StealthPersonaGenerator::generate()),
    }
    .ok_or_else(|| {
        anyhow::anyhow!(
            "unknown personality id: {} (run 'uc persona --list' for the catalogue)",
            personality.as_deref().unwrap_or_default()
        )
    })?;
    if json {
        println!("{}", serde_json::to_string_pretty(&persona)?);
        return Ok(());
    }
    println!(
        "personality              : {} ({})",
        persona.personality.label, persona.personality.id
    );
    println!("habit                    : {}", persona.personality.habit);
    println!("name                     : {}", persona.name);
    println!("type                     : {}", persona.temperament);
    println!("wpm                      : {}", persona.wpm);
    println!("hesitation               : {}", persona.hesitation);
    println!("curve offset             : {} px", persona.curve_offset);
    println!(
        "scroll aggressiveness    : {}",
        persona.scroll_aggressiveness
    );
    println!(
        "overshoot probability    : {}",
        persona.overshoot_probability
    );
    println!("mistake rate             : {}", persona.mistake_rate);
    println!("focus slips              : {}", persona.focus_slips);
    println!(
        "reading delay multiplier : {}",
        persona.reading_delay_multiplier
    );
    println!("mouse style              : {}", persona.mouse_style);
    println!(
        "dwell time               : {}..{} ms",
        persona.keystroke_dynamics.dwell_time_range.0,
        persona.keystroke_dynamics.dwell_time_range.1
    );
    println!(
        "flight time              : {}..{} ms",
        persona.keystroke_dynamics.flight_time_range.0,
        persona.keystroke_dynamics.flight_time_range.1
    );
    println!(
        "error correction         : {} ms",
        persona.keystroke_dynamics.error_correction_delay
    );
    println!(
        "jerk minimisation        : {}",
        persona.mouse_dynamics.jerk_minimization_factor
    );
    println!(
        "micro tremor             : {} px",
        persona.mouse_dynamics.micro_tremor_amplitude
    );
    println!(
        "submovements             : {}",
        persona.mouse_dynamics.submovement_count
    );
    println!(
        "focus to type            : {} s",
        persona.cognitive_latencies.focus_to_type_delay
    );
    println!(
        "post completion pause    : {} s",
        persona.cognitive_latencies.post_completion_pause
    );
    println!("backstory                : {}", persona.backstory);
    Ok(())
}

fn persona_catalogue(json: bool) -> Result<()> {
    let catalogue = StealthPersonaGenerator::personalities();
    if json {
        println!("{}", serde_json::to_string_pretty(catalogue)?);
        return Ok(());
    }
    println!("{:<34} {:<30} {:<20} device", "id", "label", "temperament");
    for entry in catalogue {
        println!(
            "{:<34} {:<30} {:<20} {}",
            entry.id, entry.label, entry.temperament, entry.device
        );
    }
    println!();
    println!("{} personalities", catalogue.len());
    Ok(())
}

#[derive(Debug, Args)]
struct RunArgs {
    /// Sessions root swept by the cleanup daemon.
    #[arg(long)]
    sessions: Option<PathBuf>,
    /// Seconds between cleanup sweeps.
    #[arg(long, default_value_t = 300)]
    cleanup_interval: u64,
    /// Age in seconds that makes a session stale.
    #[arg(long, default_value_t = 3_600)]
    max_session_age: u64,
    /// Skip the cleanup daemon.
    #[arg(long)]
    no_cleanup: bool,
    /// Proxy list URL refreshed in the background.
    #[arg(long)]
    proxy_source: Option<String>,
    /// Seconds between proxy refreshes.
    #[arg(long, default_value_t = 300)]
    proxy_interval: u64,
    /// Rotation strategy: static or rotating.
    #[arg(long, default_value = "rotating")]
    mode: String,
    /// Run the CDP tab monitor.
    #[arg(long)]
    monitor: bool,
    /// Tab monitor log file.
    #[arg(long)]
    monitor_log: Option<PathBuf>,
    /// Tab monitor poll interval in milliseconds.
    #[arg(long, default_value_t = 500)]
    monitor_interval_ms: u64,
    /// Stop after this many seconds instead of running until interrupted.
    #[arg(long)]
    for_secs: Option<u64>,
    /// Emit JSON.
    #[arg(long)]
    json: bool,
}

fn runtime() -> Result<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .context("building async runtime")
}

fn network(action: NetworkAction) -> Result<()> {
    match action {
        NetworkAction::Params { seed, json } => {
            let parameters = uc_browser::spoofed_network_parameters(seed);
            let extensions = parameters
                .get("tls_extension_count")
                .and_then(serde_json::Value::as_i64)
                .unwrap_or(12);
            let ciphers = uc_browser::ja4_cipher_suites(extensions);
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "parameters": parameters,
                        "http2_settings": uc_browser::http2_settings(),
                        "http2_window_update_delta": uc_browser::HTTP2_WINDOW_UPDATE_DELTA,
                        "ja4_ciphers": ciphers,
                    }))?
                );
            } else {
                println!("{}", serde_json::to_string_pretty(&parameters)?);
                println!("tls extensions : {extensions}");
                println!("ja4 ciphers    : {}", ciphers.join(", "));
                println!("http2 window   : {}", uc_browser::HTTP2_WINDOW_UPDATE_DELTA);
            }
            Ok(())
        }
        NetworkAction::Cookies { file, url, headed } => {
            let raw = std::fs::read_to_string(&file)
                .with_context(|| format!("reading {}", file.display()))?;
            let page = url.unwrap_or_else(|| "about:blank".to_string());
            let injected = cdp_session(page, headed, |runtime, session| {
                Ok(runtime.block_on(uc_browser::inject_cookies_json(session, &raw))?)
            })?;
            println!("injected {injected} cookie(s)");
            Ok(())
        }
        NetworkAction::Asn {
            proxy,
            db,
            probe_url,
            json,
        } => {
            let stealth = network_stealth(Vec::new(), db, probe_url);
            let runtime = runtime()?;
            let quality = runtime.block_on(stealth.validate_ip_quality(&proxy));
            if json {
                println!("{}", serde_json::to_string_pretty(&quality.to_json())?);
                return Ok(());
            }
            match &quality {
                uc_browser::IpQuality::Assessed {
                    ip,
                    asn,
                    organization,
                    residential,
                    source,
                } => {
                    println!("proxy       : {proxy}");
                    println!("egress ip   : {:?}", ip.map(|ip| ip.to_string()));
                    println!("asn         : {asn}");
                    println!("organisation: {organization}");
                    println!("residential : {residential}");
                    println!(
                        "source      : {}",
                        match source {
                            uc_browser::QualitySource::Local => "local GeoLite2",
                            uc_browser::QualitySource::Online => "on-line fallback",
                        }
                    );
                }
                uc_browser::IpQuality::NotFound { ip } => {
                    println!("proxy       : {proxy}");
                    println!("egress ip   : {ip}");
                    println!("result      : address not found in the local database");
                }
                uc_browser::IpQuality::Unavailable => {
                    println!("proxy       : {proxy}");
                    println!("result      : no verdict — neither source answered");
                }
            }
            Ok(())
        }
        NetworkAction::Rotate {
            file,
            db,
            probe_url,
            json,
        } => {
            let raw = std::fs::read_to_string(&file)
                .with_context(|| format!("reading {}", file.display()))?;
            let proxies: Vec<String> = raw
                .lines()
                .filter(|line| !line.trim().is_empty() && !line.trim_start().starts_with('#'))
                .map(|line| line.trim().to_string())
                .collect();
            let mut stealth = network_stealth(proxies, db, probe_url);
            let runtime = runtime()?;
            let chosen = runtime.block_on(stealth.next_proxy());
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "proxy": chosen,
                        "candidates": stealth.proxies().len(),
                    }))?
                );
                return Ok(());
            }
            match &chosen {
                Some(proxy) => println!("selected proxy: {proxy}"),
                None => println!("selected proxy: <none> (the list is empty)"),
            }
            Ok(())
        }
    }
}

fn network_stealth(
    proxies: Vec<String>,
    db: Option<PathBuf>,
    probe_url: Option<String>,
) -> uc_browser::NetworkStealth {
    let mut stealth = uc_browser::NetworkStealth::new(proxies);
    if let Some(db) = db {
        stealth = stealth.with_database(db);
    }
    if let Some(probe_url) = probe_url {
        stealth = stealth.with_probe_url(probe_url);
    }
    stealth
}

fn sessions_base(base: Option<PathBuf>) -> PathBuf {
    base.unwrap_or_else(|| uc_env::install_root().join("temp_sessions"))
}

fn sessions(action: SessionsAction) -> Result<()> {
    match action {
        SessionsAction::List { base, json } => {
            let manager = uc_browser::SessionIsolationManager::new(sessions_base(base))?;
            let rows = manager.registry_rows()?;
            if json {
                println!("{}", serde_json::to_string_pretty(&rows)?);
            } else if rows.is_empty() {
                println!("no sessions registered");
            } else {
                for row in &rows {
                    println!(
                        "{:<24} port {:<6} node {:<28} updated {}",
                        row["key"].as_str().unwrap_or_default(),
                        row["port"].as_i64().unwrap_or(0),
                        row["last_node"].as_str().unwrap_or_default(),
                        row["updated_at"].as_f64().unwrap_or(0.0),
                    );
                }
            }
            Ok(())
        }
        SessionsAction::Create { id, base } => {
            let manager = uc_browser::SessionIsolationManager::new(sessions_base(base))?;
            let allocation = manager.create_session(&id)?;
            println!("session : {}", allocation.session_id);
            println!("port    : {}", allocation.port);
            println!("profile : {}", allocation.data_dir.display());
            Ok(())
        }
        SessionsAction::Isolate {
            account,
            base,
            root,
            extensions: load_extensions,
            profile_directory,
            json,
        } => {
            let manager = uc_browser::SessionIsolationManager::new(sessions_base(base))?;
            let project_root = root.unwrap_or_else(uc_env::install_root);
            let isolated = manager.get_isolated_session(
                &account,
                load_extensions,
                &profile_directory,
                &project_root,
            )?;
            if json {
                let seeded = isolated.seeded.as_ref().map(|report| {
                    serde_json::json!({
                        "prefs": report.prefs_path.display().to_string(),
                        "written": report.prefs_written,
                        "extension_ids": report.extension_ids,
                        "pinned": report.pinned,
                    })
                });
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "session": isolated.session_id,
                        "port": isolated.port,
                        "profile": isolated.data_dir.display().to_string(),
                        "load_extension_arg": isolated.extension_arg,
                        "seeded": seeded,
                    }))?
                );
            } else {
                println!("session : {}", isolated.session_id);
                println!("port    : {}", isolated.port);
                println!("profile : {}", isolated.data_dir.display());
                if let Some(argument) = &isolated.extension_arg {
                    println!("ext arg : {argument}");
                }
                if let Some(report) = &isolated.seeded {
                    println!(
                        "prefs   : {} ({} extension(s), {} pinned, written={})",
                        report.prefs_path.display(),
                        report.extension_ids.len(),
                        report.pinned,
                        report.prefs_written
                    );
                }
            }
            Ok(())
        }
        SessionsAction::Cleanup { id, base } => {
            let manager = uc_browser::SessionIsolationManager::new(sessions_base(base))?;
            manager.cleanup_session(&id)?;
            println!("cleaned up session '{id}'");
            Ok(())
        }
        SessionsAction::Purge { stale, base } => {
            let manager = uc_browser::SessionIsolationManager::new(sessions_base(base))?;
            let removed = match stale {
                Some(seconds) => {
                    manager.purge_stale_sessions(std::time::Duration::from_secs(seconds))?
                }
                None => manager.purge_all()?,
            };
            println!("removed {removed} session director(ies)");
            Ok(())
        }
    }
}

fn extensions(
    root: Option<PathBuf>,
    prepare: bool,
    no_rektcaptcha: bool,
    json: bool,
) -> Result<()> {
    let root = root.unwrap_or_else(uc_env::install_root);
    let rotation = SolverRotation::open(&root);
    let planned_solver = rotation.state().active.clone();
    let prepared = prepare.then(|| {
        uc_env::load_chrome_extensions_for_solver(
            &root,
            uc_env::default_unpack_root(&root),
            !no_rektcaptcha,
            planned_solver.as_deref(),
        )
    });
    let dirs = match &prepared {
        Some(report) => report.unique_dirs(),
        None => uc_env::discover_extension_dirs(&root),
    };
    if dirs.is_empty() && prepared.is_none() && !json {
        println!("no unpacked extensions under {}", root.display());
        return Ok(());
    }
    let ids = uc_env::collect_extension_ids(&dirs);
    let load_arg = match &prepared {
        Some(report) => report.load_extension_arg(),
        None => uc_env::extension_load_arg(&dirs),
    };
    let failed: Vec<String> = prepared
        .as_ref()
        .map(|report| {
            report
                .failed
                .iter()
                .map(|path| path.display().to_string())
                .collect()
        })
        .unwrap_or_default();
    let recovered: Vec<String> = prepared
        .as_ref()
        .map(|report| {
            report
                .recovered
                .iter()
                .map(|path| path.display().to_string())
                .collect()
        })
        .unwrap_or_default();
    let plan = uc_env::plan_launch_dirs(&dirs, planned_solver.as_deref());
    if json {
        let rows: Vec<serde_json::Value> = ids
            .iter()
            .map(|(id, name)| {
                let solver = dirs
                    .iter()
                    .filter(|dir| {
                        uc_env::collect_extension_ids(std::slice::from_ref(dir)).contains_key(id)
                    })
                    .find_map(|dir| solver_catalogue::solver_for_dir(dir))
                    .map(|solver| solver.slug);
                serde_json::json!({"id": id, "name": name, "solver": solver})
            })
            .collect();
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "root": root.display().to_string(),
                "prepared": prepared.is_some(),
                "directories": dirs.len(),
                "load_extension_arg": load_arg,
                "failed": failed,
                "recovered": recovered,
                "extension_solver": plan.active,
                "solver_excluded": plan.excluded.iter().map(|path| path.display().to_string()).collect::<Vec<_>>(),
                "solver_available": plan.available,
                "extensions": rows,
            }))?
        );
        return Ok(());
    }
    println!("root    : {}", root.display());
    println!("dirs    : {}", dirs.len());
    if let Some(solver) = plan.active.as_deref() {
        println!("solver  : {solver} (one solver per launch)");
    }
    if !plan.excluded.is_empty() {
        println!("held back: {} solver director(ies)", plan.excluded.len());
    }
    if let Some(argument) = load_arg {
        println!("load arg: {argument}");
    }
    for path in &failed {
        println!("failed  : {path}");
    }
    for path in &recovered {
        println!("recovered: {path}");
    }
    for (id, name) in &ids {
        println!("{id}  {name}");
    }
    Ok(())
}

fn split_keys(raw: &str) -> Vec<String> {
    raw.split(',')
        .map(str::trim)
        .filter(|key| !key.is_empty())
        .map(str::to_string)
        .collect()
}

/// Key precedence: explicit `--keys`, then `OPENROUTER_API_KEYS`, then
/// `OPENROUTER_API_KEY`, then the settings file.
fn resolve_ai_keys(
    explicit: Option<&str>,
    env_multi: Option<&str>,
    env_single: Option<&str>,
    config_keys: &[String],
) -> Vec<String> {
    for raw in [explicit, env_multi, env_single].into_iter().flatten() {
        let keys = split_keys(raw);
        if !keys.is_empty() {
            return keys;
        }
    }
    config_keys.to_vec()
}

fn resolve_ai_settings(
    keys: Option<String>,
    config_path: Option<PathBuf>,
) -> Result<(Vec<String>, String)> {
    let (config_keys, preferred_model) = match config_path {
        Some(path) => {
            let config = AppConfig::from_file(&path)
                .with_context(|| format!("loading settings from {}", path.display()))?;
            (config.openrouter_keys, config.preferred_model)
        }
        None => (Vec::new(), String::new()),
    };
    let env_multi = std::env::var("OPENROUTER_API_KEYS").ok();
    let env_single = std::env::var("OPENROUTER_API_KEY").ok();
    let resolved = resolve_ai_keys(
        keys.as_deref(),
        env_multi.as_deref(),
        env_single.as_deref(),
        &config_keys,
    );
    Ok((resolved, preferred_model))
}

/// Solver secrets with every `auto` model already resolved from the catalogue.
fn solver_secrets_with_catalogue() -> uc_env::solvers::SolverSecrets {
    let catalog = ensure_model_catalog(false, None);
    uc_env::solvers::SolverSecrets::from_env().with_resolved_models(&catalog)
}

/// Where the discovered model catalogue lives for this install.
fn model_catalog_path() -> PathBuf {
    uc_core::ai_catalog::catalog_path_in(&uc_env::install_root())
}

/// Load the catalogue and, when `force` or a configured provider's entry is
/// stale, refresh it from the providers' own `/models` endpoints.
///
/// Every configured provider is asked at most once per TTL, and a failure keeps
/// the previous models with the error recorded, so a flaky endpoint degrades to
/// the last known catalogue rather than to nothing. Bedrock has no listing
/// endpoint for bearer-token keys, so it always resolves from the static default.
fn ensure_model_catalog(
    force: bool,
    providers: Option<&[uc_core::ai::ByokConfig]>,
) -> uc_core::ai_catalog::ModelCatalog {
    let path = model_catalog_path();
    let mut catalog = uc_core::ai_catalog::ModelCatalog::load(&path);
    let owned;
    let chain: &[uc_core::ai::ByokConfig] = match providers {
        Some(providers) => providers,
        None => {
            owned = uc_core::ai::ByokConfig::chain_from_env();
            &owned
        }
    };
    if chain.is_empty() {
        return catalog;
    }
    let now = uc_core::ai_catalog::unix_now();
    let stale = force
        || chain.iter().any(|config| {
            catalog
                .fresh_entry(config.provider_id(), now, uc_core::ai_catalog::DEFAULT_TTL)
                .is_none()
        });
    if !stale {
        return catalog;
    }
    let runtime = match tokio::runtime::Runtime::new() {
        Ok(runtime) => runtime,
        Err(error) => {
            tracing::warn!("[AICatalog] no runtime for model discovery: {error}");
            return catalog;
        }
    };
    let http = match reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(20))
        .build()
    {
        Ok(http) => http,
        Err(error) => {
            tracing::warn!("[AICatalog] discovery client failed: {error}");
            return catalog;
        }
    };
    runtime.block_on(catalog.refresh(&http, chain, now, uc_core::ai_catalog::DEFAULT_TTL));
    catalog.prune(now, std::time::Duration::from_secs(60 * 60 * 24 * 30));
    if let Err(error) = catalog.save(&path) {
        tracing::warn!("[AICatalog] could not persist {}: {error}", path.display());
    }
    catalog
}

fn ai_client(
    keys: Option<String>,
    config_path: Option<PathBuf>,
    model: Option<String>,
    byok: Option<uc_core::ai::ByokConfig>,
) -> Result<OpenRouterClient> {
    let (resolved_keys, preferred_model) = resolve_ai_settings(keys, config_path)?;
    let client = match byok {
        Some(byok) => OpenRouterClient::new(resolved_keys).with_byok(vec![byok]),
        None => OpenRouterClient::new(resolved_keys).with_byok_from_env(),
    };
    let catalog = ensure_model_catalog(false, Some(client.byok()));
    let client = client.with_model_catalog(catalog);
    let model = model.or({
        if preferred_model.is_empty() {
            None
        } else {
            Some(preferred_model)
        }
    });
    Ok(match model {
        Some(model) => client.with_default_model(model),
        None => client,
    })
}

/// Resolve the BYOK provider from explicit flags, falling back to the
/// environment for anything the flags leave out.
fn byok_config_from(
    provider: Option<&str>,
    base_url: Option<&str>,
    model: Option<&str>,
    api_key: Option<&str>,
) -> Result<Option<uc_core::ai::ByokConfig>> {
    let mut config = match provider {
        Some(id) => {
            let provider = uc_core::ai::provider_by_id(id).with_context(|| {
                format!("unknown AI provider '{id}'; run `uc ai providers` for the list")
            })?;
            uc_core::ai::ByokConfig::from_env_provider(provider).unwrap_or_else(|| {
                uc_core::ai::ByokConfig {
                    provider,
                    api_key: String::new(),
                    base_url: provider.default_base_url.to_string(),
                    model: provider.default_model.to_string(),
                    api_version: None,
                    account_id: None,
                    region: None,
                }
            })
        }
        None => {
            if base_url.is_none() && model.is_none() && api_key.is_none() {
                return Ok(None);
            }
            uc_core::ai::ByokConfig::from_env()
                .context("no provider selected; pass --provider or set UC_AI_PROVIDER")?
        }
    };
    if let Some(value) = base_url {
        config.base_url = value.trim().to_string();
    }
    if let Some(value) = model {
        config.model = value.trim().to_string();
    }
    if let Some(value) = api_key {
        config.api_key = value.trim().to_string();
    }
    Ok(Some(config))
}

fn list_ai_providers(json: bool, refresh: bool) -> Result<()> {
    let chain = uc_core::ai::ByokConfig::chain_from_env();
    let catalog = ensure_model_catalog(refresh, Some(&chain));
    let now = uc_core::ai_catalog::unix_now();
    let configured: Vec<&str> = chain.iter().map(|config| config.provider_id()).collect();
    let resolved = |provider: &uc_core::ai::AiProvider| -> Option<String> {
        let config = chain
            .iter()
            .find(|config| config.provider_id() == provider.id)?;
        Some(
            catalog
                .resolve(
                    config,
                    None,
                    provider.supports_vision,
                    now,
                    uc_core::ai_catalog::DEFAULT_TTL,
                )
                .model,
        )
    };
    if json {
        let providers: Vec<serde_json::Value> = uc_core::ai::PROVIDERS
            .iter()
            .map(|provider| {
                serde_json::json!({
                    "id": provider.id,
                    "name": provider.name,
                    "protocol": provider.protocol.as_str(),
                    "vision": provider.supports_vision,
                    "default_model": provider.default_model,
                    "default_base_url": provider.default_base_url,
                    "env_keys": provider.env_keys,
                    "env_model": provider.env_model,
                    "env_base_url": provider.env_base_url,
                    "configured": configured.contains(&provider.id),
                    "resolved_model": resolved(provider),
                    "discovered": catalog
                        .fresh_entry(
                            provider.id,
                            now,
                            uc_core::ai_catalog::DEFAULT_TTL,
                        )
                        .map(|entry| entry.models.iter().map(|model| model.id.clone()).collect::<Vec<_>>())
                        .unwrap_or_default(),
                    "discovery_error": catalog
                        .entry(provider.id)
                        .and_then(|entry| entry.error.clone()),
                    "docs": provider.docs_url,
                })
            })
            .collect();
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "chain": chain.iter().map(uc_core::ai::describe).collect::<Vec<_>>(),
                "providers": providers,
            }))?
        );
        return Ok(());
    }
    println!(
        "{:<14} {:<22} {:<26} {:<7} {:<6} {:<28} key variable",
        "provider", "name", "protocol", "vision", "ready", "model"
    );
    for provider in uc_core::ai::PROVIDERS.iter() {
        println!(
            "{} {} {} {:<7} {:<6} {} {}",
            column(provider.id, 14),
            column(provider.name, 22),
            column(provider.protocol.as_str(), 26),
            if provider.supports_vision {
                "yes"
            } else {
                "no"
            },
            if configured.contains(&provider.id) {
                "yes"
            } else {
                "-"
            },
            column(
                &resolved(provider).unwrap_or_else(|| provider.default_model.to_string()),
                28
            ),
            provider.env_keys.join(", ")
        );
    }
    println!();
    if chain.is_empty() {
        println!(
            "No provider configured. Set UC_AI_PROVIDER plus UC_AI_API_KEY (or a provider key \
             such as ANTHROPIC_API_KEY) to enable the universal BYOK path."
        );
    } else {
        println!("Resolved chain (first win, in order):");
        for config in &chain {
            println!("  - {}", uc_core::ai::describe(config));
        }
    }
    Ok(())
}

/// `uc ai models`: what each provider serves, what `auto` resolves to, and why.
fn list_ai_models(provider: Option<String>, refresh: bool, json: bool) -> Result<()> {
    let chain = uc_core::ai::ByokConfig::chain_from_env();
    let catalog = ensure_model_catalog(refresh, Some(&chain));
    let now = uc_core::ai_catalog::unix_now();
    let selected: Vec<&uc_core::ai::AiProvider> = match provider.as_deref() {
        Some(id) => vec![uc_core::ai::provider_by_id(id)
            .with_context(|| format!("unknown provider `{id}`; `uc ai providers` lists them"))?],
        None => uc_core::ai::PROVIDERS.iter().collect(),
    };

    let rows: Vec<serde_json::Value> = selected
        .iter()
        .map(|provider| {
            let config = chain
                .iter()
                .find(|config| config.provider_id() == provider.id);
            let entry = catalog.entry(provider.id);
            let resolution = config.map(|config| {
                catalog.resolve(
                    config,
                    None,
                    provider.supports_vision,
                    now,
                    uc_core::ai_catalog::DEFAULT_TTL,
                )
            });
            serde_json::json!({
                "id": provider.id,
                "name": provider.name,
                "configured": config.is_some(),
                "fetched_at": entry.map(|entry| entry.fetched_at),
                "endpoint": entry.map(|entry| entry.source.clone()),
                "models": entry
                    .map(|entry| entry.models.iter().map(|model| model.id.clone()).collect::<Vec<_>>())
                    .unwrap_or_default(),
                "discovery_error": entry.and_then(|entry| entry.error.clone()),
                "resolved_model": resolution.as_ref().map(|resolution| resolution.model.clone()),
                "resolved_source": resolution.as_ref().map(|resolution| resolution.source.as_str()),
                "static_default": provider.default_model,
            })
        })
        .collect();

    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "path": model_catalog_path().display().to_string(),
                "ttl_seconds": uc_core::ai_catalog::DEFAULT_TTL.as_secs(),
                "providers": rows,
            }))?
        );
        return Ok(());
    }

    println!("catalogue: {}", model_catalog_path().display());
    println!(
        "ttl      : {}",
        format_duration(uc_core::ai_catalog::DEFAULT_TTL)
    );
    for row in &rows {
        let id = row["id"].as_str().unwrap_or_default();
        let count = row["models"]
            .as_array()
            .map(|models| models.len())
            .unwrap_or(0);
        let resolved = row["resolved_model"].as_str().unwrap_or("—");
        let source = row["resolved_source"].as_str().unwrap_or("—");
        println!();
        println!("{id}  ({count} discovered)  →  {resolved}  [{source}]");
        if let Some(error) = row["discovery_error"].as_str() {
            println!("    discovery error: {error}");
        }
        for model in row["models"]
            .as_array()
            .map(|models| models.iter().filter_map(|model| model.as_str()).take(6))
            .into_iter()
            .flatten()
        {
            println!("    {model}");
        }
    }
    if chain.is_empty() {
        println!();
        println!("No provider configured, so nothing was queried. Set UC_AI_PROVIDER and a key.");
    }
    Ok(())
}

/// Pad a table cell to `width`, truncating with an ellipsis when it overflows.
fn column(text: &str, width: usize) -> String {
    let length = text.chars().count();
    if length <= width {
        return format!("{text:<width$}");
    }
    let kept: String = text.chars().take(width.saturating_sub(1)).collect();
    format!("{kept}…")
}

fn format_duration(duration: std::time::Duration) -> String {
    let seconds = duration.as_secs();
    // Zero is technically a multiple of every unit; reporting "0h" for a
    // sub-second run would misrepresent it.
    if seconds == 0 {
        format!("{seconds}s")
    } else if seconds.is_multiple_of(3600) {
        format!("{}h", seconds / 3600)
    } else if seconds.is_multiple_of(60) {
        format!("{}m", seconds / 60)
    } else {
        format!("{seconds}s")
    }
}

fn ai(action: AiAction) -> Result<()> {
    match action {
        AiAction::Json {
            prompt,
            model,
            temperature,
            retries,
            keys,
            config,
            provider,
            base_url,
            api_key,
        } => {
            let byok = byok_config_from(
                provider.as_deref(),
                base_url.as_deref(),
                model.as_deref(),
                api_key.as_deref(),
            )?;
            let client = ai_client(keys, config, model, byok)?;
            let runtime = runtime()?;
            let value =
                runtime.block_on(client.chat_json(&prompt, None, temperature, Some(retries)))?;
            println!("{}", serde_json::to_string_pretty(&value)?);
            Ok(())
        }
        AiAction::Text {
            prompt,
            model,
            temperature,
            retries,
            keys,
            config,
            provider,
            base_url,
            api_key,
        } => {
            let byok = byok_config_from(
                provider.as_deref(),
                base_url.as_deref(),
                model.as_deref(),
                api_key.as_deref(),
            )?;
            let client = ai_client(keys, config, model, byok)?;
            let runtime = runtime()?;
            let text =
                runtime.block_on(client.chat_text(&prompt, None, temperature, Some(retries)))?;
            println!("{text}");
            Ok(())
        }
        AiAction::Persona { json } => {
            let integration = OpenRouterIntegration::new(Vec::new());
            let persona = integration.generate_stealth_persona_sync();
            if json {
                println!("{}", serde_json::to_string_pretty(&persona)?);
            } else {
                println!(
                    "type                  : {}",
                    persona["type"].as_str().unwrap_or_default()
                );
                println!(
                    "name                  : {}",
                    persona["name"].as_str().unwrap_or_default()
                );
                println!("wpm                   : {}", persona["wpm"]);
                println!("hesitation            : {}", persona["hesitation"]);
                println!("curve_offset          : {}", persona["curve_offset"]);
                println!(
                    "scroll_aggressiveness : {}",
                    persona["scroll_aggressiveness"]
                );
            }
            Ok(())
        }
        AiAction::Providers { json, refresh } => list_ai_providers(json, refresh),
        AiAction::Models {
            provider,
            refresh,
            json,
        } => list_ai_models(provider, refresh, json),
    }
}

fn extension_config(port: u16, root: Option<PathBuf>, timeout: u64, json: bool) -> Result<()> {
    let runtime = runtime()?;
    let root = root.unwrap_or_else(uc_env::install_root);
    let dirs = uc_env::discover_extension_dirs(&root);
    let report = runtime.block_on(uc_browser::configure_extensions_post_launch(
        port,
        &dirs,
        Some(std::time::Duration::from_secs(timeout)),
    ));
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "debug_port": report.debug_port,
                "configured": report.configured,
                "expected": report.expected,
                "success": report.success(),
                "error": report.error,
            }))?
        );
        return Ok(());
    }
    println!("port       : {}", report.debug_port);
    println!("configured : {}", report.configured.len());
    for id in &report.configured {
        println!("  {id}");
    }
    if let Some(error) = &report.error {
        println!("error      : {error}");
    }
    println!(
        "result     : {}",
        if report.success() {
            "configured"
        } else {
            "not configured"
        }
    );
    Ok(())
}

struct DiscoverOptions {
    url: String,
    config: Option<PathBuf>,
    keys: Option<String>,
    model: Option<String>,
    html_only: bool,
    headed: bool,
    no_cache: bool,
    root: Option<PathBuf>,
    json: bool,
}

fn discover(options: DiscoverOptions) -> Result<()> {
    let runtime = runtime()?;
    let root = options.root.unwrap_or_else(uc_env::install_root);

    let settings = match &options.config {
        Some(path) => AppConfig::from_file(path)
            .with_context(|| format!("loading settings from {}", path.display()))?,
        None => get_config().as_ref().clone(),
    };
    let (resolved_keys, preferred_model) =
        resolve_ai_settings(options.keys, options.config.clone())?;

    let ai = AiSettings {
        api_keys: resolved_keys,
        preferred_model: options.model.unwrap_or(preferred_model),
        claude_proxy_url: settings.claude_proxy_url.clone(),
        claude_proxy_model: settings.claude_proxy_model.clone(),
        claude_proxy_enabled: settings.claude_proxy_enabled,
        openrouter_url: None,
    };

    let capture = if options.html_only {
        None
    } else {
        Some(CaptureOptions {
            target_url: options.url.clone(),
            proxy: None,
            user_agent: None,
            headless: !options.headed,
            extensions: uc_env::load_chrome_extensions_for_solver(
                &root,
                uc_env::default_unpack_root(&root),
                true,
                SolverRotation::open(&root).state().active.as_deref(),
            )
            .unique_dirs(),
            developer_mode: true,
            fields_sequence: Vec::new(),
        })
    };

    let database_path = default_cache_path(&root);
    let cache = if options.no_cache {
        None
    } else {
        Some(DiscoveryCache::new(&database_path))
    };
    let manager = DiscoveryManager::new(
        ai,
        capture,
        AgentBrowserRunner::native(),
        cache,
        &database_path,
    );

    let result = runtime.block_on(manager.run(&options.url, &|message: &str| info!("{message}")));
    let Some(result) = result else {
        bail!("discovery produced no validated result for {}", options.url);
    };

    if options.json {
        println!("{}", serde_json::to_string_pretty(&result.to_gui_dict())?);
        return Ok(());
    }
    for (field, value) in result.to_gui_dict() {
        println!("{field:<24} {value}");
    }
    let missing = result.missing_fields();
    if !missing.is_empty() {
        println!("missing                  {}", missing.join(", "));
    }
    Ok(())
}

fn cdp_session<T>(
    start_url: String,
    headed: bool,
    action: impl FnOnce(&tokio::runtime::Runtime, &mut CdpSession) -> Result<T>,
) -> Result<T> {
    let binary =
        uc_env::find_chrome_binary().context("Chrome is not installed; install Chrome first")?;
    let profile_dir = uc_env::install_root()
        .join("temp_sessions")
        .join(format!("_uc_session_{}", std::process::id()));
    let options = LaunchOptions::new(binary, profile_dir)
        .with_headless(!headed)
        .with_start_url(start_url.clone());
    let runtime = runtime()?;
    let mut browser = runtime.block_on(launch(&options))?;
    runtime.block_on(browser.prune_tabs(None, Some(&start_url)))?;
    let mut session = runtime.block_on(CdpSession::attach(&browser, Some(&start_url)))?;
    let result = action(&runtime, &mut session);
    browser.kill();
    result
}

fn browser(action: BrowserAction) -> Result<()> {
    match action {
        BrowserAction::Click {
            selector,
            url,
            headed,
            seed,
        } => {
            let page = url.unwrap_or_else(|| "about:blank".to_string());
            let mut rng = match seed {
                Some(seed) => rand::rngs::StdRng::seed_from_u64(seed),
                None => rand::rngs::StdRng::from_rng(&mut rand::rng()),
            };
            let outcome = cdp_session(page, headed, |runtime, session| {
                let geometry = runtime.block_on(session.evaluate(
                    &format!(
                        "(() => {{ const el = document.querySelector({}); if (!el) return null; const r = el.getBoundingClientRect(); return {{x: r.x + r.width / 2, y: r.y + r.height / 2, width: r.width, height: r.height}}; }})()",
                        serde_json::to_string(&selector)?
                    ),
                    false,
                ))?;
                if geometry.is_null() {
                    bail!("selector '{selector}' did not match an element");
                }
                let x = geometry
                    .get("x")
                    .and_then(serde_json::Value::as_f64)
                    .unwrap_or(0.0);
                let y = geometry
                    .get("y")
                    .and_then(serde_json::Value::as_f64)
                    .unwrap_or(0.0);
                let width = geometry
                    .get("width")
                    .and_then(serde_json::Value::as_f64)
                    .unwrap_or(100.0);
                let height = geometry
                    .get("height")
                    .and_then(serde_json::Value::as_f64)
                    .unwrap_or(30.0);
                let outcome = runtime.block_on(uc_browser::move_mouse_stealth(
                    session,
                    (0.0, 0.0),
                    (x, y),
                    (width, height),
                    true,
                    &mut rng,
                ))?;
                runtime.block_on(session.click_at(x, y))?;
                Ok(outcome)
            })?;
            println!("misclicked : {}", outcome.misclicked);
            println!("points     : {}", outcome.points);
            Ok(())
        }
        BrowserAction::Type {
            selector,
            text,
            url,
            headed,
            seed,
        } => {
            let page = url.unwrap_or_else(|| "about:blank".to_string());
            let persona = match seed {
                Some(seed) => uc_personas::StealthPersonaGenerator::generate_seeded_now(seed),
                None => uc_personas::StealthPersonaGenerator::generate(),
            };
            let mut rng = match seed {
                Some(seed) => rand::rngs::StdRng::seed_from_u64(seed),
                None => rand::rngs::StdRng::from_rng(&mut rand::rng()),
            };
            let stats = cdp_session(page, headed, |runtime, session| {
                runtime.block_on(uc_browser::interaction::focus_selector(session, &selector))?;
                Ok(runtime.block_on(uc_browser::type_text(session, &text, &persona, &mut rng))?)
            })?;
            println!("wpm         : {}", stats.wpm);
            println!("characters  : {}", stats.characters);
            println!("corrections : {}", stats.corrections);
            Ok(())
        }
        BrowserAction::Find {
            field,
            url,
            headed,
            json,
        } => {
            let kind = uc_kernel::heuristics::FieldKind::parse(&field)
                .with_context(|| format!("unknown field role '{field}'"))?;
            let page = url.unwrap_or_else(|| "about:blank".to_string());
            let found = cdp_session(page, headed, |runtime, session| {
                Ok(runtime.block_on(uc_browser::find_field(session, kind))?)
            })?;
            match found {
                Some(candidate) => {
                    if json {
                        println!("{}", serde_json::to_string_pretty(&candidate)?);
                    } else {
                        println!("selector : {}", candidate.selector);
                        println!("tag      : {}", candidate.element.tag);
                        println!("displayed: {}", candidate.element.displayed);
                        println!("enabled  : {}", candidate.element.enabled);
                    }
                    Ok(())
                }
                None => bail!("no '{}' field matched the heuristic corpus", kind.key()),
            }
        }
        BrowserAction::DetectError { kind, url, headed } => {
            let category = uc_kernel::heuristics::ErrorKind::parse(&kind)
                .with_context(|| format!("unknown error category '{kind}'"))?;
            let page = url.unwrap_or_else(|| "about:blank".to_string());
            let detected = cdp_session(page, headed, |runtime, session| {
                Ok(runtime.block_on(uc_browser::detect_error(session, category))?)
            })?;
            match detected {
                Some(detected) => {
                    println!("pattern : {}", detected.pattern);
                    println!("text    : {}", detected.text);
                    Ok(())
                }
                None => bail!("no '{}' pattern matched the page text", category.key()),
            }
        }
        BrowserAction::Eval {
            script,
            url,
            headed,
            await_promise,
        } => {
            let page = url.unwrap_or_else(|| "about:blank".to_string());
            let value = cdp_session(page, headed, |runtime, session| {
                Ok(runtime.block_on(session.evaluate(&script, await_promise))?)
            })?;
            println!("{}", serde_json::to_string_pretty(&value)?);
            Ok(())
        }
        BrowserAction::Probe {
            headed,
            url,
            profile,
            extension_load,
            json,
        } => {
            let binary = uc_env::find_chrome_binary()
                .context("Chrome is not installed; install Chrome or set UC_CHROME_BINARY")?;
            let profile_dir = profile.unwrap_or_else(|| {
                uc_env::install_root()
                    .join("temp_sessions")
                    .join(format!("_uc_probe_{}", std::process::id()))
            });
            let mut options = LaunchOptions::new(binary, profile_dir)
                .with_headless(!headed)
                .with_start_url(url.unwrap_or_else(|| "about:blank".to_string()));
            if extension_load.extensions {
                let root = extension_load.root.unwrap_or_else(uc_env::install_root);
                let report = uc_env::load_chrome_extensions_for_solver(
                    &root,
                    uc_env::default_unpack_root(&root),
                    true,
                    SolverRotation::open(&root).state().active.as_deref(),
                );
                let mut arguments = uc_browser::solver_switchboard::switchboard_arguments();
                if let Some(argument) = report.load_extension_arg() {
                    arguments.push(format!("--load-extension={argument}"));
                }
                options = options.with_extra_arguments(arguments);
            }
            let runtime = runtime()?;
            let mut browser = runtime.block_on(launch(&options))?;
            let version = runtime.block_on(browser.version())?;
            let kept = runtime.block_on(browser.prune_tabs(None, options.start_url.as_deref()))?;
            let targets = runtime.block_on(browser.targets())?;
            let banner = version
                .get("Browser")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("<unknown>");
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "port": browser.port(),
                        "pid": browser.pid(),
                        "browser": banner,
                        "profile": browser.user_data_dir(),
                        "pruned_to": kept,
                        "page_targets": targets.iter().filter(|target| target.target_type == "page").count(),
                    }))?
                );
            } else {
                println!("browser  : {banner}");
                println!("port     : {}", browser.port());
                println!("pid      : {}", browser.pid());
                println!("profile  : {}", browser.user_data_dir().display());
                println!("pruned to: {kept:?}");
                println!(
                    "pages    : {}",
                    targets
                        .iter()
                        .filter(|target| target.target_type == "page")
                        .count()
                );
            }
            browser.kill();
            Ok(())
        }
        BrowserAction::Discover {
            url,
            model,
            keys,
            config,
            headed,
            json,
        } => {
            let binary = uc_env::find_chrome_binary()
                .context("Chrome is not installed; install Chrome or set UC_CHROME_BINARY")?;
            let profile_dir = uc_env::install_root()
                .join("temp_sessions")
                .join(format!("_uc_selectors_{}", std::process::id()));
            let options = LaunchOptions::new(binary, profile_dir)
                .with_headless(!headed)
                .with_start_url(url.clone());
            let runtime = runtime()?;
            let mut browser = runtime.block_on(launch(&options))?;
            runtime.block_on(browser.prune_tabs(None, Some(&url)))?;
            let mut session = runtime.block_on(CdpSession::attach(&browser, Some(&url)))?;
            runtime.block_on(session.navigate(&url))?;

            let (resolved_keys, preferred_model) = resolve_ai_settings(keys, config.clone())?;
            let model = model.unwrap_or(preferred_model);
            let client = uc_integrations::openrouter::OpenRouterClient::new(resolved_keys);
            let enabled = config.is_some() || !model.is_empty();
            let ai = SelectorDiscoveryAi {
                client,
                model,
                enabled,
            };
            let result = if ai.enabled {
                runtime.block_on(uc_browser::discover_selectors(
                    &mut session,
                    &url,
                    Some(&ai),
                ))
            } else {
                runtime.block_on(uc_browser::discover_without_ai(&mut session))
            };
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "url": url,
                        "username": result.as_ref().map(|s| s.username.clone()),
                        "password": result.as_ref().map(|s| s.password.clone()),
                        "submit": result.as_ref().map(|s| s.submit.clone()),
                        "confident": result.as_ref().map(|s| s.is_confident()).unwrap_or(false),
                    }))?
                );
            } else {
                println!("url      : {url}");
                match &result {
                    Some(selectors) => {
                        println!("username : {}", selectors.username);
                        println!("password : {}", selectors.password);
                        println!("submit   : {}", selectors.submit);
                        println!("confident: {}", selectors.is_confident());
                    }
                    None => println!("result   : no selectors discovered"),
                }
            }
            browser.kill();
            Ok(())
        }
        BrowserAction::Stealth {
            url,
            languages,
            headed,
            json,
        } => {
            let binary = uc_env::find_chrome_binary()
                .context("Chrome is not installed; install Chrome or set UC_CHROME_BINARY")?;
            let profile_dir = uc_env::install_root()
                .join("temp_sessions")
                .join(format!("_uc_stealth_{}", std::process::id()));
            let start_url = url.unwrap_or_else(|| "about:blank".to_string());
            let options = LaunchOptions::new(binary, profile_dir)
                .with_headless(!headed)
                .with_start_url(start_url.clone());
            let runtime = runtime()?;
            let mut browser = runtime.block_on(launch(&options))?;
            let mut session = runtime.block_on(CdpSession::attach(&browser, Some(&start_url)))?;
            let mut config = uc_browser::StealthConfig::default();
            if let Some(languages) = languages {
                if !languages.is_empty() {
                    config.languages = languages;
                }
            }
            let applied = runtime.block_on(uc_browser::apply_stealth(&mut session, &config));
            let report = runtime.block_on(uc_browser::probe_stealth(&mut session));
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "url": start_url,
                        "applied": applied,
                        "report": report,
                    }))?
                );
            } else {
                println!("url       : {start_url}");
                println!("applied   : {applied}");
                match &report {
                    Some(report) => {
                        println!("webdriver : {}", report["webdriver"]);
                        println!("platform  : {}", report["platform"]);
                        println!("vendor    : {}", report["vendor"]);
                        println!("languages : {}", report["languages"]);
                        println!("plugins   : {}", report["plugins"]);
                        println!(
                            "webgl     : {} / {}",
                            report["webglVendor"], report["webglRenderer"]
                        );
                    }
                    None => println!("report    : <unavailable>"),
                }
            }
            browser.kill();
            Ok(())
        }
        BrowserAction::Hid {
            x,
            y,
            click,
            text,
            json,
        } => {
            if !uc_browser::HidEventSpoofer::available() {
                bail!("SendInput is Windows-only; hardware-level injection is unavailable here");
            }
            let spoofer = uc_browser::HidEventSpoofer::new();
            let mut moved = false;
            if let (Some(x), Some(y)) = (x, y) {
                spoofer.move_mouse(x, y, uc_browser::hid::DEFAULT_PATH_DELAY_MS);
                moved = true;
            }
            let mut clicked = false;
            match click.as_str() {
                "left" => {
                    spoofer.left_click(uc_browser::hid::DEFAULT_HOLD_MS);
                    clicked = true;
                }
                "right" => {
                    spoofer.right_click(uc_browser::hid::DEFAULT_HOLD_MS);
                    clicked = true;
                }
                "none" => {}
                other => bail!("unknown click button '{other}': use left, right, or none"),
            }
            let mut typed = 0usize;
            if let Some(value) = &text {
                for character in value.chars() {
                    if !character.is_control() {
                        spoofer.type_char(character, uc_browser::hid::DEFAULT_HOLD_MS);
                        typed += 1;
                    }
                }
            }
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "moved": moved,
                        "clicked": clicked,
                        "typed": typed,
                    }))?
                );
            } else {
                println!("moved   : {moved}");
                println!("clicked : {clicked}");
                println!("typed   : {typed}");
            }
            Ok(())
        }
        BrowserAction::Cloudflare {
            url,
            attempts,
            delay,
            headed,
            json,
        } => {
            let binary = uc_env::find_chrome_binary()
                .context("Chrome is not installed; install Chrome or set UC_CHROME_BINARY")?;
            let profile_dir = uc_env::install_root()
                .join("temp_sessions")
                .join(format!("_uc_cloudflare_{}", std::process::id()));
            let start_url = url.unwrap_or_else(|| "about:blank".to_string());
            let options = LaunchOptions::new(binary, profile_dir)
                .with_headless(!headed)
                .with_start_url(start_url.clone());
            let runtime = runtime()?;
            let mut browser = runtime.block_on(launch(&options))?;
            runtime.block_on(browser.prune_tabs(None, Some(&start_url)))?;
            let mut session = runtime.block_on(CdpSession::attach(&browser, Some(&start_url)))?;
            let solver_options = uc_browser::SolverOptions {
                max_attempts: attempts.max(1),
                attempt_delay: std::time::Duration::from_secs(delay),
                settle_delay: std::time::Duration::from_secs(5),
            };
            let outcome = runtime.block_on(uc_browser::solve_cloudflare_challenge(
                &mut session,
                &solver_options,
            ));
            let status = match outcome {
                uc_browser::SolveOutcome::NotDetected => "not_detected",
                uc_browser::SolveOutcome::Solved { .. } => "solved",
                uc_browser::SolveOutcome::Failed { .. } => "failed",
            };
            if json {
                let attempts_made = match outcome {
                    uc_browser::SolveOutcome::NotDetected => 0,
                    uc_browser::SolveOutcome::Solved { attempts }
                    | uc_browser::SolveOutcome::Failed { attempts } => attempts,
                };
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "url": start_url,
                        "status": status,
                        "attempts": attempts_made,
                    }))?
                );
            } else {
                println!("url      : {start_url}");
                println!("status   : {status}");
                if let uc_browser::SolveOutcome::Failed { attempts } = outcome {
                    println!("attempts : {attempts}");
                }
            }
            browser.kill();
            Ok(())
        }
        BrowserAction::Purge {
            user_data,
            yes,
            json,
        } => browser_purge(user_data, yes, json),
        BrowserAction::RotateHwid { node_id, eco, json } => {
            let options = uc_browser::HwidOptions {
                node_id: node_id.as_deref(),
                disable_entropy: eco,
                base_dir: uc_env::install_root(),
            };
            let outcome = uc_browser::rotate_hwid_with(&options, &uc_browser::SystemRegistry);
            if json {
                let document = match &outcome {
                    uc_browser::HwidOutcome::Rotated {
                        guid,
                        entropy_validated,
                    } => serde_json::json!({
                        "status": "rotated",
                        "guid": guid,
                        "entropy_validated": entropy_validated,
                    }),
                    uc_browser::HwidOutcome::SkippedByClock { guid } => serde_json::json!({
                        "status": "skipped_by_clock",
                        "guid": guid,
                    }),
                    uc_browser::HwidOutcome::UnsupportedPlatform => {
                        serde_json::json!({"status": "unsupported_platform"})
                    }
                    uc_browser::HwidOutcome::PermissionDenied => {
                        serde_json::json!({"status": "permission_denied"})
                    }
                    uc_browser::HwidOutcome::Failed(reason) => {
                        serde_json::json!({"status": "failed", "error": reason})
                    }
                };
                println!("{}", serde_json::to_string_pretty(&document)?);
                return Ok(());
            }
            match outcome {
                uc_browser::HwidOutcome::Rotated {
                    guid,
                    entropy_validated,
                } => println!("rotated     : {guid} (entropy_validated={entropy_validated})"),
                uc_browser::HwidOutcome::SkippedByClock { guid } => {
                    println!("skipped     : another node already rotated ({guid:?})")
                }
                uc_browser::HwidOutcome::UnsupportedPlatform => {
                    println!("unsupported : HWID rotation is Windows-only")
                }
                uc_browser::HwidOutcome::PermissionDenied => {
                    println!("denied      : run as Administrator to rotate the HWID")
                }
                uc_browser::HwidOutcome::Failed(reason) => println!("failed      : {reason}"),
            }
            Ok(())
        }
        BrowserAction::ReinstallPortable { dir, json } => {
            let report = uc_browser::wipe_fingerprint_state(&dir);
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "dir": dir.display().to_string(),
                        "created": report.created,
                        "wiped_dirs": report
                            .wiped_dirs
                            .iter()
                            .map(|path| path.display().to_string())
                            .collect::<Vec<_>>(),
                        "removed_files": report
                            .removed_files
                            .iter()
                            .map(|path| path.display().to_string())
                            .collect::<Vec<_>>(),
                        "failures": report
                            .failures
                            .iter()
                            .map(|path| path.display().to_string())
                            .collect::<Vec<_>>(),
                    }))?
                );
                return Ok(());
            }
            println!("dir         : {}", dir.display());
            println!("created     : {}", report.created);
            println!("wiped dirs  : {}", report.wiped_dirs.len());
            println!("removed     : {}", report.removed_files.len());
            println!("failures    : {}", report.failures.len());
            Ok(())
        }
    }
}

fn update(action: UpdateAction) -> Result<()> {
    match action {
        UpdateAction::Check { apply, json } => {
            let updater = uc_env::updater::ApplicationUpdater::new(
                env!("CARGO_PKG_VERSION"),
                uc_env::install_root(),
            )?
            .with_auto_download(apply);
            let info = runtime()?.block_on(updater.check_once())?;
            match info {
                Some(info) => {
                    let summary = if apply {
                        Some(runtime()?.block_on(updater.download_and_apply(&info))?)
                    } else {
                        None
                    };
                    if json {
                        println!(
                            "{}",
                            serde_json::to_string_pretty(&serde_json::json!({
                                "tag": info.tag,
                                "download_url": info.download_url,
                                "applied": summary.as_ref().map(|summary| serde_json::json!({
                                    "sha256": summary.sha256,
                                    "entries": summary.entries,
                                })),
                            }))?
                        );
                    } else {
                        println!("release     : v{}", info.tag);
                        println!("download    : {}", info.download_url);
                        match summary {
                            Some(summary) => {
                                println!("applied     : {} entries", summary.entries);
                                println!("sha256      : {}", summary.sha256);
                            }
                            None => println!("applied     : no (pass --apply to install)"),
                        }
                    }
                    Ok(())
                }
                None => {
                    if json {
                        println!("{}", serde_json::json!({"up_to_date": true}));
                    } else {
                        println!("already up to date (v{})", env!("CARGO_PKG_VERSION"));
                    }
                    Ok(())
                }
            }
        }
    }
}

fn driver(action: DriverAction) -> Result<()> {
    match action {
        DriverAction::Update {
            chrome,
            force,
            json,
        } => {
            let updater = ChromeDriverUpdater::new(chrome)?;
            let installed = runtime()?.block_on(updater.ensure_driver(force))?;
            match installed {
                Some(path) => {
                    let version = uc_env::chrome::chromedriver_major_version(&path);
                    if json {
                        println!(
                            "{}",
                            serde_json::to_string_pretty(&serde_json::json!({
                                "chromedriver_path": path,
                                "chromedriver_version": version,
                            }))?
                        );
                    } else {
                        println!("chromedriver : {}", path.display());
                        println!("version      : {version:?}");
                    }
                    Ok(())
                }
                None => {
                    bail!("could not determine the installed Chrome version; driver left unchanged")
                }
            }
        }
        DriverAction::Prewarm { json } => {
            let resolved = runtime()?.block_on(prewarm_chromedriver());
            match resolved {
                Some(path) => {
                    let version = uc_env::chrome::chromedriver_major_version(&path);
                    if json {
                        println!(
                            "{}",
                            serde_json::to_string_pretty(&serde_json::json!({
                                "status": "resolved",
                                "chromedriver_path": path,
                                "chromedriver_version": version,
                            }))?
                        );
                    } else {
                        println!("chromedriver : {}", path.display());
                        println!("version      : {version:?}");
                    }
                    Ok(())
                }
                None => {
                    if json {
                        println!(
                            "{}",
                            serde_json::to_string_pretty(&serde_json::json!({
                                "status": "unresolved",
                            }))?
                        );
                    } else {
                        println!("chromedriver : unresolved");
                    }
                    Ok(())
                }
            }
        }
    }
}

/// The panel, cross-check and consensus part of the `local ocr` health line.
fn panel_suffix(ocr: &uc_captcha::ocr::OcrConfig) -> String {
    let consensus = if ocr.consensus { ", consensus" } else { "" };
    let panel = if ocr.panel {
        format!(", panel ({:.2} share)", ocr.vote_share)
    } else {
        String::new()
    };
    let verify = if ocr.panel && ocr.verify {
        format!(", confirmed ({:.2} share)", ocr.verify_share)
    } else {
        String::new()
    };
    format!("{consensus}{panel}{verify}")
}

/// Local OCR tier as a puzzle router reader.
struct TierOcrReader<'a> {
    tier: &'a uc_captcha::ocr::LocalOcrTier,
    previous: &'a [String],
}

impl uc_captcha::OcrReader for TierOcrReader<'_> {
    fn read(&self, image: &[u8]) -> Option<String> {
        self.tier.read_text(image, self.previous)
    }
}

/// OpenRouter vision client as a puzzle router reader.
struct OpenRouterVisionReader<'a> {
    client: &'a uc_integrations::openrouter::OpenRouterClient,
    model: Option<&'a str>,
}

impl uc_captcha::VisionReader for OpenRouterVisionReader<'_> {
    fn read<'a>(
        &'a self,
        prompt: &'a str,
        image: &'a [u8],
    ) -> uc_captcha::BoxFuture<'a, Option<String>> {
        Box::pin(async move {
            self.client
                .vision(
                    prompt,
                    &uc_browser::page::base64_encode(image),
                    self.model,
                    0.0,
                    64,
                )
                .await
                .ok()
        })
    }
}

/// OpenRouter vision client as a text-reading confirmer.
struct OpenRouterConfirmer<'a> {
    client: &'a uc_integrations::openrouter::OpenRouterClient,
    model: Option<&'a str>,
}

impl uc_captcha::Confirmer for OpenRouterConfirmer<'_> {
    fn confirm<'a>(
        &'a self,
        image: &'a [u8],
        expected: &'a str,
    ) -> uc_captcha::BoxFuture<'a, Option<bool>> {
        Box::pin(async move {
            let prompt = "Read the text in this CAPTCHA image. Reply with the characters only, no spaces, no punctuation, no explanation.";
            let response = self
                .client
                .vision(
                    prompt,
                    &uc_browser::page::base64_encode(image),
                    self.model,
                    0.0,
                    32,
                )
                .await
                .ok()?;
            let reading = uc_captcha::normalize_captcha_text(&response).to_lowercase();
            let expected = uc_captcha::normalize_captcha_text(expected).to_lowercase();
            Some(!reading.is_empty() && reading == expected)
        })
    }
}

/// Read one image CAPTCHA and report it, returning the process exit code.
///
/// Split out of the command handler so the printing paths and the rejected-answer
/// rule can be tested with an injected tier: the handler itself exits the
/// process on a non-zero code, which a test cannot survive.
fn captcha_ocr(
    image: &std::path::Path,
    json: bool,
    previous: &[String],
    tier: &uc_captcha::ocr::LocalOcrTier,
) -> Result<i32> {
    let bytes = std::fs::read(image).with_context(|| format!("reading {}", image.display()))?;
    // One call for both halves: the reading when the tier has one, and the
    // panel's shortlist either way, which is what tells an operator why a hard
    // image was refused and gives the model something to choose among.
    let (reading, candidates) = tier.inspect(&bytes, previous);
    let rejected = reading.as_ref().is_some_and(|reading| {
        previous.iter().any(|answer| {
            uc_captcha::ocr::normalize_captcha_text(answer).eq_ignore_ascii_case(&reading.text)
        })
    });
    match reading {
        Some(reading) if !rejected => {
            if json {
                println!("{}", serde_json::to_string_pretty(&reading.to_json())?);
            } else {
                println!("{}", reading.text);
            }
            Ok(0)
        }
        Some(reading) => {
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "text": null,
                        "reason": "already rejected",
                        "reading": reading.text,
                    }))?
                );
            } else {
                eprintln!("{} was already rejected", reading.text);
            }
            Ok(1)
        }
        None => {
            if json {
                let mut document = serde_json::json!({
                    "text": null,
                    "reason": if tier.enabled() { "below gate or no text" } else { "tier disabled" },
                });
                if !candidates.is_empty() {
                    document["candidates"] = serde_json::json!(candidates);
                }
                println!("{}", serde_json::to_string_pretty(&document)?);
            } else if candidates.is_empty() {
                eprintln!("no reading cleared the gate");
            } else {
                eprintln!(
                    "no reading cleared the gate; the panel proposed {}",
                    candidates.join(", ")
                );
            }
            Ok(1)
        }
    }
}

fn captcha(action: CaptchaAction) -> Result<()> {
    match action {
        CaptchaAction::Solve {
            service,
            task_type,
            params,
            api_key,
        } => {
            let key = api_key
                .or_else(|| match service.as_str() {
                    "2captcha" => std::env::var("TWOCAPTCHA_API_KEY").ok(),
                    "anticaptcha" => std::env::var("ANTICAPTCHA_API_KEY").ok(),
                    _ => std::env::var("CAPSOLVER_API_KEY").ok(),
                })
                .filter(|key| !key.trim().is_empty())
                .with_context(|| format!("missing API key for service '{service}'"))?;
            let params: serde_json::Map<String, serde_json::Value> = match params {
                Some(path) => serde_json::from_str(
                    &std::fs::read_to_string(&path)
                        .with_context(|| format!("reading {}", path.display()))?,
                )
                .with_context(|| format!("parsing task params from {}", path.display()))?,
                None => serde_json::Map::new(),
            };
            let dispatcher = CaptchaDispatcher::new(&service, key);
            if !dispatcher.has_client() {
                bail!("no client for captcha service '{service}'");
            }
            let solution = runtime()?.block_on(dispatcher.solve(&task_type, params));
            match solution {
                Some(solution) => {
                    println!("{}", serde_json::to_string_pretty(&solution)?);
                    Ok(())
                }
                None => bail!(
                    "captcha solve failed for {}/{} (see log output)",
                    dispatcher.service_name(),
                    task_type
                ),
            }
        }
        CaptchaAction::Health { url, json, probe } => {
            let base_url = url.unwrap_or_else(|| proxy_defaults().base_url);
            let client = reqwest::Client::new();
            let healthy = runtime()?.block_on(is_proxy_healthy_at(
                &client,
                &base_url,
                std::time::Duration::from_secs(3),
            ));
            if healthy {
                runtime()?.block_on(uc_captcha::proxy_bridge::refresh_proxy_catalog(
                    &client,
                    &base_url,
                    &proxy_defaults().auth_token,
                ));
            }
            let ocr = uc_captcha::ocr::OcrConfig::from_env();
            let warm = probe.then(|| {
                let tier = uc_captcha::ocr::LocalOcrTier::from_env();
                tier.prewarm()
            });
            if json {
                let config = healthy.then(|| build_proxy_config(None, Some(&base_url), None, None));
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "base_url": base_url,
                        "healthy": healthy,
                        "config": config,
                        "ocr": {
                            "enabled": ocr.enabled,
                            "mode": ocr.mode,
                            "min_confidence": ocr.min_confidence,
                            "persistent": ocr.persistent,
                            "consensus": ocr.consensus,
                            "panel": ocr.panel,
                            "vote_share": ocr.vote_share,
                            "verify": ocr.verify,
                            "verify_share": ocr.verify_share,
                            "command": ocr.command,
                            "daemon_command": ocr.daemon_command,
                            "warm": warm,
                        },
                    }))?
                );
            } else {
                println!("proxy url : {base_url}");
                println!("healthy   : {healthy}");
                println!(
                    "local ocr : {} (mode {}, gate {:.2}, {}{})",
                    if ocr.enabled { "enabled" } else { "disabled" },
                    ocr.mode,
                    ocr.min_confidence,
                    if ocr.persistent {
                        "persistent"
                    } else {
                        "one-shot"
                    },
                    panel_suffix(&ocr)
                );
                println!(
                    "ocr cmd   : {}",
                    if ocr.persistent {
                        &ocr.daemon_command
                    } else {
                        &ocr.command
                    }
                );
                if let Some(warm) = warm {
                    println!(
                        "ocr probe : {}",
                        if warm { "warm" } else { "cold (see the log)" }
                    );
                }
            }
            Ok(())
        }
        CaptchaAction::Ocr {
            image,
            json,
            previous,
        } => {
            let tier = uc_captcha::ocr::LocalOcrTier::from_env();
            let code = captcha_ocr(&image, json, &previous, &tier)?;
            if code != 0 {
                std::process::exit(code);
            }
            Ok(())
        }
        CaptchaAction::Puzzle {
            kind,
            images,
            audio,
            prompt,
            site_key,
            page_url,
            action,
            min_score,
            enterprise,
            grid,
            grid_base,
            expected_count,
            track_width,
            widget,
            metadata,
            previous,
            expected_length,
            charset,
            service,
            api_key,
            require_model,
            no_require_model,
            json,
        } => {
            let mut puzzle = uc_captcha::Puzzle::new(&kind);
            for path in &images {
                let bytes =
                    std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
                puzzle.images.push(bytes);
            }
            if let Some(path) = &audio {
                puzzle.audio =
                    std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
            }
            if let Some(prompt) = prompt {
                puzzle.prompt = prompt;
            }
            if let Some(site_key) = site_key {
                puzzle.site_key = site_key;
            }
            if let Some(page_url) = page_url {
                puzzle.page_url = page_url;
            }
            if let Some(action) = action {
                puzzle.action = action;
            }
            if let Some(min_score) = min_score {
                puzzle.min_score = min_score;
            }
            puzzle.enterprise = enterprise;
            if let Some(grid) = grid {
                let (rows, cols) = grid
                    .split_once(['x', 'X'])
                    .with_context(|| format!("grid '{grid}' is not ROWSxCOLS"))?;
                puzzle.grid_rows = rows
                    .trim()
                    .parse()
                    .with_context(|| format!("grid rows in '{grid}'"))?;
                puzzle.grid_cols = cols
                    .trim()
                    .parse()
                    .with_context(|| format!("grid columns in '{grid}'"))?;
            }
            puzzle.grid_base = grid_base;
            puzzle.expected_count = expected_count;
            puzzle.track_width = track_width;
            if let Some(widget) = widget {
                puzzle.widget = widget;
            }
            for entry in &metadata {
                let (key, value) = entry
                    .split_once('=')
                    .with_context(|| format!("metadata '{entry}' is not KEY=VALUE"))?;
                let value = serde_json::from_str(value)
                    .unwrap_or_else(|_| serde_json::Value::String(value.to_string()));
                puzzle.metadata.insert(key.to_string(), value);
            }
            puzzle.previous = previous.clone();
            puzzle.expected_length = expected_length;
            if let Some(charset) = charset {
                puzzle.charset = charset;
            }

            let tier = uc_captcha::ocr::LocalOcrTier::from_env();
            let (keys, preferred) = resolve_ai_settings(None, None)?;
            let (vision_client, vision_model) =
                match runtime()?.block_on(confirm_endpoint_from_env()) {
                    Some((client, model)) => (client, Some(model)),
                    None => {
                        let model = resolve_vision_model(&preferred, &keys);
                        (
                            uc_integrations::openrouter::OpenRouterClient::new(keys),
                            (!model.trim().is_empty()).then_some(model),
                        )
                    }
                };
            let vendor_key = api_key
                .or_else(|| match service.as_str() {
                    "2captcha" => std::env::var("TWOCAPTCHA_API_KEY").ok(),
                    "anticaptcha" => std::env::var("ANTICAPTCHA_API_KEY").ok(),
                    _ => std::env::var("CAPSOLVER_API_KEY").ok(),
                })
                .filter(|key| !key.trim().is_empty());
            let dispatcher = vendor_key
                .map(|key| CaptchaDispatcher::new(&service, key))
                .filter(CaptchaDispatcher::has_client);

            let ocr_reader = TierOcrReader {
                tier: &tier,
                previous: &previous,
            };
            let vision_reader = OpenRouterVisionReader {
                client: &vision_client,
                model: vision_model.as_deref(),
            };
            let confirmer = OpenRouterConfirmer {
                client: &vision_client,
                model: vision_model.as_deref(),
            };
            let mut router = uc_captcha::PuzzleRouter::new()
                .with_ocr(&ocr_reader)
                .with_vision(&vision_reader)
                .with_confirmer(&confirmer)
                .requiring_model(require_model || (!no_require_model && ocr_require_model()));
            if let Some(dispatcher) = &dispatcher {
                router = router.with_vendor(&service, dispatcher);
            }
            let answer = runtime()?.block_on(router.solve(&puzzle));
            if json {
                let document = serde_json::json!({
                    "kind": puzzle.canonical_kind(),
                    "route": answer.route.as_str(),
                    "verified": answer.verified,
                    "answer": &answer.answer,
                    "reason": &answer.reason,
                    "attempts": answer.attempts.iter().map(|attempt| serde_json::json!({
                        "route": attempt.route.as_str(),
                        "ok": attempt.ok,
                        "detail": &attempt.detail,
                        "elapsed_ms": attempt.elapsed_ms,
                    })).collect::<Vec<_>>(),
                });
                println!("{}", serde_json::to_string_pretty(&document)?);
            } else if let Some(value) = &answer.answer {
                match value {
                    serde_json::Value::String(text) => println!("{text}"),
                    other => println!("{}", serde_json::to_string(other)?),
                }
            } else {
                eprintln!("declined: {}", answer.reason);
            }
            if !answer.solved() {
                std::process::exit(1);
            }
            Ok(())
        }
    }
}

fn tab_monitor(
    path: Option<PathBuf>,
    port: Option<u16>,
    polls: Option<usize>,
    interval_ms: u64,
    json: bool,
) -> Result<()> {
    let log_path = path.unwrap_or_else(|| PathBuf::from(uc_browser::LOG_FILE));
    if let Some(parent) = log_path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("cannot create {}", parent.display()))?;
        }
    }
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log_path)
        .with_context(|| format!("cannot write {}", log_path.display()))?;
    let mut monitor = uc_browser::TabMonitor::new(&log_path)
        .with_interval(Duration::from_millis(interval_ms.max(1)));
    if let Some(port) = port {
        monitor = monitor
            .with_candidates(vec![port])
            .with_scan_range(port..=port);
    }
    let mut collected = Vec::new();
    let with_tabs = monitor.run(polls, |line| {
        if json {
            collected.push(line.to_string());
        } else {
            println!("{line}");
        }
    });
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "log": log_path.display().to_string(),
                "polls_with_tabs": with_tabs,
                "lines": collected,
            }))?
        );
        return Ok(());
    }
    if polls.is_some() {
        println!(
            "{with_tabs} poll(s) reported tabs; log written to {}",
            log_path.display()
        );
    }
    Ok(())
}

fn browser_purge(user_data: Option<PathBuf>, yes: bool, json: bool) -> Result<()> {
    let target = user_data.unwrap_or_else(uc_env::paths::chrome_user_data_dir);
    if !yes {
        if json {
            println!(
                "{}",
                serde_json::to_string_pretty(&serde_json::json!({
                    "purged": false,
                    "requires_confirmation": "--yes",
                    "would_kill_automation_chrome": true,
                    "would_purge_driver_caches": true,
                    "would_remove_user_data": target.display().to_string(),
                }))?
            );
        } else {
            println!("purge would terminate automation Chrome, delete the ChromeDriver caches and remove:");
            println!("  {}", target.display());
            println!("re-run with --yes to perform it; nothing has been changed");
        }
        bail!("refusing to purge without --yes");
    }
    let options = uc_browser::PurgeOptions {
        user_data: Some(target),
        driver_caches: None,
        kill_processes: true,
    };
    let report = uc_browser::purge(&options);
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "purged": true,
                "chrome_processes_killed": report.chrome_processes,
                "driver_caches": report
                    .driver_caches
                    .iter()
                    .map(|path| path.display().to_string())
                    .collect::<Vec<_>>(),
                "user_data": report
                    .user_data
                    .as_ref()
                    .map(|path| path.display().to_string()),
                "user_data_removed": report.user_data_removed,
            }))?
        );
        return Ok(());
    }
    println!("chrome procs: {}", report.chrome_processes);
    println!("driver cache: {}", report.driver_caches.len());
    for cache in &report.driver_caches {
        println!("  {}", cache.display());
    }
    match &report.user_data {
        Some(path) => println!(
            "user data   : {} (removed={})",
            path.display(),
            report.user_data_removed
        ),
        None => println!("user data   : <none present>"),
    }
    Ok(())
}

fn run_services(args: RunArgs) -> Result<()> {
    let mut config = uc_browser::DaemonConfig::new();
    if !args.no_cleanup {
        config = config.with_cleanup(uc_browser::CleanupService {
            sessions_dir: args
                .sessions
                .unwrap_or_else(|| uc_env::install_root().join("temp_sessions")),
            interval_secs: args.cleanup_interval,
            max_session_age_secs: args.max_session_age,
        });
    }
    if let Some(url) = args.proxy_source {
        config = config.with_proxy(uc_browser::ProxyService {
            url,
            interval_secs: args.proxy_interval,
            mode: uc_core::proxy::RotationMode::parse(&args.mode),
        });
    }
    if args.monitor {
        let mut service = uc_browser::MonitorService::new(
            args.monitor_log
                .unwrap_or_else(|| PathBuf::from(uc_browser::LOG_FILE)),
        );
        service.interval = Duration::from_millis(args.monitor_interval_ms.max(1));
        config = config.with_monitor(service);
    }

    let daemon = uc_browser::Daemon::new(config);
    let duration = args.for_secs.map(Duration::from_secs);
    let runtime = runtime()?;
    let mut lines = Vec::new();
    let report = runtime.block_on(daemon.run(duration, |line| {
        if args.json {
            lines.push(line.to_string());
        } else {
            println!("{line}");
        }
    }));
    if args.json {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "report": report.to_json(),
                "lines": lines,
            }))?
        );
        return Ok(());
    }
    println!(
        "cleanup sweeps  : {}\nsessions removed: {}\nprocesses killed: {}\nproxies loaded  : {}\nmonitor polls   : {}",
        report.cleanup_sweeps,
        report.sessions_removed,
        report.processes_killed,
        report.proxies_loaded,
        report.monitor_polls
    );
    for error in &report.errors {
        println!("error           : {error}");
    }
    Ok(())
}

fn chrome(headless: bool, debug_port: u16, json: bool) -> Result<()> {
    let config = DriverConfig::auto_detect(headless, debug_port, Vec::new());
    let driver_version = config
        .driver()
        .as_deref()
        .and_then(uc_env::chrome::chromedriver_major_version);
    let report = serde_json::json!({
        "chrome_binary": config.chrome_binary,
        "chrome_version": config.chrome_version,
        "chromedriver_path": config.driver(),
        "chromedriver_version": driver_version,
        "chrome_user_data_dir": chrome_user_data_dir(),
        "headless": config.headless,
        "debug_port": config.debug_port,
    });
    if json {
        println!("{}", serde_json::to_string_pretty(&report)?);
        return Ok(());
    }
    println!("chrome binary        : {:?}", config.chrome_binary);
    println!("chrome version       : {:?}", config.chrome_version);
    println!("chromedriver         : {:?}", config.driver());
    println!("chromedriver version : {driver_version:?}");
    println!(
        "user data dir        : {}",
        chrome_user_data_dir().display()
    );
    match (&config.chrome_binary, &config.chrome_version) {
        (Some(binary), Some(version)) => println!(
            "version probe        : {} -> {version}",
            chrome_major_version(binary).unwrap_or_else(|| "<unknown>".to_string())
        ),
        _ => println!("version probe        : chrome not found; launcher will auto-locate"),
    }
    Ok(())
}

/// Login-form selectors for `uc check`.
#[derive(Debug, Clone, Args)]
struct CheckSelectorArgs {
    /// Login field selector.
    #[arg(long)]
    email_selector: Option<String>,
    /// Password field selector.
    #[arg(long)]
    password_selector: Option<String>,
    /// Optional intermediate next button.
    #[arg(long)]
    next_selector: Option<String>,
    /// Optional next button after the password.
    #[arg(long)]
    next_password_selector: Option<String>,
    /// Submit button selector.
    #[arg(long)]
    submit_selector: Option<String>,
    /// CAPTCHA image selector.
    #[arg(long)]
    captcha_image_selector: Option<String>,
    /// CAPTCHA input selector.
    #[arg(long)]
    captcha_input_selector: Option<String>,
    /// CAPTCHA submit selector.
    #[arg(long)]
    captcha_submit_selector: Option<String>,
}

impl CheckSelectorArgs {
    fn into_set(self) -> SelectorSet {
        SelectorSet {
            email: self.email_selector.unwrap_or_default(),
            password: self.password_selector.unwrap_or_default(),
            next: self.next_selector.unwrap_or_default(),
            next_password: self.next_password_selector.unwrap_or_default(),
            submit: self.submit_selector.unwrap_or_default(),
            captcha_image: self.captcha_image_selector.unwrap_or_default(),
            captcha_input: self.captcha_input_selector.unwrap_or_default(),
            captcha_submit: self.captcha_submit_selector.unwrap_or_default(),
            captures: Vec::new(),
        }
    }
}

/// URL patterns and static validation for `uc check`.
#[derive(Debug, Clone, Args)]
struct CheckLinkArgs {
    /// URL (optionally ending in `*`) that proves a valid login.
    #[arg(long)]
    valid_link: Option<String>,
    /// Custom valid URL, checked before `--valid-link`.
    #[arg(long)]
    custom_valid_link: Option<String>,
    /// URL that indicates a 2FA or verification wall.
    #[arg(long)]
    two_factor_link: Option<String>,
    /// Page to visit before validating the login.
    #[arg(long)]
    redirect_link: Option<String>,
    /// Require a capture selector or logged-in marker before accepting a URL match.
    #[arg(long)]
    static_link_validation: bool,
}

/// Pacing and last-resort options for `uc check`.
#[derive(Debug, Clone, Args)]
struct CheckPacingArgs {
    /// Typing speed percentage; step delay is 15 / (speed + 1) seconds.
    #[arg(long, default_value_t = 500.0)]
    speed: f64,
    /// Pause before the email field, in seconds.
    #[arg(long, default_value_t = 0.0)]
    sleep_email: f64,
    /// Pause before the password field, in seconds.
    #[arg(long, default_value_t = 0.0)]
    sleep_password: f64,
    /// Pause before the submit button, in seconds.
    #[arg(long, default_value_t = 0.0)]
    sleep_submit: f64,
    /// Type one character at a time with jitter.
    #[arg(long)]
    human_typing: bool,
    /// Allow the Tab+Enter last resort when an overlay is present.
    #[arg(long)]
    tab_nav: bool,
}

/// Provider flags shared by commands that call a model.
#[derive(Debug, Clone, Args, Default)]
struct AiProviderArgs {
    /// Provider id for the universal BYOK path; `uc ai providers` lists them.
    #[arg(long)]
    provider: Option<String>,
    /// Override the provider endpoint.
    #[arg(long)]
    base_url: Option<String>,
    /// Override the model; `auto` asks the provider for its model list.
    #[arg(long)]
    model: Option<String>,
    /// API key for the selected provider.
    #[arg(long)]
    api_key: Option<String>,
}

struct CheckArgs {
    url: String,
    accounts: PathBuf,
    results: PathBuf,
    selectors: CheckSelectorArgs,
    links: CheckLinkArgs,
    pacing: CheckPacingArgs,
    db: Option<PathBuf>,
    limit: Option<usize>,
    headed: bool,
    json: bool,
    root: Option<PathBuf>,
    no_extensions: bool,
    captcha_kind: String,
    solver: Option<String>,
    ai: AiProviderArgs,
}

/// Rotation settings for the check runner.
#[derive(Debug, Clone)]
struct SolverRuntime {
    root: PathBuf,
    enabled: bool,
    kind: solver_catalogue::CaptchaKind,
    forced: Option<String>,
}

/// AI tier for `uc browser discover`, backed by the OpenRouter client.
struct SelectorDiscoveryAi {
    client: uc_integrations::openrouter::OpenRouterClient,
    model: String,
    enabled: bool,
}

impl uc_browser::SelectorAi for SelectorDiscoveryAi {
    async fn chat_json(&self, prompt: &str) -> Result<serde_json::Value, String> {
        if !self.enabled || !self.client.has_credentials() {
            return Err("no AI client configured".to_string());
        }
        self.client
            .chat_json(prompt, Some(self.model.as_str()), 0.05, None)
            .await
            .map_err(|error| error.to_string())
    }
}

struct VisionCaptchaSolver {
    client: uc_integrations::openrouter::OpenRouterClient,
    model: String,
    /// Local CPU OCR tier, tried before any vision-model call is spent.
    ///
    /// Shared across every account in a run, so the OCR process and its loaded
    /// model are paid for once rather than once per account.
    ocr: std::sync::Arc<uc_captcha::ocr::LocalOcrTier>,
    /// Type an OCR answer only when the vision model reads the same string.
    ///
    /// On by default wherever the client has credentials; `UC_OCR_REQUIRE_MODEL=0`
    /// restores the plain tier order. Without credentials there is nothing to
    /// confirm with, so the strict panel stays the last word.
    require_model: bool,
    /// Dedicated confirmation endpoint and model, when `UC_OCR_CONFIRM_BASE_URL`
    /// and `UC_OCR_CONFIRM_MODEL` are set (e.g. the OpenProxy gateway serving
    /// the abliterated Qwen3.8-27B that won the benchmark). `None` uses the
    /// vision client and model above.
    confirm: Option<(uc_integrations::openrouter::OpenRouterClient, String)>,
    /// Store the local tier's attempts are recorded in.
    ///
    /// Injected rather than reached for, so a test can point it at a scratch
    /// document instead of the operator's real `captcha_stats.json`.
    stats: &'static uc_reporting::CaptchaStatsManager,
}

/// Whether the solver confirms an OCR answer with the vision model.
///
/// On unless `UC_OCR_REQUIRE_MODEL` is set to a falsey value, matching the
/// Python dispatcher's default.
fn ocr_require_model() -> bool {
    match std::env::var("UC_OCR_REQUIRE_MODEL") {
        Ok(raw) => !matches!(
            raw.trim().to_ascii_lowercase().as_str(),
            "0" | "false" | "no" | "off"
        ),
        Err(_) => true,
    }
}

/// Resolve `UC_OCR_CONFIRM_BASE_URL` to a chat-completions endpoint.
///
/// The Python bridge treats the value as a base URL and appends
/// `/v1/chat/completions`; the Rust client posts to the URL as given. Accepting
/// both forms keeps one environment variable working for both sides.
fn chat_completions_url(base: &str) -> String {
    let trimmed = base.trim().trim_end_matches('/');
    if trimmed.ends_with("/chat/completions") {
        trimmed.to_string()
    } else if trimmed.ends_with("/v1") {
        format!("{trimmed}/chat/completions")
    } else {
        format!("{trimmed}/v1/chat/completions")
    }
}

/// Resolve a model for an OpenAI-compatible endpoint from its live catalogue.
///
/// `explicit` is an explicit pin; unset or `auto` refreshes the endpoint's
/// `/v1/models` listing (at most once per TTL) and picks the best vision model
/// the endpoint currently serves. Returns `None` when nothing resolves, so the
/// caller declines instead of sending a retired id.
async fn resolve_endpoint_model(
    provider_id: &str,
    base_url: &str,
    token: &str,
    explicit: &str,
    http: &reqwest::Client,
) -> Option<String> {
    let pin = explicit.trim();
    if !pin.is_empty() && !pin.eq_ignore_ascii_case("auto") {
        return Some(pin.to_string());
    }
    let path = model_catalog_path();
    let mut catalog = uc_core::ai_catalog::ModelCatalog::load(&path);
    let now = uc_core::ai_catalog::unix_now();
    let ttl = uc_core::ai_catalog::DEFAULT_TTL;
    if catalog
        .refresh_gateway(http, provider_id, base_url, token, now, ttl)
        .await
    {
        if let Err(error) = catalog.save(&path) {
            tracing::warn!("[AICatalog] could not persist {}: {error}", path.display());
        }
    }
    let source = uc_core::ai_catalog::models_url_for_base(base_url);
    catalog
        .fresh_entry(provider_id, now, ttl)
        .filter(|entry| entry.source == source)
        .and_then(|entry| entry.best(true))
        .map(|entry| entry.id.clone())
}

/// A dedicated confirmation endpoint from `UC_OCR_CONFIRM_BASE_URL`,
/// authenticated with `UC_OCR_CONFIRM_TOKEN`.
///
/// `UC_OCR_CONFIRM_MODEL` pins the model; unset or `auto` resolves the best
/// vision model the gateway currently serves from its `/v1/models` listing.
/// Returns `None` when the gateway is not configured or no live vision model
/// resolves — the solver then has nothing to confirm with and declines.
async fn confirm_endpoint_from_env(
) -> Option<(uc_integrations::openrouter::OpenRouterClient, String)> {
    let base_url = std::env::var("UC_OCR_CONFIRM_BASE_URL")
        .ok()?
        .trim()
        .to_string();
    if base_url.is_empty() {
        return None;
    }
    let token = std::env::var("UC_OCR_CONFIRM_TOKEN")
        .unwrap_or_default()
        .trim()
        .to_string();
    let keys = if token.is_empty() {
        Vec::new()
    } else {
        vec![token.clone()]
    };
    let client = uc_integrations::openrouter::OpenRouterClient::new(keys)
        .with_base_url(chat_completions_url(&base_url));
    let explicit = std::env::var("UC_OCR_CONFIRM_MODEL").unwrap_or_default();
    let http = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(20))
        .build()
        .ok()?;
    let model = resolve_endpoint_model(
        uc_core::ai_catalog::OCR_CONFIRM_PROVIDER,
        &base_url,
        &token,
        &explicit,
        &http,
    )
    .await?;
    Some((client, model))
}

impl VisionCaptchaSolver {
    /// Whether a model is available to confirm an OCR answer with.
    fn can_confirm(&self) -> bool {
        self.confirm.is_some() || self.client.has_credentials()
    }

    /// Ask the model to read the image independently and compare its reading
    /// with the OCR answer, ignoring case and non-alphanumerics.
    ///
    /// The panels are one engine looking at one image and can share a blind
    /// spot; a model reading the image on its own is a different reader. Any
    /// failure to get a reading counts as no confirmation, so nothing unconfirmed
    /// is ever typed.
    async fn confirm_with_model(
        &self,
        image_png: &[u8],
        answer: &str,
        previous: &[String],
    ) -> bool {
        let mut prompt = String::from(
            "Read the text in this CAPTCHA image. Reply with the characters only, no spaces, no punctuation, no explanation.",
        );
        if !previous.is_empty() {
            prompt.push_str(&format!(
                " These answers were already rejected: {}.",
                previous.join(", ")
            ));
        }
        let (client, model) = match &self.confirm {
            Some((client, model)) => (client, Some(model.as_str())),
            None => {
                let model = self.model.trim();
                if model.is_empty() && self.client.byok().is_empty() {
                    return false;
                }
                (&self.client, (!model.is_empty()).then_some(model))
            }
        };
        let Ok(response) = client
            .vision(
                &prompt,
                &uc_browser::page::base64_encode(image_png),
                model,
                0.0,
                32,
            )
            .await
        else {
            return false;
        };
        let reading = uc_captcha::ocr::normalize_captcha_text(&response).to_lowercase();
        let expected = uc_captcha::ocr::normalize_captcha_text(answer).to_lowercase();
        !reading.is_empty() && reading == expected
    }
}

impl uc_browser::account::CaptchaSolver for VisionCaptchaSolver {
    async fn solve_image(&mut self, image_png: Vec<u8>, previous: &[String]) -> Option<String> {
        let started = std::time::Instant::now();
        let (local, candidates) = self.ocr.read_with_candidates(&image_png, previous);
        let elapsed = started.elapsed().as_secs_f64();
        // Every tier records its own attempt, so `uc stats` shows how often the
        // local engine answered and how often it had to defer.
        self.stats
            .record_attempt("local-ocr", local.is_some(), elapsed);
        if let Some(answer) = local {
            if !self.require_model || !self.can_confirm() {
                tracing::info!("[Captcha] solved locally by OCR: {answer}");
                return Some(answer);
            }
            let confirm_started = std::time::Instant::now();
            let confirmed = self.confirm_with_model(&image_png, &answer, previous).await;
            self.stats.record_attempt(
                "local-ocr-adjudicated",
                confirmed,
                confirm_started.elapsed().as_secs_f64(),
            );
            if confirmed {
                tracing::info!("[Captcha] OCR answer {answer} confirmed by the model");
                return Some(answer);
            }
            tracing::info!(
                "[Captcha] OCR answer {answer} was not confirmed by the model; declining the image"
            );
            return None;
        }
        if !self.client.has_credentials() {
            return None;
        }
        // The panel's shortlist turns a blind read into a choice: the model is
        // told which strings the judges proposed, which is the cheapest accuracy
        // the tier can buy from a model it was going to call anyway.
        let mut prompt = if candidates.is_empty() {
            String::from(
                "Read the text in this CAPTCHA image. Reply with the characters only, no spaces, no punctuation, no explanation.",
            )
        } else {
            format!(
                "Read the text in this CAPTCHA image. A local OCR engine proposed these candidates: {}. \
                 Pick the candidate that matches the image if one does; otherwise read the image yourself. \
                 Reply with the characters only, no spaces, no punctuation, no explanation.",
                candidates.join(", ")
            )
        };
        if !previous.is_empty() {
            prompt.push_str(&format!(
                " These answers were already rejected: {}.",
                previous.join(", ")
            ));
        }
        let model = self.model.trim();
        if model.is_empty() && self.client.byok().is_empty() {
            return None;
        }
        let model = (!model.is_empty()).then_some(model);
        let response = self
            .client
            .vision(
                &prompt,
                &uc_browser::page::base64_encode(&image_png),
                model,
                0.1,
                64,
            )
            .await
            .ok()?;
        let cleaned: String = response
            .chars()
            .filter(|character| !character.is_whitespace())
            .collect();
        if cleaned.is_empty() {
            None
        } else {
            Some(cleaned)
        }
    }
}

fn check_accounts(args: CheckArgs) -> Result<()> {
    let pairs = CredentialFileDetector::parse(&args.accounts, "auto");
    if pairs.is_empty() {
        bail!("no credentials parsed from {}", args.accounts.display());
    }
    let mut accounts: Vec<Account> = pairs
        .into_iter()
        .map(|pair| Account::new(pair.login, pair.password))
        .collect();
    if let Some(limit) = args.limit {
        accounts.truncate(limit);
    }
    let config = get_config();
    let settings = CheckSettings {
        selectors: args.selectors.clone().into_set(),
        valid_link: args.links.valid_link.clone().unwrap_or_default(),
        custom_valid_link: args.links.custom_valid_link.clone().unwrap_or_default(),
        two_factor_link: args.links.two_factor_link.clone().unwrap_or_default(),
        redirect_link: args.links.redirect_link.clone().unwrap_or_default(),
        static_link_validation: args.links.static_link_validation,
        speed_percentage: args.pacing.speed,
        sleep_email: args.pacing.sleep_email,
        sleep_password: args.pacing.sleep_password,
        sleep_submit: args.pacing.sleep_submit,
        human_typing: args.pacing.human_typing,
        tab_nav_enabled: args.pacing.tab_nav,
        ..CheckSettings::default()
    };

    let binary = uc_env::find_chrome_binary()
        .context("Chrome is not installed; install Chrome or set UC_CHROME_BINARY")?;
    let sink = ResultSink::new(args.results.clone());
    let db = args.db.clone();
    let control = RunControl::new();
    let runtime = runtime()?;
    let kind = solver_catalogue::CaptchaKind::parse(&args.captcha_kind)
        .with_context(|| format!("unknown captcha kind '{}'", args.captcha_kind))?;
    let forced = match args.solver.as_deref() {
        Some(slug) => Some(
            solver_catalogue::solver_by_slug(slug)
                .with_context(|| format!("unknown solver '{slug}'"))?
                .slug
                .to_string(),
        ),
        None => None,
    };
    let byok = byok_config_from(
        args.ai.provider.as_deref(),
        args.ai.base_url.as_deref(),
        args.ai.model.as_deref(),
        args.ai.api_key.as_deref(),
    )?;
    let model = if byok.is_some() {
        String::new()
    } else {
        resolve_vision_model(&config.preferred_model, &config.openrouter_keys)
    };
    // The OCR tier is started once for the whole run: the process start and the
    // model load are the expensive part, and every account after the first would
    // otherwise pay them again. Dropping the handle at the end of the run kills
    // the child, so nothing outlives the check.
    let ocr = std::sync::Arc::new(uc_captcha::ocr::LocalOcrTier::from_env());
    if ocr.enabled() {
        // Warm on a background thread: the tier serialises its reads, so the
        // first CAPTCHA waits for the warmup instead of the run waiting for it,
        // and the model load overlaps with browser launch.
        let warm = std::sync::Arc::clone(&ocr);
        std::thread::spawn(move || {
            warm.prewarm();
        });
    }
    let mut runner = ChromeRunner {
        binary,
        url: args.url.clone(),
        settings: settings.clone(),
        keys: config.openrouter_keys.clone(),
        model,
        byok: byok.into_iter().collect(),
        headed: args.headed,
        solver_runtime: SolverRuntime {
            root: args.root.clone().unwrap_or_else(uc_env::install_root),
            enabled: !args.no_extensions,
            kind,
            forced,
        },
        ocr,
    };
    let mut reporter = ConsoleReporter { json: args.json };
    let summary = runtime.block_on(async {
        run_account_checks(
            &mut runner,
            &accounts,
            &OrchestrationSettings::default(),
            &control,
            &mut reporter,
            |account| match db.as_deref() {
                Some(path) => uc_core::ingestion::pipeline::account_already_checked(
                    &account.email,
                    &account.password,
                    path,
                    true,
                ),
                None => false,
            },
        )
        .await
    });

    let outcomes: Vec<(Account, CheckReport, Vec<std::path::PathBuf>)> = summary
        .results
        .iter()
        .map(|(account, report)| {
            let files = record_verdict(&sink, &report.verdict, account);
            if let Some(path) = db.as_deref() {
                if report.verdict.is_valid() {
                    let _ = uc_core::ingestion::pipeline::mark_account_checked(
                        &account.email,
                        &account.password,
                        None,
                        path,
                        true,
                    );
                }
            }
            (account.clone(), report.clone(), files)
        })
        .collect();

    for (account, report, files) in &outcomes {
        if args.json {
            println!(
                "{}",
                serde_json::to_string(&serde_json::json!({
                    "email": account.email,
                    "verdict": report.verdict.label(),
                    "final_url": report.final_url,
                    "error": match &report.verdict {
                        Verdict::Aborted(reason) => Some(reason.clone()),
                        _ => None,
                    },
                    "recorded": files.iter().map(|path| path.display().to_string()).collect::<Vec<_>>(),
                    "diagnostics": report.diagnostics.iter().map(|path| path.display().to_string()).collect::<Vec<_>>(),
                }))?
            );
        } else {
            let reason = match &report.verdict {
                Verdict::Aborted(reason) => format!(" ({reason})"),
                _ => String::new(),
            };
            println!("{}\t{}{}", account.email, report.verdict.label(), reason);
        }
    }
    let valid = outcomes
        .iter()
        .filter(|(_, report, _)| report.verdict.is_valid())
        .count();
    if !args.json {
        println!(
            "{valid} valid of {} checked, {} skipped{}",
            outcomes.len(),
            summary.skipped,
            if summary.stopped {
                ", stopped early"
            } else {
                ""
            }
        );
    }
    Ok(())
}

struct ChromeRunner {
    binary: PathBuf,
    url: String,
    settings: CheckSettings,
    keys: Vec<String>,
    model: String,
    byok: Vec<uc_core::ai::ByokConfig>,
    headed: bool,
    solver_runtime: SolverRuntime,
    /// Warm local OCR tier, shared by every account in the run.
    ocr: std::sync::Arc<uc_captcha::ocr::LocalOcrTier>,
}

impl AccountRunner for ChromeRunner {
    async fn run(&mut self, account: &Account, _index: usize, _total: usize) -> CheckReport {
        let profile_dir = uc_env::install_root().join("temp_sessions").join(format!(
            "_uc_check_{}_{}",
            std::process::id(),
            account
                .email
                .chars()
                .map(|character| if character.is_ascii_alphanumeric() {
                    character
                } else {
                    '_'
                })
                .collect::<String>()
        ));
        let now = now_ms();
        let secrets = solver_secrets_with_catalogue();
        let host = host_from_url(&self.url);
        let mut active_solver = None;
        let mut arguments = Vec::new();
        if self.solver_runtime.enabled {
            let forced = self
                .solver_runtime
                .forced
                .as_deref()
                .and_then(solver_catalogue::solver_by_slug);
            let rotation = SolverRotation::open(&self.solver_runtime.root);
            let planned = rotation.plan(self.solver_runtime.kind, host.as_deref(), &secrets, now);
            let selected = forced.or_else(|| planned.selection.map(|selection| selection.solver));
            if let Some(solver) = selected {
                let mut rotation = SolverRotation::open(&self.solver_runtime.root);
                rotation.record_selection(solver, now);
                if let Err(error) = rotation.save() {
                    tracing::warn!("[Solvers] Could not persist the rotation selection: {error}");
                }
                let discovered = uc_env::discover_extension_dirs(&self.solver_runtime.root);
                let launch = uc_env::plan_launch_dirs(&discovered, Some(solver.slug));
                if let Some(argument) = launch.load_extension_arg() {
                    arguments.push(format!("--load-extension={argument}"));
                }
                // Branded Chrome 137+ ignores `--load-extension`; the
                // switchboard below is the runtime path that still works.
                arguments.extend(uc_browser::solver_switchboard::switchboard_arguments());
                active_solver = Some(solver);
            }
        }
        let options = LaunchOptions::new(self.binary.clone(), profile_dir)
            .with_headless(!self.headed)
            .with_start_url(self.url.clone())
            .with_extra_arguments(arguments);
        let browser = match launch_with_retries(&options, &RetryPolicy::default()).await {
            Ok(browser) => browser,
            Err(error) => {
                return CheckReport {
                    verdict: Verdict::Aborted(format!("launching Chrome failed: {error}")),
                    final_url: String::new(),
                    diagnostics: Vec::new(),
                }
            }
        };
        if let Some(solver) = active_solver {
            if let Some(directory) =
                uc_browser::solver_directory(&self.solver_runtime.root, solver.slug)
            {
                let context = solver_catalogue::ActivationContext {
                    host: host.clone(),
                    pathname: pathname_from_url(&self.url),
                    captcha_selector: Some(self.settings.selectors.captcha_image.clone())
                        .filter(|selector| !selector.trim().is_empty()),
                    input_selector: Some(self.settings.selectors.captcha_input.clone())
                        .filter(|selector| !selector.trim().is_empty()),
                };
                match SolverSwitchboard::connect(browser.port()).await {
                    Ok(mut switchboard) => {
                        match switchboard
                            .activate(solver, directory, &secrets, &context)
                            .await
                        {
                            Ok(report) if report.success() => tracing::info!(
                                "[Solvers] Activated {} ({}) for {}",
                                solver.slug,
                                report.extension_id.as_deref().unwrap_or("?"),
                                self.url
                            ),
                            Ok(report) => tracing::warn!(
                                "[Solvers] Activation of {} incomplete: {:?}",
                                solver.slug,
                                report.error
                            ),
                            Err(error) => tracing::warn!(
                                "[Solvers] Activation of {} failed: {error}",
                                solver.slug
                            ),
                        }
                    }
                    Err(error) => tracing::warn!(
                        "[Solvers] Switchboard unavailable, relying on the launch argument: {error}"
                    ),
                }
            }
        }
        let mut page = match CdpSession::attach(&browser, Some(self.url.as_str())).await {
            Ok(page) => page,
            Err(error) => {
                return CheckReport {
                    verdict: Verdict::Aborted(format!("attaching over CDP failed: {error}")),
                    final_url: String::new(),
                    diagnostics: Vec::new(),
                };
            }
        };
        let mut solver = VisionCaptchaSolver {
            client: uc_integrations::openrouter::OpenRouterClient::new(self.keys.clone())
                .with_byok(self.byok.clone()),
            model: self.model.clone(),
            ocr: std::sync::Arc::clone(&self.ocr),
            require_model: ocr_require_model(),
            confirm: confirm_endpoint_from_env().await,
            stats: uc_reporting::global_stats(),
        };
        let mut discovery = NoDiscovery;
        let mut hooks = NoHooks;
        let report = run_account_check(
            &mut page,
            &mut solver,
            &mut discovery,
            &mut hooks,
            account,
            &self.url,
            &self.settings,
        )
        .await;
        let _ = browser.prune_tabs(None, None).await;
        drop(browser);
        if let Some(solver) = active_solver {
            let mut rotation = SolverRotation::open(&self.solver_runtime.root);
            let outcome_ms = now_ms();
            match &report.verdict {
                Verdict::Valid | Verdict::ValidCustom => {
                    rotation.record_success(solver, 0, outcome_ms, Some("login passed"));
                }
                Verdict::Captcha => {
                    rotation.record_failure(solver, "captcha gate rejected the login", outcome_ms);
                }
                Verdict::Aborted(reason) => {
                    rotation.record_failure(solver, &format!("aborted: {reason}"), outcome_ms);
                }
                Verdict::TwoFactor | Verdict::Invalid => {}
            }
            if let Err(error) = rotation.save() {
                tracing::warn!("[Solvers] Could not persist the rotation outcome: {error}");
            }
        }
        report
    }
}

/// Host component of a URL without pulling in a URL parser.
fn host_from_url(url: &str) -> Option<String> {
    let trimmed = url.trim();
    let (scheme, without_scheme) = match trimmed.split_once("://") {
        Some((scheme, rest)) => (Some(scheme.to_ascii_lowercase()), rest),
        None => (None, trimmed),
    };
    // The checker only handles browser URLs, so another scheme is a mismatch
    // rather than a host to target.
    if let Some(scheme) = scheme {
        if scheme != "http" && scheme != "https" {
            return None;
        }
    }
    let authority = without_scheme.split('/').next()?.trim();
    let authority = authority.rsplit('@').next()?.trim();
    let host = if let Some(bracketed) = authority.strip_prefix('[') {
        bracketed.split(']').next()?.trim()
    } else {
        authority.split(':').next()?.trim()
    };
    // Prose ("not a url") must not be mistaken for a host.
    if host.is_empty() || host.chars().any(char::is_whitespace) {
        return None;
    }
    Some(host.to_ascii_lowercase())
}

/// Path component of a URL, defaulting to `/`.
fn pathname_from_url(url: &str) -> Option<String> {
    let trimmed = url.trim();
    let without_scheme = trimmed
        .split_once("://")
        .map(|(_, rest)| rest)
        .unwrap_or(trimmed);
    let mut parts = without_scheme.splitn(2, '/');
    let _authority = parts.next()?;
    parts
        .next()
        .map(|path| format!("/{}", path.split(['?', '#']).next().unwrap_or_default()))
}

struct ConsoleReporter {
    json: bool,
}

impl ProgressReporter for ConsoleReporter {
    fn started(&mut self, scheduled: &ScheduledAccount, total: usize) {
        if !self.json {
            eprintln!(
                "Checking account {}/{}: {}",
                scheduled.index, total, scheduled.account.email
            );
        }
    }

    fn finished(&mut self, scheduled: &ScheduledAccount, report: &CheckReport) {
        if !self.json {
            eprintln!("{}: {}", scheduled.account.email, report.verdict.label());
        }
    }

    fn skipped(&mut self, scheduled: &ScheduledAccount) {
        if !self.json {
            eprintln!(
                "Skipping already-checked account: {}",
                scheduled.account.email
            );
        }
    }

    fn paused(&mut self) {
        if !self.json {
            eprintln!("Script is paused. Waiting to resume...");
        }
    }

    fn stopped(&mut self, remaining: usize) {
        if !self.json {
            eprintln!("Force Stop activated. {remaining} account(s) not checked.");
        }
    }
}

/// Resolve the vision model for the OpenRouter client from the live catalogue.
///
/// `UC_VISION_MODEL` and the settings document's `preferred_model` are explicit
/// pins; otherwise the best vision model in a fresh catalogue entry for
/// OpenRouter is used. Returns an empty string when nothing resolves, which the
/// solver treats as "no model" and declines instead of sending a retired id.
fn resolve_vision_model(preferred: &str, keys: &[String]) -> String {
    let pin = std::env::var("UC_VISION_MODEL")
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty() && !value.eq_ignore_ascii_case("auto"))
        .or_else(|| {
            let preferred = preferred.trim();
            (!preferred.is_empty() && !preferred.eq_ignore_ascii_case("auto"))
                .then(|| preferred.to_string())
        });
    if let Some(pin) = pin {
        return pin;
    }
    let provider = uc_core::ai::provider_by_id("openrouter").expect("openrouter provider");
    let config = uc_core::ai::ByokConfig {
        provider,
        api_key: keys.first().cloned().unwrap_or_default(),
        base_url: provider.default_base_url.to_string(),
        model: "auto".to_string(),
        api_version: None,
        account_id: None,
        region: None,
    };
    let catalog = ensure_model_catalog(false, Some(std::slice::from_ref(&config)));
    let now = uc_core::ai_catalog::unix_now();
    catalog
        .resolve_discovered(
            config.provider_id(),
            None,
            "",
            true,
            now,
            uc_core::ai_catalog::DEFAULT_TTL,
        )
        .map(|resolution| resolution.model)
        .unwrap_or_default()
}

fn locate(
    selector: &str,
    url: Option<String>,
    description: &str,
    timeout: u64,
    text: Option<String>,
    headed: bool,
    json: bool,
) -> Result<()> {
    let binary = uc_env::find_chrome_binary()
        .context("Chrome is not installed; install Chrome or set UC_CHROME_BINARY")?;
    let profile_dir = uc_env::install_root()
        .join("temp_sessions")
        .join(format!("_uc_locate_{}", std::process::id()));
    let start_url = url.clone().unwrap_or_else(|| "about:blank".to_string());
    let options = LaunchOptions::new(binary, profile_dir)
        .with_headless(!headed)
        .with_start_url(start_url.clone());
    let runtime = runtime()?;
    let report = runtime.block_on(async {
        let browser = launch(&options).await.context("launching Chrome")?;
        let mut page = CdpSession::attach(&browser, Some(start_url.as_str()))
            .await
            .context("attaching to Chrome over CDP")?;
        if let Some(target) = url.as_deref() {
            if !ensure_session(&mut page, target, 3).await {
                bail!("could not open {target}");
            }
        }
        let text_found = match text.as_deref() {
            Some(needle) if !needle.is_empty() => Some(text_in_all_frames(&mut page, needle).await),
            _ => None,
        };
        let located = safe_find(
            &mut page,
            selector,
            std::time::Duration::from_secs(timeout),
            description,
        )
        .await;
        Ok::<serde_json::Value, anyhow::Error>(match located {
            Ok(located) => serde_json::json!({
                "selector": located.selector,
                "frame": located.frame.as_ref().map(|frame| serde_json::json!({
                    "indexes": frame.indexes,
                    "frame_id": frame.frame_id,
                })),
                "found": true,
                "text_in_frames": text_found,
            }),
            Err(error) => serde_json::json!({
                "selector": error.selector,
                "found": false,
                "error": error.to_string(),
                "text_in_frames": text_found,
            }),
        })
    })?;

    if json {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else if report["found"] == serde_json::Value::Bool(true) {
        let frame = report["frame"]
            .as_object()
            .and_then(|frame| frame.get("frame_id"))
            .and_then(serde_json::Value::as_str)
            .unwrap_or("main");
        println!("located {selector} in frame {frame}");
        if let Some(found) = report["text_in_frames"].as_bool() {
            println!("text present: {found}");
        }
    } else {
        println!(
            "{}",
            report["error"]
                .as_str()
                .unwrap_or("selector did not resolve")
        );
    }
    Ok(())
}

fn rules(action: RulesAction) -> Result<()> {
    match action {
        RulesAction::Run {
            file,
            url,
            email,
            password,
            hook,
            config,
            headed,
            json,
        } => rules_run(RulesRunRequest {
            file,
            url,
            email,
            password,
            hook,
            config,
            headed,
            json,
        }),
    }
}

struct OpenRouterAi {
    client: uc_integrations::openrouter::OpenRouterClient,
}

impl RuleAi for OpenRouterAi {
    async fn chat(
        &mut self,
        messages: serde_json::Value,
        model: Option<&str>,
        max_tokens: u32,
        temperature: f64,
    ) -> Result<String, String> {
        self.client
            .chat_messages(messages, model, temperature, Some(max_tokens), None)
            .await
            .map_err(|error| error.to_string())
    }
}

/// Everything `uc rules run` needs: the rule file, the page, the credentials to
/// seed the context with, and the output switches.
struct RulesRunRequest {
    file: PathBuf,
    url: String,
    email: Option<String>,
    password: Option<String>,
    hook: Option<String>,
    config: Option<PathBuf>,
    headed: bool,
    json: bool,
}

fn rules_run(request: RulesRunRequest) -> Result<()> {
    let RulesRunRequest {
        file,
        url,
        email,
        password,
        hook,
        config,
        headed,
        json,
    } = request;
    let raw =
        std::fs::read_to_string(&file).with_context(|| format!("reading {}", file.display()))?;
    let document: serde_json::Value =
        serde_json::from_str(&raw).with_context(|| format!("parsing {}", file.display()))?;
    let rules = match document {
        serde_json::Value::Array(items) => items,
        other => vec![other],
    };
    if rules.is_empty() {
        bail!("rule file holds no workflow rules");
    }

    let settings = match config {
        Some(path) => AppConfig::from_file(&path)
            .with_context(|| format!("loading settings from {}", path.display()))?,
        None => get_config().as_ref().clone(),
    };
    let mut ai = OpenRouterAi {
        client: uc_integrations::openrouter::OpenRouterClient::new(
            settings.openrouter_keys.clone(),
        )
        .with_byok_from_env(),
    };

    let binary = uc_env::find_chrome_binary()
        .context("Chrome is not installed; install Chrome or set UC_CHROME_BINARY")?;
    let profile_dir = uc_env::install_root()
        .join("temp_sessions")
        .join(format!("_uc_rules_{}", std::process::id()));
    let options = LaunchOptions::new(binary, profile_dir)
        .with_headless(!headed)
        .with_start_url(url.to_string());
    let runtime = runtime()?;
    let outcome = runtime.block_on(async {
        let browser = launch(&options).await.context("launching Chrome")?;
        let mut page = CdpSession::attach(&browser, Some(url.as_str()))
            .await
            .context("attaching to Chrome over CDP")?;
        page.navigate(&url)
            .await
            .context("opening the target page")?;
        page.wait_for_ready_state("complete", std::time::Duration::from_secs(30))
            .await
            .ok();
        let mut ctx = RuleContext::new(email.unwrap_or_default(), password.unwrap_or_default());
        match hook {
            Some(hook) => {
                let executed =
                    trigger_lifecycle_hook(&mut page, &mut ai, &rules, &hook, &mut ctx).await;
                Ok::<serde_json::Value, anyhow::Error>(serde_json::json!({
                    "hook": hook,
                    "matched": executed.len(),
                    "matched_indexes": executed,
                    "vision_result": ctx.vision_result,
                }))
            }
            None => {
                let mut aborted = Vec::new();
                let mut screenshots = Vec::new();
                for (index, rule) in rules.iter().enumerate() {
                    let outcome = execute_rule_actions(&mut page, &mut ai, rule, &mut ctx).await;
                    if let Some(path) = outcome.vision_screenshot {
                        screenshots.push(path.display().to_string());
                    }
                    if outcome.aborted {
                        aborted.push(index);
                        break;
                    }
                }
                Ok::<serde_json::Value, anyhow::Error>(serde_json::json!({
                    "rules": rules.len(),
                    "aborted": aborted,
                    "vision_screenshots": screenshots,
                    "vision_result": ctx.vision_result,
                    "tab_extract": ctx.tab_extract,
                }))
            }
        }
    })?;

    let _ = json;
    println!("{}", serde_json::to_string_pretty(&outcome)?);
    Ok(())
}

fn notify(action: NotifyAction) -> Result<()> {
    let config = get_config();
    let (token, chat, kind) = match action {
        NotifyAction::Message { text, token, chat } => (token, chat, NotifyKind::Message { text }),
        NotifyAction::Photo {
            path,
            caption,
            token,
            chat,
        } => (token, chat, NotifyKind::Photo { path, caption }),
    };
    let token = token
        .or_else(|| non_empty(&config.telegram_bot_token))
        .or_else(|| non_empty(&std::env::var("TELEGRAM_BOT_TOKEN").unwrap_or_default()))
        .context("no Telegram bot token; pass --token or set telegram_bot_token")?;
    let chat = chat
        .or_else(|| non_empty(&config.telegram_chat_id))
        .or_else(|| non_empty(&std::env::var("TELEGRAM_CHAT_ID").unwrap_or_default()))
        .context("no Telegram chat id; pass --chat or set telegram_chat_id")?;

    let client = TelegramClient::new();
    match kind {
        NotifyKind::Message { text } => {
            let message = truncate_message(&text);
            client
                .send_message(&token, &chat, &message)
                .map_err(|error| anyhow::anyhow!(error))?;
            println!("sent message to chat {chat}");
        }
        NotifyKind::Photo { path, caption } => {
            if !path.is_file() {
                bail!("photo not found: {}", path.display());
            }
            client
                .send_photo(&token, &chat, &path, caption.as_deref())
                .map_err(|error| anyhow::anyhow!(error))?;
            println!("sent photo {} to chat {chat}", path.display());
        }
    }
    Ok(())
}

enum NotifyKind {
    Message {
        text: String,
    },
    Photo {
        path: PathBuf,
        caption: Option<String>,
    },
}

fn non_empty(value: &str) -> Option<String> {
    let trimmed = value.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

fn ingest(action: IngestAction) -> Result<()> {
    match action {
        IngestAction::Credentials {
            path,
            encoding,
            json,
            limit,
        } => ingest_credentials(&path, &encoding, json, limit),
        IngestAction::Cookies { path, json, limit } => ingest_cookies(&path, json, limit),
        IngestAction::Scan {
            sources,
            workers,
            max_depth,
            encoding,
            json,
            limit,
        } => ingest_scan(&sources, workers, max_depth, &encoding, json, limit),
        IngestAction::Import {
            sources,
            db,
            workers,
            max_depth,
            encoding,
            dry_run,
            json,
        } => ingest_import(&sources, &db, workers, max_depth, &encoding, dry_run, json),
    }
}

fn ingest_import(
    sources: &[String],
    db: &Path,
    workers: usize,
    max_depth: Option<usize>,
    encoding: &str,
    dry_run: bool,
    json: bool,
) -> Result<()> {
    if sources.is_empty() {
        bail!("no sources given");
    }
    let (hits, _totals) = collect_scan(sources, workers, max_depth, encoding);
    let records: Vec<ScannedRecord> = hits.into_iter().map(ScannedRecord::from).collect();
    let valid =
        IngestionPipeline::process(&records).map_err(|error| anyhow::anyhow!(error.to_string()))?;

    if dry_run {
        if json {
            let document = serde_json::json!({
                "sources": sources.len(),
                "validated": valid.len(),
                "rejected": records.len() - valid.len(),
                "dry_run": true,
            });
            println!("{}", serde_json::to_string_pretty(&document)?);
        } else {
            println!(
                "{} record(s) validated, {} rejected (dry run; nothing written)",
                valid.len(),
                records.len() - valid.len()
            );
        }
        return Ok(());
    }

    setup_database(db).with_context(|| format!("preparing {}", db.display()))?;
    let (inserted, updated) = populate_db_from_log_scan_batch(&records, db, true)
        .map_err(|error| anyhow::anyhow!(error.to_string()))?;
    if json {
        let document = serde_json::json!({
            "sources": sources.len(),
            "db": db.display().to_string(),
            "validated": valid.len(),
            "rejected": records.len() - valid.len(),
            "inserted": inserted,
            "updated": updated,
        });
        println!("{}", serde_json::to_string_pretty(&document)?);
    } else {
        println!(
            "{} inserted, {} back-filled cookie path(s) into {}; {} rejected",
            inserted,
            updated,
            db.display(),
            records.len() - valid.len()
        );
    }
    Ok(())
}

#[derive(Default)]
struct ScanTotals {
    found: usize,
    skipped: usize,
    errors: usize,
}

fn collect_scan(
    sources: &[String],
    workers: usize,
    max_depth: Option<usize>,
    encoding: &str,
) -> (Vec<ScanHit>, ScanTotals) {
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let totals = std::sync::Mutex::new(ScanTotals::default());
    let log = |message: &str| eprintln!("{message}");
    let stat = |delta: ScanDelta| {
        let mut totals = totals.lock().expect("scan totals");
        totals.found += delta.found;
        totals.skipped += delta.skipped;
        totals.errors += delta.errors;
        if let Some(path) = &delta.current_path {
            eprintln!("          scanning {}", path.display());
        }
    };
    let callbacks = ScanCallbacks {
        log: &log,
        stat: &stat,
    };
    let mut options = ScanOptions::new(&cancel, &callbacks);
    options.workers = workers;
    options.max_depth = max_depth;
    options.encoding = encoding.to_string();
    let hits = scan_sources_parallel(sources, &options);
    let totals = totals.into_inner().expect("scan totals");
    (hits, totals)
}

fn ingest_scan(
    sources: &[String],
    workers: usize,
    max_depth: Option<usize>,
    encoding: &str,
    json: bool,
    limit: Option<usize>,
) -> Result<()> {
    if sources.is_empty() {
        bail!("no sources given");
    }
    let (mut hits, totals) = collect_scan(sources, workers, max_depth, encoding);
    if let Some(limit) = limit {
        hits.truncate(limit);
    }

    if json {
        let entries: Vec<serde_json::Value> = hits
            .iter()
            .map(|hit| {
                serde_json::json!({
                    "email": hit.email,
                    "password_masked": mask_password(&hit.password),
                    "cookie_path": hit.cookie_path.as_ref().map(|path| path.display().to_string()),
                })
            })
            .collect();
        let document = serde_json::json!({
            "sources": sources.len(),
            "count": hits.len(),
            "found": totals.found,
            "skipped": totals.skipped,
            "errors": totals.errors,
            "credentials": entries,
        });
        println!("{}", serde_json::to_string_pretty(&document)?);
    } else {
        println!(
            "{} credential(s) from {} source(s); {} skipped, {} error(s)",
            hits.len(),
            sources.len(),
            totals.skipped,
            totals.errors
        );
        for hit in &hits {
            let cookie = hit
                .cookie_path
                .as_ref()
                .map(|path| path.display().to_string())
                .unwrap_or_else(|| "-".to_string());
            println!(
                "{}\t{}\t{}",
                hit.email,
                mask_password(&hit.password),
                cookie
            );
        }
    }
    Ok(())
}

fn ingest_cookies(path: &Path, json: bool, limit: Option<usize>) -> Result<()> {
    if !path.is_file() {
        bail!("cookie file not found: {}", path.display());
    }
    let mut cookies = CookieFileDetector::parse(path);
    if let Some(limit) = limit {
        cookies.truncate(limit);
    }
    if json {
        let entries: Vec<serde_json::Value> = cookies.iter().map(cookie_json).collect();
        let document = serde_json::json!({
            "path": path.display().to_string(),
            "count": cookies.len(),
            "cookies": entries,
        });
        println!("{}", serde_json::to_string_pretty(&document)?);
    } else {
        println!("{} cookie(s) in {}", cookies.len(), path.display());
        for cookie in &cookies {
            println!(
                "{}	{}	{}	{}",
                cookie.domain,
                cookie.name,
                cookie.path,
                cookie.masked_value()
            );
        }
    }
    Ok(())
}

fn cookie_json(cookie: &Cookie) -> serde_json::Value {
    serde_json::json!({
        "domain": cookie.domain,
        "name": cookie.name,
        "path": cookie.path,
        "secure": cookie.secure,
        "httpOnly": cookie.http_only,
        "expires": cookie.expires,
        "value_masked": cookie.masked_value(),
    })
}

fn ingest_credentials(path: &Path, encoding: &str, json: bool, limit: Option<usize>) -> Result<()> {
    if !path.is_file() {
        bail!("credential file not found: {}", path.display());
    }
    let mut pairs = CredentialFileDetector::parse(path, encoding);
    if let Some(limit) = limit {
        pairs.truncate(limit);
    }
    if json {
        let entries: Vec<serde_json::Value> = pairs.iter().map(credential_json).collect();
        let document = serde_json::json!({
            "path": path.display().to_string(),
            "encoding": encoding,
            "count": pairs.len(),
            "credentials": entries,
        });
        println!("{}", serde_json::to_string_pretty(&document)?);
    } else {
        println!("{} credential(s) in {}", pairs.len(), path.display());
        for pair in &pairs {
            println!("{}", pair.masked());
        }
    }
    Ok(())
}

fn credential_json(pair: &CredentialPair) -> serde_json::Value {
    serde_json::json!({
        "login": pair.login,
        "password_masked": pair.masked_password(),
        "password_length": pair.password.chars().count(),
    })
}

fn convert(
    input: PathBuf,
    from: Option<String>,
    to: String,
    name: String,
    output: Option<PathBuf>,
) -> Result<()> {
    let source_format = match from {
        Some(raw) => {
            ConfigFormat::parse(&raw).with_context(|| format!("unknown source format '{raw}'"))?
        }
        None => ConfigFormat::from_path(&input)
            .with_context(|| format!("cannot infer format from {}", input.display()))?,
    };
    let target_format =
        ConfigFormat::parse(&to).with_context(|| format!("unknown target format '{to}'"))?;
    let bytes = std::fs::read(&input).with_context(|| format!("reading {}", input.display()))?;

    let config = if source_format == ConfigFormat::Opk {
        let result = from_opk_bytes(&bytes);
        if !result.success {
            bail!(result
                .error
                .unwrap_or_else(|| "OPK parsing failed".to_string()));
        }
        let text = result
            .data
            .expect("successful conversion carries a payload")
            .as_text();
        parse_native(&text)
    } else {
        let text = String::from_utf8_lossy(&bytes).into_owned();
        match source_format {
            ConfigFormat::Native => parse_native(&text),
            ConfigFormat::Loli | ConfigFormat::Svb => parse_loli_or_svb(&text),
            ConfigFormat::Opk => unreachable!("handled above"),
        }
    };

    let payload = match target_format {
        ConfigFormat::Native => ConversionPayload::Text(serialize_native(&config)),
        ConfigFormat::Loli => ConversionPayload::Text(serialize_loli(&config, &name)),
        ConfigFormat::Svb => ConversionPayload::Text(serialize_svb(&config, &name)),
        ConfigFormat::Opk => ConversionPayload::Bytes(serialize_opk(&config, &name)?),
    };

    if let Some(path) = output {
        std::fs::write(&path, payload.as_bytes())
            .with_context(|| format!("writing {}", path.display()))?;
        println!("wrote {} ({})", path.display(), target_format);
    } else if payload.is_bytes() {
        bail!("OPK output requires --output <path>");
    } else {
        println!("{}", payload.as_text());
    }
    Ok(())
}

/// Probe that resolves selectors from a JSON element table.
///
/// Used by `uc heuristics --field` consumers that reconcile corpus order against
/// a captured DOM snapshot; production browser probes implement the same trait.
struct SnapshotProbe {
    elements: HashMap<String, ProbedElement>,
}

impl Probe for SnapshotProbe {
    fn query_css(
        &mut self,
        selector: &str,
    ) -> std::result::Result<Option<ProbedElement>, KernelError> {
        Ok(self.elements.get(selector).cloned())
    }
}

/// Resolve a corpus field against a captured snapshot.
pub fn resolve_field_from_snapshot(snapshot: &str, field: FieldKind) -> Result<Option<String>> {
    let elements: Vec<ProbedElement> = serde_json::from_str(snapshot)
        .context("snapshot must be a JSON array of ProbedElement objects")?;
    let table: HashMap<String, ProbedElement> = elements
        .into_iter()
        .map(|element| (element.selector.clone(), element))
        .collect();
    let mut probe = SnapshotProbe { elements: table };
    let mut finder = HeuristicFinder::new();
    let found = finder.find_element(&mut probe, field)?;
    Ok(found.map(|candidate| candidate.selector))
}

/// Helper exported for integration tests of the CLI snapshot path.
pub fn snapshot_text_probe(text: &str, kind: ErrorKind) -> Option<String> {
    HeuristicFinder::new()
        .detect_error_in_text(kind, text)
        .map(|(pattern, _)| pattern.to_string())
}

fn solvers_command(action: SolversAction) -> Result<()> {
    match action {
        SolversAction::List { json } => solvers_list(json),
        SolversAction::Registry {
            source,
            dry_run,
            json,
        } => solvers_registry(source, dry_run, json),
        SolversAction::Status { root, json } => solvers_status(root, json),
        SolversAction::Plan {
            kind,
            host,
            root,
            json,
        } => solvers_plan(&kind, host, root, json),
        SolversAction::Record {
            solver,
            outcome,
            latency_ms,
            detail,
            root,
            json,
        } => solvers_record(&solver, &outcome, latency_ms, detail, root, json),
        SolversAction::Reset { root, json } => solvers_reset(root, json),
        SolversAction::Activate {
            port,
            solver,
            dir,
            host,
            pathname,
            captcha_selector,
            input_selector,
            root,
            json,
        } => solvers_activate(
            port,
            &solver,
            dir,
            host,
            pathname,
            captcha_selector,
            input_selector,
            root,
            json,
        ),
        SolversAction::Deactivate { port, json } => solvers_deactivate(port, json),
        SolversAction::Fetch {
            root,
            dest,
            only,
            timeout,
            json,
        } => solvers_fetch(root, dest, only, timeout, json),
    }
}

/// Load the external registry and merge it over the built-in catalogue.
fn solvers_registry(source: Option<String>, dry_run: bool, json: bool) -> Result<()> {
    let source = match source {
        Some(value) => value,
        None => uc_env::registry::configured_source()
            .context("the solver registry is switched off by UC_SOLVER_REGISTRY_OFFLINE")?,
    };
    let index = uc_env::registry::load(&source)
        .with_context(|| format!("loading the solver registry from {source}"))?;
    let installed = if dry_run {
        0
    } else {
        uc_env::registry::install(&index)
            .with_context(|| format!("installing the solver registry from {source}"))?
    };
    let merged = solver_catalogue::catalogue();

    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "source": source,
                "schema_version": index.schema_version,
                "generated_at": index.generated_at,
                "records": index.count,
                "installed": installed,
                "dry_run": dry_run,
                "catalogue": merged.iter().map(|solver| serde_json::json!({
                    "slug": solver.slug,
                    "version": solver.version,
                    "priority": solver.priority,
                    "kind": if solver.supports(uc_env::SolverCapability::Capture) { "capture" } else { "solver" },
                    "source": if solver.is_local() { "local" } else if solver.id.is_empty() { "artifact" } else { "store" },
                })).collect::<Vec<_>>(),
            }))?
        );
        return Ok(());
    }

    println!("registry: {source}");
    println!(
        "  schema {} built {}, {} record(s)",
        index.schema_version, index.generated_at, index.count
    );
    if dry_run {
        println!("  validated only; nothing installed");
    } else {
        println!("  installed {installed} record(s)");
    }
    println!("  catalogue: {} record(s)", merged.len());
    for solver in merged {
        let origin = if solver.is_local() {
            "local"
        } else if solver.id.is_empty() {
            "artifact"
        } else {
            "store"
        };
        println!(
            "    {:<3} {:<24} {:<10} {:<8} {}",
            solver.priority, solver.slug, solver.version, origin, solver.name
        );
    }
    Ok(())
}

fn solvers_list(json: bool) -> Result<()> {
    let catalogue = solver_catalogue::catalogue();
    let rows: Vec<serde_json::Value> = catalogue
        .iter()
        .map(|solver| {
            serde_json::json!({
                "slug": solver.slug,
                "id": solver.id,
                "name": solver.name,
                "version": solver.version,
                "store_url": solver.store_url,
                "priority": solver.priority,
                "capabilities": solver.capabilities.iter().map(|capability| capability.label()).collect::<Vec<_>>(),
                "host_patterns": solver.host_patterns,
                "requires_credentials": solver.requires_credentials(),
                "secret_fields": solver.secret_fields.iter().map(|field| field.label()).collect::<Vec<_>>(),
                "detection_only": solver.detection_only(),
                "notes": solver.notes,
            })
        })
        .collect();
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "solvers": rows,
                "count": rows.len(),
            }))?
        );
        return Ok(());
    }
    println!(
        "{:<3} {:<24} {:<10} {:<32} name",
        "#", "slug", "version", "capabilities"
    );
    for (index, solver) in catalogue.iter().enumerate() {
        let capabilities = solver
            .capabilities
            .iter()
            .map(|capability| capability.label())
            .collect::<Vec<_>>()
            .join(",");
        println!(
            "{:<3} {:<24} {:<10} {:<32} {}",
            index + 1,
            solver.slug,
            solver.version,
            capabilities,
            solver.name
        );
        match solver.resolved_local_path() {
            Some(directory) => println!("    local: {}", directory.display()),
            None => println!("    store: {}", solver.store_url),
        }
        if solver.requires_credentials() {
            println!(
                "    needs: {}",
                solver
                    .secret_fields
                    .iter()
                    .map(|field| field.label())
                    .collect::<Vec<_>>()
                    .join(", ")
            );
        }
        if !solver.host_patterns.is_empty() {
            println!("    hosts: {}", solver.host_patterns.join(", "));
        }
    }
    Ok(())
}

fn solvers_status(root: Option<PathBuf>, json: bool) -> Result<()> {
    let root = root.unwrap_or_else(uc_env::install_root);
    let rotation = SolverRotation::open(&root);
    let state = rotation.state();
    let rows = rotation.status_rows();
    if json {
        let solvers: Vec<serde_json::Value> = rows
            .iter()
            .map(|row| {
                serde_json::json!({
                    "slug": row.solver.slug,
                    "name": row.solver.name,
                    "priority": row.solver.priority,
                    "active": row.active,
                    "attempts": row.stats.attempts,
                    "successes": row.stats.successes,
                    "failures": row.stats.failures,
                    "consecutive_failures": row.stats.consecutive_failures,
                    "cooldown_until_ms": row.stats.cooldown_until_ms,
                    "success_rate": row.stats.success_rate(),
                    "average_latency_ms": row.stats.average_latency_ms(),
                    "last_failure": row.stats.last_failure,
                })
            })
            .collect();
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "root": root.display().to_string(),
                "state_path": SolverRotation::default_path(&root).display().to_string(),
                "active": state.active,
                "cursor": state.cursor,
                "policy": state.policy,
                "solvers": solvers,
                "history": state.history,
            }))?
        );
        return Ok(());
    }
    println!("root   : {}", root.display());
    println!("state  : {}", SolverRotation::default_path(&root).display());
    println!("active : {}", state.active.as_deref().unwrap_or("<none>"));
    println!(
        "policy : cooldown {}ms (max {}ms), {} attempt(s) history",
        state.policy.cooldown_ms, state.policy.max_cooldown_ms, state.policy.max_history
    );
    for row in rows {
        let marker = if row.active { "*" } else { " " };
        println!(
            "{marker} {:<24} prio {:<3} attempts {:<4} ok {:<4} fail {:<4} streak {:<3} cooldown {}",
            row.solver.slug,
            row.solver.priority,
            row.stats.attempts,
            row.stats.successes,
            row.stats.failures,
            row.stats.consecutive_failures,
            if row.stats.cooldown_until_ms > now_ms() {
                format!("{}s", (row.stats.cooldown_until_ms - now_ms()) / 1_000)
            } else {
                "ready".to_string()
            }
        );
        if let Some(reason) = row.stats.last_failure {
            println!("      last failure: {reason}");
        }
    }
    if let Some(last) = state.history.last() {
        println!(
            "last event: {} {} at {} ({})",
            last.action.as_str(),
            last.solver,
            last.at_ms,
            last.detail.as_deref().unwrap_or("-")
        );
    }
    Ok(())
}

fn solvers_plan(kind: &str, host: Option<String>, root: Option<PathBuf>, json: bool) -> Result<()> {
    let kind = solver_catalogue::CaptchaKind::parse(kind)
        .with_context(|| format!("unknown captcha kind '{kind}'"))?;
    let root = root.unwrap_or_else(uc_env::install_root);
    let rotation = SolverRotation::open(&root);
    let secrets = solver_secrets_with_catalogue();
    let plan = rotation.plan(kind, host.as_deref(), &secrets, now_ms());
    if json {
        let skipped: Vec<serde_json::Value> = plan
            .skipped
            .iter()
            .map(|skip| {
                let missing: Vec<&str> = match &skip.reason {
                    uc_captcha::solver_rotation::SkipReason::MissingCredentials(fields) => {
                        fields.clone()
                    }
                    _ => Vec::new(),
                };
                serde_json::json!({
                    "slug": skip.slug,
                    "reason": skip.reason.as_str(),
                    "missing": missing,
                    "until_ms": match &skip.reason {
                        uc_captcha::solver_rotation::SkipReason::CoolingDown { until_ms } => Some(*until_ms),
                        _ => None,
                    },
                })
            })
            .collect();
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "kind": kind.as_str(),
                "host": plan.host,
                "selected": plan.selected_slug(),
                "forced": plan.selection.as_ref().map(|selection| selection.forced),
                "retry_at_ms": plan.retry_at_ms,
                "ordered": plan.ordered.iter().map(|solver| solver.slug).collect::<Vec<_>>(),
                "skipped": skipped,
            }))?
        );
        return Ok(());
    }
    match plan.selection.as_ref() {
        Some(selection) => {
            println!(
                "selected: {} (order {}{})",
                selection.solver.slug,
                selection.index + 1,
                if selection.forced { ", forced" } else { "" }
            );
            println!("    {}", selection.solver.name);
            println!("    store: {}", selection.solver.store_url);
        }
        None => {
            println!("selected: <none>");
            if let Some(retry) = plan.retry_at_ms {
                println!("retry at: {retry}ms");
            }
        }
    }
    for skip in &plan.skipped {
        let detail = match &skip.reason {
            uc_captcha::solver_rotation::SkipReason::MissingCredentials(fields) => {
                format!(" (missing: {})", fields.join(", "))
            }
            uc_captcha::solver_rotation::SkipReason::CoolingDown { until_ms } => {
                format!(" (until {until_ms}ms)")
            }
            _ => String::new(),
        };
        println!(
            "skipped : {:<24} {}{detail}",
            skip.slug,
            skip.reason.as_str()
        );
    }
    Ok(())
}

fn solvers_record(
    slug: &str,
    outcome: &str,
    latency_ms: u64,
    detail: Option<String>,
    root: Option<PathBuf>,
    json: bool,
) -> Result<()> {
    let solver = solver_catalogue::solver_by_slug(slug)
        .with_context(|| format!("unknown solver '{slug}'"))?;
    let root = root.unwrap_or_else(uc_env::install_root);
    let mut rotation = SolverRotation::open(&root);
    let now = now_ms();
    let event = match outcome.trim().to_ascii_lowercase().as_str() {
        "success" | "succeeded" | "ok" | "solved" => {
            rotation.record_success(solver, latency_ms, now, detail.as_deref())
        }
        "failure" | "failed" | "error" => rotation.record_failure(
            solver,
            detail.as_deref().unwrap_or("recorded from the CLI"),
            now,
        ),
        "selected" | "attempt" | "started" => rotation.record_selection(solver, now),
        other => bail!("unknown outcome '{other}' (success, failure, or selected)"),
    };
    rotation.save()?;
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "event": event,
                "state_path": rotation.path().map(|path| path.display().to_string()),
            }))?
        );
        return Ok(());
    }
    println!(
        "{} {} -> {}",
        event.action.as_str(),
        event.solver,
        rotation
            .path()
            .map(|path| path.display().to_string())
            .unwrap_or_default()
    );
    Ok(())
}

fn solvers_reset(root: Option<PathBuf>, json: bool) -> Result<()> {
    let root = root.unwrap_or_else(uc_env::install_root);
    let mut rotation = SolverRotation::open(&root);
    let event = rotation.reset(now_ms());
    rotation.save()?;
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "event": event,
                "state_path": rotation.path().map(|path| path.display().to_string()),
            }))?
        );
        return Ok(());
    }
    println!("rotation statistics cleared");
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn solvers_activate(
    port: u16,
    slug: &str,
    directory: Option<PathBuf>,
    host: Option<String>,
    pathname: Option<String>,
    captcha_selector: Option<String>,
    input_selector: Option<String>,
    root: Option<PathBuf>,
    json: bool,
) -> Result<()> {
    let solver = solver_catalogue::solver_by_slug(slug)
        .with_context(|| format!("unknown solver '{slug}'"))?;
    let root = root.unwrap_or_else(uc_env::install_root);
    let directory = match directory {
        Some(directory) => Some(directory),
        None => uc_browser::solver_directory(&root, solver.slug),
    };
    let context = solver_catalogue::ActivationContext {
        host,
        pathname,
        captcha_selector,
        input_selector,
    };
    let secrets = solver_secrets_with_catalogue();
    let runtime = runtime()?;
    let mut switchboard = runtime.block_on(SolverSwitchboard::connect(port))?;
    let report = if let Some(directory) = directory {
        runtime.block_on(switchboard.activate(solver, directory, &secrets, &context))?
    } else {
        let loaded = runtime.block_on(switchboard.list())?;
        match loaded
            .iter()
            .find(|extension| extension.solver().map(|entry| entry.slug) == Some(solver.slug))
        {
            Some(extension) => runtime.block_on(switchboard.configure_loaded(
                solver,
                &extension.id,
                Path::new(&extension.path),
                &secrets,
                &context,
            ))?,
            None => bail!(
                "no directory for solver '{}' under {}; run `uc solvers fetch` first",
                solver.slug,
                root.display()
            ),
        }
    };
    if report.success() {
        let mut rotation = SolverRotation::open(&root);
        rotation.record_activation(solver, now_ms(), Some("cli activate"));
        rotation.save()?;
    }
    if json {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        println!("solver    : {}", report.solver);
        println!(
            "extension : {}",
            report.extension_id.as_deref().unwrap_or("<none>")
        );
        println!("loaded    : {}", report.loaded);
        println!("verified  : {}", report.verified);
        println!(
            "uninstalled: {}",
            if report.uninstalled.is_empty() {
                "<none>".to_string()
            } else {
                report.uninstalled.join(", ")
            }
        );
        if let Some(error) = &report.error {
            println!("error     : {error}");
        }
    }
    if !report.success() {
        bail!(
            "activation of {} incomplete: {}",
            report.solver,
            report.error.as_deref().unwrap_or("verification failed")
        );
    }
    Ok(())
}

fn solvers_deactivate(port: u16, json: bool) -> Result<()> {
    let runtime = runtime()?;
    let mut switchboard = runtime.block_on(SolverSwitchboard::connect(port))?;
    let removed = runtime.block_on(switchboard.deactivate_solvers())?;
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "port": port,
                "uninstalled": removed,
            }))?
        );
        return Ok(());
    }
    if removed.is_empty() {
        println!("no replacement solver was loaded on port {port}");
    } else {
        println!("uninstalled {} solver extension(s)", removed.len());
        for id in removed {
            println!("  {id}");
        }
    }
    Ok(())
}

fn solvers_fetch(
    root: Option<PathBuf>,
    dest: Option<PathBuf>,
    only: Option<String>,
    timeout: u64,
    json: bool,
) -> Result<()> {
    let root = root.unwrap_or_else(uc_env::install_root);
    let destination = dest.unwrap_or_else(|| root.join("chrome_extensions"));
    // Fetching is already a network operation, so the registry is merged in
    // here too. A registry that cannot be reached is reported and the built-in
    // catalogue is used, because a stale catalogue still installs something.
    let registry_note = match uc_env::registry::install_configured() {
        Ok(0) => None,
        Ok(count) => Some(format!("registry: {count} record(s) merged")),
        Err(error) => Some(format!(
            "registry unavailable, using the built-in catalogue: {error}"
        )),
    };
    if let Some(note) = &registry_note {
        if !json {
            println!("{note}");
        }
    }
    let selected: Vec<&'static solver_catalogue::SolverExtension> = match only {
        Some(token) => {
            let token = token.trim().to_ascii_lowercase();
            let solver = solver_catalogue::solver_by_slug(&token)
                .or_else(|| solver_catalogue::solver_by_id(&token))
                .with_context(|| format!("unknown solver '{token}'"))?;
            vec![solver]
        }
        None => solver_catalogue::catalogue(),
    };
    let total = selected.len();
    let mut results: Vec<serde_json::Value> = Vec::new();
    let mut failures = 0usize;
    let mut local = 0usize;
    for solver in selected {
        // A local extension is already unpacked on this machine; there is no
        // store package to fetch, and that is not a failure.
        if let Some(directory) = solver.resolved_local_path() {
            local += 1;
            let present = directory.join("manifest.json").is_file();
            if !json {
                println!(
                    "{:<24} local {} ({})",
                    solver.slug,
                    directory.display(),
                    if present { "present" } else { "MISSING" }
                );
            }
            if !present {
                failures += 1;
            }
            results.push(serde_json::json!({
                "slug": solver.slug,
                "id": solver.id,
                "ok": present,
                "local": true,
                "path": directory.display().to_string(),
                "error": if present { serde_json::Value::Null } else { serde_json::json!("local extension directory has no manifest.json") },
            }));
            continue;
        }
        match solver_catalogue::download_solver_crx(
            solver,
            &destination,
            Duration::from_secs(timeout.max(5)),
        ) {
            Ok(path) => {
                if !json {
                    let origin = if solver.is_artifact() {
                        "artifact"
                    } else {
                        "store"
                    };
                    println!("{:<24} {origin} {}", solver.slug, path.display());
                }
                results.push(serde_json::json!({
                    "slug": solver.slug,
                    "id": solver.id,
                    "ok": true,
                    "source": if solver.is_artifact() { "artifact" } else { "store" },
                    "path": path.display().to_string(),
                }));
            }
            Err(error) => {
                failures += 1;
                if !json {
                    println!("{:<24} FAILED: {error}", solver.slug);
                }
                results.push(serde_json::json!({
                    "slug": solver.slug,
                    "id": solver.id,
                    "ok": false,
                    "error": error.to_string(),
                }));
            }
        }
    }
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "destination": destination.display().to_string(),
                "downloaded": total - failures - local,
                "local": local,
                "failed": failures,
                "results": results,
            }))?
        );
    }
    if failures > 0 {
        bail!("{failures} of {total} solver downloads failed");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn purge_refuses_without_confirmation() {
        let error = browser_purge(Some(PathBuf::from("C:/uc-purge-guard-test")), false, true)
            .expect_err("purge must refuse without --yes");
        assert!(error.to_string().contains("--yes"));
        assert!(!Path::new("C:/uc-purge-guard-test").exists());
    }

    #[test]
    fn cli_parses_a_simple_subcommand() {
        use super::{Cli, Command};
        use clap::Parser;
        let cli = Cli::parse_from(["uc", "config"]);
        assert!(matches!(cli.command, Command::Config { .. }));
    }

    #[test]
    fn chat_completions_url_accepts_a_base_or_a_full_endpoint() {
        use super::chat_completions_url;
        assert_eq!(
            chat_completions_url("http://127.0.0.1:16384"),
            "http://127.0.0.1:16384/v1/chat/completions"
        );
        assert_eq!(
            chat_completions_url("http://127.0.0.1:16384/"),
            "http://127.0.0.1:16384/v1/chat/completions"
        );
        assert_eq!(
            chat_completions_url("http://127.0.0.1:16384/v1"),
            "http://127.0.0.1:16384/v1/chat/completions"
        );
        assert_eq!(
            chat_completions_url("http://127.0.0.1:16384/v1/chat/completions"),
            "http://127.0.0.1:16384/v1/chat/completions"
        );
    }

    #[tokio::test]
    async fn resolve_endpoint_model_pins_or_discovers_a_live_vision_model() {
        use super::resolve_endpoint_model;
        let path = std::env::temp_dir().join(format!(
            "uc-ai-models-{}-{}.json",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|elapsed| elapsed.as_nanos())
                .unwrap_or(0)
        ));
        std::env::set_var(uc_core::ai_catalog::CATALOG_PATH_ENV, &path);
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().expect("addr").port();
        std::thread::spawn(move || {
            use std::io::{Read, Write};
            if let Ok((mut stream, _peer)) = listener.accept() {
                let mut buffer = [0u8; 2048];
                let _ = stream.read(&mut buffer);
                let body = r#"{"data":[{"id":"openai/gpt-oss-20b","live_targets":1,"priority":90,"health":"healthy"},{"id":"qwen/qwen3.8-27b","live_targets":1,"priority":87,"health":"healthy"}]}"#;
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(response.as_bytes());
                let _ = stream.flush();
            }
        });
        let base_url = format!("http://127.0.0.1:{port}");
        let http = reqwest::Client::new();
        let pinned = resolve_endpoint_model(
            uc_core::ai_catalog::OCR_CONFIRM_PROVIDER,
            &base_url,
            "key",
            "pinned/model",
            &http,
        )
        .await;
        assert_eq!(pinned.as_deref(), Some("pinned/model"));
        let discovered = resolve_endpoint_model(
            uc_core::ai_catalog::OCR_CONFIRM_PROVIDER,
            &base_url,
            "key",
            "",
            &http,
        )
        .await;
        assert_eq!(discovered.as_deref(), Some("qwen/qwen3.8-27b"));
        std::env::remove_var(uc_core::ai_catalog::CATALOG_PATH_ENV);
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(path.with_extension("json.bak"));
    }

    #[test]
    fn cli_parses_the_captcha_puzzle_subcommand() {
        use super::{CaptchaAction, Cli, Command};
        use clap::Parser;
        let cli = Cli::parse_from([
            "uc",
            "captcha",
            "puzzle",
            "--kind",
            "image_grid",
            "--image",
            "grid.png",
            "--prompt",
            "Select all tiles with a bus",
            "--grid",
            "3x3",
            "--expected-count",
            "3",
            "--json",
        ]);
        match cli.command {
            Command::Captcha {
                action:
                    CaptchaAction::Puzzle {
                        kind,
                        images,
                        grid,
                        expected_count,
                        json,
                        ..
                    },
            } => {
                assert_eq!(kind, "image_grid");
                assert_eq!(images.len(), 1);
                assert_eq!(grid.as_deref(), Some("3x3"));
                assert_eq!(expected_count, 3);
                assert!(json);
            }
            other => panic!("unexpected command: {other:?}"),
        }
    }

    #[test]
    fn cli_parses_the_registry_subcommand() {
        use super::{Cli, Command, SolversAction};
        use clap::Parser;

        let cli = Cli::parse_from(["uc", "solvers", "registry"]);
        match cli.command {
            Command::Solvers {
                action:
                    SolversAction::Registry {
                        source,
                        dry_run,
                        json,
                    },
            } => {
                assert!(source.is_none());
                assert!(!dry_run);
                assert!(!json);
            }
            other => panic!("unexpected command: {other:?}"),
        }

        let cli = Cli::parse_from([
            "uc",
            "solvers",
            "registry",
            "--source",
            "./index.json",
            "--dry-run",
            "--json",
        ]);
        match cli.command {
            Command::Solvers {
                action:
                    SolversAction::Registry {
                        source,
                        dry_run,
                        json,
                    },
            } => {
                assert_eq!(source.as_deref(), Some("./index.json"));
                assert!(dry_run);
                assert!(json);
            }
            other => panic!("unexpected command: {other:?}"),
        }
    }

    #[test]
    fn the_registry_command_reports_a_missing_file() {
        let error = solvers_registry(Some("./definitely-not-here.json".to_string()), true, false)
            .expect_err("a missing index must fail");
        assert!(error.to_string().contains("definitely-not-here.json"));
    }

    use super::*;

    #[test]
    fn ai_key_precedence_favours_explicit_then_environment_then_file() {
        let file_keys = vec!["file-key-aaaaaaaa".to_string()];
        assert_eq!(
            resolve_ai_keys(
                Some("flag-key-111111"),
                Some("env-multi-222222"),
                Some("env-single-333333"),
                &file_keys
            ),
            vec!["flag-key-111111".to_string()]
        );
        assert_eq!(
            resolve_ai_keys(
                None,
                Some("env-multi-222222"),
                Some("env-single-333333"),
                &file_keys
            ),
            vec!["env-multi-222222".to_string()]
        );
        assert_eq!(
            resolve_ai_keys(None, None, Some("env-single-333333"), &file_keys),
            vec!["env-single-333333".to_string()]
        );
        assert_eq!(resolve_ai_keys(None, None, None, &file_keys), file_keys);
    }

    #[test]
    fn blank_ai_sources_fall_through_to_the_next_one() {
        let file_keys = vec!["file-key-bbbbbbbb".to_string()];
        assert_eq!(
            resolve_ai_keys(
                Some("   "),
                Some(","),
                Some("env-single-444444"),
                &file_keys
            ),
            vec!["env-single-444444".to_string()]
        );
        assert_eq!(resolve_ai_keys(Some(""), None, None, &file_keys), file_keys);
    }

    #[test]
    fn url_helpers_split_host_and_path_without_a_url_parser() {
        assert_eq!(
            host_from_url("https://user:pass@Example.COM:8443/login/index.php?x=1").as_deref(),
            Some("example.com")
        );
        assert_eq!(
            host_from_url("http://localhost/login").as_deref(),
            Some("localhost")
        );
        assert_eq!(
            host_from_url("https://[::1]:9222/x").as_deref(),
            Some("::1")
        );
        assert_eq!(host_from_url(""), None);

        assert_eq!(
            pathname_from_url("https://example.com/login/index.php?x=1#frag").as_deref(),
            Some("/login/index.php")
        );
        assert_eq!(pathname_from_url("https://example.com").as_deref(), None);
        assert_eq!(
            pathname_from_url("https://example.com/?q=1").as_deref(),
            Some("/")
        );
    }
}

#[cfg(test)]
mod cli_helper_tests;

#[cfg(test)]
mod cli_command_tests;
