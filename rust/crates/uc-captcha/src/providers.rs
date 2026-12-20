//! Task-based CAPTCHA provider clients.
//!
//! CapSolver, 2Captcha, and AntiCaptcha expose the same JSON workflow:
//!
//! 1. `POST {base}/createTask` with `{"clientKey", "task": {"type", ...params}}`.
//!    A non-zero `errorId` means the task was rejected.
//! 2. `POST {base}/getTaskResult` every two seconds, at most 30 times, until
//!    `status == "ready"`; the answer is the `solution` object.
//!
//! The Python clients (`ai_captcha/*_api.py`) are identical apart from the base
//! URL, so [`TaskApi`] implements the workflow once and the three provider
//! types are thin, named constructors over it.

use std::time::Duration;

use serde_json::{json, Map, Value};

use crate::error::{CaptchaError, CaptchaResult};

/// CapSolver task API.
pub const CAPSOLVER_BASE_URL: &str = "https://api.capsolver.com";
/// 2Captcha task API.
pub const TWOCAPTCHA_BASE_URL: &str = "https://api.2captcha.com";
/// AntiCaptcha task API.
pub const ANTICAPTCHA_BASE_URL: &str = "https://api.anti-captcha.com";

/// Poll cadence used by the Python clients (`time.sleep(2)`).
pub const DEFAULT_POLL_INTERVAL: Duration = Duration::from_secs(2);
/// Poll budget used by the Python clients (`for _ in range(30)`).
pub const DEFAULT_POLL_ATTEMPTS: u32 = 30;

/// One task-API client bound to a service and API key.
#[derive(Clone)]
pub struct TaskApi {
    client: reqwest::Client,
    base_url: String,
    api_key: String,
    poll_interval: Duration,
    poll_attempts: u32,
}

impl TaskApi {
    /// Build a client with its own connection pool.
    pub fn new(api_key: impl Into<String>, base_url: impl Into<String>) -> CaptchaResult<Self> {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(60))
            .build()?;
        Ok(TaskApi::with_client(client, api_key, base_url))
    }

    /// Build a client over a shared HTTP client (connection reuse across
    /// providers).
    pub fn with_client(
        client: reqwest::Client,
        api_key: impl Into<String>,
        base_url: impl Into<String>,
    ) -> Self {
        TaskApi {
            client,
            base_url: base_url.into(),
            api_key: api_key.into(),
            poll_interval: DEFAULT_POLL_INTERVAL,
            poll_attempts: DEFAULT_POLL_ATTEMPTS,
        }
    }

    /// Override the poll cadence and budget (tests and callers that need a
    /// shorter deadline).
    pub fn with_polling(mut self, interval: Duration, attempts: u32) -> Self {
        self.poll_interval = interval;
        self.poll_attempts = attempts;
        self
    }

    /// Service base URL without a trailing slash.
    pub fn base_url(&self) -> &str {
        self.base_url.trim_end_matches('/')
    }

    /// Create a task and poll until it is ready.
    ///
    /// `params` are merged into the task object after `type`, so a caller can
    /// override the type key exactly as the Python `**kwargs` spread does.
    pub async fn solve(&self, task_type: &str, params: Map<String, Value>) -> CaptchaResult<Value> {
        let mut task = Map::new();
        task.insert("type".to_string(), Value::String(task_type.to_string()));
        for (key, value) in params {
            task.insert(key, value);
        }

        let created = self
            .post_json(
                "/createTask",
                &json!({"clientKey": self.api_key, "task": Value::Object(task)}),
            )
            .await?;
        ensure_success(&created)?;

        let task_id = match created.get("taskId") {
            Some(Value::String(id)) => id.clone(),
            Some(Value::Number(id)) => id.to_string(),
            _ => return Err(CaptchaError::MissingField { field: "taskId" }),
        };

        for _ in 0..self.poll_attempts {
            tokio::time::sleep(self.poll_interval).await;
            let result = self
                .post_json(
                    "/getTaskResult",
                    &json!({"clientKey": self.api_key, "taskId": task_id}),
                )
                .await?;
            if result.get("status").and_then(Value::as_str) == Some("ready") {
                return result
                    .get("solution")
                    .cloned()
                    .ok_or(CaptchaError::MissingField { field: "solution" });
            }
            // The Python clients keep polling even when a poll response carries
            // an error; failing fast reports the same failure in seconds rather
            // than after the full 60-second window.
            ensure_success(&result)?;
        }

        Err(CaptchaError::Timeout {
            task_id,
            attempts: self.poll_attempts,
        })
    }

    async fn post_json(&self, path: &str, body: &Value) -> CaptchaResult<Value> {
        let response = self
            .client
            .post(format!("{}{path}", self.base_url()))
            .json(body)
            .send()
            .await?;
        let status = response.status();
        let text = response.text().await?;
        serde_json::from_str(&text).map_err(|error| {
            tracing::debug!("captcha endpoint {path} returned HTTP {status}: {error}");
            CaptchaError::Json(error)
        })
    }
}

fn ensure_success(response: &Value) -> CaptchaResult<()> {
    let error_id = response.get("errorId").and_then(Value::as_i64).unwrap_or(0);
    if error_id == 0 {
        return Ok(());
    }
    let code = response
        .get("errorCode")
        .and_then(Value::as_str)
        .map(str::to_string);
    let description = response
        .get("errorDescription")
        .or_else(|| response.get("errorMessage"))
        .and_then(Value::as_str)
        .unwrap_or("no description")
        .to_string();
    Err(CaptchaError::Api {
        error_id,
        code,
        description,
    })
}

/// CapSolver client (`ai_captcha/capsolver_api.py`).
pub struct CapsolverApi(TaskApi);

impl CapsolverApi {
    /// Build a CapSolver client with its own connection pool.
    pub fn new(api_key: impl Into<String>) -> CaptchaResult<Self> {
        Ok(CapsolverApi(TaskApi::new(api_key, CAPSOLVER_BASE_URL)?))
    }

    /// Build a CapSolver client over a shared HTTP client.
    pub fn with_client(client: reqwest::Client, api_key: impl Into<String>) -> Self {
        CapsolverApi(TaskApi::with_client(client, api_key, CAPSOLVER_BASE_URL))
    }

    /// Solve one task.
    pub async fn solve(&self, task_type: &str, params: Map<String, Value>) -> CaptchaResult<Value> {
        self.0.solve(task_type, params).await
    }

    /// Underlying task client.
    pub fn task_api(&self) -> &TaskApi {
        &self.0
    }
}

/// 2Captcha client (`ai_captcha/twocaptcha_api.py`).
pub struct TwoCaptchaApi(TaskApi);

impl TwoCaptchaApi {
    /// Build a 2Captcha client with its own connection pool.
    pub fn new(api_key: impl Into<String>) -> CaptchaResult<Self> {
        Ok(TwoCaptchaApi(TaskApi::new(api_key, TWOCAPTCHA_BASE_URL)?))
    }

    /// Build a 2Captcha client over a shared HTTP client.
    pub fn with_client(client: reqwest::Client, api_key: impl Into<String>) -> Self {
        TwoCaptchaApi(TaskApi::with_client(client, api_key, TWOCAPTCHA_BASE_URL))
    }

    /// Solve one task.
    pub async fn solve(&self, task_type: &str, params: Map<String, Value>) -> CaptchaResult<Value> {
        self.0.solve(task_type, params).await
    }

    /// Underlying task client.
    pub fn task_api(&self) -> &TaskApi {
        &self.0
    }
}

/// AntiCaptcha client (`ai_captcha/anticaptcha_api.py`).
pub struct AntiCaptchaApi(TaskApi);

impl AntiCaptchaApi {
    /// Build an AntiCaptcha client with its own connection pool.
    pub fn new(api_key: impl Into<String>) -> CaptchaResult<Self> {
        Ok(AntiCaptchaApi(TaskApi::new(api_key, ANTICAPTCHA_BASE_URL)?))
    }

    /// Build an AntiCaptcha client over a shared HTTP client.
    pub fn with_client(client: reqwest::Client, api_key: impl Into<String>) -> Self {
        AntiCaptchaApi(TaskApi::with_client(client, api_key, ANTICAPTCHA_BASE_URL))
    }

    /// Solve one task.
    pub async fn solve(&self, task_type: &str, params: Map<String, Value>) -> CaptchaResult<Value> {
        self.0.solve(task_type, params).await
    }

    /// Underlying task client.
    pub fn task_api(&self) -> &TaskApi {
        &self.0
    }
}

#[cfg(test)]
pub(crate) mod test_support {
    use std::sync::Arc;
    use std::time::Duration;

    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;
    use tokio::sync::Mutex;

    /// Scripted HTTP server: one canned JSON body per accepted request.
    ///
    /// Returns the base URL, the captured request bodies, and the join handle.
    pub async fn scripted_server(
        responses: Vec<&'static str>,
    ) -> (String, Arc<Mutex<Vec<String>>>, tokio::task::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind test server");
        let address = listener.local_addr().expect("local address");
        let captured = Arc::new(Mutex::new(Vec::new()));
        let captured_for_task = Arc::clone(&captured);

        let handle = tokio::spawn(async move {
            for body in responses {
                let Ok((mut socket, _)) = listener.accept().await else {
                    return;
                };
                let request = read_request(&mut socket).await;
                captured_for_task.lock().await.push(request);
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = socket.write_all(response.as_bytes()).await;
                let _ = socket.shutdown().await;
            }
        });

        (format!("http://{address}"), captured, handle)
    }

    async fn read_request(socket: &mut tokio::net::TcpStream) -> String {
        let mut buffer = Vec::new();
        let mut chunk = [0u8; 4096];
        loop {
            let read = socket.read(&mut chunk).await.unwrap_or(0);
            if read == 0 {
                break;
            }
            buffer.extend_from_slice(&chunk[..read]);
            if let Some(head_end) = find_headers_end(&buffer) {
                let headers = String::from_utf8_lossy(&buffer[..head_end]).to_string();
                let content_length = headers
                    .lines()
                    .find_map(|line| {
                        let (name, value) = line.split_once(':')?;
                        name.eq_ignore_ascii_case("content-length")
                            .then(|| value.trim().parse::<usize>().ok())
                            .flatten()
                    })
                    .unwrap_or(0);
                if buffer.len() >= head_end + content_length {
                    break;
                }
            }
        }
        String::from_utf8_lossy(&buffer).into_owned()
    }

    fn find_headers_end(buffer: &[u8]) -> Option<usize> {
        buffer
            .windows(4)
            .position(|window| window == b"\r\n\r\n")
            .map(|index| index + 4)
    }

    /// Poll cadence used by tests so the 30-poll budget finishes instantly.
    pub fn fast_polling(attempts: u32) -> (Duration, u32) {
        (Duration::from_millis(1), attempts)
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::{fast_polling, scripted_server};
    use super::*;

    fn params(pairs: &[(&str, Value)]) -> Map<String, Value> {
        pairs
            .iter()
            .map(|(key, value)| (key.to_string(), value.clone()))
            .collect()
    }

    #[tokio::test]
    async fn solves_after_processing_polls() {
        let (base_url, captured, handle) = scripted_server(vec![
            r#"{"errorId":0,"taskId":"task-1"}"#,
            r#"{"errorId":0,"status":"processing"}"#,
            r#"{"errorId":0,"status":"processing"}"#,
            r#"{"errorId":0,"status":"ready","solution":{"gRecaptchaResponse":"token"}}"#,
        ])
        .await;
        let (interval, attempts) = fast_polling(30);
        let api = TaskApi::with_client(reqwest::Client::new(), "key-123", base_url)
            .with_polling(interval, attempts);

        let solution = api
            .solve("ReCaptchaV2TaskProxyLess", params(&[]))
            .await
            .expect("solution");
        assert_eq!(solution["gRecaptchaResponse"], "token");
        handle.await.expect("server task");

        let requests = captured.lock().await;
        assert_eq!(requests.len(), 4);
        assert!(requests[0].starts_with("POST /createTask "));
        assert!(requests[0].contains("\"clientKey\":\"key-123\""));
        assert!(requests[0].contains("\"type\":\"ReCaptchaV2TaskProxyLess\""));
        assert!(requests[1].starts_with("POST /getTaskResult "));
        assert!(requests[1].contains("\"taskId\":\"task-1\""));
    }

    #[tokio::test]
    async fn caller_params_override_task_type() {
        let (base_url, captured, handle) = scripted_server(vec![
            r#"{"errorId":0,"taskId":"t"}"#,
            r#"{"status":"ready","solution":{}}"#,
        ])
        .await;
        let (interval, attempts) = fast_polling(2);
        let api = TaskApi::with_client(reqwest::Client::new(), "k", base_url)
            .with_polling(interval, attempts);
        api.solve(
            "ignored",
            params(&[("type", Value::String("Custom".into()))]),
        )
        .await
        .expect("solution");
        handle.await.expect("server task");
        let requests = captured.lock().await;
        assert!(requests[0].contains("\"type\":\"Custom\""));
        assert!(!requests[0].contains("\"type\":\"ignored\""));
    }

    #[tokio::test]
    async fn rejects_tasks_with_error_id() {
        let (base_url, _captured, handle) = scripted_server(vec![
            r#"{"errorId":12,"errorCode":"ERROR_KEY_DENIED","errorDescription":"bad key"}"#,
        ])
        .await;
        let api = TaskApi::with_client(reqwest::Client::new(), "bad", base_url);
        let error = api
            .solve("ReCaptchaV2Task", Map::new())
            .await
            .expect_err("error");
        match error {
            CaptchaError::Api {
                error_id,
                code,
                description,
            } => {
                assert_eq!(error_id, 12);
                assert_eq!(code.as_deref(), Some("ERROR_KEY_DENIED"));
                assert_eq!(description, "bad key");
            }
            other => panic!("unexpected error: {other}"),
        }
        handle.await.expect("server task");
    }

    #[tokio::test]
    async fn times_out_after_poll_budget() {
        let (base_url, _captured, handle) = scripted_server(vec![
            r#"{"errorId":0,"taskId":"slow"}"#,
            r#"{"status":"processing"}"#,
            r#"{"status":"processing"}"#,
        ])
        .await;
        let (interval, attempts) = fast_polling(2);
        let api = TaskApi::with_client(reqwest::Client::new(), "k", base_url)
            .with_polling(interval, attempts);
        let error = api.solve("task", Map::new()).await.expect_err("timeout");
        match error {
            CaptchaError::Timeout { task_id, attempts } => {
                assert_eq!(task_id, "slow");
                assert_eq!(attempts, 2);
            }
            other => panic!("unexpected error: {other}"),
        }
        handle.await.expect("server task");
    }

    #[tokio::test]
    async fn ready_response_without_solution_is_missing_field() {
        let (base_url, _captured, handle) = scripted_server(vec![
            r#"{"errorId":0,"taskId":"t"}"#,
            r#"{"status":"ready"}"#,
        ])
        .await;
        let (interval, attempts) = fast_polling(1);
        let api = TaskApi::with_client(reqwest::Client::new(), "k", base_url)
            .with_polling(interval, attempts);
        let error = api
            .solve("task", Map::new())
            .await
            .expect_err("missing solution");
        assert!(matches!(
            error,
            CaptchaError::MissingField { field: "solution" }
        ));
        handle.await.expect("server task");
    }

    #[test]
    fn provider_base_urls_match_python() {
        assert_eq!(CAPSOLVER_BASE_URL, "https://api.capsolver.com");
        assert_eq!(TWOCAPTCHA_BASE_URL, "https://api.2captcha.com");
        assert_eq!(ANTICAPTCHA_BASE_URL, "https://api.anti-captcha.com");
        assert_eq!(DEFAULT_POLL_INTERVAL, Duration::from_secs(2));
        assert_eq!(DEFAULT_POLL_ATTEMPTS, 30);
    }

    #[test]
    fn provider_clients_share_the_task_contract() {
        let capsolver = CapsolverApi::new("key").expect("capsolver");
        let twocaptcha = TwoCaptchaApi::new("key").expect("twocaptcha");
        let anticaptcha = AntiCaptchaApi::new("key").expect("anticaptcha");
        assert_eq!(capsolver.task_api().base_url(), CAPSOLVER_BASE_URL);
        assert_eq!(twocaptcha.task_api().base_url(), TWOCAPTCHA_BASE_URL);
        assert_eq!(anticaptcha.task_api().base_url(), ANTICAPTCHA_BASE_URL);
    }
}
