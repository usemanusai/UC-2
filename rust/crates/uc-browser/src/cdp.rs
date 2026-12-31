//! Chrome DevTools Protocol session over a page target's WebSocket.
//!
//! The Python kernel reaches pages through Selenium; the Rust kernel speaks CDP
//! directly. This module owns the request/response correlation, event buffering,
//! navigation with a load-state wait, and JavaScript evaluation with by-value
//! results — the primitives the checker and selector discovery need.
//!
//! Every CDP command is single-flight on one connection: the id is written, then
//! messages are read until the matching id arrives. Events emitted in between
//! (load events, lifecycle updates, console messages) are buffered in order and
//! retrievable with [`CdpSession::drain_events`].

use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{connect_async, MaybeTlsStream, WebSocketStream};

use crate::error::{BrowserError, BrowserResult};
use crate::process::Browser;

/// A connected CDP page session.
pub struct CdpSession {
    stream: WebSocketStream<MaybeTlsStream<TcpStream>>,
    next_id: u64,
    events: Vec<Value>,
    command_timeout: Duration,
    target_id: Option<String>,
}

impl CdpSession {
    /// Connect to a target's `webSocketDebuggerUrl`.
    pub async fn connect(web_socket_url: &str) -> BrowserResult<Self> {
        Self::connect_with_origin(web_socket_url, None).await
    }

    /// Connect with an explicit `Origin` header.
    ///
    /// Chrome's extension targets and the Python configurator send
    /// `Origin: http://127.0.0.1:<port>`; page targets accept requests without
    /// one, so it is optional.
    pub async fn connect_with_origin(
        web_socket_url: &str,
        origin: Option<&str>,
    ) -> BrowserResult<Self> {
        Self::connect_bounded(web_socket_url, origin, Duration::from_secs(30)).await
    }

    /// Connect with an `Origin` header and a bounded handshake.
    ///
    /// The handshake is bounded because Chrome can answer `/json/version` and
    /// then stall the WebSocket upgrade; callers with their own deadline pass
    /// the remaining budget here so they can never overrun it.
    pub async fn connect_bounded(
        web_socket_url: &str,
        origin: Option<&str>,
        connect_timeout: Duration,
    ) -> BrowserResult<Self> {
        let mut request =
            web_socket_url
                .into_client_request()
                .map_err(|error| BrowserError::Cdp {
                    method: "connect".to_string(),
                    message: error.to_string(),
                })?;
        if let Some(origin) = origin {
            let header = HeaderValue::from_str(origin).map_err(|error| BrowserError::Cdp {
                method: "connect".to_string(),
                message: format!("invalid Origin header: {error}"),
            })?;
            request.headers_mut().insert("Origin", header);
        }
        let handshake = tokio::time::timeout(connect_timeout, connect_async(request));
        let (stream, _response) = match handshake.await {
            Ok(result) => result.map_err(|error| BrowserError::Cdp {
                method: "connect".to_string(),
                message: error.to_string(),
            })?,
            Err(_) => {
                return Err(BrowserError::Cdp {
                    method: "connect".to_string(),
                    message: format!("handshake timed out after {connect_timeout:?}"),
                })
            }
        };
        Ok(CdpSession {
            stream,
            next_id: 0,
            events: Vec::new(),
            command_timeout: Duration::from_secs(30),
            target_id: None,
        })
    }

    /// Attach to the browser's page target.
    ///
    /// Prefers a target whose URL contains `url_hint`, otherwise the first
    /// `page` target.
    pub async fn attach(browser: &Browser, url_hint: Option<&str>) -> BrowserResult<Self> {
        let pages: Vec<_> = browser
            .targets()
            .await?
            .into_iter()
            .filter(|target| target.target_type == "page")
            .collect();
        let target = url_hint
            .and_then(|hint| pages.iter().find(|target| target.url.contains(hint)))
            .or_else(|| pages.first())
            .ok_or_else(|| BrowserError::DevTools("no page target to attach to".to_string()))?;
        let url = target.web_socket_debugger_url.clone().ok_or_else(|| {
            BrowserError::DevTools(format!("target {} exposes no WebSocket URL", target.id))
        })?;
        let mut session = Self::connect(&url).await?;
        if let Err(error) = session
            .wait_for_ready_state("complete", Duration::from_secs(30))
            .await
        {
            // A page that never reaches "complete" (long polling, a stuck
            // subresource) must not fail the attach: the Python validator logs
            // "Page load wait timed out" and keeps going, and every action has
            // its own readiness or timeout.
            tracing::warn!("[CDP] Page load wait timed out for {}: {error}", target.id);
        }
        session.target_id = Some(target.id.clone());
        Ok(session)
    }

    /// DevTools target id of the page this session is attached to.
    pub fn target_id(&self) -> Option<&str> {
        self.target_id.as_deref()
    }

    /// Override the per-command timeout.
    pub fn with_command_timeout(mut self, timeout: Duration) -> Self {
        self.command_timeout = timeout;
        self
    }

    /// Narrow the per-command timeout on an existing session.
    pub fn set_command_timeout(&mut self, timeout: Duration) {
        self.command_timeout = timeout;
    }

    /// Take every buffered event since the last drain.
    pub fn drain_events(&mut self) -> Vec<Value> {
        std::mem::take(&mut self.events)
    }

    /// Issue one CDP command and return its `result` object.
    pub async fn call(&mut self, method: &str, params: Value) -> BrowserResult<Value> {
        let id = self.next_id + 1;
        self.next_id = id;
        let payload = json!({"id": id, "method": method, "params": params});
        let timeout = self.command_timeout;

        let exchange = async {
            self.stream
                .send(Message::Text(payload.to_string().into()))
                .await
                .map_err(|error| BrowserError::Cdp {
                    method: method.to_string(),
                    message: error.to_string(),
                })?;

            loop {
                let message = self.stream.next().await.ok_or_else(|| BrowserError::Cdp {
                    method: method.to_string(),
                    message: "connection closed before the response arrived".to_string(),
                })?;
                let message = message.map_err(|error| BrowserError::Cdp {
                    method: method.to_string(),
                    message: error.to_string(),
                })?;
                let text = match message {
                    Message::Text(text) => text.to_string(),
                    Message::Binary(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
                    Message::Close(_) => {
                        return Err(BrowserError::Cdp {
                            method: method.to_string(),
                            message: "connection closed".to_string(),
                        })
                    }
                    _ => continue,
                };
                let Ok(value) = serde_json::from_str::<Value>(&text) else {
                    continue;
                };

                if value.get("id").and_then(Value::as_u64) == Some(id) {
                    if let Some(error) = value.get("error") {
                        let message = error
                            .get("message")
                            .and_then(Value::as_str)
                            .unwrap_or("unknown CDP error")
                            .to_string();
                        return Err(BrowserError::Cdp {
                            method: method.to_string(),
                            message,
                        });
                    }
                    return Ok(value.get("result").cloned().unwrap_or(Value::Null));
                }

                if value.get("method").is_some() {
                    self.events.push(value);
                }
            }
        };

        match tokio::time::timeout(timeout, exchange).await {
            Ok(result) => result,
            Err(_) => Err(BrowserError::Cdp {
                method: method.to_string(),
                message: format!("timed out after {timeout:?}"),
            }),
        }
    }

    /// Evaluate `expression`, returning the by-value result.
    pub async fn evaluate(
        &mut self,
        expression: &str,
        await_promise: bool,
    ) -> BrowserResult<Value> {
        let result = self
            .call(
                "Runtime.evaluate",
                json!({
                    "expression": expression,
                    "returnByValue": true,
                    "awaitPromise": await_promise,
                }),
            )
            .await?;
        if let Some(details) = result.get("exceptionDetails") {
            let message = details
                .get("text")
                .and_then(Value::as_str)
                .unwrap_or("evaluation threw");
            return Err(BrowserError::Cdp {
                method: "Runtime.evaluate".to_string(),
                message: message.to_string(),
            });
        }
        Ok(result
            .get("result")
            .and_then(|remote| remote.get("value"))
            .cloned()
            .unwrap_or(Value::Null))
    }

    /// Evaluate an expression and require a string result.
    pub async fn evaluate_string(&mut self, expression: &str) -> BrowserResult<String> {
        let value = self.evaluate(expression, false).await?;
        Ok(match value {
            Value::String(text) => text,
            other => other.to_string(),
        })
    }

    /// Navigate to `url` and wait for `document.readyState === "complete"`.
    pub async fn navigate(&mut self, url: &str) -> BrowserResult<()> {
        self.call("Page.enable", json!({})).await?;
        let result = self.call("Page.navigate", json!({"url": url})).await?;
        if let Some(error_text) = result.get("errorText").and_then(Value::as_str) {
            return Err(BrowserError::Cdp {
                method: "Page.navigate".to_string(),
                message: error_text.to_string(),
            });
        }
        self.wait_for_ready_state("complete", Duration::from_secs(30))
            .await
    }

    /// Poll `document.readyState` until it equals `state`.
    pub async fn wait_for_ready_state(
        &mut self,
        state: &str,
        timeout: Duration,
    ) -> BrowserResult<()> {
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            match self.evaluate("document.readyState", false).await {
                Ok(Value::String(ready)) if ready == state => return Ok(()),
                Ok(_) => {}
                Err(error) if tokio::time::Instant::now() >= deadline => return Err(error),
                Err(_) => {}
            }
            if tokio::time::Instant::now() >= deadline {
                return Err(BrowserError::Cdp {
                    method: "wait_for_ready_state".to_string(),
                    message: format!("readyState did not reach '{state}' within {timeout:?}"),
                });
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    /// Document title.
    pub async fn title(&mut self) -> BrowserResult<String> {
        self.evaluate_string("document.title").await
    }

    /// Current document URL.
    pub async fn current_url(&mut self) -> BrowserResult<String> {
        self.evaluate_string("location.href").await
    }

    /// Bring this page's tab to the front and report whether it is visible.
    ///
    /// Chrome throttles requestAnimationFrame and timers in hidden or occluded
    /// tabs. A human-shaped interaction awaits frame paints, so when the tab
    /// the MCP session drives sits behind another one (a second login tab, an
    /// extension onboarding page, a popup the launcher opened) every action
    /// stalls for a minute or more. Calling this first is what a person does
    /// before they type: focus the window they are about to work in.
    pub async fn bring_to_front(&mut self) -> BrowserResult<bool> {
        let _ = self.call("Page.bringToFront", json!({})).await;
        let _ = self
            .call(
                "Emulation.setFocusEmulationEnabled",
                json!({"enabled": true}),
            )
            .await;
        let state = self
            .evaluate_string("document.visibilityState")
            .await
            .unwrap_or_default();
        Ok(state.contains("visible"))
    }

    /// Resolve the first element matching `selector` to a DOM node id.
    pub async fn query_selector(&mut self, selector: &str) -> BrowserResult<Option<i64>> {
        let document = self.call("DOM.getDocument", json!({"depth": 1})).await?;
        let root = document
            .get("root")
            .and_then(|root| root.get("nodeId"))
            .and_then(Value::as_i64)
            .ok_or_else(|| BrowserError::DevTools("DOM.getDocument returned no root id".into()))?;
        let found = self
            .call(
                "DOM.querySelector",
                json!({"nodeId": root, "selector": selector}),
            )
            .await?;
        Ok(found
            .get("nodeId")
            .and_then(Value::as_i64)
            .filter(|node_id| *node_id != 0))
    }

    /// Focus an element and type `text` through `Input.insertText`.
    pub async fn type_into(&mut self, selector: &str, text: &str) -> BrowserResult<()> {
        let focused = self
            .evaluate(
                &format!(
                    "(() => {{ const el = document.querySelector({}); if (!el) return false; el.focus(); return true; }})()",
                    serde_json::to_string(selector)?
                ),
                false,
            )
            .await?;
        if focused != Value::Bool(true) {
            return Err(BrowserError::DevTools(format!(
                "selector '{selector}' did not match an element"
            )));
        }
        self.call("Input.insertText", json!({"text": text})).await?;
        Ok(())
    }

    /// Dispatch a left click at viewport coordinates.
    pub async fn click_at(&mut self, x: f64, y: f64) -> BrowserResult<()> {
        for event_type in ["mousePressed", "mouseReleased"] {
            self.call(
                "Input.dispatchMouseEvent",
                json!({
                    "type": event_type,
                    "x": x,
                    "y": y,
                    "button": "left",
                    "clickCount": 1,
                }),
            )
            .await?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::launch::LaunchOptions;
    use crate::process::launch;

    #[tokio::test]
    async fn bounded_connect_times_out_on_a_stalled_handshake() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("listener");
        let port = listener.local_addr().expect("addr").port();
        tokio::spawn(async move {
            let _accepted = listener.accept().await;
            tokio::time::sleep(Duration::from_secs(5)).await;
        });

        let started = tokio::time::Instant::now();
        let error = match CdpSession::connect_bounded(
            &format!("ws://127.0.0.1:{port}/devtools/page/stalled"),
            None,
            Duration::from_millis(300),
        )
        .await
        {
            Ok(_) => panic!("handshake must time out"),
            Err(error) => error,
        };
        assert!(
            error.to_string().contains("timed out"),
            "unexpected error: {error}"
        );
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    #[tokio::test]
    async fn drives_a_real_page_over_cdp() {
        let _browser_guard = crate::test_support::chrome_test_lock().await;
        let Some(binary) = uc_env::find_chrome_binary() else {
            eprintln!("Chrome not installed; skipping CDP smoke test.");
            return;
        };
        let dir = tempfile::tempdir().expect("tempdir");
        let options = LaunchOptions::new(binary, dir.path().join("profile"))
            .with_headless(true)
            .with_start_url("data:text/html,<title>cdp-first</title><input id=q>")
            .with_timeout(Duration::from_secs(60));

        let mut browser = launch(&options).await.expect("launch");
        browser
            .prune_tabs(None, Some("data:text/html"))
            .await
            .expect("prune");

        let mut session = CdpSession::attach(&browser, Some("data:text/html"))
            .await
            .expect("attach");
        assert_eq!(session.title().await.expect("title"), "cdp-first");

        let sum = session.evaluate("6 * 7", false).await.expect("arithmetic");
        assert_eq!(sum, json!(42));

        let node = session.query_selector("#q").await.expect("query");
        assert!(node.is_some(), "input should resolve to a node id");

        session.type_into("#q", "hello").await.expect("type");
        let value = session
            .evaluate("document.querySelector('#q').value", false)
            .await
            .expect("value");
        assert_eq!(value, json!("hello"));
        assert!(session.type_into("#missing", "x").await.is_err());

        session
            .navigate("data:text/html,<title>cdp-second</title>")
            .await
            .expect("navigate");
        assert_eq!(session.title().await.expect("title"), "cdp-second");
        assert!(session
            .current_url()
            .await
            .expect("url")
            .starts_with("data:text/html"));

        browser.kill();
    }
}
