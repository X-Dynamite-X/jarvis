//! Anthropic Messages API, streamed, with prompt caching of the unchanged start.

use std::collections::BTreeMap;

use async_trait::async_trait;
use futures::StreamExt;
use serde_json::{json, Value};

use super::{
    client, parse_arguments, split_system, sse, EventStream, Message, Provider, ProviderError,
    Request, StreamEvent, ToolCall, Usage,
};
use crate::config::ProviderConfig;

const VERSION: &str = "2023-06-01";

pub struct Anthropic {
    name: String,
    cfg: ProviderConfig,
    http: reqwest::Client,
}

impl Anthropic {
    pub fn new(name: &str, cfg: &ProviderConfig) -> Self {
        Self { name: name.into(), cfg: cfg.clone(), http: client(cfg) }
    }

    fn url(&self, path: &str) -> String {
        let base = self.cfg.base_url.as_deref().unwrap_or("https://api.anthropic.com");
        format!("{}{}", base.trim_end_matches('/'), path)
    }

    fn request(&self, builder: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        let mut builder = builder.header("anthropic-version", VERSION);
        if let Some(key) = self.cfg.resolve_key() {
            builder = builder.header("x-api-key", key);
        }
        for (k, v) in &self.cfg.headers {
            builder = builder.header(k, v);
        }
        builder
    }
}

/// Anthropic wants alternating turns; tool results go back as user content blocks.
pub fn wire_messages(messages: &[Message]) -> Vec<Value> {
    let mut out: Vec<Value> = vec![];
    for m in messages {
        let (role, block): (&str, Vec<Value>) = match m.role.as_str() {
            "tool" => (
                "user",
                vec![json!({"type": "tool_result",
                    "tool_use_id": m.tool_call_id.clone().unwrap_or_default(),
                    "content": m.content})],
            ),
            "assistant" => {
                let mut blocks = vec![];
                if !m.content.is_empty() {
                    blocks.push(json!({"type": "text", "text": m.content}));
                }
                for c in &m.tool_calls {
                    blocks.push(json!({"type": "tool_use", "id": c.id, "name": c.name,
                        "input": if c.arguments.is_object() { c.arguments.clone() } else { json!({}) }}));
                }
                ("assistant", blocks)
            }
            _ => {
                let mut blocks = vec![];
                for image in &m.images {
                    blocks.push(json!({"type": "image", "source": {"type": "base64",
                        "media_type": "image/png", "data": image}}));
                }
                blocks.push(json!({"type": "text", "text": m.content}));
                ("user", blocks)
            }
        };
        if block.is_empty() {
            continue;
        }
        match out.last_mut() {
            Some(last) if last["role"] == role => {
                if let Some(list) = last["content"].as_array_mut() {
                    list.extend(block);
                }
            }
            _ => out.push(json!({"role": role, "content": block})),
        }
    }
    out
}

/// Mark the system prompt, the tools and the last message as cacheable.
fn add_cache_marks(payload: &mut Value) {
    let mark = json!({"type": "ephemeral"});
    if let Some(system) = payload["system"].as_str().map(String::from) {
        payload["system"] = json!([{"type": "text", "text": system, "cache_control": mark}]);
    }
    if let Some(tools) = payload["tools"].as_array_mut() {
        if let Some(last) = tools.last_mut() {
            last["cache_control"] = mark.clone();
        }
    }
    if let Some(messages) = payload["messages"].as_array_mut() {
        if let Some(last) = messages.last_mut() {
            if let Some(blocks) = last["content"].as_array_mut() {
                if let Some(block) = blocks.last_mut() {
                    block["cache_control"] = mark;
                }
            }
        }
    }
}

#[async_trait]
impl Provider for Anthropic {
    fn kind(&self) -> &'static str {
        "anthropic"
    }
    fn name(&self) -> &str {
        &self.name
    }

    async fn list_models(&self) -> Result<Vec<String>, ProviderError> {
        if !self.cfg.models.is_empty() {
            return Ok(self.cfg.models.clone());
        }
        let resp = self
            .request(self.http.get(self.url("/v1/models")))
            .send()
            .await
            .map_err(|e| ProviderError::new(&self.name, format!("{}: {e}", self.name)))?;
        let status = resp.status().as_u16();
        let body = resp.text().await.unwrap_or_default();
        if status >= 400 {
            return Err(ProviderError::http(&self.name, status, &body));
        }
        let data: Value = serde_json::from_str(&body).unwrap_or_default();
        Ok(data["data"]
            .as_array()
            .map(|a| a.iter().filter_map(|m| m["id"].as_str().map(String::from)).collect())
            .unwrap_or_default())
    }

    fn stream(&self, request: Request) -> EventStream {
        let (system, rest) = split_system(&request.messages);
        let mut payload = json!({
            "model": request.model,
            "messages": wire_messages(&rest),
            "max_tokens": request.max_tokens.unwrap_or(4096),
            "temperature": request.temperature,
            "stream": true,
        });
        if !system.is_empty() {
            payload["system"] = json!(system);
        }
        if !request.tools.is_empty() {
            payload["tools"] = json!(request.tools.iter().map(|t| t.as_anthropic()).collect::<Vec<_>>());
        }
        if self.cfg.prompt_cache {
            add_cache_marks(&mut payload);
        }
        let builder = self.request(self.http.post(self.url("/v1/messages"))).json(&payload);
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
            // index → (id, name, partial JSON)
            let mut calls: BTreeMap<u64, (String, String, String)> = BTreeMap::new();
            let mut usage = Usage::default();
            let lines = sse::lines(resp.bytes_stream());
            futures::pin_mut!(lines);
            while let Some(line) = lines.next().await {
                let line = match line {
                    Ok(l) => l,
                    Err(e) => { yield Err(ProviderError::new(&name, format!("{name}: {e}"))); return; }
                };
                let Some(data) = sse::data(&line) else { continue };
                let Ok(event) = serde_json::from_str::<Value>(data) else { continue };
                match event["type"].as_str().unwrap_or("") {
                    "message_start" => {
                        let u = &event["message"]["usage"];
                        usage.input_tokens = u["input_tokens"].as_u64().unwrap_or(0)
                            + u["cache_read_input_tokens"].as_u64().unwrap_or(0)
                            + u["cache_creation_input_tokens"].as_u64().unwrap_or(0);
                        usage.cached_tokens = u["cache_read_input_tokens"].as_u64().unwrap_or(0);
                    }
                    "content_block_start" => {
                        let block = &event["content_block"];
                        if block["type"] == "tool_use" {
                            calls.insert(event["index"].as_u64().unwrap_or(0), (
                                block["id"].as_str().unwrap_or("").to_string(),
                                block["name"].as_str().unwrap_or("").to_string(),
                                String::new(),
                            ));
                        }
                    }
                    "content_block_delta" => {
                        let delta = &event["delta"];
                        match delta["type"].as_str() {
                            Some("text_delta") => {
                                if let Some(text) = delta["text"].as_str() {
                                    yield Ok(StreamEvent::Delta(text.to_string()));
                                }
                            }
                            Some("input_json_delta") => {
                                if let Some(slot) = calls.get_mut(&event["index"].as_u64().unwrap_or(0)) {
                                    slot.2.push_str(delta["partial_json"].as_str().unwrap_or(""));
                                }
                            }
                            _ => {}
                        }
                    }
                    "message_delta" => {
                        usage.output_tokens = event["usage"]["output_tokens"].as_u64().unwrap_or(usage.output_tokens);
                    }
                    "error" => {
                        yield Err(ProviderError::new(&name, format!("{name}: {}",
                            event["error"]["message"].as_str().unwrap_or("error"))));
                        return;
                    }
                    "message_stop" => break,
                    _ => {}
                }
            }
            if !calls.is_empty() {
                let done: Vec<ToolCall> = calls.into_values().map(|(id, name, json)| ToolCall {
                    id, name, arguments: parse_arguments(&Value::String(json)), signature: None,
                }).collect();
                yield Ok(StreamEvent::ToolCalls(done));
            }
            yield Ok(StreamEvent::Done(usage));
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tool_turns_are_merged() {
        let call = ToolCall { id: "t1".into(), name: "x".into(), arguments: json!({"a": 1}), signature: None };
        let mut assistant = Message::assistant("");
        assistant.tool_calls = vec![call.clone()];
        let wire = wire_messages(&[Message::user("hi"), assistant, Message::tool(&call, "ok"), Message::user("next")]);
        assert_eq!(wire.len(), 3);
        assert_eq!(wire[1]["content"][0]["type"], "tool_use");
        assert_eq!(wire[2]["content"][0]["type"], "tool_result");
        assert_eq!(wire[2]["content"][1]["text"], "next");
    }
}
