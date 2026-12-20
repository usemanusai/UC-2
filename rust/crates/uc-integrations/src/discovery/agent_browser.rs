//! agent-browser subprocess orchestration and accessibility capture.
//!
//! Port of `_run_agent_browser`, `_capture_accessibility_tree`, the workflow-rule
//! command builder, and `_patch_rektcaptcha_defaults`. The Python bridge shells
//! out to the `agent-browser` npm CLI through `pwsh`; the port keeps the same
//! argument routing and shell-line construction (including the unquoted command
//! joins, which intentionally split on spaces) so the spawned lines match.
//!
//! Proxy resolution is not part of this module: `_capture_accessibility_tree`
//! asks `network_stealth` for a validated residential proxy, and that resolver
//! is still Python-only. The capture takes the already-resolved proxy instead.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::Value;

/// Session name the bridge uses for every capture.
pub const SESSION_NAME: &str = "discovery_session";
/// Stealth flags exported to the CLI.
pub const STEALTH_ARGS: &str = "--disable-blink-features=AutomationControlled,--disable-features=IsolateOrigins,site-per-process";
/// JS click on the developer-mode toggle inside `chrome://extensions`.
pub const DEVELOPER_MODE_SCRIPT: &str = "(function() { var mgr = document.querySelector('extensions-manager'); if (!mgr) return; var toolbar = mgr.shadowRoot && mgr.shadowRoot.querySelector('extensions-toolbar'); if (!toolbar || !toolbar.shadowRoot) return; var toggle = toolbar.shadowRoot.querySelector('#devMode, cr-toggle[id=devMode]'); if (toggle && !toggle.checked) { toggle.click(); } })();";

/// Flags that consume the following argument and stay before the subcommand.
const VALUE_FLAGS: [&str; 6] = [
    "--session",
    "--timeout",
    "--cdp",
    "--extension",
    "--proxy",
    "--user-agent",
];
/// Boolean flags that stay before the subcommand.
const BOOLEAN_FLAGS: [&str; 4] = ["--headed", "--headless", "--json", "--full"];

/// Remove redundant `npx`, `-y`, and `agent-browser` tokens from `args`.
pub fn normalize_args(args: &[String]) -> Vec<String> {
    let mut clean: Vec<String> = Vec::new();
    let mut skip_next = false;
    for (index, arg) in args.iter().enumerate() {
        if skip_next {
            skip_next = false;
            continue;
        }
        match arg.as_str() {
            "npx" => {
                if args.get(index + 1).map(String::as_str) == Some("-y") {
                    skip_next = true;
                }
            }
            "agent-browser" => {}
            _ => clean.push(arg.clone()),
        }
    }
    clean
}

/// How several agent-browser commands are sequenced inside one shell line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChainStyle {
    /// `&&`, the reference's form (PowerShell 7 and POSIX shells).
    AndAlso,
    /// PowerShell 5.1, which rejects `&&`: run each command, then exit with its
    /// code when it failed, so failures still short-circuit.
    PowerShell51,
}

/// Render the `pwsh -Command` line for already-normalised arguments.
///
/// `install` and `close` are dispatched straight through with single-quoted
/// arguments; every other subcommand routes global flags ahead of the remaining
/// commands and chains multiple commands, exactly like the reference.
pub fn shell_command(clean: &[String]) -> String {
    shell_command_with(clean, ChainStyle::AndAlso)
}

/// [`shell_command`] with an explicit chaining style.
pub fn shell_command_with(clean: &[String], style: ChainStyle) -> String {
    if let Some(first) = clean.first() {
        if first == "install" || first == "close" {
            let quoted = clean
                .iter()
                .map(|arg| format!("'{}'", arg.replace('\'', "''")))
                .collect::<Vec<_>>()
                .join(" ");
            return format!("npx -y agent-browser {quoted}");
        }
    }

    let mut global_flags: Vec<String> = Vec::new();
    let mut commands: Vec<String> = Vec::new();
    let mut index = 0;
    while index < clean.len() {
        let arg = clean[index].as_str();
        if VALUE_FLAGS.contains(&arg) {
            global_flags.push(arg.to_string());
            if let Some(value) = clean.get(index + 1) {
                global_flags.push(value.clone());
                index += 2;
            } else {
                index += 1;
            }
            continue;
        }
        if BOOLEAN_FLAGS.contains(&arg) {
            global_flags.push(arg.to_string());
            index += 1;
            continue;
        }
        match arg {
            "--args" => index += 2,
            "batch" => index += 1,
            other => {
                commands.push(other.to_string());
                index += 1;
            }
        }
    }

    let global = global_flags.join(" ");
    match commands.len() {
        0 => format!("npx -y agent-browser {global}"),
        1 => format!("npx -y agent-browser {global} {}", commands[0]),
        _ => {
            let lines: Vec<String> = commands
                .iter()
                .map(|command| format!("npx --no-install agent-browser {global} {command}"))
                .collect();
            match style {
                ChainStyle::AndAlso => lines.join(" && "),
                ChainStyle::PowerShell51 => {
                    lines.join("; if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }; ")
                }
            }
        }
    }
}

/// Result of one spawned command line.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CommandOutcome {
    /// Captured stdout.
    pub stdout: String,
    /// Captured stderr.
    pub stderr: String,
    /// Exit code (`1` for timeouts and spawn failures, like the reference).
    pub code: i32,
}

impl CommandOutcome {
    /// Exit status was zero.
    pub fn success(&self) -> bool {
        self.code == 0
    }
}

/// Spawns `pwsh -NoProfile -Command <line>` (or a shell on non-Windows hosts).
#[derive(Debug, Clone)]
pub struct AgentBrowserRunner {
    program: String,
    prefix: Vec<String>,
    chain_style: ChainStyle,
    extra_env: Vec<(String, String)>,
}

impl Default for AgentBrowserRunner {
    fn default() -> Self {
        Self::native()
    }
}

impl AgentBrowserRunner {
    /// Runner for this host: PowerShell on Windows, `sh -c` elsewhere.
    ///
    /// The Python bridge hard-codes `pwsh` (PowerShell 7). Windows PowerShell
    /// 5.1 is present on every supported Windows host and `pwsh` is not, so the
    /// runner prefers `pwsh` when it is on `PATH` and falls back to
    /// `powershell` otherwise.
    pub fn native() -> Self {
        if cfg!(windows) {
            let program = windows_powershell();
            AgentBrowserRunner {
                chain_style: if program == "pwsh" {
                    ChainStyle::AndAlso
                } else {
                    ChainStyle::PowerShell51
                },
                program,
                prefix: vec!["-NoProfile".to_string(), "-Command".to_string()],
                extra_env: Vec::new(),
            }
        } else {
            AgentBrowserRunner {
                program: "sh".to_string(),
                prefix: vec!["-c".to_string()],
                chain_style: ChainStyle::AndAlso,
                extra_env: Vec::new(),
            }
        }
    }

    /// Runner with an explicit program and argument prefix (tests, wrappers).
    pub fn with_program(program: impl Into<String>, prefix: Vec<String>) -> Self {
        AgentBrowserRunner {
            program: program.into(),
            prefix,
            chain_style: ChainStyle::AndAlso,
            extra_env: Vec::new(),
        }
    }

    /// Override how commands are chained inside one shell line.
    pub fn with_chain_style(mut self, style: ChainStyle) -> Self {
        self.chain_style = style;
        self
    }

    /// Add an environment variable for spawned commands (test seams, wrappers).
    pub fn with_env(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.extra_env.push((key.into(), value.into()));
        self
    }

    /// Program the runner spawns.
    pub fn program(&self) -> &str {
        &self.program
    }

    /// Run `args` as an agent-browser invocation.
    ///
    /// Mirrors `_run_agent_browser`: offline-first retry for everything except
    /// `install`, `--no-install` rewriting, stealth environment variables, and a
    /// kill on timeout.
    pub fn run(
        &self,
        args: &[String],
        timeout: Duration,
        proxy: Option<&str>,
        user_agent: Option<&str>,
    ) -> CommandOutcome {
        let clean = normalize_args(args);
        let command_line = shell_command_with(&clean, self.chain_style);
        let can_use_offline = clean.first().map(String::as_str) != Some("install");
        let variants: Vec<String> = if can_use_offline {
            vec![
                command_line.replace("npx -y", "npx --no-install"),
                command_line.clone(),
            ]
        } else {
            vec![command_line]
        };

        for line in variants {
            let mut command = Command::new(&self.program);
            command.args(&self.prefix).arg(&line);
            command.stdout(Stdio::piped()).stderr(Stdio::piped());
            apply_environment(&mut command, proxy, user_agent);
            for (key, value) in &self.extra_env {
                command.env(key, value);
            }
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                command.creation_flags(0x0800_0000);
            }

            let mut child = match command.spawn() {
                Ok(child) => child,
                Err(error) => {
                    return CommandOutcome {
                        stdout: String::new(),
                        stderr: error.to_string(),
                        code: 1,
                    }
                }
            };

            let stdout_pipe = child.stdout.take();
            let stderr_pipe = child.stderr.take();
            let stdout_reader = std::thread::spawn(move || read_all(stdout_pipe));
            let stderr_reader = std::thread::spawn(move || read_all(stderr_pipe));

            let deadline = Instant::now() + timeout;
            let mut timed_out = false;
            loop {
                match child.try_wait() {
                    Ok(Some(_status)) => break,
                    Ok(None) if Instant::now() >= deadline => {
                        timed_out = true;
                        let _ = child.kill();
                        let _ = child.wait();
                        break;
                    }
                    Ok(None) => std::thread::sleep(Duration::from_millis(50)),
                    Err(_) => break,
                }
            }

            let stdout = stdout_reader.join().unwrap_or_default();
            let stderr = stderr_reader.join().unwrap_or_default();
            if timed_out {
                return CommandOutcome {
                    stdout,
                    stderr,
                    code: 1,
                };
            }
            let code = child
                .wait()
                .ok()
                .and_then(|status| status.code())
                .unwrap_or(1);
            if code == 0 {
                return CommandOutcome {
                    stdout,
                    stderr,
                    code: 0,
                };
            }
            let stderr_lower = stderr.to_lowercase();
            if can_use_offline
                && (stderr_lower.contains("not found") || stderr_lower.contains("cannot find"))
            {
                continue;
            }
            return CommandOutcome {
                stdout,
                stderr,
                code,
            };
        }

        CommandOutcome {
            stdout: String::new(),
            stderr: "agent-browser command execution failed".to_string(),
            code: 1,
        }
    }
}

#[cfg(windows)]
fn windows_powershell() -> String {
    let on_path = std::env::var("PATH")
        .map(|paths| {
            std::env::split_paths(&paths).any(|directory| directory.join("pwsh.exe").is_file())
        })
        .unwrap_or(false);
    if on_path {
        "pwsh".to_string()
    } else {
        "powershell".to_string()
    }
}

#[cfg(not(windows))]
fn windows_powershell() -> String {
    "pwsh".to_string()
}

fn apply_environment(command: &mut Command, proxy: Option<&str>, user_agent: Option<&str>) {
    command.env("AGENT_BROWSER_ARGS", STEALTH_ARGS);
    command.env("AGENT_BROWSER_STEALTH", "true");
    if let Some(proxy) = proxy {
        command.env("AGENT_BROWSER_PROXY", proxy);
    }
    if let Some(user_agent) = user_agent {
        command.env("AGENT_BROWSER_USER_AGENT", user_agent);
    }
}

fn read_all(pipe: Option<impl Read>) -> String {
    let Some(mut pipe) = pipe else {
        return String::new();
    };
    let mut buffer = Vec::new();
    let _ = pipe.read_to_end(&mut buffer);
    String::from_utf8_lossy(&buffer).into_owned()
}

/// Turn the GUI's `fields_sequence` workflow rules into browser commands.
///
/// Rules without any enabled timing hook, or with only other hooks (such as
/// `after_capture`), are skipped. Returns `(before_open, after_open)`.
pub fn workflow_commands(fields_sequence: &[Value]) -> (Vec<String>, Vec<String>) {
    let mut before: Vec<String> = Vec::new();
    let mut after: Vec<String> = Vec::new();

    for field in fields_sequence {
        if field.get("type").and_then(Value::as_str) != Some("workflow_rule") {
            continue;
        }
        let timing = field.get("timing");
        let enabled = |name: &str| {
            timing
                .and_then(|timing| timing.get(name))
                .and_then(|hook| hook.get("enabled"))
                .and_then(Value::as_bool)
                .unwrap_or(false)
        };
        let has_any_trigger = timing
            .and_then(Value::as_object)
            .map(|hooks| {
                hooks.values().any(|hook| {
                    hook.get("enabled")
                        .and_then(Value::as_bool)
                        .unwrap_or(false)
                })
            })
            .unwrap_or(false);
        let is_before_open = enabled("before_open_url");
        let is_page_ready = enabled("page_dom_ready");
        if !(is_before_open || is_page_ready || !has_any_trigger) {
            continue;
        }

        let actions = field.get("actions");
        let mut commands: Vec<String> = Vec::new();

        if let Some(click) = actions.and_then(|actions| actions.get("basic_click")) {
            if click.get("enabled").and_then(Value::as_bool) == Some(true) {
                if let Some(selector) = click.get("selector").and_then(Value::as_str) {
                    if !selector.is_empty() {
                        commands.push(format!(
                            "find first \"{}\" click",
                            selector.replace('"', "'")
                        ));
                        commands.push("wait 1000".to_string());
                    }
                }
            }
        }

        if let Some(type_action) = actions.and_then(|actions| actions.get("basic_type")) {
            if type_action.get("enabled").and_then(Value::as_bool) == Some(true) {
                if let Some(selector) = type_action.get("selector").and_then(Value::as_str) {
                    if !selector.is_empty() {
                        let value = type_action
                            .get("value")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .replace("{email}", "test_user@example.com")
                            .replace("{password}", "TestPassword123!");
                        commands.push(format!(
                            "find first \"{}\" fill \"{}\"",
                            selector.replace('"', "'"),
                            value
                        ));
                        commands.push("wait 500".to_string());
                    }
                }
            }
        }

        if let Some(wait_action) = actions.and_then(|actions| actions.get("basic_wait")) {
            if wait_action.get("enabled").and_then(Value::as_bool) == Some(true) {
                let milliseconds = wait_action.get("ms").and_then(Value::as_i64).unwrap_or(500);
                commands.push(format!("wait {milliseconds}"));
            }
        }

        if is_before_open {
            before.extend(commands);
        } else {
            after.extend(commands);
        }
    }

    (before, after)
}

/// One capture request.
#[derive(Debug, Clone)]
pub struct CaptureOptions {
    /// Page to open.
    pub target_url: String,
    /// Already-resolved proxy, passed through as `--proxy`.
    pub proxy: Option<String>,
    /// User agent, passed through as `--user-agent`.
    pub user_agent: Option<String>,
    /// Headless when true, headed otherwise.
    pub headless: bool,
    /// Unpacked extension directories to load.
    pub extensions: Vec<PathBuf>,
    /// Open `chrome://extensions` and enable developer mode before navigating.
    pub developer_mode: bool,
    /// GUI workflow rules.
    pub fields_sequence: Vec<Value>,
}

/// The five agent-browser invocations a capture performs, in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapturePlan {
    /// Close the named session.
    pub close_session: Vec<String>,
    /// Close every session.
    pub close_all: Vec<String>,
    /// Pre-warm the browser binaries.
    pub install: Vec<String>,
    /// Open the page (with developer-mode and workflow commands).
    pub open: Vec<String>,
    /// Snapshot the interactive accessibility tree as JSON.
    pub snapshot: Vec<String>,
}

/// Build the argument lists a capture runs, matching the reference order.
pub fn capture_plan(options: &CaptureOptions) -> CapturePlan {
    let mut global: Vec<String> = vec!["--session".to_string(), SESSION_NAME.to_string()];
    global.push(if options.headless {
        "--headless".to_string()
    } else {
        "--headed".to_string()
    });
    if let Some(proxy) = &options.proxy {
        global.push("--proxy".to_string());
        global.push(proxy.clone());
    }
    if let Some(user_agent) = &options.user_agent {
        global.push("--user-agent".to_string());
        global.push(user_agent.clone());
    }
    for extension in &options.extensions {
        global.push("--extension".to_string());
        global.push(extension.display().to_string());
    }

    let mut open_commands: Vec<String> = Vec::new();
    if !options.extensions.is_empty() && options.developer_mode {
        open_commands.push("open chrome://extensions/".to_string());
        open_commands.push("wait 1500".to_string());
        open_commands.push(format!("eval {DEVELOPER_MODE_SCRIPT}"));
        open_commands.push("wait 800".to_string());
    }

    let (before_open, after_open) = workflow_commands(&options.fields_sequence);
    open_commands.extend(before_open);
    open_commands.push(format!("open {}", options.target_url));
    open_commands.push("wait 3000".to_string());
    open_commands.extend(after_open);

    let mut open = global.clone();
    open.extend(open_commands);

    let mut snapshot = global.clone();
    snapshot.push("--json".to_string());
    snapshot.push("snapshot -i".to_string());

    CapturePlan {
        close_session: vec![
            "--session".to_string(),
            SESSION_NAME.to_string(),
            "close".to_string(),
        ],
        close_all: vec!["close".to_string(), "--all".to_string()],
        install: vec!["install".to_string()],
        open,
        snapshot,
    }
}

/// Extract the snapshot text from the CLI's JSON output.
pub fn parse_snapshot(stdout: &str) -> Option<String> {
    let trimmed = stdout.trim();
    if trimmed.is_empty() {
        return None;
    }
    match serde_json::from_str::<Value>(trimmed) {
        Ok(Value::String(text)) => Some(text),
        Ok(Value::Object(map)) => map
            .get("snapshot")
            .or_else(|| map.get("text"))
            .and_then(Value::as_str)
            .map(str::to_string)
            .filter(|text| !text.is_empty()),
        Ok(_) => None,
        Err(_) => Some(trimmed.to_string()),
    }
}

/// Hard-patch rektCaptcha's `background.js` to enable auto-open and auto-solve.
///
/// Only runs for directories whose stem mentions rektCaptcha; returns `true`
/// when the file now carries the enabled flags.
pub fn patch_rektcaptcha_defaults(
    unpack_dir: impl AsRef<Path>,
    stem: &str,
    log: &dyn Fn(&str),
) -> bool {
    if !stem.to_lowercase().contains("rektcaptcha") {
        return false;
    }
    let background = unpack_dir.as_ref().join("background.js");
    if !background.is_file() {
        return false;
    }
    let source = match std::fs::read_to_string(&background) {
        Ok(source) => source,
        Err(error) => {
            log(&format!(
                "[rektCaptcha] Warning patching background.js defaults: {error}"
            ));
            return false;
        }
    };
    if source.contains("recaptcha_auto_open:!0") {
        log("[rektCaptcha] Auto-Open/Auto-Solve already patched to ON.");
        return true;
    }
    let patched = source.replace(
        "recaptcha_auto_open:!1,recaptcha_auto_solve:!1",
        "recaptcha_auto_open:!0,recaptcha_auto_solve:!0",
    );
    if patched == source {
        log("[rektCaptcha] WARNING: Could not find default flags in background.js");
        return false;
    }
    match std::fs::write(&background, patched) {
        Ok(()) => {
            log("[rektCaptcha] ✓ background.js patched: Auto-Open=ON, Auto-Solve=ON");
            true
        }
        Err(error) => {
            log(&format!(
                "[rektCaptcha] Warning patching background.js defaults: {error}"
            ));
            false
        }
    }
}

/// Patch every supplied extension's rektCaptcha defaults before loading it.
///
/// Returns the number of directories that now carry the enabled flags.
pub fn patch_extensions(extensions: &[PathBuf], log: &dyn Fn(&str)) -> usize {
    let mut patched = 0;
    for extension in extensions {
        let stem = extension
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        if patch_rektcaptcha_defaults(extension, &stem, log) {
            patched += 1;
        }
    }
    patched
}

/// Run the plan and return the accessibility tree snapshot.
pub fn capture_accessibility_tree(
    options: &CaptureOptions,
    runner: &AgentBrowserRunner,
    log: &dyn Fn(&str),
) -> Option<String> {
    let plan = capture_plan(options);
    patch_extensions(&options.extensions, log);
    log("[Bridge] Cleaning up background browser daemons...");
    runner.run(
        &plan.close_session,
        Duration::from_secs(30),
        options.proxy.as_deref(),
        options.user_agent.as_deref(),
    );
    runner.run(
        &plan.close_all,
        Duration::from_secs(30),
        options.proxy.as_deref(),
        options.user_agent.as_deref(),
    );

    log("[Bridge] Pre-warming local browser binaries...");
    let install = runner.run(
        &plan.install,
        Duration::from_secs(30),
        options.proxy.as_deref(),
        options.user_agent.as_deref(),
    );
    if !install.success() {
        let detail = if install.stderr.is_empty() {
            install.stdout
        } else {
            install.stderr
        };
        log(&format!(
            "[Bridge] Warning: binary pre-warm failed: {detail}"
        ));
    }

    log(&format!(
        "[Bridge] Opening target URL via agent-browser: {}",
        options.target_url
    ));
    let open = runner.run(
        &plan.open,
        Duration::from_secs(60),
        options.proxy.as_deref(),
        options.user_agent.as_deref(),
    );
    if !open.success() {
        let detail = if open.stderr.is_empty() {
            open.stdout
        } else {
            open.stderr
        };
        log(&format!("[Bridge] Warning: failed to open page: {detail}"));
    }

    log("[Bridge] Taking accessibility tree snapshot...");
    let snapshot = runner.run(
        &plan.snapshot,
        Duration::from_secs(30),
        options.proxy.as_deref(),
        options.user_agent.as_deref(),
    );
    if snapshot.success() && !snapshot.stdout.trim().is_empty() {
        if let Some(text) = parse_snapshot(&snapshot.stdout) {
            return Some(text);
        }
    }

    let detail = if snapshot.stderr.is_empty() {
        snapshot.stdout
    } else {
        snapshot.stderr
    };
    log(&format!(
        "[Bridge] Warning: Accessibility tree snapshot failed (code {}): {detail}",
        snapshot.code
    ));
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn strings(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| value.to_string()).collect()
    }

    #[test]
    fn normalize_drops_npx_and_agent_browser_tokens() {
        assert_eq!(
            normalize_args(&strings(&["npx", "-y", "agent-browser", "open", "x"])),
            strings(&["open", "x"])
        );
        assert_eq!(
            normalize_args(&strings(&["agent-browser", "--json", "snapshot -i"])),
            strings(&["--json", "snapshot -i"])
        );
        assert_eq!(
            normalize_args(&strings(&["npx", "agent-browser"])),
            Vec::<String>::new()
        );
    }

    #[test]
    fn install_and_close_are_quoted() {
        assert_eq!(
            shell_command(&strings(&["install"])),
            "npx -y agent-browser 'install'"
        );
        assert_eq!(
            shell_command(&strings(&["close", "--all"])),
            "npx -y agent-browser 'close' '--all'"
        );
        assert_eq!(
            shell_command(&strings(&["close", "it's"])),
            "npx -y agent-browser 'close' 'it''s'"
        );
    }

    #[test]
    fn global_flags_are_hoisted_and_commands_are_chained() {
        let line = shell_command(&strings(&[
            "--session",
            "discovery_session",
            "--headed",
            "--extension",
            "C:/ext",
            "open",
            "https://example.test",
            "wait",
            "3000",
        ]));
        assert_eq!(
            line,
            "npx --no-install agent-browser --session discovery_session --headed --extension C:/ext open && npx --no-install agent-browser --session discovery_session --headed --extension C:/ext https://example.test && npx --no-install agent-browser --session discovery_session --headed --extension C:/ext wait && npx --no-install agent-browser --session discovery_session --headed --extension C:/ext 3000"
        );
    }

    #[test]
    fn single_command_keeps_the_online_prefix() {
        let line = shell_command(&strings(&["--json", "snapshot -i"]));
        assert_eq!(line, "npx -y agent-browser --json snapshot -i");
    }

    #[test]
    fn flags_without_values_and_batch_are_handled() {
        assert_eq!(
            shell_command(&strings(&["--args", "x", "batch", "open"])),
            "npx -y agent-browser  open"
        );
        assert_eq!(
            shell_command(&strings(&["--session"])),
            "npx -y agent-browser --session"
        );
        assert_eq!(shell_command(&[]), "npx -y agent-browser ");
    }

    #[test]
    fn workflow_rules_split_by_timing_and_skip_other_hooks() {
        let sequence = vec![
            json!({
                "type": "workflow_rule",
                "timing": {"before_open_url": {"enabled": true}},
                "actions": {"basic_click": {"enabled": true, "selector": "button[data-x=\"1\"]"}}
            }),
            json!({
                "type": "workflow_rule",
                "timing": {"page_dom_ready": {"enabled": true}},
                "actions": {
                    "basic_type": {"enabled": true, "selector": "#email", "value": "{email}"},
                    "basic_wait": {"enabled": true, "ms": 250}
                }
            }),
            json!({
                "type": "workflow_rule",
                "timing": {"after_capture": {"enabled": true}},
                "actions": {"basic_wait": {"enabled": true, "ms": 999}}
            }),
            json!({"type": "email", "timing": {}}),
        ];
        let (before, after) = workflow_commands(&sequence);
        assert_eq!(
            before,
            vec![
                "find first \"button[data-x='1']\" click".to_string(),
                "wait 1000".to_string()
            ]
        );
        assert_eq!(
            after,
            vec![
                "find first \"#email\" fill \"test_user@example.com\"".to_string(),
                "wait 500".to_string(),
                "wait 250".to_string()
            ]
        );
    }

    #[test]
    fn capture_plan_orders_dev_mode_extensions_and_rules() {
        let options = CaptureOptions {
            target_url: "https://example.test/login".to_string(),
            proxy: Some("http://127.0.0.1:9000".to_string()),
            user_agent: Some("UC/1".to_string()),
            headless: true,
            extensions: vec![PathBuf::from("C:/ext/solver")],
            developer_mode: true,
            fields_sequence: vec![json!({
                "type": "workflow_rule",
                "timing": {"page_dom_ready": {"enabled": true}},
                "actions": {"basic_wait": {"enabled": true, "ms": 100}}
            })],
        };
        let plan = capture_plan(&options);
        assert_eq!(
            plan.close_session,
            strings(&["--session", SESSION_NAME, "close"])
        );
        assert_eq!(plan.close_all, strings(&["close", "--all"]));
        assert_eq!(plan.install, strings(&["install"]));

        let open = plan.open.join(" ");
        assert!(open.contains("--headless"));
        assert!(open.contains("--proxy http://127.0.0.1:9000"));
        assert!(open.contains("--user-agent UC/1"));
        assert!(open.contains("--extension C:/ext/solver"));
        assert!(open.contains("open chrome://extensions/"));
        assert!(open.contains("eval (function()"));
        assert!(open.contains("open https://example.test/login"));
        assert!(open.contains("wait 3000"));
        assert!(open.ends_with("wait 100"));
        assert_eq!(plan.snapshot, {
            let mut expected = options_prelude(&options);
            expected.push("--json".to_string());
            expected.push("snapshot -i".to_string());
            expected
        });
    }

    fn options_prelude(options: &CaptureOptions) -> Vec<String> {
        let mut prelude = strings(&["--session", SESSION_NAME]);
        prelude.push(
            if options.headless {
                "--headless"
            } else {
                "--headed"
            }
            .to_string(),
        );
        prelude.push("--proxy".to_string());
        prelude.push(options.proxy.clone().unwrap_or_default());
        prelude.push("--user-agent".to_string());
        prelude.push(options.user_agent.clone().unwrap_or_default());
        prelude.push("--extension".to_string());
        prelude.push("C:/ext/solver".to_string());
        prelude
    }

    #[test]
    fn dev_mode_is_skipped_without_extensions() {
        let options = CaptureOptions {
            target_url: "https://example.test".to_string(),
            proxy: None,
            user_agent: None,
            headless: false,
            extensions: Vec::new(),
            developer_mode: true,
            fields_sequence: Vec::new(),
        };
        let open = capture_plan(&options).open.join(" ");
        assert!(!open.contains("chrome://extensions"));
        assert!(open.contains("--headed"));
    }

    #[test]
    fn powershell_51_chain_rewrites_and_short_circuits() {
        let clean = strings(&["open", "https://example.test", "wait", "3000"]);
        let line = shell_command_with(&clean, ChainStyle::PowerShell51);
        assert!(!line.contains("&&"));
        assert_eq!(
            line,
            "npx --no-install agent-browser  open; if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }; npx --no-install agent-browser  https://example.test; if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }; npx --no-install agent-browser  wait; if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }; npx --no-install agent-browser  3000"
        );
        assert_eq!(
            shell_command_with(&clean, ChainStyle::AndAlso),
            shell_command(&clean)
        );
    }

    #[test]
    fn capture_patches_extensions_before_opening() {
        let dir = tempfile::tempdir().expect("tempdir");
        npx_shim(dir.path());
        let extension = dir.path().join("_ext_unpacked").join("rektCaptcha");
        std::fs::create_dir_all(&extension).expect("mkdir");
        let background = extension.join("background.js");
        std::fs::write(
            &background,
            "const d={recaptcha_auto_open:!1,recaptcha_auto_solve:!1};",
        )
        .expect("write");

        let options = CaptureOptions {
            target_url: "https://example.test/login".to_string(),
            proxy: None,
            user_agent: None,
            headless: true,
            extensions: vec![extension.clone()],
            developer_mode: false,
            fields_sequence: Vec::new(),
        };
        let messages = std::sync::Mutex::new(Vec::new());
        let log = |message: &str| messages.lock().expect("lock").push(message.to_string());
        let runner = shimmed_runner(dir.path());
        let _ = capture_accessibility_tree(&options, &runner, &log);

        let patched = std::fs::read_to_string(&background).expect("patched");
        assert!(patched.contains("recaptcha_auto_open:!0"));
        assert!(patched.contains("recaptcha_auto_solve:!0"));
        assert!(messages
            .lock()
            .expect("lock")
            .iter()
            .any(|message| message.contains("background.js patched")));
    }

    #[test]
    fn patch_extensions_counts_only_rektcaptcha() {
        let dir = tempfile::tempdir().expect("tempdir");
        let rekt = dir.path().join("rektCaptcha");
        std::fs::create_dir_all(&rekt).expect("mkdir");
        std::fs::write(
            rekt.join("background.js"),
            "recaptcha_auto_open:!1,recaptcha_auto_solve:!1",
        )
        .expect("write");
        let other = dir.path().join("other");
        std::fs::create_dir_all(&other).expect("mkdir");
        let log = |_message: &str| {};
        assert_eq!(patch_extensions(&[rekt, other], &log), 1);
    }

    #[test]
    fn snapshots_parse_from_objects_strings_and_raw_text() {
        assert_eq!(
            parse_snapshot("{\"snapshot\": \"@e1 button\"}").as_deref(),
            Some("@e1 button")
        );
        assert_eq!(
            parse_snapshot("{\"text\": \"@e2 link\"}").as_deref(),
            Some("@e2 link")
        );
        assert_eq!(
            parse_snapshot("\"@e3 textbox\"").as_deref(),
            Some("@e3 textbox")
        );
        assert_eq!(parse_snapshot("plain tree").as_deref(), Some("plain tree"));
        assert_eq!(parse_snapshot("{}"), None);
        assert_eq!(parse_snapshot("   "), None);
    }

    #[test]
    fn rektcaptcha_patch_is_idempotent_and_scoped() {
        let dir = tempfile::tempdir().expect("tempdir");
        let ext = dir.path().join("ext");
        std::fs::create_dir_all(&ext).expect("mkdir");
        let background = ext.join("background.js");
        std::fs::write(
            &background,
            "const d={recaptcha_auto_open:!1,recaptcha_auto_solve:!1};",
        )
        .expect("write");
        let messages = std::sync::Mutex::new(Vec::new());
        let log = |message: &str| messages.lock().expect("lock").push(message.to_string());

        assert!(patch_rektcaptcha_defaults(
            &ext,
            "Reviews-rektCaptcha",
            &log
        ));
        assert_eq!(
            std::fs::read_to_string(&background).expect("read"),
            "const d={recaptcha_auto_open:!0,recaptcha_auto_solve:!0};"
        );
        assert!(patch_rektcaptcha_defaults(&ext, "rektcaptcha", &log));
        assert!(!patch_rektcaptcha_defaults(&ext, "other-extension", &log));
        assert!(!patch_rektcaptcha_defaults(
            dir.path().join("missing"),
            "rektcaptcha",
            &log
        ));
        let messages = messages.lock().expect("lock");
        assert!(messages
            .iter()
            .any(|message| message.contains("already patched")));
        assert!(messages
            .iter()
            .any(|message| message.contains("background.js patched")));
    }

    #[test]
    fn patch_reports_missing_flags() {
        let dir = tempfile::tempdir().expect("tempdir");
        let ext = dir.path().join("ext");
        std::fs::create_dir_all(&ext).expect("mkdir");
        std::fs::write(ext.join("background.js"), "nothing").expect("write");
        let messages = std::sync::Mutex::new(Vec::new());
        let log = |message: &str| messages.lock().expect("lock").push(message.to_string());
        assert!(!patch_rektcaptcha_defaults(&ext, "rektCaptcha", &log));
        assert!(messages
            .lock()
            .expect("lock")
            .iter()
            .any(|message| message.contains("Could not find default flags")));
    }

    fn npx_shim(dir: &Path) -> PathBuf {
        if cfg!(windows) {
            let path = dir.join("npx.cmd");
            std::fs::write(
                &path,
                "@echo off\r\nif not \"%OUT_FILE%\"==\"\" echo %* > \"%OUT_FILE%\"\r\nif not \"%SLOW%\"==\"\" ping -n 6 127.0.0.1 > nul\r\nexit /b %EXIT_CODE%\r\n",
            )
            .expect("shim");
            path
        } else {
            let path = dir.join("npx");
            std::fs::write(
                &path,
                "#!/bin/sh\nif [ -n \"$OUT_FILE\" ]; then printf '%s' \"$*\" > \"$OUT_FILE\"; fi\nif [ -n \"$SLOW\" ]; then sleep 5; fi\nexit \"${EXIT_CODE:-0}\"\n",
            )
            .expect("shim");
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let mut permissions = std::fs::metadata(&path).expect("meta").permissions();
                permissions.set_mode(0o755);
                std::fs::set_permissions(&path, permissions).expect("chmod");
            }
            path
        }
    }

    fn shimmed_runner(dir: &Path) -> AgentBrowserRunner {
        let path_value = {
            let separator = if cfg!(windows) { ";" } else { ":" };
            let existing = std::env::var("PATH").unwrap_or_default();
            format!("{}{separator}{existing}", dir.display())
        };
        AgentBrowserRunner::native().with_env("PATH", path_value)
    }

    #[test]
    fn runner_executes_the_agent_browser_line_and_reports_the_code() {
        let dir = tempfile::tempdir().expect("tempdir");
        npx_shim(dir.path());
        let out_file = dir.path().join("out.txt");
        let runner =
            shimmed_runner(dir.path()).with_env("OUT_FILE", out_file.display().to_string());

        let ok = runner.run(&strings(&["install"]), Duration::from_secs(20), None, None);
        assert_eq!(ok.code, 0, "{ok:?}");
        let recorded = std::fs::read_to_string(&out_file).expect("recorded");
        assert!(
            recorded.contains("agent-browser"),
            "recorded invocation: {recorded}"
        );

        let failed = shimmed_runner(dir.path())
            .with_env("OUT_FILE", out_file.display().to_string())
            .with_env("EXIT_CODE", "7")
            .run(&strings(&["install"]), Duration::from_secs(20), None, None);
        // Windows PowerShell reports 1 for any failed native command, so the
        // shell's exit code — not the shim's 7 — is what the runner sees.
        assert_ne!(failed.code, 0, "{failed:?}");
    }

    #[test]
    fn runner_returns_one_when_the_command_times_out() {
        let dir = tempfile::tempdir().expect("tempdir");
        npx_shim(dir.path());
        let runner = shimmed_runner(dir.path()).with_env("SLOW", "1");
        let outcome = runner.run(
            &strings(&["install"]),
            Duration::from_millis(300),
            None,
            None,
        );
        assert_eq!(outcome.code, 1);
    }
}
