//! Jarvis as an MCP server: Claude Code, OpenCode, Antigravity and other agents ask it,
//! search its memory, speak through it. Over stdio (`jarvis mcp-server`) or HTTP (`/mcp`);
//! each call is checked against the caller's scopes (see [`super::clients`]).

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt};

use super::clients::{Caller, McpClients};
use super::link::PROTOCOL;
use crate::agents::council::CouncilRequest;
use crate::assistant::Assistant;
use crate::runtime::Runtime;
use crate::tools::{arg_i64, arg_str};

pub const PROPOSAL_TAG: &str = "mcp-proposal";
const MAX_PROPOSAL_CHARS: usize = 500;
const MAX_SPOKEN: usize = 300;
/// Memory proposals one client may make in an hour.
const PROPOSALS_PER_HOUR: usize = 20;

/// Short, and saying who it comes from, so an agent never speaks as Jarvis.
pub fn spoken_text(text: &str, who: &str) -> String {
    let text: String = text.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(MAX_SPOKEN).collect();
    if text.is_empty() || who == "local" {
        return text;
    }
    format!("{who} يقول: {text}")
}

fn tool(name: &str, description: &str, properties: Value, required: &[&str]) -> Value {
    json!({
        "name": name,
        "description": description,
        "inputSchema": {"type": "object", "properties": properties, "required": required},
    })
}

/// What Jarvis offers over MCP.
pub fn tools() -> Vec<Value> {
    let text = |default: &str| json!({"type": "string", "default": default});
    let number = |default: i64| json!({"type": "integer", "default": default});
    let needed = json!({"type": "string"});
    vec![
        tool("jarvis_ask", "Ask Jarvis a question or delegate a task using its active or specified model.",
             json!({"prompt": needed, "model": text("")}), &["prompt"]),
        tool("jarvis_council", "Run Jarvis's multi-agent Council (workers -> critics -> judge) on a task or project.",
             json!({"task": needed, "mode": text("debate"), "cwd": text(""), "rounds": number(1)}), &["task"]),
        tool("jarvis_speak", "Speak a short message aloud through the user's speakers using Jarvis TTS.",
             json!({"text": needed, "language": text("auto")}), &["text"]),
        tool("jarvis_notify", "Show a desktop notification on the user's Linux screen.",
             json!({"body": needed, "title": text("Jarvis")}), &["body"]),
        tool("jarvis_memory_save", "Propose a fact for Jarvis's long-term memory; the user approves it in Jarvis.",
             json!({"text": needed, "tags": text("")}), &["text"]),
        tool("jarvis_memory_search", "Search Jarvis's long-term facts memory.",
             json!({"query": needed, "limit": number(5)}), &["query"]),
        tool("jarvis_conversations_search", "Search past conversations saved in Jarvis's database.",
             json!({"query": needed, "limit": number(8)}), &["query"]),
        tool("jarvis_list_models", "List configured providers and available models in Jarvis.", json!({}), &[]),
    ]
}

/// The MCP server's own state: who may call, and how often each one proposed a memory.
pub struct JarvisMcp {
    pub clients: McpClients,
    proposals: Mutex<HashMap<String, VecDeque<Instant>>>,
}

impl JarvisMcp {
    pub fn new(data: &std::path::Path) -> Self {
        Self { clients: McpClients::new(data), proposals: Mutex::default() }
    }

    fn may_propose(&self, who: &str) -> bool {
        let mut all = self.proposals.lock().unwrap();
        let times = all.entry(who.to_string()).or_default();
        let now = Instant::now();
        while times.front().is_some_and(|t| now.duration_since(*t) > Duration::from_secs(3600)) {
            times.pop_front();
        }
        if times.len() >= PROPOSALS_PER_HOUR {
            return false;
        }
        times.push_back(now);
        true
    }

    /// Answer one JSON-RPC message (or a batch); None when nothing is to be answered.
    pub async fn handle(&self, runtime: &Arc<Runtime>, caller: &Caller, message: Value) -> Option<Value> {
        if let Value::Array(items) = message {
            let mut answers = vec![];
            for item in items {
                answers.extend(Box::pin(self.handle(runtime, caller, item)).await);
            }
            return (!answers.is_empty()).then_some(Value::Array(answers));
        }
        let id = message.get("id").cloned().filter(|id| !id.is_null())?; // notifications and answers
        let method = message["method"].as_str()?;
        let params = &message["params"];
        let result = match method {
            "initialize" => {
                let asked = params["protocolVersion"].as_str().unwrap_or(PROTOCOL);
                let version = if ["2024-11-05", "2025-03-26", "2025-06-18"].contains(&asked) { asked } else { PROTOCOL };
                Ok(json!({
                    "protocolVersion": version,
                    "capabilities": {"tools": {"listChanged": false}},
                    "serverInfo": {"name": "jarvis", "version": env!("CARGO_PKG_VERSION")},
                }))
            }
            "ping" => Ok(json!({})),
            "tools/list" => Ok(json!({"tools": tools()})),
            "tools/call" => {
                let name = params["name"].as_str().unwrap_or_default();
                let args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
                let answer = match caller.check(name) {
                    Ok(()) => self.call(runtime, caller, name, &args).await,
                    Err(refused) => Err(refused),
                };
                let (text, failed) = match answer {
                    Ok(text) => (text, false),
                    Err(e) => (format!("error: {e}"), true),
                };
                Ok(json!({"content": [{"type": "text", "text": text}], "isError": failed}))
            }
            _ => Err((-32601, format!("method not found: {method}"))),
        };
        Some(match result {
            Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
            Err((code, message)) => json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}}),
        })
    }

    async fn call(&self, runtime: &Arc<Runtime>, caller: &Caller, name: &str, args: &Value) -> Result<String, String> {
        let memory = || runtime.memory.as_ref().ok_or("memory is disabled");
        match name {
            "jarvis_ask" => {
                let model = arg_str(args, "model").trim().to_string();
                let assistant = Assistant::new(
                    runtime.settings.clone(), runtime.catalog.clone(), runtime.bus.clone(), runtime.tools.clone(),
                    runtime.memory.clone(), "mcp", (!model.is_empty()).then_some(model),
                );
                assistant.load_history(None).await;
                assistant.ask(&arg_str(args, "prompt")).await.map_err(|e| e.message)
            }
            "jarvis_council" => {
                let mut request = CouncilRequest::new(&arg_str(args, "task"));
                let mode = arg_str(args, "mode");
                if !mode.is_empty() {
                    request.mode = mode;
                }
                request.cwd = arg_str(args, "cwd").trim().to_string();
                request.rounds = Some(arg_i64(args, "rounds", 1).clamp(1, 3) as u32);
                runtime.council.solve(&request).await.map(|done| done.final_answer)
            }
            "jarvis_speak" => {
                let text = spoken_text(&arg_str(args, "text"), &caller.name);
                if text.is_empty() {
                    return Err("empty text".into());
                }
                let language = arg_str(args, "language");
                let language = (!language.is_empty() && language != "auto").then_some(language.as_str());
                runtime.voice().say(&text, language).await;
                Ok(format!("spoke ({} chars)", text.chars().count()))
            }
            "jarvis_notify" => {
                let title = Some(arg_str(args, "title")).filter(|t| !t.is_empty()).unwrap_or_else(|| "Jarvis".into());
                let argv = ["notify-send", "-a", "Jarvis", &title, &arg_str(args, "body")].map(String::from);
                let done = crate::tools::exec::run(&argv, Duration::from_secs(8), None, None, None).await;
                match done.code {
                    0 => Ok("notification sent".into()),
                    code if done.stderr.trim().is_empty() => Err(code.to_string()),
                    _ => Err(done.stderr.trim().to_string()),
                }
            }
            "jarvis_memory_save" => {
                let text: String = arg_str(args, "text").split_whitespace().collect::<Vec<_>>().join(" ");
                let text: String = text.chars().take(MAX_PROPOSAL_CHARS).collect();
                if text.is_empty() {
                    return Err("empty fact".into());
                }
                if !self.may_propose(&caller.name) {
                    return Err("too many memory proposals, try again later".into());
                }
                // A connected agent may have read a hostile page: what it saves stays in the
                // archive, out of every answer, until the user restores it from the memory map.
                let tags: String = arg_str(args, "tags").trim().chars().take(80).collect();
                let label = [tags.as_str(), PROPOSAL_TAG].into_iter().filter(|t| !t.is_empty()).collect::<Vec<_>>().join(",");
                let source = format!("mcp:{}", caller.name);
                let (id, created) = memory()?.add_fact(&text, &label, &source, "archive").map_err(|e| e.to_string())?;
                let state = if created { "proposed" } else { "already known as" };
                Ok(format!("{state} memory #{id}; it is used once the user accepts it in Jarvis"))
            }
            "jarvis_memory_search" => {
                let limit = arg_i64(args, "limit", 5).clamp(1, 20) as usize;
                let facts = memory()?.search_facts(&arg_str(args, "query"), limit, false).map_err(|e| e.to_string())?;
                if facts.is_empty() {
                    return Ok("no matching facts".into());
                }
                Ok(facts.iter().map(|f| format!("#{} {}", f["id"], f["text"].as_str().unwrap_or_default())).collect::<Vec<_>>().join("\n"))
            }
            "jarvis_conversations_search" => {
                let limit = arg_i64(args, "limit", 8).clamp(1, 25) as usize;
                let turns = memory()?.search_turns(&arg_str(args, "query"), limit).map_err(|e| e.to_string())?;
                if turns.is_empty() {
                    return Ok("no matching conversation turns".into());
                }
                let line = |t: &Value| {
                    let text = |k: &str| t[k].as_str().unwrap_or_default().to_string();
                    let place = Some(text("conversation_id")).filter(|c| !c.is_empty()).unwrap_or_else(|| text("surface"));
                    let when: String = text("created_at").chars().take(16).collect();
                    let said: String = text("content").chars().take(220).collect();
                    format!("[{when} · {place} · {}] {said}", text("role"))
                };
                Ok(turns.iter().map(line).collect::<Vec<_>>().join("\n"))
            }
            "jarvis_list_models" => {
                let listing: serde_json::Map<String, Value> = runtime
                    .catalog
                    .list_models()
                    .await
                    .into_iter()
                    .map(|p| (p.name, json!({"models": p.models.into_iter().take(30).collect::<Vec<_>>(), "error": p.error})))
                    .collect();
                serde_json::to_string_pretty(&listing).map_err(|e| e.to_string())
            }
            _ => Err(format!("unknown tool {name}")),
        }
    }
}

/// `jarvis mcp-server`: one JSON-RPC message per line on stdin, answers on stdout.
/// Calls run side by side, so a long council never holds up a ping.
pub async fn serve_stdio(runtime: Arc<Runtime>, caller: Caller) -> std::io::Result<()> {
    let out = Arc::new(tokio::sync::Mutex::new(tokio::io::stdout()));
    let mut lines = tokio::io::BufReader::new(tokio::io::stdin()).lines();
    let mut calls = tokio::task::JoinSet::new();
    while let Some(line) = lines.next_line().await? {
        let message: Value = match serde_json::from_str(&line) {
            Ok(message) => message,
            Err(_) if line.trim().is_empty() => continue,
            Err(_) => json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32700, "message": "parse error"}}),
        };
        let (runtime, caller, out) = (runtime.clone(), caller.clone(), out.clone());
        calls.spawn(async move {
            let answer = if message.get("error").is_some() && message["id"].is_null() {
                Some(message)
            } else {
                runtime.mcp_server.handle(&runtime, &caller, message).await
            };
            if let Some(answer) = answer {
                let mut out = out.lock().await;
                let _ = out.write_all(format!("{answer}\n").as_bytes()).await;
                let _ = out.flush().await;
            }
        });
    }
    while calls.join_next().await.is_some() {}
    Ok(())
}

/// Ready-to-paste settings for the agents that call Jarvis.
pub fn config_snippets(settings: &crate::config::Settings) -> Value {
    let program = std::env::current_exe().map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|_| "jarvis".into());
    json!({
        "antigravity_and_claude_code": {"mcpServers": {"jarvis": {"command": program, "args": ["mcp-server"]}}},
        "opencode": {"mcp": {"jarvis": {"type": "local", "command": [program, "mcp-server"], "enabled": true}}},
        "http_endpoint": format!("http://{}:{}/mcp", settings.server.host, settings.server.port),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_agent_never_speaks_as_jarvis() {
        assert_eq!(spoken_text("  hello\n world ", "local"), "hello world");
        assert_eq!(spoken_text("done", "claude-code"), "claude-code يقول: done");
        assert_eq!(spoken_text("   ", "claude-code"), "");
        assert_eq!(spoken_text(&"a".repeat(400), "local").len(), MAX_SPOKEN);
    }

    #[test]
    fn every_tool_has_a_scope() {
        for tool in tools() {
            assert!(super::super::clients::scope_for(tool["name"].as_str().unwrap()).is_some(), "{tool}");
        }
    }

    #[test]
    fn proposals_are_limited_per_client() {
        let server = JarvisMcp::new(&std::env::temp_dir());
        assert!((0..PROPOSALS_PER_HOUR).all(|_| server.may_propose("a")));
        assert!(!server.may_propose("a"));
        assert!(server.may_propose("b"));
    }
}
