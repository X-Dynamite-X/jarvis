//! The client side of MCP: JSON-RPC 2.0 to one server, over a program's stdin and stdout,
//! Streamable HTTP, or the older HTTP + SSE. Jarvis only lists tools and calls them, so
//! this is all it speaks: `initialize`, `tools/list`, `tools/call`, and an answer to `ping`.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::{Stream, StreamExt};
use reqwest::header::{HeaderMap, HeaderName, HeaderValue, ACCEPT, CONTENT_TYPE};
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt};
use tokio::sync::oneshot;

use crate::config::{McpServerConfig, McpTransport};
use crate::providers::{sse, ToolSpec};

pub const PROTOCOL: &str = "2025-06-18";
const SESSION: &str = "mcp-session-id";
/// What a tool answers is cut here (in characters).
const MAX_RESULT: usize = 20_000;

type Waiting = Arc<Mutex<HashMap<u64, oneshot::Sender<Value>>>>;

/// The end of a program Jarvis started: it goes, with all it started, when this does.
struct Program {
    pid: u32,
    _child: tokio::process::Child,
}

impl Drop for Program {
    fn drop(&mut self) {
        if self.pid != 0 {
            crate::tools::exec::kill_group(self.pid, libc::SIGKILL);
        }
    }
}

/// Where messages go.
enum Out {
    /// The program runs as long as this does.
    Stdio { stdin: tokio::sync::Mutex<tokio::process::ChildStdin>, _program: Program },
    Http { http: reqwest::Client, url: String, session: Mutex<Option<String>>, version: Mutex<String> },
    Sse { http: reqwest::Client, endpoint: String },
}

impl Out {
    /// Send one message. Streamable HTTP may answer in the same response: those are returned.
    async fn send(&self, message: &Value) -> Result<Vec<Value>, String> {
        match self {
            Out::Stdio { stdin, .. } => {
                let mut line = message.to_string();
                line.push('\n');
                let mut pipe = stdin.lock().await;
                pipe.write_all(line.as_bytes()).await.map_err(|e| format!("the server's input closed: {e}"))?;
                pipe.flush().await.map_err(|e| e.to_string())?;
                Ok(vec![])
            }
            Out::Sse { http, endpoint } => {
                let response = http.post(endpoint).json(message).send().await.map_err(|e| e.to_string())?;
                if !response.status().is_success() {
                    return Err(failed(response).await);
                }
                Ok(vec![])
            }
            Out::Http { http, url, session, version } => {
                let mut request = http
                    .post(url)
                    .header(ACCEPT, "application/json, text/event-stream")
                    .json(message);
                if let Some(id) = session.lock().unwrap().clone() {
                    request = request.header(SESSION, id);
                }
                let version = version.lock().unwrap().clone();
                if !version.is_empty() {
                    request = request.header("mcp-protocol-version", version);
                }
                let response = request.send().await.map_err(|e| e.to_string())?;
                if let Some(id) = response.headers().get(SESSION).and_then(|v| v.to_str().ok()) {
                    *session.lock().unwrap() = Some(id.to_string());
                }
                if response.status() == reqwest::StatusCode::ACCEPTED {
                    return Ok(vec![]);
                }
                if !response.status().is_success() {
                    return Err(failed(response).await);
                }
                let streamed = response
                    .headers()
                    .get(CONTENT_TYPE)
                    .and_then(|v| v.to_str().ok())
                    .is_some_and(|t| t.starts_with("text/event-stream"));
                if streamed {
                    // Read until the answer to this message; the stream may stay open after it.
                    let mut found = vec![];
                    let mut events = Box::pin(events(response.bytes_stream()));
                    while let Some((_, data)) = events.next().await {
                        let Ok(item) = serde_json::from_str::<Value>(&data) else { continue };
                        let answered = message.get("id").is_some_and(|id| answers(&item, id));
                        found.push(item);
                        if answered {
                            break;
                        }
                    }
                    return Ok(found);
                }
                let body = response.text().await.map_err(|e| e.to_string())?;
                if body.trim().is_empty() {
                    return Ok(vec![]);
                }
                let item: Value = serde_json::from_str(&body).map_err(|_| "the server answered something that is not JSON")?;
                Ok(match item {
                    Value::Array(items) => items,
                    one => vec![one],
                })
            }
        }
    }
}

/// `item` is the answer (or a batch holding the answer) to request `id`.
fn answers(item: &Value, id: &Value) -> bool {
    match item {
        Value::Array(items) => items.iter().any(|i| answers(i, id)),
        _ => item.get("method").is_none() && item.get("id") == Some(id),
    }
}

async fn failed(response: reqwest::Response) -> String {
    let status = response.status();
    let body: String = response.text().await.unwrap_or_default().chars().take(300).collect();
    format!("HTTP {status}: {}", body.trim())
}

/// SSE events (`event` name, `data`) from a byte stream.
fn events(
    body: impl Stream<Item = reqwest::Result<bytes::Bytes>> + Send + 'static,
) -> impl Stream<Item = (String, String)> + Send + 'static {
    async_stream::stream! {
        let lines = sse::lines(body);
        futures::pin_mut!(lines);
        let (mut name, mut data) = (String::new(), Vec::<String>::new());
        while let Some(Ok(line)) = lines.next().await {
            if line.is_empty() {
                if !data.is_empty() {
                    yield (std::mem::take(&mut name), data.join("\n"));
                }
                (name, data) = (String::new(), vec![]);
            } else if let Some(value) = line.strip_prefix("event:") {
                name = value.trim().to_string();
            } else if let Some(value) = sse::data(&line) {
                data.push(value.to_string());
            }
        }
        if !data.is_empty() {
            yield (name, data.join("\n"));
        }
    }
}

/// One live connection to an MCP server.
pub struct Session {
    out: Arc<Out>,
    waiting: Waiting,
    next: AtomicU64,
    /// Why the connection ended, once it has.
    ended: Arc<Mutex<Option<String>>>,
    reader: Option<tokio::task::JoinHandle<()>>,
}

impl Drop for Session {
    fn drop(&mut self) {
        if let Some(reader) = &self.reader {
            reader.abort();
        }
    }
}

/// Route one incoming message: an answer to its waiting request, a request from the server
/// (only `ping` is known), or a notification (nothing to do).
fn receive(out: &Arc<Out>, waiting: &Waiting, message: Value) {
    if let Value::Array(items) = message {
        items.into_iter().for_each(|item| receive(out, waiting, item));
        return;
    }
    let id = message.get("id").cloned();
    match (message.get("method").and_then(Value::as_str), id) {
        (Some(method), Some(id)) => {
            let reply = if method == "ping" {
                json!({"jsonrpc": "2.0", "id": id, "result": {}})
            } else {
                json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": "method not found"}})
            };
            let out = out.clone();
            tokio::spawn(async move {
                let _ = out.send(&reply).await;
            });
        }
        (None, Some(id)) => {
            if let Some(sender) = id.as_u64().and_then(|n| waiting.lock().unwrap().remove(&n)) {
                let _ = sender.send(message);
            }
        }
        _ => {}
    }
}

/// Read messages until the stream ends; then nothing more will be answered.
fn start_reader(
    out: &Arc<Out>,
    waiting: &Waiting,
    ended: &Arc<Mutex<Option<String>>>,
    messages: impl Stream<Item = Value> + Send + 'static,
    why: impl std::future::Future<Output = String> + Send + 'static,
) -> tokio::task::JoinHandle<()> {
    let (out, waiting, ended) = (out.clone(), waiting.clone(), ended.clone());
    tokio::spawn(async move {
        futures::pin_mut!(messages);
        while let Some(message) = messages.next().await {
            receive(&out, &waiting, message);
        }
        *ended.lock().unwrap() = Some(why.await);
        waiting.lock().unwrap().clear(); // the requests still waiting learn it at once
    })
}

fn http_client(headers: &std::collections::BTreeMap<String, String>) -> Result<reqwest::Client, String> {
    let mut map = HeaderMap::new();
    for (name, value) in headers {
        let name = HeaderName::from_bytes(name.as_bytes()).map_err(|_| format!("bad header name {name}"))?;
        let value = HeaderValue::from_str(value).map_err(|_| format!("bad value for header {name}"))?;
        map.insert(name, value);
    }
    reqwest::Client::builder()
        .default_headers(map)
        .connect_timeout(Duration::from_secs(15))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|e| e.to_string())
}

impl Session {
    /// Connect and say hello (`initialize`, then `notifications/initialized`).
    pub async fn connect(config: &McpServerConfig) -> Result<Self, String> {
        let waiting: Waiting = Arc::default();
        let ended: Arc<Mutex<Option<String>>> = Arc::default();
        let (out, reader) = match config.transport {
            McpTransport::Stdio => Self::spawn(config, &waiting, &ended)?,
            McpTransport::Http => {
                let out = Out::Http {
                    http: http_client(&config.headers)?,
                    url: config.url.clone(),
                    session: Mutex::new(None),
                    version: Mutex::new(String::new()),
                };
                (Arc::new(out), None)
            }
            McpTransport::Sse => Self::listen(config, &waiting, &ended).await?,
        };
        let session = Self { out, waiting, next: AtomicU64::new(1), ended, reader };
        let hello = json!({
            "protocolVersion": PROTOCOL,
            "capabilities": {},
            "clientInfo": {"name": "jarvis", "version": env!("CARGO_PKG_VERSION")},
        });
        let welcome = session.request("initialize", hello).await?;
        if let Out::Http { version, .. } = session.out.as_ref() {
            *version.lock().unwrap() = welcome["protocolVersion"].as_str().unwrap_or(PROTOCOL).to_string();
        }
        session.notify("notifications/initialized").await?;
        Ok(session)
    }

    /// Start the server program; its output is read as one JSON message per line.
    fn spawn(
        config: &McpServerConfig,
        waiting: &Waiting,
        ended: &Arc<Mutex<Option<String>>>,
    ) -> Result<(Arc<Out>, Option<tokio::task::JoinHandle<()>>), String> {
        let extra: Vec<(&str, String)> = config.env.iter().map(|(k, v)| (k.as_str(), v.clone())).collect();
        let mut child = tokio::process::Command::new(&config.command)
            .args(&config.args)
            .env_clear()
            .envs(crate::tools::exec::safe_env(&extra)) // only what the server's own settings name
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .process_group(0)
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| format!("failed to start {}: {e}", config.command))?;
        let stdin = child.stdin.take().ok_or("no stdin")?;
        let stdout = child.stdout.take().ok_or("no stdout")?;
        let mut err_pipe = child.stderr.take().ok_or("no stderr")?;
        // The last of what it writes to stderr: why it stopped, when it does.
        let stderr = tokio::spawn(async move {
            let (mut kept, mut chunk) = (Vec::<u8>::new(), [0u8; 4096]);
            while let Ok(n @ 1..) = err_pipe.read(&mut chunk).await {
                kept.extend_from_slice(&chunk[..n]);
                if kept.len() > 4096 {
                    kept.drain(..kept.len() - 2048);
                }
            }
            String::from_utf8_lossy(&kept).into_owned()
        });
        let pid = child.id().unwrap_or(0);
        let program = Program { pid, _child: child };
        let out = Arc::new(Out::Stdio { stdin: tokio::sync::Mutex::new(stdin), _program: program });
        let lines = tokio::io::BufReader::new(stdout).lines();
        let messages = futures::stream::unfold(lines, |mut lines| async move {
            loop {
                let line = lines.next_line().await.ok().flatten()?;
                // Some servers print a banner or log lines on stdout: those are passed over.
                if let Ok(message) = serde_json::from_str::<Value>(&line) {
                    return Some((message, lines));
                }
            }
        });
        let why = async move {
            let said = tokio::time::timeout(Duration::from_secs(1), stderr).await.ok().and_then(Result::ok).unwrap_or_default();
            match said.trim().lines().last() {
                Some(line) => format!("the server stopped: {line}"),
                None => "the server stopped".to_string(),
            }
        };
        let reader = start_reader(&out, waiting, ended, messages, why);
        Ok((out, Some(reader)))
    }

    /// The older HTTP + SSE: a stream that first names where to send, then carries the answers.
    async fn listen(
        config: &McpServerConfig,
        waiting: &Waiting,
        ended: &Arc<Mutex<Option<String>>>,
    ) -> Result<(Arc<Out>, Option<tokio::task::JoinHandle<()>>), String> {
        let http = http_client(&config.headers)?;
        let response = http
            .get(&config.url)
            .header(ACCEPT, "text/event-stream")
            .send()
            .await
            .map_err(|e| e.to_string())?;
        if !response.status().is_success() {
            return Err(failed(response).await);
        }
        let mut stream = Box::pin(events(response.bytes_stream()));
        let base = reqwest::Url::parse(&config.url).map_err(|e| e.to_string())?;
        let endpoint = loop {
            let (name, data) = stream.next().await.ok_or("the server closed the stream before naming its endpoint")?;
            if name == "endpoint" {
                break base.join(data.trim()).map_err(|e| e.to_string())?;
            }
        };
        if endpoint.origin() != base.origin() {
            return Err(format!("the server sends elsewhere ({endpoint}): refused"));
        }
        let out = Arc::new(Out::Sse { http, endpoint: endpoint.to_string() });
        let messages = stream.filter_map(|(name, data)| async move {
            (name.is_empty() || name == "message").then(|| serde_json::from_str(&data).ok()).flatten()
        });
        let reader = start_reader(&out, waiting, ended, messages, async { "the server closed the stream".to_string() });
        Ok((out, Some(reader)))
    }

    fn gone(&self) -> String {
        self.ended.lock().unwrap().clone().unwrap_or_else(|| "the connection ended".into())
    }

    /// Send a request and wait for its answer: the `result`, or the error's message.
    pub async fn request(&self, method: &str, params: Value) -> Result<Value, String> {
        if let Some(why) = self.ended.lock().unwrap().clone() {
            return Err(why);
        }
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let (sender, answer) = oneshot::channel();
        self.waiting.lock().unwrap().insert(id, sender);
        let message = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        let replies = self.out.send(&message).await.inspect_err(|_| {
            self.waiting.lock().unwrap().remove(&id);
        })?;
        for reply in replies {
            receive(&self.out, &self.waiting, reply);
        }
        if matches!(self.out.as_ref(), Out::Http { .. }) && self.waiting.lock().unwrap().remove(&id).is_some() {
            return Err("the server sent no answer".into());
        }
        let answer = answer.await.map_err(|_| self.gone())?;
        match answer.get("error") {
            Some(error) => Err(error["message"].as_str().map_or_else(|| error.to_string(), str::to_string)),
            None => Ok(answer["result"].clone()),
        }
    }

    async fn notify(&self, method: &str) -> Result<(), String> {
        let replies = self.out.send(&json!({"jsonrpc": "2.0", "method": method})).await?;
        for reply in replies {
            receive(&self.out, &self.waiting, reply);
        }
        Ok(())
    }

    /// Every tool the server offers (all pages of the list).
    pub async fn list_tools(&self) -> Result<Vec<ToolSpec>, String> {
        let mut tools = vec![];
        let mut cursor: Option<String> = None;
        loop {
            let params = cursor.as_ref().map_or_else(|| json!({}), |c| json!({"cursor": c}));
            let page = self.request("tools/list", params).await?;
            for tool in page["tools"].as_array().into_iter().flatten() {
                let Some(name) = tool["name"].as_str() else { continue };
                let schema = tool.get("inputSchema").filter(|s| s.is_object()).cloned();
                tools.push(ToolSpec {
                    name: name.to_string(),
                    description: tool["description"].as_str().unwrap_or_default().to_string(),
                    parameters: schema.unwrap_or_else(|| json!({"type": "object", "properties": {}})),
                });
            }
            match page["nextCursor"].as_str().filter(|c| !c.is_empty()) {
                Some(next) if cursor.as_deref() != Some(next) => cursor = Some(next.to_string()),
                _ => return Ok(tools),
            }
        }
    }

    /// Call one tool: its answer as text (an answer marked as an error is an error).
    pub async fn call_tool(&self, name: &str, arguments: Value) -> Result<String, String> {
        let result = self.request("tools/call", json!({"name": name, "arguments": arguments})).await?;
        let text = render(&result);
        if result["isError"] == true { Err(text) } else { Ok(text) }
    }

    /// Say goodbye where the protocol has a way to (a Streamable HTTP session).
    pub async fn close(&self) {
        if let Out::Http { http, url, session, .. } = self.out.as_ref() {
            let id = session.lock().unwrap().take();
            if let Some(id) = id {
                let _ = tokio::time::timeout(Duration::from_secs(3), http.delete(url).header(SESSION, id).send()).await;
            }
        }
    }
}

/// A tool's answer as text: its text blocks; else its structured content; else "done".
pub fn render(result: &Value) -> String {
    let parts: Vec<String> = result["content"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|block| match block["text"].as_str() {
            Some(text) if !text.is_empty() => Some(text.to_string()),
            _ => block.get("data").filter(|d| !d.is_null()).map(|_| {
                format!("[{} data omitted]", block["type"].as_str().unwrap_or("data"))
            }),
        })
        .collect();
    let text = if !parts.is_empty() {
        parts.join("\n")
    } else if let Some(structured) = result.get("structuredContent").filter(|s| !s.is_null() && *s != &json!({})) {
        structured.to_string()
    } else {
        return "done".into();
    };
    text.chars().take(MAX_RESULT).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_read_like_jarvis() {
        let blocks = json!({"content": [
            {"type": "text", "text": "one"},
            {"type": "image", "data": "AAAA", "mimeType": "image/png"},
            {"type": "text", "text": ""},
            {"type": "resource", "resource": {"uri": "x"}},
            {"type": "text", "text": "two"},
        ]});
        assert_eq!(render(&blocks), "one\n[image data omitted]\ntwo");
        assert_eq!(render(&json!({"content": [], "structuredContent": {"a": 1}})), r#"{"a":1}"#);
        assert_eq!(render(&json!({"content": []})), "done");
        assert_eq!(render(&json!({"content": [{"type": "text", "text": "x".repeat(30_000)}]})).len(), MAX_RESULT);
    }

    /// A tiny MCP server in a shell script: it answers by line, as a real one does.
    fn script_server(body: &str) -> McpServerConfig {
        McpServerConfig { command: "sh".into(), args: vec!["-c".into(), body.into()], ..Default::default() }
    }

    const ECHO: &str = r#"
        while IFS= read -r line; do
          id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9]*\).*/\1/p')
          case "$line" in
            *'"initialize"'*) echo "{\"jsonrpc\":\"2.0\",\"id\":$id,\"result\":{\"protocolVersion\":\"2025-06-18\",\"capabilities\":{},\"serverInfo\":{\"name\":\"t\",\"version\":\"1\"}}}" ;;
            *'"tools/list"'*) echo 'a log line, not JSON'; echo "{\"jsonrpc\":\"2.0\",\"method\":\"ping\",\"id\":99}"; echo "{\"jsonrpc\":\"2.0\",\"id\":$id,\"result\":{\"tools\":[{\"name\":\"echo\",\"description\":\"says it back\",\"inputSchema\":{\"type\":\"object\"}}]}}" ;;
            *'"tools/call"'*'"boom"'*) echo "{\"jsonrpc\":\"2.0\",\"id\":$id,\"error\":{\"code\":-1,\"message\":\"it broke\"}}" ;;
            *'"tools/call"'*'"quit"'*) echo 'going away' >&2; exit 0 ;;
            *'"tools/call"'*) echo "{\"jsonrpc\":\"2.0\",\"id\":$id,\"result\":{\"content\":[{\"type\":\"text\",\"text\":\"hi\"}]}}" ;;
          esac
        done"#;

    #[tokio::test]
    async fn a_program_server_lists_and_answers() {
        let session = Session::connect(&script_server(ECHO)).await.unwrap();
        let tools = session.list_tools().await.unwrap();
        assert_eq!(tools.len(), 1);
        assert_eq!((tools[0].name.as_str(), tools[0].description.as_str()), ("echo", "says it back"));
        assert_eq!(session.call_tool("echo", json!({"text": "x"})).await.unwrap(), "hi");
        assert_eq!(session.call_tool("boom", json!({})).await.unwrap_err(), "it broke");
        let err = session.call_tool("quit", json!({})).await.unwrap_err();
        assert_eq!(err, "the server stopped: going away");
        assert!(session.call_tool("echo", json!({})).await.unwrap_err().contains("stopped"));
    }

    #[tokio::test]
    async fn a_missing_program_says_so() {
        let config = McpServerConfig { command: "/no/such/server".into(), ..Default::default() };
        assert!(Session::connect(&config).await.err().unwrap().starts_with("failed to start /no/such/server"));
    }

    /// What a test server answers to one request.
    fn answer(request: &Value) -> Option<Value> {
        let id = request.get("id")?.clone();
        let result = match request["method"].as_str()? {
            "initialize" => json!({"protocolVersion": "2025-03-26", "capabilities": {}}),
            "tools/list" if request["params"]["cursor"].is_null() => json!({"tools": [{"name": "a"}], "nextCursor": "2"}),
            "tools/list" => json!({"tools": [{"name": "b", "description": "second page"}]}),
            _ => json!({"content": [{"type": "text", "text": format!("called with {}", request["params"]["arguments"])}]}),
        };
        Some(json!({"jsonrpc": "2.0", "id": id, "result": result}))
    }

    /// A server on a free local port: `/sse` + `/messages` (the older transport) and
    /// `/mcp` (Streamable HTTP that answers as an event stream and checks its session).
    async fn http_server() -> String {
        use axum::response::sse::{Event, Sse};
        use axum::routing::{get, post};
        let (sender, receiver) = tokio::sync::mpsc::unbounded_channel::<Value>();
        let receiver = Arc::new(tokio::sync::Mutex::new(Some(receiver)));
        let app = axum::Router::new()
            .route("/sse", get(move || {
                let receiver = receiver.clone();
                async move {
                    let mut receiver = receiver.lock().await.take().expect("one listener");
                    let stream = async_stream::stream! {
                        yield Ok::<_, std::convert::Infallible>(Event::default().event("endpoint").data("/messages?session=1"));
                        while let Some(message) = receiver.recv().await {
                            yield Ok(Event::default().event("message").data(message.to_string()));
                        }
                    };
                    Sse::new(stream)
                }
            }))
            .route("/messages", post(move |axum::Json(request): axum::Json<Value>| {
                let sender = sender.clone();
                async move {
                    if let Some(reply) = answer(&request) {
                        let _ = sender.send(reply);
                    }
                    axum::http::StatusCode::ACCEPTED
                }
            }))
            .route("/mcp", post(|headers: axum::http::HeaderMap, axum::Json(request): axum::Json<Value>| async move {
                use axum::response::IntoResponse;
                let initializing = request["method"] == "initialize";
                if !initializing && headers.get(SESSION).is_none_or(|s| s != "abc") {
                    return axum::http::StatusCode::BAD_REQUEST.into_response();
                }
                let Some(reply) = answer(&request) else { return axum::http::StatusCode::ACCEPTED.into_response() };
                let body = format!("event: message\ndata: {{\"jsonrpc\":\"2.0\",\"method\":\"notifications/message\"}}\n\nevent: message\ndata: {reply}\n\n");
                ([(CONTENT_TYPE, "text/event-stream"), (HeaderName::from_static(SESSION), "abc")], body).into_response()
            }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        format!("http://{address}")
    }

    #[tokio::test]
    async fn both_web_transports_list_and_call() {
        let base = http_server().await;
        for (transport, path) in [(McpTransport::Sse, "/sse"), (McpTransport::Http, "/mcp")] {
            let config = McpServerConfig { transport, url: format!("{base}{path}"), ..Default::default() };
            let session = Session::connect(&config).await.unwrap_or_else(|e| panic!("{path}: {e}"));
            let names: Vec<String> = session.list_tools().await.unwrap().into_iter().map(|t| t.name).collect();
            assert_eq!(names, ["a", "b"], "{path}: both pages are read");
            assert_eq!(session.call_tool("a", json!({"x": 1})).await.unwrap(), r#"called with {"x":1}"#, "{path}");
            session.close().await;
        }
    }

    #[tokio::test]
    async fn streamed_answers_are_found() {
        let body = "event: message\ndata: {\"jsonrpc\":\"2.0\",\"method\":\"notifications/progress\"}\n\n\
                    data: {\"jsonrpc\":\"2.0\",\n\
                    data:  \"id\":1,\"result\":{}}\n\n";
        let stream = futures::stream::iter([Ok(bytes::Bytes::from(body))]);
        let found: Vec<(String, String)> = events(stream).collect().await;
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].0, "message");
        let answer: Value = serde_json::from_str(&found[1].1).unwrap();
        assert!(answers(&answer, &json!(1)) && !answers(&answer, &json!(2)));
        assert!(answers(&json!([{"id": 3, "result": {}}]), &json!(3)));
        assert!(!answers(&json!({"id": 1, "method": "ping"}), &json!(1)));
    }
}
