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

const OPENROUTER_DEFAULT_BASE_URL: &str = "https://openrouter.ai/api/v1";
const OPENROUTER_DEFAULT_TITLE: &str = "Jarvis";
const OPENROUTER_DEFAULT_REFERER: &str = "https://github.com/jarvis";

pub const CURATED_OPENROUTER_MODELS: &[&str] = &[
    "anthropic/claude-3.5-sonnet",
    "anthropic/claude-sonnet-4.5",
    "deepseek/deepseek-chat-v3-0324",
    "google/gemini-2.5-flash",
    "google/gemini-2.5-pro",
    "meta-llama/llama-3.3-70b-instruct",
    "openai/gpt-4o",
    "openai/gpt-5",
    "qwen/qwen-2.5-72b-instruct",
];

pub struct OpenAi {
    name: String,
    cfg: ProviderConfig,
    http: reqwest::Client,
}

impl OpenAi {
    pub fn new(name: &str, cfg: &ProviderConfig) -> Self {
        Self { name: name.into(), cfg: cfg.clone(), http: client(cfg) }
    }

    fn is_openrouter(&self) -> bool {
        self.name.eq_ignore_ascii_case("openrouter")
            || self
                .cfg
                .base_url
                .as_deref()
                .is_some_and(|u| u.to_ascii_lowercase().contains("openrouter.ai"))
    }

    fn url(&self, path: &str) -> String {
        let default_base = if self.name.eq_ignore_ascii_case("openrouter") {
            OPENROUTER_DEFAULT_BASE_URL
        } else {
            "https://api.openai.com/v1"
        };
        let base = self
            .cfg
            .base_url
            .as_deref()
            .filter(|u| !u.trim().is_empty())
            .unwrap_or(default_base);
        format!("{}{}", base.trim_end_matches('/'), path)
    }

    fn effective_headers(&self) -> BTreeMap<String, String> {
        let mut headers = self.cfg.headers.clone();
        if self.is_openrouter() {
            if !headers.keys().any(|k| k.eq_ignore_ascii_case("HTTP-Referer")) {
                headers.insert("HTTP-Referer".into(), OPENROUTER_DEFAULT_REFERER.into());
            }
            if !headers.keys().any(|k| k.eq_ignore_ascii_case("X-Title")) {
                headers.insert("X-Title".into(), OPENROUTER_DEFAULT_TITLE.into());
            }
        }
        headers
    }

    fn request(&self, builder: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        let mut builder = builder;
        if let Some(key) = self.cfg.resolve_key() {
            builder = builder.bearer_auth(key);
        }
        for (k, v) in self.effective_headers() {
            builder = builder.header(&k, &v);
        }
        builder
    }
}

fn parse_models_response(body: &str) -> Vec<String> {
    let data: Value = serde_json::from_str(body).unwrap_or_default();
    let mut models: Vec<String> = data["data"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|m| m["id"].as_str())
                .map(str::trim)
                .filter(|id| !id.is_empty())
                .map(String::from)
                .collect()
        })
        .unwrap_or_default();
    models.sort();
    models.dedup();
    models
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
        let models = parse_models_response(&body);
        if models.is_empty() && self.is_openrouter() {
            return Ok(CURATED_OPENROUTER_MODELS.iter().map(|s| (*s).to_string()).collect());
        }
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
                    signature: None,
                }).collect();
                if !done.is_empty() { yield Ok(StreamEvent::ToolCalls(done)); }
            }
            yield Ok(StreamEvent::Done(usage));
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    async fn spawn_mock_models_server(body: String) -> (String, tokio::task::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 4096];
            let n = socket.read(&mut buf).await.unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]).to_string();
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = socket.write_all(resp.as_bytes()).await;
            req
        });
        (format!("http://{addr}/v1"), handle)
    }

    #[test]
    fn openrouter_attaches_default_headers_without_overwriting_custom() {
        let cfg = ProviderConfig {
            kind: "openai".into(),
            base_url: Some("https://openrouter.ai/api/v1".into()),
            ..Default::default()
        };
        let p = OpenAi::new("openrouter", &cfg);
        let headers = p.effective_headers();
        assert_eq!(headers.get("X-Title").map(String::as_str), Some("Jarvis"));
        assert_eq!(headers.get("HTTP-Referer").map(String::as_str), Some("https://github.com/jarvis"));

        // Custom case-insensitive headers are preserved instead of duplicated.
        let mut custom = BTreeMap::new();
        custom.insert("x-title".into(), "CustomApp".into());
        custom.insert("http-referer".into(), "https://example.com".into());
        let custom_cfg = ProviderConfig {
            kind: "openai".into(),
            base_url: Some("https://openrouter.ai/api/v1".into()),
            headers: custom,
            ..Default::default()
        };
        let p_custom = OpenAi::new("custom_or", &custom_cfg);
        assert!(p_custom.is_openrouter());
        let h2 = p_custom.effective_headers();
        assert_eq!(h2.len(), 2);
        assert_eq!(h2.get("x-title").map(String::as_str), Some("CustomApp"));
        assert_eq!(h2.get("http-referer").map(String::as_str), Some("https://example.com"));

        // Non-openrouter OpenAI provider does not attach OpenRouter headers.
        let openai = OpenAi::new("openai", &ProviderConfig::default());
        assert!(!openai.is_openrouter());
        assert!(openai.effective_headers().is_empty());
    }

    #[test]
    fn parse_models_response_sorts_dedups_and_skips_empty() {
        let raw = r#"{
            "data": [
                {"id": "openai/gpt-4o"},
                {"id": "anthropic/claude-sonnet-4.5"},
                {"id": "openai/gpt-4o"},
                {"id": "  "},
                {"id": "google/gemini-2.5-pro"}
            ]
        }"#;
        assert_eq!(
            parse_models_response(raw),
            vec![
                "anthropic/claude-sonnet-4.5",
                "google/gemini-2.5-pro",
                "openai/gpt-4o",
            ]
        );
    }

    #[tokio::test]
    async fn openrouter_list_models_sends_headers_and_parses_or_falls_back() {
        let (base_url, req_handle) = spawn_mock_models_server(
            r#"{"data":[{"id":"openai/gpt-4o"},{"id":"anthropic/claude-3.5-sonnet"},{"id":"openai/gpt-4o"}]}"#.into(),
        )
        .await;
        let cfg = ProviderConfig {
            kind: "openai".into(),
            base_url: Some(base_url),
            api_key: Some("test-key".into()),
            ..Default::default()
        };
        let mut provider = OpenAi::new("openrouter", &cfg);
        provider.http = reqwest::Client::builder().no_proxy().build().unwrap();
        let models = provider.list_models().await.unwrap();
        assert_eq!(models, vec!["anthropic/claude-3.5-sonnet", "openai/gpt-4o"]);

        let raw_req = req_handle.await.unwrap().to_ascii_lowercase();
        assert!(raw_req.contains("x-title: jarvis"), "missing X-Title header in {raw_req}");
        assert!(raw_req.contains("http-referer: https://github.com/jarvis"), "missing HTTP-Referer header in {raw_req}");
        assert!(raw_req.contains("authorization: bearer test-key"));

        // Empty /models response falls back to curated OpenRouter models.
        let (empty_url, _) = spawn_mock_models_server(r#"{"data":[]}"#.into()).await;
        let empty_cfg = ProviderConfig {
            kind: "openai".into(),
            base_url: Some(empty_url),
            ..Default::default()
        };
        let mut empty_provider = OpenAi::new("openrouter", &empty_cfg);
        empty_provider.http = reqwest::Client::builder().no_proxy().build().unwrap();
        let fallback_models = empty_provider.list_models().await.unwrap();
        assert!(!fallback_models.is_empty());
        assert!(fallback_models.contains(&"anthropic/claude-sonnet-4.5".to_string()));
    }

    #[tokio::test]
    async fn list_models_uses_configured_models_without_http() {
        let cfg = ProviderConfig {
            kind: "openai".into(),
            models: vec!["google/gemini-2.5-pro".into(), "openai/gpt-4o".into()],
            ..Default::default()
        };
        let provider = OpenAi::new("openrouter", &cfg);
        assert_eq!(
            provider.list_models().await.unwrap(),
            vec!["google/gemini-2.5-pro", "openai/gpt-4o"]
        );
    }
}
