//! Local CPU OCR tier for image CAPTCHAs.
//!
//! Port of `ai_captcha/ocr_engine.py`. The tier reads a CAPTCHA image on the
//! local CPU before any vision-model call is spent, and declines (returns
//! `None`) when the reading is missing or below the confidence gate, so the
//! caller falls through to the Claude proxy.
//!
//! # Why a command backend
//!
//! RapidOCR ships as a Python package (`rapidocr`, ONNX Runtime) and as
//! RapidOCRLite (`rapidocrlite`, a native C++ PP-OCRv6 engine with a C ABI and a
//! Python binding). Neither has a Rust crate, and linking the C ABI would put a
//! C++ toolchain and a model file in the build for every user. The tier
//! therefore speaks a process contract instead:
//!
//! * the image bytes go to the child's **stdin**,
//! * the answer comes back on **stdout**, either as JSON
//!   (`{"text": "K7XQ2", "score": 0.93, "variant": "raw"}`) or as a bare line,
//! * a non-zero exit, empty stdout, or a timeout means "no reading".
//!
//! The default command is the Python reference implementation, so a machine that
//! already has the Python tree works with no configuration. Any other OCR binary
//! that honours the same contract — a RapidOCRLite CLI, Tesseract with a wrapper —
//! can be substituted through `UC_OCR_COMMAND`.
//!
//! # Two transports
//!
//! A process start plus a model load costs 1-2.5 s with RapidOCR, against ~20 ms
//! once the engine is warm, so the tier keeps a process alive by default:
//!
//! * [`StdioOcrBackend`] (default) spawns `UC_OCR_DAEMON_COMMAND` once and speaks
//!   a framed protocol with it — a 4-byte big-endian length, then the image, and
//!   the same framing back with a JSON reading. The child exits when stdin
//!   closes, so a crashed solver cannot orphan it, and a dead or hung child is
//!   killed and respawned on the next read.
//! * [`CommandOcrBackend`] runs one process per image, for an operator-supplied
//!   binary that speaks the simpler one-shot contract.
//!
//! # What lives here rather than in the child
//!
//! The decisions that must match the Python tier exactly: text normalisation,
//! the confidence gate, and rejected-answer filtering. The child owns the
//! model, the preprocessing ladder, and its own scoring.
//!
//! # Environment
//!
//! | Variable | Meaning |
//! |---|---|
//! | `UC_OCR_ENABLED` | `0`/`false`/`no`/`off` disables the tier |
//! | `UC_OCR_COMMAND` | one-shot command line, split with quote support |
//! | `UC_OCR_DAEMON_COMMAND` | persistent command line (framed protocol) |
//! | `UC_OCR_PERSISTENT` | `0` runs one process per image instead |
//! | `UC_OCR_MIN_CONFIDENCE` | gate for a usable reading (default `0.62`) |
//! | `UC_OCR_EARLY_EXIT_SCORE` | reported for parity; the child applies it |
//! | `UC_OCR_MODE` | `line` (default) or `detect`, passed to the child |
//! | `UC_OCR_CONSENSUS` | `1` requires two variants to agree (default off) |
//! | `UC_OCR_PANEL` | `1` votes a judge panel when the ladder hesitates (default on) |
//! | `UC_OCR_VOTE_SHARE` | confidence share the leading text must exceed (default `0.85`) |
//! | `UC_OCR_VERIFY` | `1` confirms the answer with a second panel (default on) |
//! | `UC_OCR_VERIFY_SHARE` | share that confirming panel must exceed (default `0.85`) |

use std::io::{Read, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::Value;

/// Environment switch that turns the tier off.
pub const ENV_ENABLED: &str = "UC_OCR_ENABLED";
/// Environment switch that replaces the one-shot OCR command line.
pub const ENV_COMMAND: &str = "UC_OCR_COMMAND";
/// Environment switch that replaces the persistent OCR command line.
pub const ENV_DAEMON_COMMAND: &str = "UC_OCR_DAEMON_COMMAND";
/// Environment switch that turns the persistent transport off.
pub const ENV_PERSISTENT: &str = "UC_OCR_PERSISTENT";
/// Environment switch for the confidence gate.
pub const ENV_MIN_CONFIDENCE: &str = "UC_OCR_MIN_CONFIDENCE";
/// Environment switch for the ladder's early-exit score.
pub const ENV_EARLY_EXIT_SCORE: &str = "UC_OCR_EARLY_EXIT_SCORE";
/// Environment switch for the recognition mode.
pub const ENV_MODE: &str = "UC_OCR_MODE";
/// Environment switch that requires two variants to agree.
pub const ENV_CONSENSUS: &str = "UC_OCR_CONSENSUS";
/// Environment switch that votes a judge panel when the ladder hesitates.
pub const ENV_PANEL: &str = "UC_OCR_PANEL";
/// Environment switch for the panel's confidence share.
pub const ENV_VOTE_SHARE: &str = "UC_OCR_VOTE_SHARE";
/// Environment switch that confirms an answer with a second panel.
pub const ENV_VERIFY: &str = "UC_OCR_VERIFY";
/// Environment switch for the confirming panel's share.
pub const ENV_VERIFY_SHARE: &str = "UC_OCR_VERIFY_SHARE";

/// Gate below which a reading is treated as no reading.
pub const DEFAULT_MIN_CONFIDENCE: f64 = 0.62;
/// Score at which the child's variant ladder stops.
pub const DEFAULT_EARLY_EXIT_SCORE: f64 = 0.90;
/// Detection-free single-line recognition.
pub const DEFAULT_MODE: &str = "line";
/// The Python reference implementation, one process per image.
pub const DEFAULT_COMMAND: &str = "python -m ai_captcha.ocr_cli --stdin --json";
/// The Python reference daemon, one process per run.
pub const DEFAULT_DAEMON_COMMAND: &str = "python -m ai_captcha.ocr_daemon --stdio";
/// Largest frame the persistent transport accepts, matching the Python daemon.
pub const MAX_FRAME_BYTES: usize = 16 * 1024 * 1024;
/// How long a child may run before it is killed and the tier declines.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);
/// The shipped tier votes a judge panel: accuracy first, and only on images the
/// cheap ladder could not put 0.90 on.
pub const DEFAULT_PANEL: bool = true;
/// Share of the panel's confidence the leading text must exceed.
/// Measured on a 40-challenge corpus: a 0.50 share answered 31 with 9 wrong, a
/// 0.65 share answered 23 with 3, and the zero-wrong frontier sits at 0.85. A
/// wrong answer is typed into the form and costs the attempt; a refusal costs
/// one model call or one fresh challenge.
pub const DEFAULT_VOTE_SHARE: f64 = 0.85;
/// Share the confirming panel must clear before anything is typed. Held at the
/// deciding panel's bar: with eight cross-check judges a 0.90 share needed
/// unanimity, so a seven-to-one confirmation refused.
pub const DEFAULT_VERIFY_SHARE: f64 = 0.85;
/// How many candidates travel back with a reading.
pub const MAX_CANDIDATES: usize = 3;

/// Reduce engine output to the characters a CAPTCHA answer can contain.
///
/// Whitespace, punctuation, and box-drawing artefacts are dropped; case is
/// preserved because it is part of the answer on many forms.
pub fn normalize_captcha_text(text: &str) -> String {
    text.chars()
        .filter(|character| character.is_alphanumeric())
        .collect()
}

/// What a backend reports for one image, before the tier's gate is applied.
#[derive(Debug, Clone, PartialEq)]
pub struct OcrAnswer {
    /// Raw text the engine produced.
    pub text: String,
    /// Confidence reported by the engine, `0.0..=1.0`.
    pub score: f64,
    /// How many variants produced this answer (2 when consensus confirmed it).
    pub agreement: u32,
    /// Judges that backed this answer; `1` outside the panel.
    pub votes: u32,
    /// Share of the panel's confidence behind it, `0.0..=1.0`.
    pub share: f64,
    /// The panel's other candidates, best first, excluding the answer.
    pub candidates: Vec<String>,
}

impl OcrAnswer {
    /// An answer from one variant.
    pub fn new(text: impl Into<String>, score: f64) -> Self {
        OcrAnswer {
            text: text.into(),
            score,
            agreement: 1,
            votes: 1,
            share: 1.0,
            candidates: Vec::new(),
        }
    }
}

/// One accepted reading of a CAPTCHA image.
#[derive(Debug, Clone, PartialEq)]
pub struct OcrReading {
    /// Normalised answer.
    pub text: String,
    /// Confidence reported by the engine, `0.0..=1.0`.
    pub score: f64,
    /// Which preprocessing variant produced it.
    pub variant: String,
    /// Recognition mode the tier ran in.
    pub mode: String,
    /// Wall time for the whole read.
    pub elapsed_ms: f64,
    /// How many variants produced this answer (2 when consensus confirmed it).
    pub agreement: u32,
    /// Judges that backed this answer; `1` outside the panel.
    pub votes: u32,
    /// Share of the panel's confidence behind it, `0.0..=1.0`.
    pub share: f64,
    /// The panel's other candidates, best first, excluding the answer.
    pub candidates: Vec<String>,
}

impl OcrReading {
    /// The reading as the JSON document `uc captcha ocr --json` prints.
    pub fn to_json(&self) -> Value {
        let mut document = serde_json::json!({
            "text": self.text,
            "score": (self.score * 10_000.0).round() / 10_000.0,
            "variant": self.variant,
            "mode": self.mode,
            "elapsed_ms": (self.elapsed_ms * 10.0).round() / 10.0,
            "agreement": self.agreement,
        });
        if self.votes != 1 {
            document["votes"] = serde_json::json!(self.votes);
        }
        if !self.candidates.is_empty() {
            document["share"] = serde_json::json!((self.share * 1_000.0).round() / 1_000.0);
            document["candidates"] = serde_json::json!(self.candidates);
        }
        document
    }
}

/// Tier configuration, resolved from the environment.
#[derive(Debug, Clone, PartialEq)]
pub struct OcrConfig {
    /// Whether the tier runs at all.
    pub enabled: bool,
    /// `line` or `detect`.
    pub mode: String,
    /// Gate below which a reading is discarded.
    pub min_confidence: f64,
    /// Score at which the child stops trying variants.
    pub early_exit_score: f64,
    /// One-shot command line, run once per image.
    pub command: String,
    /// Persistent command line, run once per process.
    pub daemon_command: String,
    /// Whether the persistent transport is used.
    pub persistent: bool,
    /// Whether the child must confirm an answer with a second variant.
    ///
    /// Applied inside the child, which owns the preprocessing ladder; carried
    /// here so `uc captcha health` can report what the run will do.
    pub consensus: bool,
    /// Whether the child votes its judge panel when the ladder hesitates.
    ///
    /// The tier's accuracy lever: a panel of orthogonal judges replaces the
    /// cheap ladder's read on any image it is unsure of. Injected into the
    /// child's environment so the child decides the way this configuration says.
    pub panel: bool,
    /// Confidence share the panel's leading text must exceed to be accepted.
    pub vote_share: f64,
    /// Whether a second panel must confirm the answer before it is typed.
    pub verify: bool,
    /// Confidence share the confirming panel must exceed.
    pub verify_share: f64,
}

impl Default for OcrConfig {
    fn default() -> Self {
        OcrConfig {
            enabled: true,
            mode: DEFAULT_MODE.to_string(),
            min_confidence: DEFAULT_MIN_CONFIDENCE,
            early_exit_score: DEFAULT_EARLY_EXIT_SCORE,
            command: DEFAULT_COMMAND.to_string(),
            daemon_command: DEFAULT_DAEMON_COMMAND.to_string(),
            persistent: true,
            consensus: false,
            panel: DEFAULT_PANEL,
            vote_share: DEFAULT_VOTE_SHARE,
            verify: true,
            verify_share: DEFAULT_VERIFY_SHARE,
        }
    }
}

impl OcrConfig {
    /// Resolve the configuration from the environment, keeping the defaults
    /// for anything unset or unparseable.
    pub fn from_env() -> Self {
        let defaults = OcrConfig::default();
        let enabled = match std::env::var(ENV_ENABLED) {
            Ok(raw) => !matches!(
                raw.trim().to_ascii_lowercase().as_str(),
                "0" | "false" | "no" | "off"
            ),
            Err(_) => defaults.enabled,
        };
        let mode = std::env::var(ENV_MODE)
            .ok()
            .map(|raw| raw.trim().to_ascii_lowercase())
            .filter(|raw| raw == "line" || raw == "detect")
            .unwrap_or(defaults.mode);
        let min_confidence = env_f64(ENV_MIN_CONFIDENCE).unwrap_or(defaults.min_confidence);
        let early_exit_score = env_f64(ENV_EARLY_EXIT_SCORE).unwrap_or(defaults.early_exit_score);
        let command = std::env::var(ENV_COMMAND)
            .ok()
            .map(|raw| raw.trim().to_string())
            .filter(|raw| !raw.is_empty())
            .unwrap_or(defaults.command);
        let daemon_command = std::env::var(ENV_DAEMON_COMMAND)
            .ok()
            .map(|raw| raw.trim().to_string())
            .filter(|raw| !raw.is_empty())
            .unwrap_or(defaults.daemon_command);
        let persistent = match std::env::var(ENV_PERSISTENT) {
            Ok(raw) => !matches!(
                raw.trim().to_ascii_lowercase().as_str(),
                "0" | "false" | "no" | "off"
            ),
            Err(_) => defaults.persistent,
        };
        let consensus = match std::env::var(ENV_CONSENSUS) {
            Ok(raw) => matches!(
                raw.trim().to_ascii_lowercase().as_str(),
                "1" | "true" | "yes" | "on"
            ),
            Err(_) => defaults.consensus,
        };
        let panel = match std::env::var(ENV_PANEL) {
            Ok(raw) => !matches!(
                raw.trim().to_ascii_lowercase().as_str(),
                "0" | "false" | "no" | "off"
            ),
            Err(_) => defaults.panel,
        };
        let vote_share = env_f64(ENV_VOTE_SHARE).unwrap_or(defaults.vote_share);
        let verify = match std::env::var(ENV_VERIFY) {
            Ok(raw) => !matches!(
                raw.trim().to_ascii_lowercase().as_str(),
                "0" | "false" | "no" | "off"
            ),
            Err(_) => defaults.verify,
        };
        let verify_share = env_f64(ENV_VERIFY_SHARE).unwrap_or(defaults.verify_share);
        OcrConfig {
            enabled,
            mode,
            min_confidence,
            early_exit_score,
            command,
            daemon_command,
            persistent,
            consensus,
            panel,
            vote_share,
            verify,
            verify_share,
        }
    }

    /// The environment the tier injects into its child.
    ///
    /// The child owns the panel, and it must not decide differently from the
    /// tier that spawned it — so the resolved settings are passed explicitly
    /// rather than left to whatever the ambient environment happens to say.
    pub fn child_settings(&self) -> ChildSettings {
        ChildSettings {
            panel: self.panel,
            vote_share: self.vote_share,
            verify: self.verify,
            verify_share: self.verify_share,
        }
    }

    /// A configuration that never runs.
    pub fn disabled() -> Self {
        OcrConfig {
            enabled: false,
            ..OcrConfig::default()
        }
    }
}

fn env_f64(name: &str) -> Option<f64> {
    std::env::var(name)
        .ok()
        .and_then(|raw| raw.trim().parse::<f64>().ok())
}

/// Something that can read a CAPTCHA image and report text plus confidence.
pub trait OcrBackend: Send + Sync {
    /// Read `image`, returning the raw text, its score, and how many variants
    /// agreed on it.
    fn read(&self, image: &[u8]) -> Option<OcrAnswer>;

    /// Start the backend and pay its one-time cost, before the first image.
    ///
    /// Returns `true` when the backend is warm. The default is `false`: a
    /// one-shot command has nothing to warm, because it starts per image.
    fn prewarm(&self) -> bool {
        false
    }
}

/// Split a command line into arguments, honouring single and double quotes.
///
/// The tier is configured through one environment string, and OCR commands
/// routinely carry quoted arguments (`python -c "..."`) or a path with a space,
/// so a bare `split_whitespace` would break them. Quotes are removed; there is
/// no escaping, because a CAPTCHA reader never needs it.
pub fn split_command(command: &str) -> Vec<String> {
    let mut arguments = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut started = false;
    for character in command.chars() {
        match quote {
            Some(open) => {
                if character == open {
                    quote = None;
                } else {
                    current.push(character);
                }
            }
            None => match character {
                '"' | '\'' => {
                    quote = Some(character);
                    started = true;
                }
                character if character.is_whitespace() => {
                    if started || !current.is_empty() {
                        arguments.push(std::mem::take(&mut current));
                        started = false;
                    }
                }
                character => {
                    current.push(character);
                    started = true;
                }
            },
        }
    }
    if started || !current.is_empty() {
        arguments.push(current);
    }
    arguments
}

/// Environment the tier injects into its OCR child.
///
/// The child owns the judge panel, so the tier passes its resolved settings
/// explicitly: a run must not decide two different ways depending on what
/// happens to be in the ambient environment.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ChildSettings {
    /// Whether the child votes its judge panel.
    pub panel: bool,
    /// Confidence share the panel's leading text must exceed.
    pub vote_share: f64,
    /// Whether the child confirms its answer with a second panel.
    pub verify: bool,
    /// Confidence share the confirming panel must exceed.
    pub verify_share: f64,
}

impl Default for ChildSettings {
    fn default() -> Self {
        ChildSettings {
            panel: DEFAULT_PANEL,
            vote_share: DEFAULT_VOTE_SHARE,
            verify: true,
            verify_share: DEFAULT_VERIFY_SHARE,
        }
    }
}

impl ChildSettings {
    /// Apply these settings to a command that is about to be spawned.
    pub fn apply(&self, command: &mut Command) {
        command.env(ENV_PANEL, if self.panel { "1" } else { "0" });
        command.env(ENV_VOTE_SHARE, self.vote_share.to_string());
        command.env(ENV_VERIFY, if self.verify { "1" } else { "0" });
        command.env(ENV_VERIFY_SHARE, self.verify_share.to_string());
    }
}

/// Backend that runs an external OCR command over stdin/stdout.
#[derive(Debug, Clone)]
pub struct CommandOcrBackend {
    command: String,
    timeout: Duration,
    settings: ChildSettings,
}

impl CommandOcrBackend {
    /// Build a backend for `command`, split with [`split_command`].
    pub fn new(command: impl Into<String>) -> Self {
        CommandOcrBackend {
            command: command.into(),
            timeout: DEFAULT_TIMEOUT,
            settings: ChildSettings::default(),
        }
    }

    /// Pass the tier's panel settings into the child's environment.
    pub fn with_settings(mut self, settings: ChildSettings) -> Self {
        self.settings = settings;
        self
    }

    /// Override how long the child may run.
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// The command line this backend runs.
    pub fn command(&self) -> &str {
        &self.command
    }

    /// Parse a child's stdout: JSON first, then a bare first line.
    ///
    /// Output that *is* JSON is only ever read as JSON: a document without a
    /// usable reading means no reading, never the document itself as a bare line.
    pub fn parse(stdout: &str) -> Option<OcrAnswer> {
        let trimmed = stdout.trim();
        if trimmed.is_empty() {
            return None;
        }
        if let Ok(value) = serde_json::from_str::<Value>(trimmed) {
            return CommandOcrBackend::from_document(&value);
        }
        let line = trimmed.lines().next().unwrap_or("").trim();
        if line.is_empty() {
            None
        } else {
            Some(OcrAnswer::new(line, 1.0))
        }
    }

    /// Parse stdout only when it is a JSON reading document.
    ///
    /// Used for a child that exited non-zero: the reference CLI prints a refusal
    /// document — no text, but the panel's shortlist — and then exits 1, so the
    /// exit code alone cannot decide that the output is worthless. A crash also
    /// exits non-zero, and its output is not JSON, so it is still discarded.
    pub fn parse_json(stdout: &str) -> Option<OcrAnswer> {
        let trimmed = stdout.trim();
        if trimmed.is_empty() {
            return None;
        }
        match serde_json::from_str::<Value>(trimmed) {
            Ok(value) => CommandOcrBackend::from_document(&value),
            Err(_) => None,
        }
    }

    /// Turn a JSON reading document into an answer, or `None` when it holds no
    /// text and no candidates.
    fn from_document(value: &Value) -> Option<OcrAnswer> {
        let text = value.get("text").and_then(Value::as_str).unwrap_or("");
        let score = value.get("score").and_then(Value::as_f64).unwrap_or(1.0);
        let agreement = value
            .get("agreement")
            .and_then(Value::as_u64)
            .unwrap_or(1)
            .max(1) as u32;
        let votes = value
            .get("votes")
            .and_then(Value::as_u64)
            .unwrap_or(agreement as u64)
            .max(1) as u32;
        let share = value.get("share").and_then(Value::as_f64).unwrap_or(1.0);
        let candidates: Vec<String> = value
            .get("candidates")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| match item {
                        // Both shapes are accepted: the child prints objects
                        // with their evidence, and a foreign CLI may print
                        // plain strings.
                        Value::String(text) => Some(text.clone()),
                        other => other
                            .get("text")
                            .and_then(Value::as_str)
                            .map(str::to_string),
                    })
                    .filter(|text| !text.trim().is_empty())
                    .take(MAX_CANDIDATES)
                    .collect()
            })
            .unwrap_or_default();
        // A refusal still carries the panel's shortlist, which is the whole
        // point of reporting it: the caller can hand those strings to a model
        // instead of asking it to read the image blind.
        if text.is_empty() && candidates.is_empty() {
            return None;
        }
        Some(OcrAnswer {
            text: text.to_string(),
            score,
            agreement,
            votes,
            share,
            candidates,
        })
    }
}

impl OcrBackend for CommandOcrBackend {
    fn read(&self, image: &[u8]) -> Option<OcrAnswer> {
        let mut parts = split_command(&self.command).into_iter();
        let program = parts.next()?;
        let mut command = Command::new(program);
        command
            .args(parts)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        self.settings.apply(&mut command);
        let mut child = command.spawn().ok()?;

        if let Some(mut stdin) = child.stdin.take() {
            if stdin.write_all(image).is_err() {
                let _ = child.kill();
                return None;
            }
        }

        let deadline = Instant::now() + self.timeout;
        loop {
            match child.try_wait() {
                Ok(Some(_status)) => {
                    // The exit code is judged after the output is read: a refusal
                    // is exit 1 with a usable document, a crash is exit 1 with
                    // nothing to parse.
                    break;
                }
                Ok(None) => {
                    if Instant::now() >= deadline {
                        let _ = child.kill();
                        let _ = child.wait();
                        tracing::warn!("[LocalOCR] {} timed out", self.command);
                        return None;
                    }
                    std::thread::sleep(Duration::from_millis(20));
                }
                Err(error) => {
                    tracing::warn!("[LocalOCR] waiting for {} failed: {error}", self.command);
                    let _ = child.kill();
                    return None;
                }
            }
        }

        let output = child.wait_with_output().ok()?;
        let stdout = String::from_utf8_lossy(&output.stdout);
        if output.status.success() {
            CommandOcrBackend::parse(&stdout)
        } else {
            CommandOcrBackend::parse_json(&stdout)
        }
    }
}

/// One live child process and the channel its framed answers arrive on.
struct Session {
    child: Child,
    stdin: ChildStdin,
    responses: Receiver<String>,
}

impl Session {
    /// Spawn `command` and start the reader thread that decodes its frames.
    fn spawn(command: &str, settings: ChildSettings) -> Option<Session> {
        let mut parts = split_command(command).into_iter();
        let program = parts.next()?;
        let mut command = Command::new(program);
        command
            .args(parts)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        settings.apply(&mut command);
        let mut child = command.spawn().ok()?;
        let stdin = child.stdin.take()?;
        let stdout = child.stdout.take()?;
        let (sender, responses) = mpsc::channel();
        std::thread::spawn(move || read_frames(stdout, sender));
        Some(Session {
            child,
            stdin,
            responses,
        })
    }

    /// Kill the child and reap it, so no orphan survives a failed read.
    fn shutdown(mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Decode length-prefixed frames from the child until the pipe closes.
fn read_frames(mut stdout: ChildStdout, sender: mpsc::Sender<String>) {
    loop {
        let mut header = [0u8; 4];
        if stdout.read_exact(&mut header).is_err() {
            return;
        }
        let length = u32::from_be_bytes(header) as usize;
        if length > MAX_FRAME_BYTES {
            tracing::warn!("[LocalOCR] daemon sent an oversized frame ({length} bytes)");
            return;
        }
        let mut payload = vec![0u8; length];
        if stdout.read_exact(&mut payload).is_err() {
            return;
        }
        if sender
            .send(String::from_utf8_lossy(&payload).into_owned())
            .is_err()
        {
            return;
        }
    }
}

/// Backend that keeps one OCR process alive across images.
///
/// The first read pays the process start and the model load; every later read
/// costs one round trip (~20 ms with RapidOCR). A child that dies, hangs, or
/// answers garbage is killed and respawned on the next read, so a broken engine
/// degrades to "no reading" rather than to a stuck solver.
pub struct StdioOcrBackend {
    command: String,
    timeout: Duration,
    settings: ChildSettings,
    session: Mutex<Option<Session>>,
}

impl StdioOcrBackend {
    /// Build a backend for `command`, spawned on the first read.
    pub fn new(command: impl Into<String>) -> Self {
        StdioOcrBackend {
            command: command.into(),
            timeout: DEFAULT_TIMEOUT,
            settings: ChildSettings::default(),
            session: Mutex::new(None),
        }
    }

    /// Pass the tier's panel settings into the child's environment.
    pub fn with_settings(mut self, settings: ChildSettings) -> Self {
        self.settings = settings;
        self
    }

    /// Override how long one round trip may take.
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// The command line this backend runs.
    pub fn command(&self) -> &str {
        &self.command
    }

    /// Whether a child is currently alive.
    pub fn is_running(&self) -> bool {
        self.lock().is_some_and(|session| session.is_some())
    }

    /// Take the session lock, recovering from a poisoned mutex.
    ///
    /// The warmup runs on a background thread; if it panicked, the mutex would
    /// be poisoned and every later read would silently decline. Recovering the
    /// guard keeps a panicked warmup from disabling the tier for the whole run.
    fn lock(&self) -> Option<std::sync::MutexGuard<'_, Option<Session>>> {
        match self.session.lock() {
            Ok(guard) => Some(guard),
            Err(poisoned) => {
                tracing::warn!("[LocalOCR] session lock was poisoned; recovering");
                Some(poisoned.into_inner())
            }
        }
    }

    fn discard(&self, guard: &mut Option<Session>) {
        if let Some(session) = guard.take() {
            session.shutdown();
        }
    }

    /// Spawn the child and exchange a ping frame with it.
    ///
    /// The Python daemon warms the engine before it answers anything, so a ping
    /// that comes back proves both that the process started and that the model
    /// is loaded. A failed ping leaves the tier without a session, and the next
    /// read tries again.
    fn start(&self) -> bool {
        let Some(mut guard) = self.lock() else {
            return false;
        };
        if guard.is_none() {
            *guard = Session::spawn(&self.command, self.settings);
        }
        let Some(session) = guard.as_mut() else {
            return false;
        };
        if session.stdin.write_all(&0u32.to_be_bytes()).is_err() || session.stdin.flush().is_err() {
            self.discard(&mut guard);
            return false;
        }
        match session.responses.recv_timeout(self.timeout) {
            Ok(payload) => {
                // Any frame back proves the process is alive and its engine is
                // loaded; the reference daemon answers the ping with {"ok":true},
                // and a foreign daemon that answers differently is still warm.
                if !payload.contains("\"ok\"") {
                    tracing::debug!("[LocalOCR] daemon answered the ping with {payload}");
                }
                true
            }
            Err(error) => {
                tracing::warn!("[LocalOCR] daemon did not answer the ping ({error})");
                self.discard(&mut guard);
                false
            }
        }
    }
}

impl OcrBackend for StdioOcrBackend {
    fn prewarm(&self) -> bool {
        self.start()
    }

    fn read(&self, image: &[u8]) -> Option<OcrAnswer> {
        if image.len() > MAX_FRAME_BYTES {
            tracing::warn!(
                "[LocalOCR] image of {} bytes exceeds the {} byte frame limit",
                image.len(),
                MAX_FRAME_BYTES
            );
            return None;
        }
        let mut guard = self.lock()?;
        // A child that died between reads is replaced and the image retried once;
        // a child that hangs is killed and the tier declines, because waiting out
        // a second full timeout would stall the solve loop.
        for _attempt in 0..2 {
            if guard.is_none() {
                *guard = Some(Session::spawn(&self.command, self.settings)?);
            }
            let session = guard.as_mut()?;

            let mut frame = Vec::with_capacity(image.len() + 4);
            frame.extend_from_slice(&(image.len() as u32).to_be_bytes());
            frame.extend_from_slice(image);
            if session.stdin.write_all(&frame).is_err() || session.stdin.flush().is_err() {
                tracing::warn!("[LocalOCR] daemon stdin closed; respawning");
                self.discard(&mut guard);
                continue;
            }

            match session.responses.recv_timeout(self.timeout) {
                Ok(payload) => return CommandOcrBackend::parse(&payload),
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    tracing::warn!("[LocalOCR] daemon exited; respawning");
                    self.discard(&mut guard);
                    continue;
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    tracing::warn!("[LocalOCR] daemon did not answer in time; killing it");
                    self.discard(&mut guard);
                    return None;
                }
            }
        }
        None
    }
}

impl Drop for StdioOcrBackend {
    fn drop(&mut self) {
        let mut guard = match self.session.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        if let Some(session) = guard.take() {
            session.shutdown();
        }
    }
}

impl std::fmt::Debug for StdioOcrBackend {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("StdioOcrBackend")
            .field("command", &self.command)
            .field("timeout", &self.timeout)
            .finish()
    }
}

/// The local OCR tier: configuration, backend, and the gate.
pub struct LocalOcrTier {
    config: OcrConfig,
    backend: Box<dyn OcrBackend>,
}

impl LocalOcrTier {
    /// Build the tier from the environment, choosing the transport.
    ///
    /// The persistent backend is the default because a check run meets several
    /// images and the model load dominates each one; `UC_OCR_PERSISTENT=0` falls
    /// back to one process per image.
    pub fn from_env() -> Self {
        let config = OcrConfig::from_env();
        let settings = config.child_settings();
        let backend: Box<dyn OcrBackend> = if config.persistent {
            Box::new(StdioOcrBackend::new(config.daemon_command.clone()).with_settings(settings))
        } else {
            Box::new(CommandOcrBackend::new(config.command.clone()).with_settings(settings))
        };
        LocalOcrTier { config, backend }
    }

    /// Build the tier from an explicit configuration and backend.
    pub fn with_backend(config: OcrConfig, backend: Box<dyn OcrBackend>) -> Self {
        LocalOcrTier { config, backend }
    }

    /// The tier's configuration.
    pub fn config(&self) -> &OcrConfig {
        &self.config
    }

    /// Whether the tier will run.
    pub fn enabled(&self) -> bool {
        self.config.enabled
    }

    /// Start the backend and pay its one-time cost before the first image.
    ///
    /// A check run calls this once at the start, so the first CAPTCHA it meets
    /// does not pay the process start and model load. Returns `true` when the
    /// backend is warm; a `false` here is not fatal, because the next read
    /// starts the backend again.
    pub fn prewarm(&self) -> bool {
        if !self.config.enabled {
            return false;
        }
        let warm = self.backend.prewarm();
        if warm {
            tracing::info!("[LocalOCR] warm and ready");
        } else {
            tracing::warn!("[LocalOCR] could not warm the backend; the first read will retry");
        }
        warm
    }

    /// Ask the child once, without applying any gate.
    fn answer(&self, image: &[u8]) -> Option<OcrAnswer> {
        if !self.config.enabled || image.is_empty() {
            return None;
        }
        self.backend.read(image)
    }

    /// Read one image, applying normalisation, the gate, and the rejected list.
    ///
    /// The pair is the whole point: the reading when the tier has one, and the
    /// panel's shortlist either way. A caller that declines can hand those
    /// candidates to a model instead of asking it to read the image blind, and
    /// the shortlist is already free of anything the form refused.
    pub fn inspect(&self, image: &[u8], previous: &[String]) -> (Option<OcrReading>, Vec<String>) {
        let rejected: Vec<String> = previous
            .iter()
            .map(|answer| normalize_captcha_text(answer).to_lowercase())
            .collect();
        let started = Instant::now();
        let Some(answer) = self.answer(image) else {
            return (None, Vec::new());
        };
        let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;

        let mut candidates: Vec<String> = answer
            .candidates
            .iter()
            .map(|candidate| normalize_captcha_text(candidate))
            .filter(|candidate| !candidate.is_empty())
            .filter(|candidate| !rejected.contains(&candidate.to_lowercase()))
            .collect();
        candidates.dedup();

        let text = normalize_captcha_text(&answer.text);
        if text.is_empty() {
            return (None, candidates);
        }
        candidates.retain(|candidate| candidate.to_lowercase() != text.to_lowercase());
        if rejected.contains(&text.to_lowercase()) {
            tracing::info!("[LocalOCR] {text:?} was already rejected; escalating");
            return (None, candidates);
        }
        if answer.score < self.config.min_confidence {
            tracing::info!(
                "[LocalOCR] {text:?} scored {:.2} below the {:.2} gate; deferring with {} candidate(s)",
                answer.score,
                self.config.min_confidence,
                candidates.len()
            );
            return (None, candidates);
        }
        tracing::info!(
            "[LocalOCR] {text:?} (score {:.2}, {} judge(s), {} variant(s), {elapsed_ms:.0} ms)",
            answer.score,
            answer.votes,
            answer.agreement
        );
        let reading = OcrReading {
            text,
            score: answer.score,
            variant: "command".to_string(),
            mode: self.config.mode.clone(),
            elapsed_ms,
            agreement: answer.agreement,
            votes: answer.votes,
            share: answer.share,
            candidates: candidates.clone(),
        };
        (Some(reading), candidates)
    }

    /// Read one image, applying normalisation and the confidence gate.
    ///
    /// `None` means "no reading": the caller should use the next tier.
    pub fn read(&self, image: &[u8]) -> Option<OcrReading> {
        self.inspect(image, &[]).0
    }

    /// Read one image and report both the answer and the panel's shortlist.
    pub fn read_with_candidates(
        &self,
        image: &[u8],
        previous: &[String],
    ) -> (Option<String>, Vec<String>) {
        let (reading, candidates) = self.inspect(image, previous);
        (reading.map(|reading| reading.text), candidates)
    }

    /// Read one image, skipping answers the form already rejected.
    pub fn read_text(&self, image: &[u8], previous: &[String]) -> Option<String> {
        self.read_with_candidates(image, previous).0
    }
}

impl std::fmt::Debug for LocalOcrTier {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("LocalOcrTier")
            .field("config", &self.config)
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct FixedBackend {
        answer: Option<OcrAnswer>,
        calls: std::sync::atomic::AtomicUsize,
    }

    impl FixedBackend {
        fn new(answer: Option<(&str, f64)>) -> Self {
            FixedBackend {
                answer: answer.map(|(text, score)| OcrAnswer::new(text, score)),
                calls: std::sync::atomic::AtomicUsize::new(0),
            }
        }
    }

    impl OcrBackend for FixedBackend {
        fn read(&self, _image: &[u8]) -> Option<OcrAnswer> {
            self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            self.answer.clone()
        }
    }

    fn tier(answer: Option<(&str, f64)>) -> LocalOcrTier {
        LocalOcrTier::with_backend(OcrConfig::default(), Box::new(FixedBackend::new(answer)))
    }

    /// A backend that answers with a whole panel reading, candidates included.
    struct PanelBackend(OcrAnswer);

    impl OcrBackend for PanelBackend {
        fn read(&self, _image: &[u8]) -> Option<OcrAnswer> {
            Some(self.0.clone())
        }
    }

    fn panel_tier(answer: OcrAnswer) -> LocalOcrTier {
        LocalOcrTier::with_backend(OcrConfig::default(), Box::new(PanelBackend(answer)))
    }

    /// A panel answer: the text, its score, and the judges behind it.
    fn panel_answer(
        text: &str,
        score: f64,
        votes: u32,
        share: f64,
        candidates: &[&str],
    ) -> OcrAnswer {
        OcrAnswer {
            text: text.to_string(),
            score,
            agreement: votes,
            votes,
            share,
            candidates: candidates.iter().map(|text| text.to_string()).collect(),
        }
    }

    #[test]
    fn normalisation_keeps_alphanumerics_and_case() {
        assert_eq!(normalize_captcha_text("K7XQ2"), "K7XQ2");
        assert_eq!(normalize_captcha_text(" K7 XQ2 "), "K7XQ2");
        assert_eq!(normalize_captcha_text("a9-Bd.4"), "a9Bd4");
        assert_eq!(normalize_captcha_text("58321\n"), "58321");
        assert_eq!(normalize_captcha_text(""), "");
        assert_eq!(normalize_captcha_text("• • •"), "");
    }

    #[test]
    fn defaults_match_the_python_tier() {
        let config = OcrConfig::default();
        assert!(config.enabled);
        assert_eq!(config.mode, "line");
        assert_eq!(config.min_confidence, 0.62);
        assert_eq!(config.early_exit_score, 0.90);
        assert_eq!(config.command, DEFAULT_COMMAND);
    }

    #[test]
    fn a_confident_reading_is_returned_normalised() {
        let reading = tier(Some((" K7-XQ2 ", 0.93)))
            .read(b"png")
            .expect("reading");
        assert_eq!(reading.text, "K7XQ2");
        assert_eq!(reading.score, 0.93);
        assert_eq!(reading.mode, "line");
    }

    #[test]
    fn a_reading_below_the_gate_is_no_reading() {
        assert!(tier(Some(("K7XQ2", 0.40))).read(b"png").is_none());
    }

    #[test]
    fn the_gate_is_configurable() {
        let config = OcrConfig {
            min_confidence: 0.30,
            ..OcrConfig::default()
        };
        let tier =
            LocalOcrTier::with_backend(config, Box::new(FixedBackend::new(Some(("K7XQ2", 0.40)))));
        assert_eq!(tier.read(b"png").expect("reading").text, "K7XQ2");
    }

    #[test]
    fn a_disabled_tier_never_calls_the_backend() {
        let backend = FixedBackend::new(Some(("K7XQ2", 0.99)));
        let tier = LocalOcrTier::with_backend(OcrConfig::disabled(), Box::new(backend));
        assert!(tier.read(b"png").is_none());
        assert!(!tier.enabled());
    }

    #[test]
    fn an_empty_image_is_never_sent() {
        let backend = FixedBackend::new(Some(("K7XQ2", 0.99)));
        let tier = LocalOcrTier::with_backend(OcrConfig::default(), Box::new(backend));
        assert!(tier.read(b"").is_none());
    }

    #[test]
    fn text_without_alphanumerics_is_no_reading() {
        assert!(tier(Some(("• • •", 0.99))).read(b"png").is_none());
    }

    #[test]
    fn a_rejected_answer_is_not_offered_again() {
        let tier = tier(Some(("K7XQ2", 0.95)));
        assert!(tier.read_text(b"png", &["k7xq2".to_string()]).is_none());
    }

    #[test]
    fn a_fresh_answer_survives_the_rejected_list() {
        let tier = tier(Some(("K7XQ2", 0.95)));
        assert_eq!(
            tier.read_text(b"png", &["a9Bd4".to_string()]),
            Some("K7XQ2".to_string())
        );
    }

    #[test]
    fn json_output_is_parsed_with_its_score() {
        let parsed = CommandOcrBackend::parse(r#"{"text":"K7XQ2","score":0.93,"variant":"raw"}"#);
        assert_eq!(parsed, Some(OcrAnswer::new("K7XQ2", 0.93)));
    }

    #[test]
    fn the_agreement_count_survives_the_transport() {
        let parsed = CommandOcrBackend::parse(
            r#"{"text":"K7XQ2","score":0.98,"variant":"raw","agreement":2}"#,
        );
        assert_eq!(parsed.map(|answer| answer.agreement), Some(2));
    }

    #[test]
    fn a_missing_agreement_defaults_to_one() {
        let parsed = CommandOcrBackend::parse(r#"{"text":"K7XQ2","score":0.98}"#);
        assert_eq!(parsed.map(|answer| answer.agreement), Some(1));
    }

    #[test]
    fn json_without_text_is_no_reading() {
        assert_eq!(
            CommandOcrBackend::parse(r#"{"text":null,"reason":"below gate"}"#),
            None
        );
        assert_eq!(CommandOcrBackend::parse(r#"{"text":""}"#), None);
    }

    #[test]
    fn a_bare_line_is_an_answer_with_full_confidence() {
        assert_eq!(
            CommandOcrBackend::parse("K7XQ2\n"),
            Some(OcrAnswer::new("K7XQ2", 1.0))
        );
    }

    #[test]
    fn empty_output_is_no_reading() {
        assert_eq!(CommandOcrBackend::parse(""), None);
        assert_eq!(CommandOcrBackend::parse("   \n"), None);
    }

    #[test]
    fn the_command_line_is_split_with_quotes_honoured() {
        assert_eq!(
            split_command("python -m ai_captcha.ocr_cli --stdin --json"),
            vec!["python", "-m", "ai_captcha.ocr_cli", "--stdin", "--json"]
        );
        assert_eq!(
            split_command(r#"python -c "import sys; print('K7XQ2')""#),
            vec!["python", "-c", "import sys; print('K7XQ2')"]
        );
        assert_eq!(
            split_command(r#""C:\Program Files\OCR\ocr.exe" --json"#),
            vec![r"C:\Program Files\OCR\ocr.exe", "--json"]
        );
        assert_eq!(split_command("   "), Vec::<String>::new());
    }

    #[test]
    fn the_command_backend_round_trips_through_a_real_process() {
        let backend = CommandOcrBackend::new(
            "python -c \"import sys;sys.stdin.buffer.read();print('K7XQ2')\"",
        );
        let parsed = backend.read(b"png");
        assert_eq!(parsed, Some(OcrAnswer::new("K7XQ2", 1.0)));
    }

    #[test]
    fn a_failing_command_is_no_reading() {
        let backend = CommandOcrBackend::new("python -c \"import sys;sys.exit(3)\"");
        assert!(backend.read(b"png").is_none());
    }

    #[test]
    fn a_missing_command_is_no_reading() {
        let backend = CommandOcrBackend::new("definitely-not-an-ocr-binary");
        assert!(backend.read(b"png").is_none());
    }

    #[test]
    fn a_slow_command_times_out() {
        let backend = CommandOcrBackend::new("python -c \"import time;time.sleep(5)\"")
            .with_timeout(Duration::from_millis(200));
        let started = Instant::now();
        assert!(backend.read(b"png").is_none());
        assert!(started.elapsed() < Duration::from_secs(4));
    }

    /// A child that answers every frame with its own PID, so a test can tell
    /// whether two reads shared one process.
    const PID_DAEMON: &str = r#"import sys, struct, os, json
while True:
    header = sys.stdin.buffer.read(4)
    if len(header) < 4:
        break
    length = struct.unpack('>I', header)[0]
    sys.stdin.buffer.read(length)
    payload = json.dumps({'text': str(os.getpid()), 'score': 1.0}).encode()
    sys.stdout.buffer.write(struct.pack('>I', len(payload)) + payload)
    sys.stdout.buffer.flush()
"#;

    /// A child that answers exactly one frame and then exits.
    const ONE_SHOT_DAEMON: &str = r#"import sys, struct, os, json
header = sys.stdin.buffer.read(4)
length = struct.unpack('>I', header)[0]
sys.stdin.buffer.read(length)
payload = json.dumps({'text': str(os.getpid()), 'score': 1.0}).encode()
sys.stdout.buffer.write(struct.pack('>I', len(payload)) + payload)
sys.stdout.buffer.flush()
"#;

    /// A child that swallows the frame and never answers.
    const SILENT_DAEMON: &str = r#"import sys, time
sys.stdin.buffer.read(4)
time.sleep(30)
"#;

    fn daemon(script: &str) -> StdioOcrBackend {
        StdioOcrBackend::new(format!("python -c \"{script}\""))
    }

    #[test]
    fn the_persistent_backend_reuses_one_process() {
        let backend = daemon(PID_DAEMON);
        let first = backend.read(b"png").expect("first reading");
        let second = backend.read(b"png").expect("second reading");

        assert_eq!(
            first.text, second.text,
            "the same child must answer both reads"
        );
        assert!(backend.is_running());
    }

    #[test]
    fn a_dead_child_is_respawned_within_the_same_read() {
        let backend = daemon(ONE_SHOT_DAEMON);
        let first = backend.read(b"png").expect("first reading");
        let second = backend.read(b"png").expect("second reading");

        assert_ne!(first.text, second.text, "a new child must answer the retry");
    }

    #[test]
    fn a_silent_child_times_out_and_is_killed() {
        let backend = daemon(SILENT_DAEMON).with_timeout(Duration::from_millis(300));
        let started = Instant::now();

        assert!(backend.read(b"png").is_none());
        assert!(started.elapsed() < Duration::from_secs(5));
        assert!(!backend.is_running());
    }

    #[test]
    fn a_missing_daemon_command_is_no_reading() {
        let backend = StdioOcrBackend::new("definitely-not-an-ocr-daemon");

        assert!(backend.read(b"png").is_none());
        assert!(!backend.is_running());
    }

    #[test]
    fn prewarm_starts_the_daemon_and_the_first_read_reuses_it() {
        let backend = daemon(PID_DAEMON);

        assert!(backend.prewarm());
        assert!(backend.is_running());
        let first = backend.read(b"png").expect("reading after prewarm");
        let second = backend.read(b"png").expect("second reading");
        assert_eq!(
            first.text, second.text,
            "prewarm and both reads share one child"
        );
    }

    #[test]
    fn prewarm_on_a_missing_command_reports_cold() {
        let backend = StdioOcrBackend::new("definitely-not-an-ocr-daemon");

        assert!(!backend.prewarm());
        assert!(!backend.is_running());
    }

    #[test]
    fn the_tier_prewarm_reports_the_backend_state() {
        struct WarmBackend(bool);

        impl OcrBackend for WarmBackend {
            fn read(&self, _image: &[u8]) -> Option<OcrAnswer> {
                None
            }

            fn prewarm(&self) -> bool {
                self.0
            }
        }

        let warm = LocalOcrTier::with_backend(OcrConfig::default(), Box::new(WarmBackend(true)));
        assert!(warm.prewarm());

        let cold = LocalOcrTier::with_backend(OcrConfig::default(), Box::new(WarmBackend(false)));
        assert!(!cold.prewarm());
    }

    #[test]
    fn a_disabled_tier_never_prewarms() {
        struct Exploding;

        impl OcrBackend for Exploding {
            fn read(&self, _image: &[u8]) -> Option<OcrAnswer> {
                panic!("a disabled tier must not touch the backend");
            }

            fn prewarm(&self) -> bool {
                panic!("a disabled tier must not touch the backend");
            }
        }

        let tier = LocalOcrTier::with_backend(OcrConfig::disabled(), Box::new(Exploding));
        assert!(!tier.prewarm());
    }

    #[test]
    fn an_oversized_image_is_refused_before_it_is_sent() {
        let backend = daemon(PID_DAEMON);
        let oversized = vec![0u8; MAX_FRAME_BYTES + 1];

        assert!(backend.read(&oversized).is_none());
        assert!(!backend.is_running(), "nothing should have been spawned");
    }

    #[test]
    fn a_poisoned_lock_does_not_disable_the_tier() {
        let backend = daemon(PID_DAEMON);
        let poisoned = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = backend.session.lock().expect("lock");
            panic!("warmup thread panicked");
        }));
        assert!(poisoned.is_err());

        let reading = backend.read(b"png").expect("the tier must recover");
        assert!(!reading.text.is_empty());
    }

    #[test]
    fn the_consensus_switch_is_read_from_the_environment() {
        std::env::set_var(ENV_CONSENSUS, "1");
        assert!(OcrConfig::from_env().consensus);
        std::env::set_var(ENV_CONSENSUS, "0");
        assert!(!OcrConfig::from_env().consensus);
        std::env::remove_var(ENV_CONSENSUS);
        assert!(!OcrConfig::from_env().consensus);
    }

    #[test]
    fn the_default_transport_is_persistent() {
        let config = OcrConfig::default();

        assert!(config.persistent);
        assert_eq!(config.daemon_command, DEFAULT_DAEMON_COMMAND);
        assert_eq!(config.command, DEFAULT_COMMAND);
    }

    #[test]
    fn the_reading_serialises_for_the_cli() {
        let reading = OcrReading {
            text: "K7XQ2".to_string(),
            score: 0.91234,
            variant: "raw".to_string(),
            mode: "line".to_string(),
            elapsed_ms: 31.25,
            agreement: 1,
            votes: 1,
            share: 1.0,
            candidates: Vec::new(),
        };
        let document = reading.to_json();
        assert_eq!(document["text"], "K7XQ2");
        assert_eq!(document["score"], 0.9123);
        assert_eq!(document["elapsed_ms"], 31.3);
        // A plain ladder reading prints exactly the keys it always did.
        assert!(document.get("votes").is_none());
        assert!(document.get("candidates").is_none());
        assert!(document.get("share").is_none());
    }

    #[test]
    fn a_panel_reading_serialises_its_votes_and_candidates() {
        let reading = OcrReading {
            text: "K7XQ2".to_string(),
            score: 0.93,
            variant: "bin".to_string(),
            mode: "line".to_string(),
            elapsed_ms: 82.0,
            agreement: 3,
            votes: 3,
            share: 0.7421,
            candidates: vec!["6B5CJ".to_string(), "W4nQ7".to_string()],
        };
        let document = reading.to_json();

        assert_eq!(document["votes"], 3);
        assert_eq!(document["share"], 0.742);
        assert_eq!(document["candidates"][0], "6B5CJ");
    }

    #[test]
    fn the_panel_is_on_by_default_and_the_share_is_the_documented_one() {
        let config = OcrConfig::default();

        assert!(config.panel);
        assert_eq!(config.vote_share, 0.85);
        assert!(config.verify, "the shipped tier confirms before it types");
        assert_eq!(config.verify_share, 0.85);
        assert!(config.child_settings().panel);
    }

    #[test]
    fn the_cross_check_switches_are_read_from_the_environment() {
        std::env::set_var(ENV_VERIFY, "0");
        std::env::set_var(ENV_VERIFY_SHARE, "0.95");
        let off = OcrConfig::from_env();
        assert!(!off.verify);
        assert_eq!(off.verify_share, 0.95);

        std::env::set_var(ENV_VERIFY, "1");
        assert!(OcrConfig::from_env().verify);

        std::env::remove_var(ENV_VERIFY);
        std::env::remove_var(ENV_VERIFY_SHARE);
        assert!(
            OcrConfig::from_env().verify,
            "unset keeps the shipped default"
        );
    }

    #[test]
    fn the_panel_switches_are_read_from_the_environment() {
        std::env::set_var(ENV_PANEL, "0");
        std::env::set_var(ENV_VOTE_SHARE, "0.6");
        let off = OcrConfig::from_env();
        assert!(!off.panel);
        assert_eq!(off.vote_share, 0.6);

        std::env::set_var(ENV_PANEL, "1");
        assert!(OcrConfig::from_env().panel);

        std::env::remove_var(ENV_PANEL);
        std::env::remove_var(ENV_VOTE_SHARE);
        assert!(
            OcrConfig::from_env().panel,
            "unset keeps the shipped default"
        );
    }

    #[test]
    fn a_bad_share_keeps_the_default() {
        std::env::set_var(ENV_VOTE_SHARE, "half");
        assert_eq!(OcrConfig::from_env().vote_share, DEFAULT_VOTE_SHARE);
        std::env::remove_var(ENV_VOTE_SHARE);
    }

    #[test]
    fn the_child_settings_reach_the_spawned_environment() {
        let settings = ChildSettings {
            panel: false,
            vote_share: 0.6,
            verify: false,
            verify_share: 0.95,
        };
        let mut command = Command::new("ocr");
        settings.apply(&mut command);
        let environment: Vec<(String, Option<String>)> = command
            .get_envs()
            .map(|(key, value)| {
                (
                    key.to_string_lossy().into_owned(),
                    value.map(|value| value.to_string_lossy().into_owned()),
                )
            })
            .collect();

        assert!(environment
            .iter()
            .any(|(key, value)| key == ENV_PANEL && value.as_deref() == Some("0")));
        assert!(environment
            .iter()
            .any(|(key, value)| key == ENV_VOTE_SHARE && value.as_deref() == Some("0.6")));
        assert!(environment
            .iter()
            .any(|(key, value)| key == ENV_VERIFY && value.as_deref() == Some("0")));
        assert!(environment
            .iter()
            .any(|(key, value)| key == ENV_VERIFY_SHARE && value.as_deref() == Some("0.95")));
    }

    #[test]
    fn votes_and_candidates_survive_the_transport() {
        let parsed = CommandOcrBackend::parse(
            r#"{"text":"K7XQ2","score":0.93,"agreement":3,"votes":3,"share":0.74,"candidates":[{"text":"K7XQ2","votes":3},{"text":"6B5CJ","votes":1},{"text":"W4nQ7","votes":1}]}"#,
        )
        .expect("a panel reading");

        assert_eq!(parsed.votes, 3);
        assert_eq!(parsed.share, 0.74);
        assert_eq!(parsed.candidates, vec!["K7XQ2", "6B5CJ", "W4nQ7"]);
    }

    #[test]
    fn a_non_zero_exit_still_yields_a_refusal_document() {
        // The reference CLI prints the refusal and exits 1, so the document has
        // to be read before the exit code is judged.
        let backend = CommandOcrBackend::new(
            r#"python -c "import sys, json; sys.stdin.read(); print(json.dumps({'text': None, 'candidates': [{'text': 'K7XQ2'}]})); sys.exit(1)""#,
        );

        let answer = backend.read(b"png").expect("a refusal document");

        assert!(answer.text.is_empty());
        assert_eq!(answer.candidates, vec!["K7XQ2"]);
    }

    #[test]
    fn a_crash_that_exits_non_zero_yields_nothing() {
        let crashing =
            CommandOcrBackend::new(r#"python -c "import sys; sys.stdin.read(); sys.exit(2)""#);

        assert!(crashing.read(b"png").is_none());
    }

    #[test]
    fn a_refusal_travels_with_its_candidates() {
        let parsed = CommandOcrBackend::parse(
            r#"{"text":null,"reason":"below gate","share":0.42,"candidates":[{"text":"K7XQ2","votes":2},{"text":"6B5CJ","votes":1}]}"#,
        )
        .expect("a refusal that still carries evidence");

        assert!(parsed.text.is_empty());
        assert_eq!(parsed.candidates, vec!["K7XQ2", "6B5CJ"]);
    }

    #[test]
    fn the_tier_surfaces_a_refusals_candidates() {
        let tier = panel_tier(OcrAnswer {
            text: String::new(),
            score: 0.0,
            agreement: 1,
            votes: 1,
            share: 0.42,
            candidates: vec!["K7XQ2".to_string(), "6B5CJ".to_string()],
        });

        let (answer, candidates) = tier.read_with_candidates(b"png", &[]);

        assert!(answer.is_none());
        assert_eq!(candidates, vec!["K7XQ2", "6B5CJ"]);
    }

    #[test]
    fn a_plain_string_candidate_is_accepted_too() {
        let parsed =
            CommandOcrBackend::parse(r#"{"text":"K7XQ2","score":0.9,"candidates":["6B5CJ"]}"#)
                .expect("a reading");

        assert_eq!(parsed.candidates, vec!["6B5CJ"]);
        assert_eq!(parsed.votes, 1, "votes default to the agreement count");
    }

    #[test]
    fn the_candidate_list_is_capped() {
        let parsed = CommandOcrBackend::parse(
            r#"{"text":"K7XQ2","score":0.9,"candidates":["a","b","c","d","e"]}"#,
        )
        .expect("a reading");

        assert_eq!(parsed.candidates.len(), MAX_CANDIDATES);
    }

    #[test]
    fn a_gated_reading_still_reports_its_candidates() {
        let tier = panel_tier(panel_answer("K7XQ2", 0.40, 2, 0.55, &["K7XQ2", "6B5CJ"]));

        let (answer, candidates) = tier.read_with_candidates(b"png", &[]);

        assert!(answer.is_none(), "below the gate");
        assert_eq!(candidates, vec!["6B5CJ"], "the answer itself is not a hint");
    }

    #[test]
    fn rejected_answers_leave_both_halves_of_the_pair() {
        let tier = panel_tier(panel_answer("K7XQ2", 0.40, 2, 0.55, &["K7XQ2", "6B5CJ"]));

        let (answer, candidates) = tier.read_with_candidates(b"png", &["k7xq2".to_string()]);

        assert!(answer.is_none());
        assert_eq!(candidates, vec!["6B5CJ"]);
    }

    #[test]
    fn an_accepted_reading_carries_its_votes_and_no_self_candidate() {
        let tier = panel_tier(panel_answer("K7XQ2", 0.93, 3, 0.74, &["K7XQ2"]));

        let (answer, candidates) = tier.read_with_candidates(b"png", &[]);
        let reading = tier.read(b"png").expect("an answer");

        assert_eq!(answer.as_deref(), Some("K7XQ2"));
        assert!(candidates.is_empty());
        assert_eq!(reading.votes, 3);
        assert_eq!(reading.share, 0.74);
    }
}
