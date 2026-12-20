//! Thread-safe synchronous publish-subscribe event bus.
//!
//! Port of `engine/core/event_bus.py`. The Python implementation keeps a
//! `dict[str, list[callable]]` under an `RLock`, delivers events on the
//! publisher's thread, and deduplicates handlers that appear both under a
//! topic and under the `"*"` wildcard.
//!
//! Callables are represented as `Arc<dyn EventHandler>` so deduplication uses
//! pointer identity — the exact analogue of Python's `id(handler)`.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

use serde_json::{Map, Value};
use tracing::{debug, error};

/// A single delivered event: the topic plus its payload map.
///
/// The payload always contains a `_topic` entry, mirroring the Python
/// `payload["_topic"] = topic` injection.
#[derive(Debug, Clone, PartialEq)]
pub struct Event {
    topic: String,
    payload: Map<String, Value>,
}

impl Event {
    /// Event topic (`"captcha.solved"`, `"result.valid"`, …).
    pub fn topic(&self) -> &str {
        &self.topic
    }

    /// Payload map, including the injected `_topic` key.
    pub fn payload(&self) -> &Map<String, Value> {
        &self.payload
    }

    /// Read one payload field.
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.payload.get(key)
    }

    /// Read one payload field as a string.
    pub fn get_str(&self, key: &str) -> Option<&str> {
        self.payload.get(key).and_then(Value::as_str)
    }

    /// Read one payload field as a boolean.
    pub fn get_bool(&self, key: &str) -> Option<bool> {
        self.payload.get(key).and_then(Value::as_bool)
    }

    /// Read one payload field as a float.
    pub fn get_f64(&self, key: &str) -> Option<f64> {
        self.payload.get(key).and_then(Value::as_f64)
    }
}

/// Trait implemented by every subscriber.
///
/// Implementations must not block indefinitely: publication runs on the
/// publisher's thread, exactly as in the Python bus.
pub trait EventHandler: Send + Sync {
    /// Handle one delivered event.
    fn handle(&self, event: &Event);
}

impl<F> EventHandler for F
where
    F: Fn(&Event) + Send + Sync,
{
    fn handle(&self, event: &Event) {
        self(event);
    }
}

type HandlerRef = Arc<dyn EventHandler>;

/// Well-known topics used across the codebase.
pub mod topics {
    pub const CAPTCHA_SOLVED: &str = "captcha.solved";
    pub const CAPTCHA_FAILED: &str = "captcha.failed";
    pub const SESSION_STARTED: &str = "session.started";
    pub const SESSION_FINISHED: &str = "session.finished";
    pub const RESULT_VALID: &str = "result.valid";
    pub const RESULT_INVALID: &str = "result.invalid";
    pub const RESULT_FREE: &str = "result.free";
    pub const RESULT_ERROR: &str = "result.error";
    pub const DISCOVERY_DONE: &str = "discovery.done";
    pub const DISCOVERY_FAILED: &str = "discovery.failed";
    pub const APP_SHUTDOWN: &str = "app.shutdown";
}

/// Thread-safe synchronous publish-subscribe event bus.
#[derive(Default)]
pub struct EventBus {
    state: Mutex<HashMap<String, Vec<HandlerRef>>>,
    delivered: AtomicU64,
}

impl EventBus {
    /// Create an empty bus.
    pub fn new() -> Self {
        Self::default()
    }

    /// Return the process-wide singleton bus.
    pub fn instance() -> &'static EventBus {
        static GLOBAL: OnceLock<EventBus> = OnceLock::new();
        GLOBAL.get_or_init(EventBus::new)
    }

    fn guard(&self) -> MutexGuard<'_, HashMap<String, Vec<HandlerRef>>> {
        self.state.lock().expect("event bus mutex poisoned")
    }

    /// Register `handler` for `topic` (`"*"` subscribes to every topic).
    ///
    /// Duplicate registrations of the same handler reference are ignored,
    /// matching the Python `if handler not in subscribers[topic]` guard.
    pub fn subscribe(&self, topic: impl Into<String>, handler: Arc<dyn EventHandler>) {
        let topic = topic.into();
        let mut state = self.guard();
        let list = state.entry(topic.clone()).or_default();
        if list.iter().any(|existing| Arc::ptr_eq(existing, &handler)) {
            return;
        }
        list.push(handler);
        debug!("subscribed handler to topic {topic}");
    }

    /// Remove one handler reference from `topic`. No-op when absent.
    pub fn unsubscribe(&self, topic: &str, handler: &Arc<dyn EventHandler>) {
        let mut state = self.guard();
        if let Some(list) = state.get_mut(topic) {
            let before = list.len();
            list.retain(|existing| !Arc::ptr_eq(existing, handler));
            if list.len() != before {
                debug!("unsubscribed handler from topic {topic}");
            }
        }
    }

    /// Remove every handler for `topic`, or clear the entire bus when `None`.
    pub fn unsubscribe_all(&self, topic: Option<&str>) {
        let mut state = self.guard();
        match topic {
            Some(topic) => {
                state.remove(topic);
            }
            None => state.clear(),
        }
    }

    /// Number of handlers currently registered for `topic` (excluding `"*"`).
    pub fn subscriber_count(&self, topic: &str) -> usize {
        self.guard().get(topic).map(Vec::len).unwrap_or(0)
    }

    /// Publish an event and return how many handlers were invoked.
    ///
    /// Handlers are snapshotted under the lock and then executed without it,
    /// so a handler may subscribe or unsubscribe while the event is in flight
    /// without deadlocking. Failures are logged and do not stop delivery.
    pub fn publish(&self, topic: impl Into<String>, payload: Option<Map<String, Value>>) -> usize {
        let topic = topic.into();
        let mut payload = payload.unwrap_or_default();
        payload.insert("_topic".to_string(), Value::String(topic.clone()));

        let handlers = {
            let state = self.guard();
            let mut collected: Vec<HandlerRef> = Vec::new();
            collected.extend(state.get(&topic).into_iter().flatten().cloned());
            collected.extend(state.get("*").into_iter().flatten().cloned());

            let mut unique: Vec<HandlerRef> = Vec::with_capacity(collected.len());
            for candidate in collected {
                if !unique.iter().any(|seen| Arc::ptr_eq(seen, &candidate)) {
                    unique.push(candidate);
                }
            }
            unique
        };

        let event = Event { topic, payload };
        let mut called = 0usize;
        for handler in handlers {
            match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| handler.handle(&event)))
            {
                Ok(()) => called += 1,
                Err(_) => error!("event handler panicked on topic {}", event.topic),
            }
        }
        self.delivered.fetch_add(called as u64, Ordering::Relaxed);
        called
    }

    /// Total number of successful handler invocations on this bus.
    pub fn delivered_count(&self) -> u64 {
        self.delivered.load(Ordering::Relaxed)
    }
}
