//! External coding agents (Claude Code, Codex, OpenCode, Antigravity): the one table that
//! knows them, how to read the JSON events they stream, and the tools that hand them a task.
//!
//! The same readers serve the `cli` model provider (chatting with an agent as a model) and
//! the `*_run` tools (delegating a whole task), so both understand an agent the same way.
//! Prompts always go in on stdin: as an argument, anyone on the machine sees them in `ps`.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::config::{ConnectorsConfig, Settings};
use crate::events::EventBus;
use crate::permissions::Risk;
use crate::tools::exec::{self, Lines};
use crate::tools::paths::resolve_path;
use crate::tools::{arg_bool, arg_str, schema, Assessment, Registry, Tool};

const MAX_OUTPUT: usize = 24_000;
const PROGRESS_INTERVAL: Duration = Duration::from_millis(600);
const HEARTBEAT: Duration = Duration::from_secs(15);

/// What one line of an agent's output said.
#[derive(Debug, Default, PartialEq)]
pub struct Read {
    /// A piece of the answer, as it streams.
    pub text: Option<String>,
    /// The whole answer, sent once at the end.
    pub result: Option<String>,
    pub error: Option<String>,
    /// A short note for the live progress line.
    pub progress: Option<String>,
}

pub struct Agent {
    pub name: &'static str,
    pub label: &'static str,
    pub binaries: &'static [&'static str],
    /// Other names people type or say.
    pub aliases: &'static [&'static str],
    /// The tool that delegates a task to it.
    pub run_tool: &'static str,
    default_mode: &'static str,
    /// Between two streamed pieces of text.
    joiner: &'static str,
    read: fn(&Value) -> Read,
    install_hint: &'static str,
}

pub const AGENTS: &[Agent] = &[
    Agent {
        name: "agy", label: "Antigravity", binaries: &["agy", "antigravity"],
        aliases: &["antigravity", "أنتيجرافيتي", "انتيجرافيتي"], run_tool: "antigravity_run",
        default_mode: "", joiner: "", read: read_agy,
        install_hint: "install Antigravity CLI (`agy`) and ensure it is on PATH",
    },
    Agent {
        name: "claude", label: "Claude Code", binaries: &["claude"],
        aliases: &["claude code", "claude-code", "كلود", "كلود كود"], run_tool: "claude_code_run",
        default_mode: "default", joiner: "\n", read: read_claude,
        install_hint: "install Claude Code CLI (`claude` from https://claude.com/claude-code)",
    },
    Agent {
        name: "codex", label: "Codex", binaries: &["codex"], aliases: &["openai codex", "كوديكس"],
        run_tool: "codex_run", default_mode: "read-only", joiner: "\n", read: read_codex,
        install_hint: "install OpenAI Codex CLI (`npm i -g @openai/codex`)",
    },
    Agent {
        name: "opencode", label: "OpenCode", binaries: &["opencode"],
        aliases: &["open code", "أوبن كود", "اوبن كود"], run_tool: "opencode_run",
        default_mode: "", joiner: "\n", read: read_opencode,
        install_hint: "install OpenCode CLI (`opencode` from https://opencode.ai)",
    },
];

/// The agent a name or alias means: "كلود" → claude.
pub fn agent_for(word: &str) -> Option<&'static Agent> {
    let key = word.trim().to_lowercase();
    AGENTS.iter().find(|a| {
        a.name == key || a.binaries.iter().chain(a.aliases).any(|w| w.to_lowercase() == key)
    })
}

impl Agent {
    /// Its program on PATH.
    pub fn binary(&self) -> Option<PathBuf> {
        self.binaries.iter().find_map(|b| exec::which(b))
    }

    pub fn missing(&self) -> String {
        format!("{} is not installed ({})", self.label, self.install_hint)
    }

    pub fn read_line(&self, line: &str) -> Read {
        json_line(line).map(|event| (self.read)(&event)).unwrap_or_default()
    }

    pub fn joiner(&self) -> &'static str {
        self.joiner
    }

    /// The command that runs one prompt (sent on stdin, see `stdin`). `extra` flags go
    /// before the trailing ones that say where the prompt comes from.
    pub fn command(&self, exe: &Path, model: &str, mode: &str, cwd: &str, extra: &[String]) -> Vec<String> {
        let mode = if mode.is_empty() { self.default_mode } else { mode };
        let mut cmd: Vec<String> = vec![exe.to_string_lossy().into()];
        let mut push = |items: &[&str]| cmd.extend(items.iter().map(|s| s.to_string()));
        match self.name {
            "agy" => {
                push(&["--output-format", "stream-json"]);
                if !mode.is_empty() {
                    push(&["--mode", mode]);
                }
            }
            "claude" => push(&["-p", "--output-format", "stream-json", "--verbose", "--permission-mode", mode]),
            "codex" => push(&["exec", "--json", "--skip-git-repo-check", "-C", cwd, "--sandbox", mode]),
            _ => push(&["run", "--format", "json"]),
        }
        if !model.is_empty() {
            cmd.extend(["--model".to_string(), model.to_string()]);
        }
        cmd.extend(extra.iter().cloned());
        match self.name {
            // `-p=` with nothing attached keeps `-p` from taking the next flag as its prompt.
            "agy" => cmd.extend(["--input-format", "stream-json", "-p="].map(String::from)),
            "codex" => cmd.push("-".into()),
            _ => {}
        }
        cmd
    }

    /// The prompt as the agent reads it on stdin.
    pub fn stdin(&self, prompt: &str) -> String {
        if self.name == "agy" {
            format!("{}\n", json!({"event": "user", "message": {"content": prompt}}))
        } else {
            prompt.to_string()
        }
    }
}

// -- reading the streams ---------------------------------------------------------------

fn json_line(line: &str) -> Option<Value> {
    let line = line.trim();
    if !line.starts_with('{') {
        return None;
    }
    serde_json::from_str::<Value>(line).ok().filter(Value::is_object)
}

fn text(value: &Value) -> Option<String> {
    match value {
        Value::String(s) if !s.is_empty() => Some(s.clone()),
        _ => None,
    }
}

fn snippet(raw: &str, limit: usize) -> String {
    let clean = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    let cut: String = clean.chars().take(limit).collect();
    if clean.chars().count() > limit { format!("{cut}…") } else { cut }
}

/// An error field that is either text or `{"message": …}`.
fn error_text(error: &Value, fallback: &Value) -> Option<String> {
    let detail = if error.is_object() { &error["message"] } else if error.is_null() || error == "" { fallback } else { error };
    match detail {
        Value::Null => None,
        Value::String(s) if s.is_empty() => None,
        Value::String(s) => Some(s.clone()),
        other => Some(other.to_string()),
    }
}

fn unique_join(items: impl IntoIterator<Item = String>) -> String {
    let mut seen: Vec<String> = vec![];
    for item in items {
        if !seen.contains(&item) {
            seen.push(item);
        }
    }
    seen.join("; ")
}

fn read_claude(event: &Value) -> Read {
    let mut read = Read::default();
    match event["type"].as_str().unwrap_or("") {
        "assistant" => {
            let blocks = event["message"]["content"].as_array().cloned().unwrap_or_default();
            let texts: Vec<String> =
                blocks.iter().filter(|b| b["type"] == "text").filter_map(|b| text(&b["text"])).collect();
            read.progress = blocks.iter().find_map(|b| match b["type"].as_str() {
                Some("tool_use") => Some(format!("tool {}", snippet(b["name"].as_str().unwrap_or("tool"), 40))),
                Some("text") => text(&b["text"]).map(|t| snippet(&t, 140)),
                _ => None,
            });
            if !texts.is_empty() {
                read.text = Some(texts.join("\n"));
            }
        }
        "content_block_delta" if event["delta"]["type"] == "text_delta" => read.text = text(&event["delta"]["text"]),
        "system" => read.progress = Some("session started".into()),
        "result" => {
            read.progress = Some("result ready".into());
            read.result = event["result"].as_str().map(str::trim).filter(|r| !r.is_empty()).map(String::from);
            if event["is_error"].as_bool().unwrap_or(false) {
                let mut errors: Vec<String> = event["errors"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|e| e.as_str().map_or_else(|| e.to_string(), String::from))
                    .collect();
                if let Some(subtype) = text(&event["subtype"]) {
                    errors.push(subtype);
                }
                let joined = unique_join(errors);
                read.error = Some(if !joined.is_empty() {
                    joined
                } else {
                    read.result.clone().unwrap_or_else(|| "CLI error".into())
                });
            }
        }
        _ => {}
    }
    read
}

fn read_opencode(event: &Value) -> Read {
    let mut read = Read::default();
    let kind = event["type"].as_str().unwrap_or("");
    if kind == "error" {
        let detail = error_text(&event["error"], &Value::Null).unwrap_or_else(|| "opencode error".into());
        read.progress = Some(format!("error: {}", snippet(&detail, 140)));
        read.error = Some(detail);
        return read;
    }
    let part = &event["part"];
    match part["type"].as_str() {
        Some("text") => read.text = text(&part["text"]),
        Some("tool") | Some("tool_use") => {
            let name = text(&part["tool"]).or_else(|| text(&part["name"])).unwrap_or_else(|| "tool".into());
            let state = &part["state"];
            let status = text(&state["status"]).or_else(|| text(&part["status"])).unwrap_or_default();
            let title = snippet(state["title"].as_str().unwrap_or(""), 70);
            let pieces: Vec<&str> = [name.as_str(), status.trim(), title.as_str()].into_iter().filter(|s| !s.is_empty()).collect();
            read.progress = Some(pieces.join(" · "));
        }
        _ if kind == "text" => read.text = text(&event["text"]),
        _ if matches!(kind, "step_start" | "step_finish") => read.progress = Some(kind.replace('_', " ")),
        _ => {}
    }
    if read.progress.is_none() {
        read.progress = read.text.as_deref().map(|t| snippet(t, 140));
    }
    read
}

fn read_codex(event: &Value) -> Read {
    let mut read = Read::default();
    match event["type"].as_str().unwrap_or("") {
        "error" | "turn.failed" => {
            let detail = error_text(&event["error"], &event["message"]).unwrap_or_else(|| "codex error".into());
            read.progress = Some(format!("error: {}", snippet(&detail, 140)));
            read.error = Some(detail);
        }
        "item.completed" => {
            let item = &event["item"];
            match item["type"].as_str() {
                Some("agent_message") => {
                    read.text = text(&item["text"]);
                    read.progress = read.text.as_deref().map(|t| snippet(t, 140));
                }
                Some("command_execution") => read.progress = Some(format!("cmd {}", snippet(item["command"].as_str().unwrap_or(""), 70))),
                Some("file_change") => read.progress = Some("file edited".into()),
                Some("mcp_tool_call") => read.progress = Some(format!("mcp {}", snippet(item["tool"].as_str().unwrap_or("tool"), 40))),
                _ => {}
            }
        }
        "thread.started" => read.progress = Some("session started".into()),
        "turn.started" => read.progress = Some("thinking".into()),
        "turn.completed" => read.progress = Some("turn completed".into()),
        _ => {}
    }
    read
}

fn read_agy(event: &Value) -> Read {
    if event.get("event").is_none() {
        return read_claude(event);
    }
    let mut read = Read::default();
    match event["event"].as_str().unwrap_or("") {
        "error" => {
            let detail = error_text(&event["error"], &event["message"]).unwrap_or_else(|| "agy error".into());
            read.progress = Some(format!("error: {}", snippet(&detail, 140)));
            read.error = Some(detail);
        }
        "init" => read.progress = Some("session started".into()),
        "step_update" => {
            let step = &event["step_update"];
            if !step["error"].is_null() {
                read.error = error_text(&step["error"], &Value::Null);
            }
            read.text = text(&step["text_delta"]);
            let kind = step["step_type"].as_str().unwrap_or("").trim();
            read.progress = match &read.text {
                Some(delta) => Some(snippet(delta, 140)),
                None if !kind.is_empty() && !matches!(kind, "user_input" | "agent_response") => Some(snippet(&kind.replace('_', " "), 140)),
                None => None,
            };
        }
        "result" => {
            read.progress = Some("result ready".into());
            let result = &event["result"];
            let status = result["status"].as_str().unwrap_or("").to_uppercase();
            if !status.is_empty() && !matches!(status.as_str(), "SUCCESS" | "OK" | "COMPLETED") {
                read.error = [&result["error"], &result["message"], &result["response"]]
                    .into_iter()
                    .find_map(|v| error_text(v, &Value::Null))
                    .or(Some(status));
            }
            read.result = result["response"].as_str().map(str::trim).filter(|r| !r.is_empty()).map(String::from);
        }
        _ => {}
    }
    read
}

/// A custom CLI (`[providers.x] command = […]`): a known JSON stream, or plain text lines.
pub fn read_custom(line: &str) -> Read {
    let Some(event) = json_line(line) else {
        return Read { text: Some(format!("{line}\n")), ..Default::default() };
    };
    if event.get("event").is_some() {
        return read_agy(&event);
    }
    for read in [read_claude, read_opencode, read_codex] {
        let found = read(&event);
        if found.text.is_some() || found.result.is_some() || found.error.is_some() {
            return found;
        }
    }
    Read { text: text(&event["content"]), ..Default::default() }
}

/// The answer in a whole run's output: the final result, else the streamed text; errors
/// are added when there is no final result.
pub fn answer(agent: &Agent, stdout: &str) -> String {
    let (mut texts, mut result, mut errors) = (vec![], None, vec![]);
    for line in stdout.lines() {
        let read = agent.read_line(line);
        texts.extend(read.text);
        result = read.result.or(result);
        errors.extend(read.error);
    }
    let streamed = texts.join(agent.joiner).trim().to_string();
    let body = result.clone().unwrap_or(if streamed.is_empty() { stdout.trim().to_string() } else { streamed });
    if !errors.is_empty() && result.is_none() {
        format!("{body}\n\n[{} error] {}", agent.name, unique_join(errors)).trim().to_string()
    } else {
        body.trim().to_string()
    }
}

// -- the tools -------------------------------------------------------------------------

/// Live progress on the bus (`connector` events), at most a few a second.
struct Progress {
    bus: Option<EventBus>,
    tool: &'static str,
    label: &'static str,
    started: Instant,
    last: Option<Instant>,
    last_message: String,
}

impl Progress {
    fn emit(&mut self, phase: &str, message: &str, force: bool) {
        let clean: String = message.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(200).collect();
        if clean.is_empty() {
            return;
        }
        if phase == "progress" {
            let recent = self.last.is_some_and(|t| t.elapsed() < PROGRESS_INTERVAL);
            if !force && (clean == self.last_message || recent) {
                return;
            }
            self.last = Some(Instant::now());
        }
        self.last_message = clean.clone();
        if let Some(bus) = &self.bus {
            let seconds = (self.started.elapsed().as_secs_f64() * 10.0).round() / 10.0;
            bus.publish("connector", json!({
                "tool": self.tool, "label": self.label, "phase": phase, "message": clean, "seconds": seconds,
            }));
        }
    }
}

pub struct Connectors {
    config: ConnectorsConfig,
    bus: Option<EventBus>,
}

/// How a delegated run ended.
struct Ran {
    code: i32,
    stdout: String,
    stderr: String,
}

impl Connectors {
    pub fn new(settings: &Settings, bus: Option<EventBus>) -> Arc<Self> {
        Arc::new(Self { config: settings.connectors.clone(), bus })
    }

    /// Run an agent with live progress and a heartbeat while it is silent.
    async fn run_tracked(&self, agent: &'static Agent, tool: &'static str, argv: &[String], cwd: &Path, prompt: &str, report_error: bool) -> Ran {
        let mut progress = Progress { bus: self.bus.clone(), tool, label: agent.label, started: Instant::now(), last: None, last_message: String::new() };
        progress.emit("start", &format!("بدأ {}", agent.label), true);
        let env = exec::agent_env(&argv[0]);
        let mut lines = match Lines::spawn(argv, cwd, Some(agent.stdin(prompt)), env) {
            Ok(lines) => lines,
            Err(e) => return Ran { code: 127, stdout: String::new(), stderr: e },
        };
        let deadline = tokio::time::Instant::now() + Duration::from_secs_f64(self.config.timeout.max(5.0));
        let mut beat = tokio::time::interval_at(tokio::time::Instant::now() + HEARTBEAT, HEARTBEAT);
        let mut stdout = String::new();
        let mut timed_out = false;
        loop {
            tokio::select! {
                line = tokio::time::timeout_at(deadline, lines.next_line()) => match line {
                    Err(_) => { timed_out = true; break; }
                    Ok(None) => break,
                    Ok(Some(line)) => {
                        if let Some(note) = agent.read_line(&line).progress {
                            progress.emit("progress", &note, false);
                        }
                        stdout.push_str(&line);
                        stdout.push('\n');
                    }
                },
                _ = beat.tick() => {
                    let seconds = progress.started.elapsed().as_secs();
                    progress.emit("progress", &format!("{} لا يزال يعمل ({seconds}s)", agent.label), true);
                }
            }
        }
        let (code, stderr) = if timed_out {
            drop(lines); // stops the agent and everything it started
            (124, String::new())
        } else {
            match tokio::time::timeout_at(deadline + Duration::from_secs(1), lines.finish()).await {
                Ok(done) => done,
                Err(_) => (124, String::new()),
            }
        };
        match code {
            124 => progress.emit("timeout", &format!("انتهت مهلة {}", agent.label), true),
            0 => progress.emit("done", &format!("انتهى {} ({:.1}s)", agent.label, progress.started.elapsed().as_secs_f64()), true),
            _ if report_error => progress.emit("error", &format!("فشل {} (exit {code})", agent.label), true),
            _ => {}
        }
        Ran { code, stdout, stderr }
    }

    /// The agent's answer, or why there is none.
    fn outcome(&self, agent: &Agent, ran: Ran) -> Result<String, String> {
        if ran.code == 124 {
            return Err(format!("{} timed out after {:.0}s", agent.name, self.config.timeout));
        }
        let text = answer(agent, &ran.stdout);
        if ran.code != 0 && text.is_empty() {
            let detail = [ran.stderr.as_str(), ran.stdout.trim()].into_iter().find(|s| !s.is_empty()).unwrap_or("no output");
            return Err(format!("{} failed (exit {}): {detail}", agent.name, ran.code));
        }
        let body = if !text.is_empty() {
            text
        } else if !ran.stderr.is_empty() {
            ran.stderr
        } else {
            format!("{} exited with {} and no output", agent.name, ran.code)
        };
        Ok(clip(&body))
    }

    pub(crate) async fn delegate(&self, agent_name: &str, args: &Value) -> Result<String, String> {
        let agent = agent_for(agent_name).expect("a known agent");
        let exe = agent.binary().ok_or_else(|| agent.missing())?;
        let prompt = arg_str(args, "prompt").trim().to_string();
        if prompt.is_empty() {
            return Err("prompt is required".into());
        }
        let cwd = workspace(args)?;
        let cwd_text = cwd.to_string_lossy().to_string();
        let flag = |name: &str, value: &str| -> Vec<String> {
            if value.is_empty() { vec![] } else { vec![name.into(), value.into()] }
        };
        let session = arg_str(args, "session_id").trim().to_string();
        let continue_last = arg_bool(args, "continue_session", false);
        let resume = |flag_name: &str| -> Vec<String> {
            if !session.is_empty() {
                vec![flag_name.into(), session.clone()]
            } else if continue_last {
                vec!["--continue".into()]
            } else {
                vec![]
            }
        };
        let pick = |configured: &str| -> String {
            let asked = arg_str(args, "model");
            if asked.trim().is_empty() { configured.trim().to_string() } else { asked.trim().to_string() }
        };
        let tool = agent.run_tool;
        let ran = match agent.name {
            "claude" => {
                let budget = args["max_budget_usd"].as_f64().filter(|b| *b > 0.0).unwrap_or(self.config.claude_budget_usd).clamp(0.05, 20.0);
                // Never bypassPermissions, whatever the model asks for.
                let mode = match arg_str(args, "permission_mode").trim() {
                    m @ ("default" | "acceptEdits" | "plan") => m.to_string(),
                    _ => "acceptEdits".into(),
                };
                let mut extra = vec!["--max-budget-usd".to_string(), format_budget(budget)];
                extra.extend(resume("--resume"));
                let argv = agent.command(&exe, &pick(&self.config.claude_model), &mode, &cwd_text, &extra);
                self.run_tracked(agent, tool, &argv, &cwd, &prompt, true).await
            }
            "codex" => {
                let sandbox = match arg_str(args, "sandbox").trim() {
                    s @ ("read-only" | "workspace-write" | "danger-full-access") => s.to_string(),
                    _ => "workspace-write".into(),
                };
                let argv = agent.command(&exe, &pick(&self.config.codex_model), &sandbox, &cwd_text, &[]);
                self.run_tracked(agent, tool, &argv, &cwd, &prompt, true).await
            }
            "agy" => {
                let asked = [arg_str(args, "mode"), arg_str(args, "permission_mode")].into_iter().find(|m| !m.trim().is_empty()).unwrap_or_default();
                let mode = match asked.trim() {
                    "auto" => "auto",
                    "plan" => "plan",
                    _ => "accept-edits",
                };
                let conversation = [arg_str(args, "conversation_id"), session.clone()].into_iter().find(|c| !c.trim().is_empty()).unwrap_or_default();
                let extra = if !conversation.is_empty() {
                    flag("--conversation", conversation.trim())
                } else if continue_last {
                    vec!["--continue".into()]
                } else {
                    vec![]
                };
                let argv = agent.command(&exe, &pick(&self.config.agy_model), mode, &cwd_text, &extra);
                self.run_tracked(agent, tool, &argv, &cwd, &prompt, true).await
            }
            _ => {
                let mut extra = flag("--agent", arg_str(args, "agent").trim());
                extra.extend(resume("--session"));
                let model = pick(&self.config.opencode_model);
                let auto: Vec<String> = extra.iter().cloned().chain(["--auto".to_string()]).collect();
                let ran = self.run_tracked(agent, tool, &agent.command(&exe, &model, "", &cwd_text, &auto), &cwd, &prompt, false).await;
                // Older opencode builds have no --auto.
                if ran.code != 0 && (ran.stderr.contains("--auto") || ran.stderr.to_lowercase().contains("unknown flag")) {
                    self.run_tracked(agent, tool, &agent.command(&exe, &model, "", &cwd_text, &extra), &cwd, &prompt, true).await
                } else {
                    ran
                }
            }
        };
        self.outcome(agent, ran)
    }
}

fn format_budget(budget: f64) -> String {
    let text = format!("{budget}");
    text.strip_suffix(".0").map(String::from).unwrap_or(text)
}

fn clip(text: &str) -> String {
    let count = text.chars().count();
    if count <= MAX_OUTPUT {
        return text.to_string();
    }
    let cut: String = text.chars().take(MAX_OUTPUT).collect();
    format!("{cut}\n… truncated ({} more characters)", count - MAX_OUTPUT)
}

/// The folder an agent works in: the one asked for, or home.
fn workspace(args: &Value) -> Result<PathBuf, String> {
    let raw = arg_str(args, "cwd");
    if raw.trim().is_empty() {
        return dirs::home_dir().ok_or_else(|| "no home folder".to_string());
    }
    let path = resolve_path(&raw, true)?;
    if !path.is_dir() {
        return Err(format!("cwd is not a directory: {}", path.display()));
    }
    Ok(path)
}

/// Letting an agent run commands on its own is a bigger step than letting it edit.
fn agent_risk(args: &Value) -> Assessment {
    let wanted = ["sandbox", "mode", "permission_mode"].iter().map(|k| arg_str(args, k)).find(|v| !v.trim().is_empty()).unwrap_or_default();
    Assessment::of(if matches!(wanted.trim(), "danger-full-access" | "auto") { Risk::Dangerous } else { Risk::Write })
}

fn open_in_antigravity(args: &Value) -> Result<String, String> {
    let raw = arg_str(args, "path");
    let target = resolve_path(if raw.trim().is_empty() { "~" } else { &raw }, true)?;
    let task = arg_str(args, "task").trim().to_string();
    let mut brief = None;
    if !task.is_empty() {
        let folder = if target.is_dir() { target.clone() } else { target.parent().map(Path::to_path_buf).unwrap_or_default() };
        let file = folder.join(".jarvis-task.md");
        std::fs::write(&file, format!("# Jarvis Task Brief\n\n{task}\n")).map_err(|e| e.to_string())?;
        brief = Some(file);
    }
    for binary in ["antigravity", "agy"] {
        if let Some(exe) = exec::which(binary) {
            exec::detach(&[exe.to_string_lossy().into(), target.to_string_lossy().into()]).map_err(|e| e.to_string())?;
            let extra = brief.as_ref().map(|f| format!(" and wrote {}", f.display())).unwrap_or_default();
            return Ok(format!("opened {} in {binary}{extra}", target.display()));
        }
    }
    Ok(match brief {
        Some(file) => format!("wrote task brief to {} (antigravity CLI binary not on PATH; open the workspace in Antigravity IDE)", file.display()),
        None => "antigravity CLI is not on PATH".into(),
    })
}

fn prompt_summary(label: &'static str) -> impl Fn(&Value) -> String {
    move |args| format!("تشغيل {label} على: {}", snippet(&arg_str(args, "prompt"), 140))
}

pub fn register(connectors: &Arc<Connectors>, registry: &mut Registry) {
    if !connectors.config.enabled {
        return;
    }
    let common = || json!({
        "prompt": {"type": "string"},
        "cwd": {"type": "string", "description": "working directory (default: home)"},
    });
    let with = |mut base: Value, more: Value| {
        base.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        base
    };
    let tool = |name: &'static str, agent: &'static str, description: &str, properties: Value, risk: Risk| {
        let c = connectors.clone();
        Tool::new(name, description, schema(properties, &["prompt"]), risk, move |args| {
            let c = c.clone();
            async move { c.delegate(agent, &args).await }
        })
        .with_summary(prompt_summary(agent_for(agent).expect("a known agent").label))
        .timeout(None)
        .tags(&["connector", "coding"])
    };
    registry.add(tool("opencode_run", "opencode",
        "Delegate a coding task to the OpenCode CLI agent in a directory. It can read/edit files and \
         run commands. Use for multi-step coding work, not for quick reads.",
        with(common(), json!({
            "model": {"type": "string", "description": "provider/model, optional"},
            "agent": {"type": "string", "description": "opencode agent name, optional"},
            "session_id": {"type": "string", "description": "resume session id, optional"},
            "continue_session": {"type": "boolean"},
        })), Risk::Write));
    registry.add(tool("claude_code_run", "claude",
        "Delegate a coding task to the Claude Code CLI agent in a directory. It can read/edit files \
         and run commands, and is charged against an API/OAuth budget. Use for multi-step coding \
         work, not for quick reads.",
        with(common(), json!({
            "model": {"type": "string", "description": "Claude model name, optional"},
            "max_budget_usd": {"type": "number", "minimum": 0.05, "maximum": 20},
            "permission_mode": {"type": "string", "enum": ["default", "acceptEdits", "plan"]},
            "session_id": {"type": "string", "description": "resume session id, optional"},
            "continue_session": {"type": "boolean"},
        })), Risk::Write));
    registry.add(tool("antigravity_run", "agy",
        "Delegate a coding task to the headless Antigravity (`agy`) CLI agent in a directory. It can \
         read/edit files and run commands.",
        with(common(), json!({
            "model": {"type": "string", "description": "Antigravity model, optional"},
            "mode": {"type": "string", "enum": ["accept-edits", "auto", "plan"]},
            "conversation_id": {"type": "string", "description": "resume conversation id, optional"},
            "continue_session": {"type": "boolean"},
        })), Risk::Write).with_assess(agent_risk));
    registry.add(tool("codex_run", "codex",
        "Delegate a coding task to OpenAI's Codex CLI (`codex exec`) in a directory. It can read/edit \
         files and run commands inside the workspace.",
        with(common(), json!({
            "model": {"type": "string", "description": "Codex model name, optional"},
            "sandbox": {"type": "string", "enum": ["read-only", "workspace-write", "danger-full-access"]},
        })), Risk::Write).with_assess(agent_risk));
    registry.add(
        Tool::new("antigravity_open", "Open a project folder or file in Antigravity IDE, optionally \
            writing a .jarvis-task.md brief in the workspace.",
            schema(json!({
                "path": {"type": "string", "description": "project directory or file path"},
                "task": {"type": "string", "description": "optional task brief to write"},
            }), &["path"]),
            Risk::Safe,
            |args| async move { open_in_antigravity(&args) },
        )
        .with_assess(|args| Assessment::of(if arg_str(args, "task").trim().is_empty() { Risk::Safe } else { Risk::Write }))
        .with_summary(|args| format!("فتح {} في Antigravity", arg_str(args, "path")))
        .timeout(None)
        .tags(&["connector", "coding"]),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn agent(name: &str) -> &'static Agent {
        agent_for(name).unwrap()
    }

    #[test]
    fn names_and_aliases_find_the_agent() {
        assert_eq!(agent("كلود").name, "claude");
        assert_eq!(agent("Claude-Code").name, "claude");
        assert_eq!(agent("antigravity").name, "agy");
        assert!(agent_for("gpt").is_none());
    }

    #[test]
    fn claude_streams_are_read() {
        let claude = agent("claude");
        let out = r#"{"type":"system"}
{"type":"assistant","message":{"content":[{"type":"tool_use","name":"Read"}]}}
{"type":"assistant","message":{"content":[{"type":"text","text":"working"}]}}
{"type":"result","result":"all done","is_error":false}"#;
        assert_eq!(answer(claude, out), "all done");
        assert_eq!(claude.read_line(r#"{"type":"assistant","message":{"content":[{"type":"tool_use","name":"Read"}]}}"#).progress.unwrap(), "tool Read");
        let failed = r#"{"type":"result","is_error":true,"errors":["budget","budget"],"subtype":"error_max_budget"}"#;
        assert_eq!(answer(claude, failed), "{\"type\":\"result\",\"is_error\":true,\"errors\":[\"budget\",\"budget\"],\"subtype\":\"error_max_budget\"}\n\n[claude error] budget; error_max_budget");
    }

    #[test]
    fn codex_opencode_and_agy_streams_are_read() {
        let codex = r#"{"type":"thread.started"}
{"type":"item.completed","item":{"type":"command_execution","command":"ls"}}
{"type":"item.completed","item":{"type":"agent_message","text":"one"}}
{"type":"item.completed","item":{"type":"agent_message","text":"two"}}"#;
        assert_eq!(answer(agent("codex"), codex), "one\ntwo");
        assert_eq!(agent("codex").read_line(r#"{"type":"item.completed","item":{"type":"command_execution","command":"ls -la"}}"#).progress.unwrap(), "cmd ls -la");
        let opencode = r#"{"type":"step_start"}
{"part":{"type":"tool","tool":"edit","state":{"status":"done","title":"a.rs"}}}
{"part":{"type":"text","text":"fixed it"}}"#;
        assert_eq!(answer(agent("opencode"), opencode), "fixed it");
        assert_eq!(agent("opencode").read_line(r#"{"part":{"type":"tool","tool":"edit","state":{"status":"done","title":"a.rs"}}}"#).progress.unwrap(), "edit · done · a.rs");
        let agy = r#"{"event":"init"}
{"event":"step_update","step_update":{"text_delta":"Hel"}}
{"event":"step_update","step_update":{"text_delta":"lo"}}"#;
        assert_eq!(answer(agent("agy"), agy), "Hello");
        let agy_failed = r#"{"event":"result","result":{"status":"FAILED","message":"quota"}}"#;
        assert!(answer(agent("agy"), agy_failed).ends_with("[agy error] quota"));
    }

    #[test]
    fn commands_keep_the_prompt_off_the_command_line() {
        let exe = Path::new("/bin/agy");
        assert_eq!(agent("agy").command(exe, "m", "plan", "/w", &[]),
            ["/bin/agy", "--output-format", "stream-json", "--mode", "plan", "--model", "m", "--input-format", "stream-json", "-p="]);
        assert_eq!(agent("agy").stdin("hi"), "{\"event\":\"user\",\"message\":{\"content\":\"hi\"}}\n");
        assert_eq!(agent("codex").command(Path::new("codex"), "", "", "/w", &[]),
            ["codex", "exec", "--json", "--skip-git-repo-check", "-C", "/w", "--sandbox", "read-only", "-"]);
        assert_eq!(agent("claude").command(Path::new("claude"), "", "", "/w", &["--max-budget-usd".into(), "0.75".into()]),
            ["claude", "-p", "--output-format", "stream-json", "--verbose", "--permission-mode", "default", "--max-budget-usd", "0.75"]);
        assert_eq!(format_budget(2.0), "2");
    }

    #[test]
    fn custom_clis_may_print_plain_text() {
        assert_eq!(read_custom("hello").text.unwrap(), "hello\n");
        assert_eq!(read_custom(r#"{"content":"x"}"#).text.unwrap(), "x");
        assert_eq!(read_custom(r#"{"type":"item.completed","item":{"type":"agent_message","text":"c"}}"#).text.unwrap(), "c");
    }

    #[tokio::test]
    async fn a_fake_agent_runs_through_the_tool() {
        let dir = tempfile::tempdir().unwrap();
        // A stand-in `codex` that echoes its stdin as one agent message.
        let script = dir.path().join("codex");
        std::fs::write(&script, "#!/bin/sh\nread -r line\nprintf '{\"type\":\"item.completed\",\"item\":{\"type\":\"agent_message\",\"text\":\"got: %s\"}}\\n' \"$line\"\n").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let connectors = Connectors::new(&Settings::default(), None);
        let argv = agent("codex").command(&script, "", "", "/tmp", &[]);
        let ran = connectors.run_tracked(agent("codex"), "codex_run", &argv, dir.path(), "hello agent", true).await;
        assert_eq!(connectors.outcome(agent("codex"), ran).unwrap(), "got: hello agent");
    }
}
