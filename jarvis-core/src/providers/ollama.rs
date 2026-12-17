//! Ollama `/api/chat` (local or ollama.com), streamed as NDJSON.

use async_trait::async_trait;
use futures::StreamExt;
use serde_json::{json, Value};

use super::{
    client, new_call_id, parse_arguments, sse, EventStream, Message, Provider, ProviderError,
    Request, StreamEvent, ToolCall, Usage,
};
use crate::config::ProviderConfig;

pub struct Ollama {
    name: String,
    cfg: ProviderConfig,
    http: reqwest::Client,
}

fn physical_cores() -> i64 {
    // Count distinct (physical id, core id) pairs; fall back to logical CPUs.
    let text = std::fs::read_to_string("/proc/cpuinfo").unwrap_or_default();
    let mut seen = std::collections::BTreeSet::new();
    let mut phys = String::new();
    for line in text.lines() {
        if let Some(v) = line.strip_prefix("physical id") {
            phys = v.trim_start_matches([' ', '\t', ':']).to_string();
        } else if let Some(v) = line.strip_prefix("core id") {
            seen.insert((phys.clone(), v.trim_start_matches([' ', '\t', ':']).to_string()));
        }
    }
    if seen.is_empty() {
        std::thread::available_parallelism().map(|n| n.get() as i64).unwrap_or(4)
    } else {
        seen.len() as i64
    }
}

/// Ollama's usual window (4096) is smaller than a long answer, whose beginning would be
/// forgotten: such a request says how much room it needs. Short ones keep the usual window,
/// since another size loads the model anew.
fn room_for(request: &Request) -> Option<i64> {
    const LONG_ANSWER: u32 = 4000;
    let answer = request.max_tokens.filter(|most| *most >= LONG_ANSWER)?;
    let asked: usize = request.messages.iter().map(|m| m.content.len()).sum();
    let tokens = asked as i64 / 3 + i64::from(answer);
    Some(((tokens + 4095) / 4096 * 4096).min(16_384))
}

impl Ollama {
    pub fn new(name: &str, cfg: &ProviderConfig) -> Self {
        Self { name: name.into(), cfg: cfg.clone(), http: client(cfg) }
    }

    fn url(&self, path: &str) -> String {
        let base = self.cfg.base_url.as_deref().unwrap_or("http://localhost:11434");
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

    fn options(&self, request: &Request) -> Value {
        let mut options = json!({"temperature": request.temperature});
        if let Some(max) = request.max_tokens {
            options["num_predict"] = json!(max);
        }
        if let Some(threads) = self.cfg.num_thread {
            options["num_thread"] = json!(if threads == 0 { physical_cores() } else { threads });
        }
        if let Some(ctx) = self.cfg.num_ctx.filter(|c| *c > 0).or_else(|| room_for(request)) {
            options["num_ctx"] = json!(ctx);
        }
        options
    }
}

pub fn wire_messages(messages: &[Message]) -> Vec<Value> {
    messages
        .iter()
        .map(|m| {
            let mut item = json!({"role": m.role, "content": m.content});
            if !m.images.is_empty() {
                item["images"] = json!(m.images);
            }
            if !m.tool_calls.is_empty() {
                item["tool_calls"] = json!(m
                    .tool_calls
                    .iter()
                    .map(|c| json!({"function": {"name": c.name, "arguments": c.arguments}}))
                    .collect::<Vec<_>>());
            }
            if m.role == "tool" {
                if let Some(name) = &m.name {
                    item["tool_name"] = json!(name);
                }
            }
            item
        })
        .collect()
}

#[async_trait]
impl Provider for Ollama {
    fn kind(&self) -> &'static str {
        "ollama"
    }
    fn name(&self) -> &str {
        &self.name
    }

    async fn list_models(&self) -> Result<Vec<String>, ProviderError> {
        let url = self.url("/api/tags");
        let resp = self.request(self.http.get(&url)).send().await.map_err(|e| {
            ProviderError::new(&self.name, format!("{}: cannot reach {url} — {e}", self.name))
        })?;
        let status = resp.status().as_u16();
        let body = resp.text().await.unwrap_or_default();
        if status >= 400 {
            return Err(ProviderError::http(&self.name, status, &body));
        }
        let data: Value = serde_json::from_str(&body).unwrap_or_default();
        Ok(data["models"]
            .as_array()
            .map(|a| a.iter().filter_map(|m| m["name"].as_str().map(String::from)).collect())
            .unwrap_or_default())
    }

    fn stream(&self, request: Request) -> EventStream {
        let mut payload = json!({
            "model": request.model,
            "messages": wire_messages(&request.messages),
            "stream": true,
            "options": self.options(&request),
        });
        if !request.tools.is_empty() {
            payload["tools"] = json!(request.tools.iter().map(|t| t.as_openai()).collect::<Vec<_>>());
        }
        if let Some(think) = self.cfg.think {
            payload["think"] = json!(think);
        }
        if let Some(keep) = &self.cfg.keep_alive {
            payload["keep_alive"] = json!(keep);
        }
        let builder = self.request(self.http.post(self.url("/api/chat"))).json(&payload);
        let name = self.name.clone();
        let url = self.url("/api/chat");
        Box::pin(async_stream::stream! {
            let resp = match builder.send().await {
                Ok(r) => r,
                Err(e) => { yield Err(ProviderError::new(&name, format!("{name}: cannot reach {url} — {e}"))); return; }
            };
            let status = resp.status().as_u16();
            if status >= 400 {
                let body = resp.text().await.unwrap_or_default();
                yield Err(ProviderError::http(&name, status, &body));
                return;
            }
            let mut calls: Vec<ToolCall> = vec![];
            let mut usage = Usage::default();
            let lines = sse::lines(resp.bytes_stream());
            futures::pin_mut!(lines);
            while let Some(line) = lines.next().await {
                let line = match line {
                    Ok(l) => l,
                    Err(e) => { yield Err(ProviderError::new(&name, format!("{name}: {e}"))); return; }
                };
                if line.trim().is_empty() { continue; }
                let Ok(chunk) = serde_json::from_str::<Value>(&line) else { continue };
                if let Some(err) = chunk["error"].as_str() {
                    yield Err(ProviderError::new(&name, format!("{name}: {err}")));
                    return;
                }
                let message = &chunk["message"];
                if let Some(text) = message["content"].as_str() {
                    if !text.is_empty() { yield Ok(StreamEvent::Delta(text.to_string())); }
                }
                if let Some(list) = message["tool_calls"].as_array() {
                    for call in list {
                        calls.push(ToolCall {
                            id: call["id"].as_str().map(String::from).unwrap_or_else(new_call_id),
                            name: call["function"]["name"].as_str().unwrap_or("").to_string(),
                            arguments: parse_arguments(&call["function"]["arguments"]),
                            signature: None,
                        });
                    }
                }
                if chunk["done"].as_bool() == Some(true) {
                    usage.input_tokens = chunk["prompt_eval_count"].as_u64().unwrap_or(0);
                    usage.output_tokens = chunk["eval_count"].as_u64().unwrap_or(0);
                    break;
                }
            }
            calls.retain(|c| !c.name.is_empty());
            if !calls.is_empty() { yield Ok(StreamEvent::ToolCalls(calls)); }
            yield Ok(StreamEvent::Done(usage));
        })
    }
}

#[cfg(test)]
mod room_tests {
    use super::*;

    #[test]
    fn only_a_long_answer_asks_for_more_room() {
        let request = |max_tokens, text: &str| Request { max_tokens, messages: vec![Message::user(text)], model: String::new(), tools: vec![], temperature: 0.0 };
        assert_eq!(room_for(&request(Some(800), &"x".repeat(90_000))), None);
        assert_eq!(room_for(&request(None, "x")), None);
        assert_eq!(room_for(&request(Some(8000), &"x".repeat(6000))), Some(12_288));
        assert_eq!(room_for(&request(Some(8000), &"x".repeat(90_000))), Some(16_384));
    }
}
