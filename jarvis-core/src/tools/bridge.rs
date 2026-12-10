//! Find a tool when the keyword router finds none, and scripts that call many tools.
//!
//! Local models get a trimmed tool list chosen by keywords. When a request is phrased in a
//! way the keywords miss («علّي الصوت شوي», "crank it up"), the model gets two bridge tools:
//!
//! - `tool_search(query)`: the closest tools by name, description and the bilingual hints
//!   (Arabic normalized, word stems), with their parameters;
//! - `tool_call(name, arguments)`: runs one of them through the same registry, so every
//!   permission rule, confirmation and audit row applies exactly as for a direct call.
//!
//! `run_tool_script` runs one Python script instead of many tool calls: in bubblewrap,
//! with no network, the system read-only and secrets hidden. Its `call()` reaches Jarvis
//! over a private Unix socket, through the normal permission check and audit. Only reading
//! tools run from inside a script; anything that would change something is listed at the
//! end for Jarvis to call itself. At most 50 tool calls and 2 minutes.

use std::collections::HashSet;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

use super::exec::{run, safe_env, sandbox_available, sandbox_wrap, Profile};
use super::hints::TOOL_HINTS;
use super::{arg_str, schema, Later, Registry, Tool};
use crate::permissions::Risk;
use crate::textsim::{normalize_ar, semantic_similarity, tokens, variants};

pub const BRIDGE: [&str; 2] = ["tool_search", "tool_call"];
/// A score this high means at least one hint matched.
pub const STRONG: f64 = 2.0;
/// Never reachable through the bridge: the bridge itself and tools that change Jarvis's rules.
const HIDDEN: [&str; 4] = ["tool_search", "tool_call", "set_permission_mode", "set_incognito"];

/// Everyday and dialect wording the router's hints do not cover (search only).
const SEARCH_HINTS: &[(&str, &[&str])] = &[
    ("set_volume", &["turn it up", "turn it down", "louder", "quieter", "علي الصوت", "وطي", "ارفع الصوت", "خفض الصوت", "صوت اعلى"]),
    ("get_weather", &["rain", "sunny", "cold", "hot", "مطر", "تمطر", "برد", "شوب", "حر"]),
    ("find_files", &["where is", "وين ملف", "وين الملف", "دور على ملف", "لاقي ملف"]),
    ("clipboard_read", &["copied", "paste", "منسوخ", "نسخت", "الحافظه"]),
    ("list_processes", &["running programs", "what is running", "البرامج الشغاله", "شو شغال", "العمليات"]),
    ("kill_process", &["frozen", "not responding", "hung", "force quit", "معلق", "علق", "سكر البرنامج", "اقتل"]),
    ("system_info", &["about this computer", "specs", "معلومات الجهاز", "مواصفات"]),
    ("power", &["shut down", "restart", "reboot", "طفي الجهاز", "اطفي", "اعاده تشغيل"]),
    ("media_control", &["next song", "previous song", "pause", "play", "الاغنيه الجايه", "وقف الاغنيه", "كمل الاغنيه"]),
    ("set_timer", &["remind me", "in 10 minutes", "نبهني", "ذكرني", "منبه"]),
];

fn hints_of(name: &str) -> Vec<&'static str> {
    let find = |table: &[(&str, &'static [&'static str])]| {
        table.iter().find(|(n, _)| *n == name).map_or(&[][..], |(_, h)| *h).to_vec()
    };
    let mut all = find(TOOL_HINTS);
    all.extend(find(SEARCH_HINTS));
    all
}

fn word_set(text: &str) -> HashSet<String> {
    tokens(text).iter().flat_map(|t| variants(t)).map(|v| normalize_ar(&v)).collect()
}

/// The closest tools to `query`, best first: (name, score).
pub fn rank(tools: &[Tool], query: &str, top: usize) -> Vec<(String, f64)> {
    let wanted = word_set(query);
    let phrase = normalize_ar(&query.to_lowercase()).replace('\u{651}', "");
    let mut scored: Vec<(f64, String)> = Vec::new();
    for tool in tools {
        let name = tool.name.as_str();
        if HIDDEN.contains(&name) {
            continue;
        }
        let hints = hints_of(name);
        let hint_words: HashSet<String> = hints.iter().map(|h| normalize_ar(&h.to_lowercase())).collect();
        let hits = hint_words
            .iter()
            .filter(|h| {
                wanted.contains(*h)
                    || (h.contains(' ') && phrase.contains(h.as_str())) // a whole phrase: «علي الصوت»
                    || (h.chars().count() > 3 && wanted.iter().any(|w| w.contains(h.as_str())))
            })
            .count();
        let spaced = name.replace('_', " ");
        let name_hits = wanted.intersection(&word_set(&spaced)).count();
        let text = format!("{spaced} {} {}", tool.description, hints.join(" "));
        let score = 2.0 * hits as f64 + 1.5 * name_hits as f64 + semantic_similarity(query, &text);
        if score > 0.15 {
            scored.push((score, name.to_string()));
        }
    }
    scored.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
    scored.into_iter().take(top).map(|(score, name)| (name, (score * 1000.0).round() / 1000.0)).collect()
}

// -- scripts ---------------------------------------------------------------------------

const MAX_CALLS: usize = 50;
const SCRIPT_TIME: Duration = Duration::from_secs(120);
const MAX_OUTPUT: usize = 20_000;
const MAX_CODE: usize = 20_000;
const NEVER_IN_SCRIPT: [&str; 8] = [
    "run_tool_script", "run_shell", "tool_call", "spawn_agent", "message_agent", "run_council",
    "switch_model", "set_permission_mode",
];

const CLIENT: &str = r#""""Call Jarvis tools from a script: call(name, **arguments) -> text."""
import json, os, socket


def call(name, **arguments):
    s = socket.socket(socket.AF_UNIX)
    s.connect(os.environ["JARVIS_TOOLS"])
    s.sendall((json.dumps({"tool": name, "arguments": arguments}) + "\n").encode())
    data = b""
    while not data.endswith(b"\n"):
        chunk = s.recv(65536)
        if not chunk:
            break
        data += chunk
    s.close()
    return json.loads(data or b'{"output": "error: no answer"}')["output"]
"#;

/// One script's calls: the reading ones run, the changing ones wait in `queued`.
struct ScriptRun {
    registry: Arc<Registry>,
    calls: AtomicUsize,
    queued: Mutex<Vec<Value>>,
}

impl ScriptRun {
    async fn answer(&self, name: &str, arguments: Value) -> String {
        if self.calls.fetch_add(1, Ordering::SeqCst) >= MAX_CALLS {
            return format!("error: more than {MAX_CALLS} tool calls");
        }
        let Some(tool) = self.registry.tool(name).filter(|_| !NEVER_IN_SCRIPT.contains(&name)) else {
            return format!("error: {name} is not available inside a script");
        };
        if !arguments.is_object() {
            return "error: arguments must be keyword arguments".into();
        }
        let assessed = (tool.assess)(&arguments);
        if assessed.blocked {
            return format!("error: refused ({})", assessed.reason);
        }
        if !matches!(assessed.risk, Risk::Read | Risk::Safe) {
            self.queued.lock().unwrap().push(json!({"tool": name, "arguments": arguments}));
            return format!("not done: {name} changes something; it was listed for Jarvis to ask you");
        }
        self.registry.execute(name, arguments).await.output
    }

    async fn serve(self: Arc<Self>, stream: tokio::net::UnixStream) {
        let (read, mut write) = stream.into_split();
        let mut line = String::new();
        let output = match tokio::time::timeout(Duration::from_secs(10), BufReader::new(read).read_line(&mut line)).await {
            Ok(Ok(_)) => match serde_json::from_str::<Value>(if line.trim().is_empty() { "{}" } else { &line }) {
                Ok(request) => {
                    let arguments = if request["arguments"].is_null() { json!({}) } else { request["arguments"].clone() };
                    self.answer(&arg_str(&request, "tool"), arguments).await
                }
                Err(e) => format!("error: {e}"),
            },
            _ => "error: no request".into(),
        };
        let reply = format!("{}\n", json!({"output": output}));
        let _ = write.write_all(reply.as_bytes()).await;
    }
}

pub async fn run_script(registry: Arc<Registry>, code: &str) -> Result<String, String> {
    if !sandbox_available() {
        return Err("bubblewrap (bwrap) is not installed, so scripts cannot run safely".into());
    }
    if code.chars().count() > MAX_CODE {
        return Err(format!("the script is longer than {MAX_CODE} characters"));
    }
    let folder = tempfile::Builder::new().prefix("jarvis-script-").tempdir().map_err(|e| e.to_string())?;
    let work = folder.path().to_path_buf();
    std::fs::write(work.join("jarvis_tools.py"), CLIENT).map_err(|e| e.to_string())?;
    std::fs::write(work.join("script.py"), code).map_err(|e| e.to_string())?;
    let socket = work.join("tools.sock");
    let listener = tokio::net::UnixListener::bind(&socket).map_err(|e| e.to_string())?;
    let script = Arc::new(ScriptRun { registry, calls: AtomicUsize::new(0), queued: Mutex::default() });
    let server = {
        let script = script.clone();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                tokio::spawn(script.clone().serve(stream));
            }
        })
    };
    let launcher = format!(
        "import sys; sys.path.insert(0, {folder:?}); exec(compile(open({file:?}).read(), 'script.py', 'exec'))",
        folder = work.display().to_string(),
        file = work.join("script.py").display().to_string(),
    );
    let command: Vec<String> = ["python3", "-I", "-c", &launcher].iter().map(|s| s.to_string()).collect();
    let argv = sandbox_wrap(&command, Profile::Project, Some(&work), false);
    let env = safe_env(&[("JARVIS_TOOLS", socket.display().to_string()), ("PYTHONDONTWRITEBYTECODE", "1".into())]);
    let out = match argv {
        Ok(argv) => run(&argv, SCRIPT_TIME, Some(&work), None, Some(env)).await,
        Err(e) => {
            server.abort();
            return Err(e);
        }
    };
    server.abort();
    let printed: String = out.stdout.trim().chars().take(MAX_OUTPUT).collect();
    let mut parts = vec![if printed.is_empty() { "(the script printed nothing)".to_string() } else { printed }];
    if out.code != 0 {
        let err = out.stderr.trim();
        let tail: String = err.chars().skip(err.chars().count().saturating_sub(3000)).collect();
        parts.push(format!("exit code {}\n{tail}", out.code));
    }
    let queued = std::mem::take(&mut *script.queued.lock().unwrap());
    if !queued.is_empty() {
        let listing: Vec<String> = queued
            .iter()
            .map(|q| format!("- {} {}", arg_str(q, "tool"), crate::pyjson::dumps(&q["arguments"]).chars().take(300).collect::<String>()))
            .collect();
        parts.push(format!(
            "The script asked for changes that were NOT made (scripts only read). Call these tools \
             yourself if they are still wanted:\n{}",
            listing.join("\n")
        ));
    }
    parts.push(format!("({} tool calls)", script.calls.load(Ordering::SeqCst)));
    Ok(parts.join("\n\n"))
}

/// `scripts`: also `run_tool_script` (on with the same switch as commands: a script is code).
pub fn register(registry: &mut Registry, scripts: bool) {
    let later: Later = registry.later();
    let (search_with, call_with, script_with) = (later.clone(), later.clone(), later);
    registry.add(
        Tool::new("tool_search",
            "Find the right tool for a request when none of your tools fit (ابحث عن أداة). Returns \
             tool names and parameters.",
            schema(json!({"query": {"type": "string", "description": "what the user wants"}}), &["query"]),
            Risk::Read,
            move |a| {
                let later = search_with.clone();
                async move {
                    let query = arg_str(&a, "query").trim().to_string();
                    if query.is_empty() {
                        return Err("query is required".into());
                    }
                    let registry = later.get().ok_or("the tools are not ready")?;
                    let tools = registry.all();
                    let found = rank(&tools, &query, 5);
                    if found.is_empty() {
                        return Ok("no matching tool: answer without one".to_string());
                    }
                    let lines: Vec<String> = found
                        .iter()
                        .filter_map(|(name, _)| tools.iter().find(|t| &t.name == name))
                        .map(|tool| {
                            let params = crate::pyjson::dumps(&tool.parameters["properties"]);
                            format!(
                                "- {}: {}\n  parameters: {}",
                                tool.name,
                                tool.description.chars().take(160).collect::<String>(),
                                params.chars().take(400).collect::<String>()
                            )
                        })
                        .collect();
                    Ok(format!("Call one with tool_call(name, arguments):\n{}", lines.join("\n")))
                }
            })
            .tags(&["meta"]),
    );
    registry.add(
        Tool::new("tool_call", "Call a tool found with tool_search: name and its arguments object.",
            schema(json!({"name": {"type": "string"}, "arguments": {"type": "object"}}), &["name"]),
            Risk::Read, // the tool it calls is checked with its own risk
            move |a| {
                let later = call_with.clone();
                async move {
                    let registry = later.get().ok_or("the tools are not ready")?;
                    let name = arg_str(&a, "name");
                    if HIDDEN.contains(&name.as_str()) || registry.tool(&name).is_none() {
                        return Err(format!("{name:?} is not a tool you can call here; use tool_search"));
                    }
                    let arguments = match &a["arguments"] {
                        Value::Null => json!({}),
                        Value::String(text) => serde_json::from_str(text).map_err(|_| "arguments must be a JSON object")?,
                        other => other.clone(),
                    };
                    if !arguments.is_object() {
                        return Err("arguments must be an object".into());
                    }
                    Ok(registry.execute(&name, arguments).await.for_model()) // every rule applies as usual
                }
            })
            .timeout(None)
            .tags(&["meta"]),
    );
    if !scripts {
        return;
    }
    registry.add(
        Tool::new("run_tool_script",
            "Run a short Python script that calls Jarvis's READ tools many times and prints only the \
             result (instead of many separate tool calls). In the script: `from jarvis_tools import \
             call` then `call('read_file', path='...')` returns the tool's text. No network, read-only \
             system, 50 calls, 2 minutes; tools that change things are not run inside (they are listed \
             for you instead).",
            schema(json!({
                "code": {"type": "string", "description": "Python 3 source"},
                "purpose": {"type": "string"},
            }), &["code"]),
            Risk::Safe,
            move |a| {
                let later = script_with.clone();
                async move {
                    let code = arg_str(&a, "code");
                    if code.trim().is_empty() {
                        return Err("code is required".into());
                    }
                    run_script(later.get().ok_or("the tools are not ready")?, &code).await
                }
            })
            .with_summary(|a| format!("script: {}", arg_str(a, "purpose").chars().take(120).collect::<String>()))
            .untrusted()
            .timeout(Some(SCRIPT_TIME + Duration::from_secs(15)))
            .tags(&["script"]),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tool(name: &str, description: &str) -> Tool {
        Tool::new(name, description, json!({}), Risk::Read, |_| async { Ok(String::new()) })
    }

    #[tokio::test]
    async fn a_script_reads_and_lists_what_would_change() {
        if !sandbox_available() {
            return;
        }
        let permissions = crate::permissions::PermissionManager::new("full", None, 1.0).unwrap();
        let mut registry = Registry::new(permissions, None);
        registry.add(Tool::new("echo_text", "", json!({}), Risk::Read, |a| async move { Ok(format!("got {}", a["text"])) }));
        registry.add(Tool::new("write_file", "", json!({}), Risk::Write, |_| async { Ok("written".to_string()) }));
        let registry = Arc::new(registry);
        let code = "from jarvis_tools import call\nprint(call('echo_text', text='hi'))\nprint(call('write_file', path='/x'))\n";
        let out = run_script(registry, code).await.unwrap();
        assert!(out.starts_with("got \"hi\"\nnot done: write_file changes something"), "{out}");
        assert!(out.contains("- write_file {\"path\": \"/x\"}") && out.ends_with("(2 tool calls)"), "{out}");
    }

    #[test]
    fn finds_tools_by_dialect_words() {
        let tools = vec![
            tool("set_volume", "Set the speaker volume"),
            tool("get_weather", "Weather forecast for a city"),
            tool("tool_call", "bridge"),
        ];
        assert_eq!(rank(&tools, "علّي الصوت شوي", 3)[0].0, "set_volume");
        let rain = rank(&tools, "is it going to rain tomorrow", 3);
        assert_eq!(rain[0].0, "get_weather");
        assert!(rain[0].1 >= STRONG);
        assert!(rank(&tools, "tool call", 3).iter().all(|(n, _)| n != "tool_call"));
    }
}
