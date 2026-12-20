//! Shared mock HTTP server for offline integration tests.

use std::sync::{Arc, Mutex};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

/// One request the mock server received.
#[derive(Debug, Clone, Default)]
pub struct RecordedRequest {
    /// Request path, including any query string.
    pub path: String,
    /// `name: value` pairs, lower-cased names.
    pub headers: Vec<(String, String)>,
    /// Request body.
    pub body: String,
}

impl RecordedRequest {
    /// Header value by lower-case name.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(header, _)| header == name)
            .map(|(_, value)| value.as_str())
    }
}

/// Scripted HTTP/1.1 server that answers one connection per response.
#[derive(Debug)]
pub struct MockHttpServer {
    port: u16,
    requests: Arc<Mutex<Vec<RecordedRequest>>>,
}

impl MockHttpServer {
    /// Start serving `responses` in order: `(status, body)`.
    pub async fn start(responses: Vec<(u16, String)>) -> MockHttpServer {
        let raw: Vec<String> = responses
            .into_iter()
            .map(|(status, body)| {
                format!(
                    "HTTP/1.1 {status} Status\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
            })
            .collect();
        Self::start_raw(raw).await
    }

    /// Start serving literal HTTP responses in order.
    pub async fn start_raw(responses: Vec<String>) -> MockHttpServer {
        Self::start_raw_bytes(responses.into_iter().map(String::into_bytes).collect()).await
    }

    /// Start serving literal HTTP responses as bytes, for non-UTF-8 bodies.
    pub async fn start_raw_bytes(responses: Vec<Vec<u8>>) -> MockHttpServer {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let recorded = Arc::clone(&requests);

        tokio::spawn(async move {
            for response in responses {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let mut buffer = Vec::new();
                let mut chunk = [0u8; 2048];
                loop {
                    let read = socket.read(&mut chunk).await.unwrap_or(0);
                    if read == 0 {
                        break;
                    }
                    buffer.extend_from_slice(&chunk[..read]);
                    if let Some(request) = parse_request(&buffer) {
                        if let Some(length) = request.header("content-length") {
                            let expected = length.parse::<usize>().unwrap_or(0);
                            let body_start = header_end(&buffer).map(|end| end + 4).unwrap_or(0);
                            if buffer.len().saturating_sub(body_start) >= expected {
                                recorded.lock().expect("lock").push(request);
                                break;
                            }
                        } else {
                            recorded.lock().expect("lock").push(request);
                            break;
                        }
                    }
                }
                let _ = socket.write_all(&response).await;
                let _ = socket.shutdown().await;
            }
        });

        MockHttpServer { port, requests }
    }

    /// Base URL (`http://127.0.0.1:<port>`).
    pub fn base_url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    /// Port the server listens on.
    pub fn port(&self) -> u16 {
        self.port
    }

    /// Requests received so far.
    pub fn requests(&self) -> Vec<RecordedRequest> {
        self.requests.lock().expect("lock").clone()
    }
}

fn header_end(buffer: &[u8]) -> Option<usize> {
    buffer.windows(4).position(|window| window == b"\r\n\r\n")
}

fn parse_request(buffer: &[u8]) -> Option<RecordedRequest> {
    let end = header_end(buffer)?;
    let head = String::from_utf8_lossy(&buffer[..end]);
    let mut lines = head.lines();
    let request_line = lines.next()?;
    let path = request_line.split_whitespace().nth(1)?.to_string();
    let headers: Vec<(String, String)> = lines
        .filter_map(|line| {
            let (name, value) = line.split_once(':')?;
            Some((name.trim().to_lowercase(), value.trim().to_string()))
        })
        .collect();
    let body = String::from_utf8_lossy(&buffer[end + 4..]).to_string();
    Some(RecordedRequest {
        path,
        headers,
        body,
    })
}

/// Write an `npx` shim that mirrors `SNAPSHOT_OUT` when set and exits zero.
pub fn npx_shim(dir: &std::path::Path) -> std::path::PathBuf {
    use std::path::PathBuf;
    if cfg!(windows) {
        let path: PathBuf = dir.join("npx.cmd");
        let content = [
            "@echo off",
            "if not \"%SNAPSHOT_OUT%\"==\"\" echo %SNAPSHOT_OUT%",
            "if not \"%ARGS_FILE%\"==\"\" echo %*>> \"%ARGS_FILE%\"",
            "exit /b 0",
        ]
        .join("\r\n")
            + "\r\n";
        std::fs::write(&path, content).expect("shim");
        path
    } else {
        let path: PathBuf = dir.join("npx");
        std::fs::write(
            &path,
            "#!/bin/sh
if [ -n \"$SNAPSHOT_OUT\" ]; then printf '%s' \"$SNAPSHOT_OUT\"; fi
if [ -n \"$ARGS_FILE\" ]; then printf '%s\\n' \"$*\" >> \"$ARGS_FILE\"; fi
exit 0
",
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

/// Runner whose `npx` resolves to `dir`'s shim, optionally echoing a snapshot.
pub fn agent_runner(
    dir: &std::path::Path,
    snapshot: Option<&str>,
) -> crate::discovery::agent_browser::AgentBrowserRunner {
    let separator = if cfg!(windows) { ";" } else { ":" };
    let existing = std::env::var("PATH").unwrap_or_default();
    let mut runner = crate::discovery::agent_browser::AgentBrowserRunner::native()
        .with_env("PATH", format!("{}{separator}{existing}", dir.display()));
    if let Some(snapshot) = snapshot {
        runner = runner.with_env("SNAPSHOT_OUT", snapshot);
    }
    runner
}

/// Canonical valid discovery payload.
pub fn discovery_payload() -> String {
    serde_json::json!({
        "email_field": "#email",
        "password_field": "#password",
        "submit_button": "#submit",
        "auth_pattern": 1,
        "login_url": "https://login.test/",
    })
    .to_string()
}

/// Chat-completions envelope carrying `content` as the model reply.
pub fn agent_reply(content: &str) -> String {
    serde_json::json!({"choices": [{"message": {"role": "assistant", "content": content}}]})
        .to_string()
}
