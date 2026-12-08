//! Event bus and assistant state shared by the chat, voice and dashboard.
//!
//! Every event is a JSON object `{"type": …, "ts": …, …}` — exactly what the dashboard's
//! WebSocket handler expects. A slow subscriber loses the oldest events, never blocks.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Map, Value};
use tokio::sync::broadcast;

const ACTIVITY_TYPES: &[&str] = &[
    "tool_call", "tool_result", "connector", "agent_start", "agent_done", "agent_error",
    "council_start", "council_phase", "council_message", "council_done", "timer",
];

pub fn now() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

#[derive(Default)]
struct Inner {
    state: String,
    last_error: Option<String>,
    activity: VecDeque<Value>,
    incognito_since: Option<f64>,
}

#[derive(Clone)]
pub struct EventBus {
    tx: broadcast::Sender<Value>,
    inner: Arc<Mutex<Inner>>,
}

impl Default for EventBus {
    fn default() -> Self {
        Self::new()
    }
}

impl EventBus {
    pub fn new() -> Self {
        let (tx, _) = broadcast::channel(512);
        let inner = Inner { state: "idle".into(), ..Default::default() };
        Self { tx, inner: Arc::new(Mutex::new(inner)) }
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Value> {
        self.tx.subscribe()
    }

    pub fn state(&self) -> String {
        self.inner.lock().unwrap().state.clone()
    }

    pub fn set_state(&self, state: &str) {
        self.publish("state", json!({ "state": state }));
    }

    pub fn last_error(&self) -> Option<String> {
        self.inner.lock().unwrap().last_error.clone()
    }

    pub fn recent_activity(&self, limit: usize) -> Vec<Value> {
        let inner = self.inner.lock().unwrap();
        let skip = inner.activity.len().saturating_sub(limit);
        inner.activity.iter().skip(skip).cloned().collect()
    }

    /// Publish `{type, ts, ...data}`. `data` must be a JSON object (or null).
    pub fn publish(&self, kind: &str, data: Value) -> Value {
        let ts = now();
        let mut event = Map::new();
        event.insert("type".into(), json!(kind));
        event.insert("ts".into(), json!(ts));
        if let Value::Object(fields) = data {
            event.extend(fields);
        }
        let event = Value::Object(event);
        {
            let mut inner = self.inner.lock().unwrap();
            match kind {
                "state" => {
                    inner.state = event["state"].as_str().unwrap_or("idle").to_string();
                }
                "error" => {
                    inner.last_error = event["message"].as_str().map(str::to_string);
                }
                "incognito" => {
                    if event["active"].as_bool().unwrap_or(false) {
                        inner.incognito_since = Some(ts);
                    } else if let Some(since) = inner.incognito_since.take() {
                        // Nothing done in incognito stays in the activity list.
                        inner.activity.retain(|e| e["ts"].as_f64().unwrap_or(0.0) < since);
                    }
                }
                _ => {}
            }
            if ACTIVITY_TYPES.contains(&kind) {
                inner.activity.push_back(event.clone());
                while inner.activity.len() > 80 {
                    inner.activity.pop_front();
                }
            }
        }
        let _ = self.tx.send(event.clone());
        event
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn fan_out_state_and_activity() {
        let bus = EventBus::new();
        let mut rx = bus.subscribe();
        bus.set_state("thinking");
        assert_eq!(bus.state(), "thinking");
        let ev = rx.recv().await.unwrap();
        assert_eq!(ev["type"], "state");
        bus.publish("tool_call", json!({"tool": "x"}));
        bus.publish("user_text", json!({"text": "hi"}));
        assert_eq!(bus.recent_activity(10).len(), 1);
        bus.publish("incognito", json!({"active": true}));
        bus.publish("tool_call", json!({"tool": "secret"}));
        bus.publish("incognito", json!({"active": false}));
        assert_eq!(bus.recent_activity(10).len(), 1);
        bus.publish("error", json!({"message": "boom"}));
        assert_eq!(bus.last_error().as_deref(), Some("boom"));
    }
}
