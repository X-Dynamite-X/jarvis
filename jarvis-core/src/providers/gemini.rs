//! Google Gemini `streamGenerateContent` (SSE).

use async_trait::async_trait;
use futures::StreamExt;
use serde_json::{json, Value};

use super::{
    client, new_call_id, split_system, sse, EventStream, Message, Provider, ProviderError, Request,
    StreamEvent, ToolCall, Usage,
};
use crate::config::ProviderConfig;

pub struct Gemini {
    name: String,
    cfg: ProviderConfig,
    http: reqwest::Client,
}

impl Gemini {
    pub fn new(name: &str, cfg: &ProviderConfig) -> Self {
        Self { name: name.into(), cfg: cfg.clone(), http: client(cfg) }
    }

    fn url(&self, path: &str) -> String {
        let base = self
            .cfg
            .base_url
            .as_deref()
            .unwrap_or("https://generativelanguage.googleapis.com/v1beta");
        format!("{}{}", base.trim_end_matches('/'), path)
    }

    fn request(&self, builder: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        let mut builder = builder;
        if let Some(key) = self.cfg.resolve_key() {
            builder = builder.header("x-goog-api-key", key);
        }
        for (k, v) in &self.cfg.headers {
            builder = builder.header(k, v);
        }
        builder
    }
}

/// Stands in for the signature of a call another model made: Gemini refuses one without any.
const FOREIGN_CALL: &str = "context_engineering_is_the_way_to_go";

pub fn wire_contents(messages: &[Message]) -> Vec<Value> {
    let mut out: Vec<Value> = vec![];
    for m in messages {
        let (role, parts): (&str, Vec<Value>) = match m.role.as_str() {
            "assistant" => {
                let mut parts = vec![];
                if !m.content.is_empty() {
                    parts.push(json!({"text": m.content}));
                }
                for (i, c) in m.tool_calls.iter().enumerate() {
                    let mut part = json!({"functionCall": {"name": c.name, "args": c.arguments}});
                    // Of calls made together only the first is signed.
                    if let Some(signature) = c.signature.as_deref().or((i == 0).then_some(FOREIGN_CALL)) {
                        part["thoughtSignature"] = json!(signature);
                    }
                    parts.push(part);
                }
                ("model", parts)
            }
            "tool" => (
                "user",
                vec![json!({"functionResponse": {
                    "name": m.name.clone().unwrap_or_default(),
                    "response": {"content": m.content}}})],
            ),
            _ => {
                let mut parts: Vec<Value> = m
                    .images
                    .iter()
                    .map(|i| json!({"inlineData": {"mimeType": "image/png", "data": i}}))
                    .collect();
                parts.push(json!({"text": m.content}));
                ("user", parts)
            }
        };
        if parts.is_empty() {
            continue;
        }
        match out.last_mut() {
            Some(last) if last["role"] == role => {
                if let Some(list) = last["parts"].as_array_mut() {
                    list.extend(parts);
                }
            }
            _ => out.push(json!({"role": role, "parts": parts})),
        }
    }
    out
}

#[async_trait]
impl Provider for Gemini {
    fn kind(&self) -> &'static str {
        "gemini"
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
        Ok(data["models"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter(|m| {
                        m["supportedGenerationMethods"]
                            .as_array()
                            .is_some_and(|l| l.iter().any(|x| x == "generateContent"))
                    })
                    .filter_map(|m| m["name"].as_str().map(|n| n.trim_start_matches("models/").to_string()))
                    .collect()
            })
            .unwrap_or_default())
    }

    fn stream(&self, request: Request) -> EventStream {
        let (system, rest) = split_system(&request.messages);
        let mut payload = json!({
            "contents": wire_contents(&rest),
            "generationConfig": {"temperature": request.temperature},
        });
        if let Some(max) = request.max_tokens {
            payload["generationConfig"]["maxOutputTokens"] = json!(max);
        }
        if !system.is_empty() {
            payload["systemInstruction"] = json!({"parts": [{"text": system}]});
        }
        if !request.tools.is_empty() {
            payload["tools"] = json!([{"functionDeclarations":
                request.tools.iter().map(|t| t.as_gemini()).collect::<Vec<_>>()}]);
        }
        let url = self.url(&format!("/models/{}:streamGenerateContent?alt=sse", request.model));
        let builder = self.request(self.http.post(url)).json(&payload);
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
            let mut calls = vec![];
            let mut usage = Usage::default();
            let lines = sse::lines(resp.bytes_stream());
            futures::pin_mut!(lines);
            while let Some(line) = lines.next().await {
                let line = match line {
                    Ok(l) => l,
                    Err(e) => { yield Err(ProviderError::new(&name, format!("{name}: {e}"))); return; }
                };
                let Some(data) = sse::data(&line) else { continue };
                let Ok(chunk) = serde_json::from_str::<Value>(data) else { continue };
                if let Some(u) = chunk.get("usageMetadata") {
                    usage.input_tokens = u["promptTokenCount"].as_u64().unwrap_or(0);
                    usage.output_tokens = u["candidatesTokenCount"].as_u64().unwrap_or(0);
                    usage.cached_tokens = u["cachedContentTokenCount"].as_u64().unwrap_or(0);
                }
                for part in chunk["candidates"][0]["content"]["parts"].as_array().cloned().unwrap_or_default() {
                    if let Some(text) = part["text"].as_str() {
                        if !text.is_empty() { yield Ok(StreamEvent::Delta(text.to_string())); }
                    }
                    if let Some(call) = part.get("functionCall") {
                        calls.push(ToolCall {
                            id: new_call_id(),
                            name: call["name"].as_str().unwrap_or("").to_string(),
                            arguments: if call["args"].is_object() { call["args"].clone() } else { json!({}) },
                            signature: part["thoughtSignature"].as_str().map(str::to_string),
                        });
                    }
                }
            }
            if !calls.is_empty() { yield Ok(StreamEvent::ToolCalls(calls)); }
            yield Ok(StreamEvent::Done(usage));
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calls_go_back_with_their_signature() {
        let call = |name: &str, signature: Option<&str>| ToolCall {
            id: name.into(), name: name.into(), arguments: json!({}), signature: signature.map(String::from),
        };
        let mut signed = Message::assistant("");
        signed.tool_calls = vec![call("a", Some("sealed")), call("b", None)];
        let mut foreign = Message::assistant("");
        foreign.tool_calls = vec![call("c", None), call("d", None)];
        let wire = wire_contents(&[signed, Message::user("next"), foreign]);
        assert_eq!(wire[0]["parts"][0]["thoughtSignature"], "sealed");
        assert!(wire[0]["parts"][1]["thoughtSignature"].is_null());
        assert_eq!(wire[2]["parts"][0]["thoughtSignature"], FOREIGN_CALL);
        assert!(wire[2]["parts"][1]["thoughtSignature"].is_null());
    }
}
