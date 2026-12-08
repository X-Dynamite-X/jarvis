//! OpenAI-compatible chat completions: OpenAI, OpenRouter, Groq, any `/v1` server.

use std::collections::BTreeMap;

use async_trait::async_trait;
use futures::StreamExt;
use serde_json::{json, Value};

use super::{
    client, new_call_id, parse_arguments, sse, EventStream, Message, Provider, ProviderError,
    Request, StreamEvent, ToolCall, Usage,
};
use crate::config::ProviderConfig;

pub struct OpenAi {
    name: String,
    cfg: ProviderConfig,
    http: reqwest::Client,
}

impl OpenAi {
    pub fn new(name: &str, cfg: &ProviderConfig) -> Self {
        Self { name: name.into(), cfg: cfg.clone(), http: client(cfg) }
    }

    fn url(&self, path: &str) -> String {
        let base = self.cfg.base_url.as_deref().unwrap_or("https://api.openai.com/v1");
        format!("{}{}", base.trim_end_matches('/'), path)
    }

    fn request(&self, builder: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        let mut builder = builder;
        if let Some(key) = self.cfg.resolve_key() {
            builder = builder.bearer_auth(key);
        }
        for (k, v) in &self.cfg.headers {
            builder = builder.header(k, v);
        }
        builder
    }
}

pub fn wire_messages(messages: &[Message]) -> Vec<Value> {
    messages
        .iter()
        .map(|m| {
            let mut item = json!({"role": m.role, "content": m.content});
            if !m.images.is_empty() && m.role == "user" {
                let mut parts = vec![json!({"type": "text", "text": m.content})];
                for image in &m.images {
                    parts.push(json!({"type": "image_url",
                        "image_url": {"url": format!("data:image/png;base64,{image}")}}));
                }
                item["content"] = json!(parts);
            }
            if !m.tool_calls.is_empty() {
                item["tool_calls"] = json!(m
                    .tool_calls
                    .iter()
                    .map(|c| json!({"id": c.id, "type": "function", "function": {
                        "name": c.name, "arguments": c.arguments.to_string()}}))
                    .collect::<Vec<_>>());
                if m.content.is_empty() {
                    item["content"] = Value::Null;
                }
            }
            if let Some(id) = &m.tool_call_id {
                item["tool_call_id"] = json!(id);
            }
            item
        })
        .collect()
}

#[derive(Default)]
struct PartialCall {
    id: String,
    name: String,
    arguments: String,
}

#[async_trait]
impl Provider for OpenAi {
    fn kind(&self) -> &'static str {
        "openai"
    }
    fn name(&self) -> &str {
        &self.name
    }

    async fn list_models(&self) -> Result<Vec<String>, ProviderError> {
        if !self.cfg.models.is_empty() {
            return Ok(self.cfg.models.clone());
        }
        let resp = self
            .request(self.http.get(self.url("/models")))
            .send()
            .await
            .map_err(|e| ProviderError::new(&self.name, format!("{}: {e}", self.name)))?;
        let status = resp.status().as_u16();
        let body = resp.text().await.unwrap_or_default();
        if status >= 400 {
            return Err(ProviderError::http(&self.name, status, &body));
        }
        let data: Value = serde_json::from_str(&body).unwrap_or_default();
        let mut models: Vec<String> = data["data"]
            .as_array()
            .map(|a| a.iter().filter_map(|m| m["id"].as_str().map(String::from)).collect())
            .unwrap_or_default();
        models.sort();
        Ok(models)
    }

    fn stream(&self, request: Request) -> EventStream {
        let mut payload = json!({
            "model": request.model,
            "messages": wire_messages(&request.messages),
            "temperature": request.temperature,
            "stream": true,
            "stream_options": {"include_usage": true},
        });
        if let Some(max) = request.max_tokens {
            payload["max_tokens"] = json!(max);
        }
        if !request.tools.is_empty() {
            payload["tools"] = json!(request.tools.iter().map(|t| t.as_openai()).collect::<Vec<_>>());
        }
        let builder = self.request(self.http.post(self.url("/chat/completions"))).json(&payload);
        let name = self.name.clone();
        Box::pin(async_stream::stream! {
            let resp = match builder.send().await {
                Ok(r) => r,
                Err(e) => { yield Err(ProviderError::new(&name, format!("{name}: {e}"))); return; }
            };
            let status = resp.status().as_u16();
            if status >= 400 {
                let body = resp.text().await.unwrap_or_default();
                yield Err(ProviderError::http(&name, status, &body));
                return;
            }
            let mut calls: BTreeMap<u64, PartialCall> = BTreeMap::new();
            let mut usage = Usage::default();
            let lines = sse::lines(resp.bytes_stream());
            futures::pin_mut!(lines);
            while let Some(line) = lines.next().await {
                let line = match line {
                    Ok(l) => l,
                    Err(e) => { yield Err(ProviderError::new(&name, format!("{name}: {e}"))); return; }
                };
                let Some(data) = sse::data(&line) else { continue };
                if data == "[DONE]" { break; }
                let Ok(chunk) = serde_json::from_str::<Value>(data) else { continue };
                if let Some(err) = chunk.get("error") {
                    yield Err(ProviderError::new(&name, format!("{name}: {}", err["message"].as_str().unwrap_or("error"))));
                    return;
                }
                if let Some(u) = chunk.get("usage").filter(|u| u.is_object()) {
                    usage.input_tokens = u["prompt_tokens"].as_u64().unwrap_or(0);
                    usage.output_tokens = u["completion_tokens"].as_u64().unwrap_or(0);
                    usage.cached_tokens = u["prompt_tokens_details"]["cached_tokens"].as_u64().unwrap_or(0);
                }
                let delta = &chunk["choices"][0]["delta"];
                if let Some(text) = delta["content"].as_str() {
                    if !text.is_empty() { yield Ok(StreamEvent::Delta(text.to_string())); }
                }
                if let Some(parts) = delta["tool_calls"].as_array() {
                    for part in parts {
                        let index = part["index"].as_u64().unwrap_or(calls.len() as u64);
                        let slot = calls.entry(index).or_default();
                        if let Some(id) = part["id"].as_str() { slot.id = id.to_string(); }
                        if let Some(n) = part["function"]["name"].as_str() { slot.name.push_str(n); }
                        if let Some(a) = part["function"]["arguments"].as_str() { slot.arguments.push_str(a); }
                    }
                }
            }
            if !calls.is_empty() {
                let done: Vec<ToolCall> = calls.into_values().filter(|c| !c.name.is_empty()).map(|c| ToolCall {
                    id: if c.id.is_empty() { new_call_id() } else { c.id },
                    name: c.name,
                    arguments: parse_arguments(&Value::String(c.arguments)),
                }).collect();
                if !done.is_empty() { yield Ok(StreamEvent::ToolCalls(done)); }
            }
            yield Ok(StreamEvent::Done(usage));
        })
    }
}
