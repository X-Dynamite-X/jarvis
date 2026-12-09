//! Model providers: Ollama, OpenAI-compatible (OpenAI, OpenRouter, Groq…), Anthropic, Gemini.
//!
//! Every provider streams: text arrives as `Delta`s, tool calls are gathered and handed out
//! once complete, and `Done` closes the stream. `catalog()` turns a `provider/model`
//! reference into a ready provider.

pub mod anthropic;
pub mod gemini;
pub mod ollama;
pub mod openai;
mod sse;

use std::collections::BTreeMap;
use std::sync::Arc;

use async_trait::async_trait;
use futures::stream::BoxStream;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use thiserror::Error;

use crate::config::{ProviderConfig, Settings};

#[derive(Debug, Error)]
#[error("{message}")]
pub struct ProviderError {
    pub message: String,
    pub provider: String,
    pub status: Option<u16>,
}

impl ProviderError {
    pub fn new(provider: &str, message: impl Into<String>) -> Self {
        Self { message: message.into(), provider: provider.into(), status: None }
    }

    pub fn http(provider: &str, status: u16, body: &str) -> Self {
        Self {
            message: format!("{provider}: HTTP {status} — {}", error_detail(body)),
            provider: provider.into(),
            status: Some(status),
        }
    }
}

/// The provider's own message, without the rest of its answer.
pub fn error_detail(body: &str) -> String {
    let body = body.trim();
    let Ok(data) = serde_json::from_str::<Value>(body) else {
        return body.chars().take(600).collect();
    };
    let error = &data["error"];
    let message = error["message"].as_str().or_else(|| error.as_str());
    match message {
        Some(m) if !m.is_empty() => m.chars().take(600).collect(),
        _ => body.chars().take(600).collect(),
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub arguments: Value,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Message {
    pub role: String,
    #[serde(default)]
    pub content: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_calls: Vec<ToolCall>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Base64 PNG/JPEG images attached to a user message (never saved).
    #[serde(skip)]
    pub images: Vec<String>,
}

impl Message {
    pub fn system(text: impl Into<String>) -> Self {
        Self { role: "system".into(), content: text.into(), ..Default::default() }
    }
    pub fn user(text: impl Into<String>) -> Self {
        Self { role: "user".into(), content: text.into(), ..Default::default() }
    }
    pub fn assistant(text: impl Into<String>) -> Self {
        Self { role: "assistant".into(), content: text.into(), ..Default::default() }
    }
    pub fn tool(call: &ToolCall, output: impl Into<String>) -> Self {
        Self {
            role: "tool".into(),
            content: output.into(),
            tool_call_id: Some(call.id.clone()),
            name: Some(call.name.clone()),
            ..Default::default()
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolSpec {
    pub name: String,
    pub description: String,
    pub parameters: Value,
}

impl ToolSpec {
    fn params(&self) -> Value {
        if self.parameters.is_null() {
            json!({"type": "object", "properties": {}})
        } else {
            self.parameters.clone()
        }
    }
    pub fn as_openai(&self) -> Value {
        json!({"type": "function", "function": {
            "name": self.name, "description": self.description, "parameters": self.params()}})
    }
    pub fn as_anthropic(&self) -> Value {
        json!({"name": self.name, "description": self.description, "input_schema": self.params()})
    }
    pub fn as_gemini(&self) -> Value {
        json!({"name": self.name, "description": self.description, "parameters": self.params()})
    }
}

#[derive(Debug, Clone, Copy, Default, Serialize)]
pub struct Usage {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cached_tokens: u64,
}

#[derive(Debug, Clone)]
pub enum StreamEvent {
    Delta(String),
    ToolCalls(Vec<ToolCall>),
    Done(Usage),
}

#[derive(Debug, Clone)]
pub struct Request {
    pub model: String,
    pub messages: Vec<Message>,
    pub tools: Vec<ToolSpec>,
    pub temperature: f32,
    pub max_tokens: Option<u32>,
}

pub type EventStream = BoxStream<'static, Result<StreamEvent, ProviderError>>;

#[async_trait]
pub trait Provider: Send + Sync {
    fn kind(&self) -> &'static str;
    fn name(&self) -> &str;
    async fn list_models(&self) -> Result<Vec<String>, ProviderError>;
    fn stream(&self, request: Request) -> EventStream;
}

/// (system text, the other messages)
pub fn split_system(messages: &[Message]) -> (String, Vec<Message>) {
    let system: Vec<&str> = messages
        .iter()
        .filter(|m| m.role == "system" && !m.content.is_empty())
        .map(|m| m.content.as_str())
        .collect();
    let rest = messages.iter().filter(|m| m.role != "system").cloned().collect();
    (system.join("\n\n"), rest)
}

pub(crate) fn client(cfg: &ProviderConfig) -> reqwest::Client {
    reqwest::Client::builder()
        .connect_timeout(std::time::Duration::from_secs(10))
        .timeout(std::time::Duration::from_secs_f64(cfg.timeout.max(5.0)))
        .build()
        .unwrap_or_default()
}

pub fn build(name: &str, cfg: &ProviderConfig) -> Option<Arc<dyn Provider>> {
    Some(match cfg.kind.as_str() {
        "ollama" => Arc::new(ollama::Ollama::new(name, cfg)),
        "openai" => Arc::new(openai::OpenAi::new(name, cfg)),
        "anthropic" => Arc::new(anthropic::Anthropic::new(name, cfg)),
        "gemini" => Arc::new(gemini::Gemini::new(name, cfg)),
        _ => return None, // "cli" agents come in a later phase
    })
}

#[derive(Debug, Clone, Serialize)]
pub struct ProviderModels {
    pub name: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub models: Vec<String>,
    pub error: Option<String>,
    pub configured: bool,
}

/// All configured providers, by name.
pub struct Catalog {
    pub providers: BTreeMap<String, Arc<dyn Provider>>,
    configs: BTreeMap<String, ProviderConfig>,
}

impl Catalog {
    pub fn new(settings: &Settings) -> Self {
        let mut providers = BTreeMap::new();
        for (name, cfg) in &settings.providers {
            if let Some(provider) = build(name, cfg) {
                providers.insert(name.clone(), provider);
            }
        }
        Self { providers, configs: settings.providers.clone() }
    }

    pub fn resolve(&self, reference: &str) -> Result<(Arc<dyn Provider>, String), ProviderError> {
        let (name, model) = reference
            .split_once('/')
            .filter(|(p, m)| !p.is_empty() && !m.is_empty())
            .ok_or_else(|| ProviderError::new("", format!("invalid model reference: {reference:?}")))?;
        let provider = self.providers.get(name).ok_or_else(|| {
            let known: Vec<_> = self.providers.keys().cloned().collect();
            ProviderError::new(name, format!("unknown provider {name:?} (configured: {})", known.join(", ")))
        })?;
        Ok((provider.clone(), model.to_string()))
    }

    pub fn is_configured(&self, name: &str) -> bool {
        match self.configs.get(name) {
            Some(cfg) if cfg.kind == "ollama" => {
                cfg.resolve_key().is_some()
                    || cfg.base_url.as_deref().is_none_or(|u| !u.contains("ollama.com"))
            }
            Some(cfg) => cfg.resolve_key().is_some(),
            None => false,
        }
    }

    /// A model on this machine: what it reads never leaves it.
    pub fn is_local(&self, reference: &str) -> bool {
        let name = reference.split('/').next().unwrap_or("");
        self.configs.get(name).is_some_and(|cfg| {
            let url = cfg.base_url.as_deref().unwrap_or("http://localhost");
            cfg.kind == "ollama" && ["localhost", "127.0.0.1", "[::1]"].iter().any(|host| url.contains(host))
        })
    }

    /// One answer, without tools or history: the streamed text put together.
    pub async fn complete(&self, reference: &str, messages: Vec<Message>, max_tokens: u32) -> Result<String, ProviderError> {
        use futures::StreamExt;
        let (provider, model) = self.resolve(reference)?;
        let request = Request { model, messages, tools: vec![], temperature: 0.2, max_tokens: Some(max_tokens) };
        let mut stream = provider.stream(request);
        let mut text = String::new();
        while let Some(event) = stream.next().await {
            match event? {
                StreamEvent::Delta(delta) => text.push_str(&delta),
                StreamEvent::Done(_) => break,
                StreamEvent::ToolCalls(_) => {}
            }
        }
        Ok(text)
    }

    pub async fn list_models(&self) -> Vec<ProviderModels> {
        let jobs = self.providers.iter().map(|(name, provider)| {
            let configured = self.is_configured(name);
            let env = self.configs.get(name).and_then(|c| c.api_key_env.clone()).unwrap_or_default();
            async move {
                if !configured {
                    return ProviderModels {
                        name: name.clone(),
                        kind: provider.kind().into(),
                        models: vec![],
                        error: Some(format!("{name}: set {env} in .env")),
                        configured: false,
                    };
                }
                match provider.list_models().await {
                    Ok(models) => ProviderModels {
                        name: name.clone(), kind: provider.kind().into(), models,
                        error: None, configured: true,
                    },
                    Err(e) => ProviderModels {
                        name: name.clone(), kind: provider.kind().into(), models: vec![],
                        error: Some(e.message), configured: true,
                    },
                }
            }
        });
        futures::future::join_all(jobs).await
    }
}

/// Parse tool-call arguments that some providers send as a JSON string.
pub(crate) fn parse_arguments(raw: &Value) -> Value {
    match raw {
        Value::String(text) if text.trim().is_empty() => json!({}),
        Value::String(text) => serde_json::from_str(text).unwrap_or_else(|_| json!({"_raw": text})),
        Value::Null => json!({}),
        other => other.clone(),
    }
}

pub(crate) fn new_call_id() -> String {
    format!("call_{}", &uuid::Uuid::new_v4().simple().to_string()[..12])
}
