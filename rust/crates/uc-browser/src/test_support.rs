//! Test-only helpers shared by the browser smoke tests.

use std::sync::{Mutex, MutexGuard, OnceLock};

/// Serialise tests that launch a real Chrome.
///
/// Each of these tests spawns a full browser; running them concurrently on a
/// loaded host makes page-load and DevTools handshakes miss their deadlines and
/// fail spuriously. The guard keeps one browser test at a time in this crate.
pub fn chrome_test_lock() -> MutexGuard<'static, ()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// A page that replies from a script and records what the engine did.
///
/// `js` returns queued values in order and falls back to a default once the
/// queue is empty; key presses are recorded by `key`/`code`.
pub struct ScriptedPage {
    replies: std::collections::VecDeque<Result<serde_json::Value, String>>,
    fallback: serde_json::Value,
    keys: Vec<String>,
    logs: Vec<(String, String)>,
    scripts: Vec<String>,
    cdp_calls: Vec<(String, serde_json::Value)>,
    cdp_replies: std::collections::VecDeque<Result<serde_json::Value, String>>,
}

impl ScriptedPage {
    /// An empty page that replies `false` to everything.
    pub fn new() -> Self {
        Self {
            replies: std::collections::VecDeque::new(),
            fallback: serde_json::Value::Bool(false),
            keys: Vec::new(),
            logs: Vec::new(),
            scripts: Vec::new(),
            cdp_calls: Vec::new(),
            cdp_replies: std::collections::VecDeque::new(),
        }
    }

    /// Queue one JavaScript reply.
    pub fn push(&mut self, value: serde_json::Value) {
        self.replies.push_back(Ok(value));
    }

    /// Queue a boolean reply.
    pub fn push_bool(&mut self, value: bool) {
        self.push(serde_json::Value::Bool(value));
    }

    /// Queue an object reply.
    pub fn push_object(&mut self, value: serde_json::Value) {
        self.push(value);
    }

    /// Queue a null reply.
    pub fn push_null(&mut self) {
        self.push(serde_json::Value::Null);
    }

    /// Queue a failure.
    pub fn fail(&mut self, message: &str) {
        self.replies.push_back(Err(message.to_string()));
    }

    /// Queue one DevTools reply.
    pub fn push_cdp(&mut self, value: serde_json::Value) {
        self.cdp_replies.push_back(Ok(value));
    }


    /// Value returned once the queue is empty.
    pub fn fallback(&mut self, value: serde_json::Value) {
        self.fallback = value;
    }

    /// Keys pressed, in order.
    pub fn keys(&self) -> Vec<&str> {
        self.keys.iter().map(String::as_str).collect()
    }

    /// Logged lines as `(level, message)`.
    pub fn logs(&self) -> Vec<String> {
        self.logs.iter().map(|(_, line)| line.clone()).collect()
    }

    /// Scripts evaluated, in order.
    pub fn scripts(&self) -> &[String] {
        &self.scripts
    }

    /// DevTools calls as `(method, params)`.
    pub fn cdp_calls(&self) -> &[(String, serde_json::Value)] {
        &self.cdp_calls
    }
}

impl Default for ScriptedPage {
    fn default() -> Self {
        Self::new()
    }
}

impl crate::page::AutomationPage for ScriptedPage {
    async fn js(&mut self, script: &str) -> Result<serde_json::Value, String> {
        self.scripts.push(script.to_string());
        match self.replies.pop_front() {
            Some(reply) => reply,
            None => Ok(self.fallback.clone()),
        }
    }

    async fn cdp(
        &mut self,
        method: &str,
        params: serde_json::Value,
    ) -> Result<serde_json::Value, String> {
        if method == "Input.dispatchKeyEvent" {
            if params.get("type").and_then(|value| value.as_str()) == Some("keyDown") {
                if let Some(key) = params.get("key").and_then(|value| value.as_str()) {
                    self.keys.push(key.to_string());
                }
            }
        }
        self.cdp_calls.push((method.to_string(), params));
        match self.cdp_replies.pop_front() {
            Some(reply) => reply,
            None => Ok(serde_json::Value::Null),
        }
    }

    async fn go(&mut self, url: &str) -> Result<(), String> {
        self.cdp_calls.push((
            "Page.navigate".to_string(),
            serde_json::json!({ "url": url }),
        ));
        Ok(())
    }

    async fn screenshot_png(&mut self) -> Result<Vec<u8>, String> {
        Ok(b"PNGDATA".to_vec())
    }

    async fn pause(&mut self, _ms: u64) {}

    fn log(&mut self, level: crate::page::LogLevel, message: &str) {
        let label = match level {
            crate::page::LogLevel::Info => "info",
            crate::page::LogLevel::Warning => "warn",
            crate::page::LogLevel::Error => "error",
        };
        self.logs.push((label.to_string(), message.to_string()));
    }
}
