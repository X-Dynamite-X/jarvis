//! Model providers: Ollama, OpenAI-compatible (OpenAI, OpenRouter, Groq…), Anthropic, Gemini.
//!
//! Every provider streams: text arrives as `Delta`s, tool calls are gathered and handed out
//! once complete, and `Done` closes the stream. `catalog()` turns a `provider/model`
//! reference into a ready provider.

pub mod anthropic;
pub mod cli;
pub mod gemini;
pub mod ollama;
pub mod openai;
pub(crate) mod sse;
#[cfg(test)]
pub mod testing;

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
    /// Gemini's sealed reasoning behind the call: it must come back with the result.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signature: Option<String>,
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
    /// Base64 PNG/JPEG images attached to a user message (sent once, never saved as such).
    #[serde(skip)]
    pub images: Vec<String>,
    /// Pictures and files that came with this message, kept on disk (paths; see
    /// `crate::attachments`).
    #[serde(skip)]
    pub attachments: Vec<String>,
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
    /// `parametersJsonSchema` takes any JSON Schema; `parameters` only a part of it.
    pub fn as_gemini(&self) -> Value {
        json!({"name": self.name, "description": self.description, "parametersJsonSchema": self.params()})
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
    /// More for the dashboard's model list (the coding agents' sub-models).
    fn details(&self) -> Option<serde_json::Map<String, Value>> {
        None
    }
    /// The model is computed on this machine and costs nothing.
    fn runs_here(&self, _model: &str) -> bool {
        false
    }
}

/// Providers whose models may write a tool call as JSON text instead of using the tool
/// channel: local Ollama models, and coding agents (they only ever answer in text).
pub fn writes_calls_as_text(kind: &str) -> bool {
    matches!(kind, "ollama" | "cli")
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

/// Answers are streamed: the timeout is for silence, not for a long answer that is still coming.
pub(crate) fn client(cfg: &ProviderConfig) -> reqwest::Client {
    reqwest::Client::builder()
        .connect_timeout(std::time::Duration::from_secs(10))
        .read_timeout(std::time::Duration::from_secs_f64(cfg.timeout.max(5.0)))
        .build()
        .unwrap_or_default()
}

pub fn build(name: &str, cfg: &ProviderConfig) -> Option<Arc<dyn Provider>> {
    let inner: Arc<dyn Provider> = match cfg.kind.as_str() {
        "ollama" => Arc::new(ollama::Ollama::new(name, cfg)),
        "openai" => Arc::new(openai::OpenAi::new(name, cfg)),
        "anthropic" => Arc::new(anthropic::Anthropic::new(name, cfg)),
        "gemini" => Arc::new(gemini::Gemini::new(name, cfg)),
        "cli" => Arc::new(cli::Cli::new(name, cfg)),
        _ => return None,
    };
    let url = cfg.base_url.as_deref().unwrap_or("http://localhost").to_lowercase();
    let local_server = cfg.kind == "ollama" && (url.contains("localhost") || url.contains("127.0.0.1"));
    Some(Arc::new(Metered { inner, local_server }))
}

/// Counts each finished request in the usage log, under the caller's role.
struct Metered {
    inner: Arc<dyn Provider>,
    /// An Ollama on this machine: its models (not "…cloud") cost nothing.
    local_server: bool,
}

#[async_trait]
impl Provider for Metered {
    fn kind(&self) -> &'static str {
        self.inner.kind()
    }
    fn name(&self) -> &str {
        self.inner.name()
    }
    async fn list_models(&self) -> Result<Vec<String>, ProviderError> {
        self.inner.list_models().await
    }
    fn details(&self) -> Option<serde_json::Map<String, Value>> {
        self.inner.details()
    }
    fn runs_here(&self, model: &str) -> bool {
        self.local_server && !model.ends_with("cloud")
    }
    fn stream(&self, request: Request) -> EventStream {
        use futures::StreamExt;
        let (provider, model) = (self.inner.name().to_string(), request.model.clone());
        let (role, local) = (crate::usage::current_role(), self.runs_here(&model));
        let started = std::time::Instant::now();
        let mut first = None;
        self.inner
            .stream(request)
            .inspect(move |event| match event {
                Ok(StreamEvent::Delta(_) | StreamEvent::ToolCalls(_)) => {
                    first.get_or_insert_with(std::time::Instant::now);
                }
                Ok(StreamEvent::Done(usage)) => {
                    crate::usage::record_usage(&provider, &model, role, *usage, started, first, local);
                }
                Err(_) => {}
            })
            .boxed()
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ProviderModels {
    pub name: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub models: Vec<String>,
    pub error: Option<String>,
    pub configured: bool,
    #[serde(flatten, skip_serializing_if = "Option::is_none")]
    pub details: Option<serde_json::Map<String, Value>>,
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

    /// Which tools to send `provider`'s models, where `setting` is `[tools] profile`. Local
    /// models and coding agents get the lean list, the others every tool, unless their own
    /// settings say which.
    pub fn tools_profile<'a>(&'a self, provider: &dyn Provider, setting: &'a str) -> &'a str {
        if setting != "auto" {
            return setting;
        }
        match self.configs.get(provider.name()).map(|c| c.tools_profile.as_str()) {
            Some(own) if !own.is_empty() => own,
            _ if writes_calls_as_text(provider.kind()) => "core",
            _ => "full",
        }
    }

    /// Why `name` cannot be called: its key is missing (or it is not configured at all).
    pub fn missing_key_hint(&self, name: &str) -> String {
        match self.configs.get(name).map(|c| c.api_key_env.clone().unwrap_or_default()) {
            None => format!("provider {name:?} is not configured"),
            Some(env) if env.is_empty() => format!("{name}: API key not configured"),
            Some(env) => format!("{name}: set {env} in .env"),
        }
    }

    pub fn is_configured(&self, name: &str) -> bool {
        match self.configs.get(name) {
            Some(cfg) if cfg.kind == "ollama" => {
                cfg.resolve_key().is_some()
                    || cfg.base_url.as_deref().is_none_or(|u| !u.contains("ollama.com"))
            }
            // Agents sign in on their own; a key is needed only when one is named.
            Some(cfg) if cfg.kind == "cli" => cfg.api_key_env.is_none() || cfg.resolve_key().is_some(),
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
        Ok(self.chat(reference, messages, vec![], max_tokens).await?.text)
    }

    /// One model turn, not streamed to anyone: its text and the tool calls it asked for.
    /// Local models that write a call as JSON text get it read back as a call.
    pub async fn chat(
        &self,
        reference: &str,
        messages: Vec<Message>,
        tools: Vec<ToolSpec>,
        max_tokens: u32,
    ) -> Result<Completion, ProviderError> {
        self.chat_at(reference, messages, tools, max_tokens, 0.2).await
    }

    /// `chat` at a chosen temperature (the council's critics run cooler than its workers).
    pub async fn chat_at(
        &self,
        reference: &str,
        messages: Vec<Message>,
        tools: Vec<ToolSpec>,
        max_tokens: u32,
        temperature: f32,
    ) -> Result<Completion, ProviderError> {
        use futures::StreamExt;
        let (provider, model) = self.resolve(reference)?;
        let names: Vec<String> = tools.iter().map(|t| t.name.clone()).collect();
        let request = Request { model, messages, tools, temperature, max_tokens: Some(max_tokens) };
        let mut stream = provider.stream(request);
        let mut done = Completion::default();
        while let Some(event) = stream.next().await {
            match event? {
                StreamEvent::Delta(delta) => done.text.push_str(&delta),
                StreamEvent::ToolCalls(calls) => done.calls.extend(calls),
                StreamEvent::Done(usage) => {
                    done.usage = Some(usage);
                    break;
                }
            }
        }
        if done.calls.is_empty() && writes_calls_as_text(provider.kind()) {
            done.calls = text_tool_calls(&done.text, |name| names.iter().any(|n| n == name));
            if !done.calls.is_empty() {
                done.text.clear();
            }
        }
        Ok(done)
    }

    pub async fn list_models(&self) -> Vec<ProviderModels> {
        let jobs = self.providers.iter().map(|(name, provider)| {
            let configured = self.is_configured(name);
            let hint = self.missing_key_hint(name);
            async move {
                if !configured {
                    return ProviderModels {
                        name: name.clone(),
                        kind: provider.kind().into(),
                        models: vec![],
                        error: Some(hint),
                        configured: false,
                        details: provider.details(),
                    };
                }
                match provider.list_models().await {
                    Ok(models) => ProviderModels {
                        name: name.clone(), kind: provider.kind().into(), models,
                        error: None, configured: true, details: provider.details(),
                    },
                    Err(e) => ProviderModels {
                        name: name.clone(), kind: provider.kind().into(), models: vec![],
                        error: Some(e.message), configured: true, details: provider.details(),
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

/// What one model turn produced.
#[derive(Debug, Clone, Default)]
pub struct Completion {
    pub text: String,
    pub calls: Vec<ToolCall>,
    /// The tokens the provider counted, when it said.
    pub usage: Option<Usage>,
}

/// Tool calls that some local models write as JSON text instead of using the tool channel
/// (often in a fenced block). Only a near-pure JSON payload naming known tools counts, so
/// prose that merely shows JSON is left alone.
pub fn text_tool_calls(text: &str, known: impl Fn(&str) -> bool) -> Vec<ToolCall> {
    let mut candidate = text.trim();
    if candidate.is_empty() || candidate.len() > 4000 {
        return vec![];
    }
    if candidate.starts_with("```") {
        let lines: Vec<&str> = candidate.lines().collect();
        if lines.len() < 3 || !lines[lines.len() - 1].trim().starts_with("```") {
            return vec![];
        }
        let start = candidate.find('\n').map_or(candidate.len(), |i| i + 1);
        let end = candidate.rfind('\n').unwrap_or(start);
        candidate = candidate[start..end.max(start)].trim();
        if candidate.get(..4).is_some_and(|head| head.eq_ignore_ascii_case("json")) {
            candidate = candidate[4..].trim();
        }
    }
    if !(candidate.starts_with('{') || candidate.starts_with('[')) {
        return vec![];
    }
    let Ok(parsed) = serde_json::from_str::<Value>(candidate) else {
        return vec![];
    };
    let items = match parsed {
        Value::Array(items) => items,
        single => vec![single],
    };
    let mut calls = vec![];
    for (index, item) in items.iter().enumerate() {
        if !item.is_object() {
            return vec![];
        }
        let payload = if item["function"].is_object() { &item["function"] } else { item };
        let name = payload["name"].as_str().unwrap_or("").trim();
        if !known(name) {
            return vec![];
        }
        calls.push(ToolCall { id: format!("text_{index}"), name: name.into(), arguments: parse_arguments(&payload["arguments"]), signature: None });
    }
    calls
}

pub(crate) fn new_call_id() -> String {
    format!("call_{}", &uuid::Uuid::new_v4().simple().to_string()[..12])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(calls: &[ToolCall]) -> Vec<(&str, Value)> {
        calls.iter().map(|c| (c.name.as_str(), c.arguments.clone())).collect()
    }

    #[test]
    fn each_provider_gets_its_tools_list() {
        let mut settings = Settings::default();
        settings.providers.clear();
        for (name, kind, own) in [("local", "ollama", ""), ("api", "openai", ""), ("gemini", "gemini", "core")] {
            let cfg = ProviderConfig { kind: kind.into(), tools_profile: own.into(), ..Default::default() };
            settings.providers.insert(name.into(), cfg);
        }
        let catalog = Catalog::new(&settings);
        let profile = |name: &str, setting: &'static str| catalog.tools_profile(catalog.providers[name].as_ref(), setting).to_string();
        assert_eq!(["local", "api", "gemini"].map(|n| profile(n, "auto")), ["core", "full", "core"]);
        assert_eq!(profile("gemini", "full"), "full");
    }

    #[test]
    fn calls_written_as_text_are_read_back() {
        let known = |name: &str| ["list_dir", "read_file"].contains(&name);
        let plain = r#"{"name": "list_dir", "arguments": {"path": "~"}}"#;
        assert_eq!(names(&text_tool_calls(plain, known)), [("list_dir", json!({"path": "~"}))]);
        let fenced = "```json\n[{\"function\": {\"name\": \"read_file\", \"arguments\": \"{\\\"path\\\": \\\"a\\\"}\"}}]\n```";
        assert_eq!(names(&text_tool_calls(fenced, known)), [("read_file", json!({"path": "a"}))]);
        // Prose, unknown tools and half-closed fences are left alone.
        assert!(text_tool_calls("Use {\"name\": \"list_dir\"} to list.", known).is_empty());
        assert!(text_tool_calls(r#"{"name": "rm_rf", "arguments": {}}"#, known).is_empty());
        assert!(text_tool_calls("```\n{\"name\": \"list_dir\"}", known).is_empty());
    }

    #[tokio::test]
    async fn catalog_resolves_and_lists_openrouter_models_with_slashes() {
        let settings = Settings::from_toml(
            r#"
            [providers.openrouter]
            type = "openai"
            base_url = "https://openrouter.ai/api/v1"
            api_key = "test-or-key"
            models = ["anthropic/claude-sonnet-4.5", "google/gemini-2.5-pro", "meta-llama/llama-3.3-70b-instruct:free"]

            [providers.unconfigured_or]
            type = "openai"
            base_url = "https://openrouter.ai/api/v1"
            api_key_env = "JARVIS_TEST_MISSING_OPENROUTER_KEY"

            [models]
            default = "openrouter/anthropic/claude-sonnet-4.5"
            voice_fast = "openrouter/google/gemini-2.5-pro"
            "#,
        )
        .unwrap();

        let catalog = Catalog::new(&settings);
        let (prov, model) = catalog.resolve("openrouter/anthropic/claude-sonnet-4.5").unwrap();
        assert_eq!(prov.name(), "openrouter");
        assert_eq!(model, "anthropic/claude-sonnet-4.5");

        let (_, free_model) = catalog
            .resolve("openrouter/meta-llama/llama-3.3-70b-instruct:free")
            .unwrap();
        assert_eq!(free_model, "meta-llama/llama-3.3-70b-instruct:free");

        assert!(catalog.resolve("openrouter/").is_err());
        assert!(catalog.resolve("openrouter").is_err());
        assert!(catalog.is_configured("openrouter"));
        assert!(!catalog.is_configured("unconfigured_or"));
        assert!(!catalog.is_local("openrouter/anthropic/claude-sonnet-4.5"));

        let listed = catalog.list_models().await;
        let or = listed.iter().find(|p| p.name == "openrouter").unwrap();
        assert!(or.configured);
        assert!(or.error.is_none());
        assert_eq!(or.models.len(), 3);

        let missing = listed.iter().find(|p| p.name == "unconfigured_or").unwrap();
        assert!(!missing.configured);
        assert!(missing.models.is_empty());
        assert!(missing
            .error
            .as_deref()
            .unwrap_or("")
            .contains("JARVIS_TEST_MISSING_OPENROUTER_KEY"));
    }
}
