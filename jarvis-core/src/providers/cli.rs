//! `type = "cli"`: external coding agents (Claude Code, Codex, OpenCode, Antigravity) or a
//! custom command, used as a model. The whole conversation is rendered into one prompt, so
//! switching between a local model and an agent never loses the thread.
//!
//! References: `cli/claude`, `cli/claude/opus`, `cli/claude:opus`, `cli/opencode/openrouter/x`.
//! A provider named after an agent (`[providers.claude] type = "cli"`) takes the sub-model
//! directly: `claude/opus`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::Duration;

use async_trait::async_trait;
use base64::Engine;
use serde_json::{json, Map, Value};

use super::{split_system, EventStream, Message, Provider, ProviderError, Request, StreamEvent, ToolSpec, Usage};
use crate::config::ProviderConfig;
use crate::connectors::agents::{self, agent_for, Agent, AGENTS};
use crate::tools::exec::{self, Lines};

const MAX_HISTORY_MESSAGES: usize = 14;
const MAX_HISTORY_CHARS: usize = 16_000;

/// Each agent's well-known sub-models, by power tier (fast → balanced → powerful → max).
static CATALOG: LazyLock<BTreeMap<String, Vec<Value>>> =
    LazyLock::new(|| serde_json::from_str(include_str!("../../data/cli_models.json")).expect("cli_models.json"));

pub struct Cli {
    name: String,
    cfg: ProviderConfig,
}

/// What to run: the agent (None for a custom command) and its sub-model.
type Target = (Option<&'static Agent>, String);

/// A ready command: what goes on stdin, and the agent whose lines it prints (None for a
/// custom command, which takes the prompt in its arguments).
struct Invocation {
    argv: Vec<String>,
    stdin: Option<String>,
    agent: Option<&'static Agent>,
}

/// `claude/opus`, `claude:opus` or `claude:opus/x` → ("claude", "opus…"), keeping the
/// slashes inside a model name (`opencode/openrouter/model`).
pub fn split_service(raw: &str) -> (String, String) {
    if let Some((head, tail)) = raw.split_once('/') {
        if let Some((service, sub)) = head.split_once(':') {
            let model = if tail.trim().is_empty() { sub.trim().to_string() } else { format!("{sub}/{tail}").trim_matches('/').trim().to_string() };
            return (service.trim().into(), model);
        }
        return (head.trim().into(), tail.trim().into());
    }
    match raw.split_once(':') {
        Some((head, tail)) => (head.trim().into(), tail.trim().into()),
        None => (raw.trim().into(), String::new()),
    }
}

/// Fill a custom command template. A `--model {model}` pair is dropped when there is no
/// model; the prompt is added at the end when the template does not place it.
pub fn custom_command(template: &[String], prompt: &str, model: &str, cwd: &str, mode: &str) -> Vec<String> {
    let model = if model == "default" { "" } else { model };
    let mut cmd: Vec<String> = vec![];
    let mut placed = false;
    for part in template {
        placed |= part.contains("{prompt}");
        let filled = part.replace("{prompt}", prompt).replace("{model}", model).replace("{cwd}", cwd).replace("{mode}", mode);
        if filled.is_empty() && part.contains("{model}") {
            if cmd.last().is_some_and(|flag| flag.starts_with('-')) {
                cmd.pop();
            }
            continue;
        }
        cmd.push(filled);
    }
    if !placed {
        cmd.push(prompt.into());
    }
    cmd
}

fn tools_guidance(tools: &[ToolSpec]) -> String {
    let mut lines = vec![
        "## Jarvis local tools".to_string(),
        "You have access to the following Jarvis local tools. If you need one to perform a host \
         or Jarvis action (switching models, volume, timers, memory, etc.), reply ONLY with raw \
         JSON matching {\"name\": \"<tool>\", \"arguments\": {...}} and no extra text. Otherwise reply \
         normally, in the reply language set above."
            .to_string(),
    ];
    for spec in tools {
        let params = if spec.parameters.is_null() { json!({}) } else { spec.parameters.clone() };
        lines.push(format!("- {}: {} (schema: {params})", spec.name, spec.description));
    }
    lines.join("\n")
}

/// The conversation as one self-contained prompt for an agent.
pub fn render_prompt(messages: &[Message], tools: &[ToolSpec], images: &[PathBuf]) -> String {
    let (system, rest) = split_system(messages);
    let mut sections = vec![];
    if !system.is_empty() {
        sections.push(format!("[System guidance]\n{system}"));
    }
    if !tools.is_empty() {
        sections.push(tools_guidance(tools));
    }
    let recent = &rest[rest.len().saturating_sub(MAX_HISTORY_MESSAGES)..];
    if let Some((last, prior)) = recent.split_last() {
        let mut history = vec![];
        let mut used = 0;
        for message in prior.iter().rev() {
            let label = match message.role.as_str() {
                "tool" => format!("Tool ({})", message.name.as_deref().unwrap_or("tool")),
                "assistant" => "Assistant".into(),
                _ => "User".into(),
            };
            let mut body = message.content.trim().to_string();
            if body.is_empty() {
                body = message.tool_calls.iter().map(|c| c.name.as_str()).collect::<Vec<_>>().join(", ");
            }
            if body.is_empty() {
                continue;
            }
            let entry = format!("{label}: {}", body.chars().take(2000).collect::<String>());
            let size = entry.chars().count();
            if used + size > MAX_HISTORY_CHARS {
                break;
            }
            history.push(entry);
            used += size;
        }
        if !history.is_empty() {
            history.reverse();
            sections.push(format!("[Conversation history]\n{}", history.join("\n")));
        }
        if last.role == "tool" {
            sections.push(format!("[Tool output ({})]\n{}", last.name.as_deref().unwrap_or("tool"), last.content));
        } else {
            sections.push(format!("[Current request]\n{}", last.content));
        }
        for path in images {
            sections.push(format!("[Attached image — open and look at this file]\n{}", path.display()));
        }
    }
    sections.join("\n\n").trim().to_string()
}

/// Agents take files, not bytes: the last message's images, in a private folder that goes
/// away with this value.
struct ImageFiles {
    folder: Option<PathBuf>,
    paths: Vec<PathBuf>,
}

impl ImageFiles {
    fn write(messages: &[Message]) -> Result<Self, String> {
        let images = messages.last().map(|m| m.images.as_slice()).unwrap_or_default();
        if images.is_empty() {
            return Ok(Self { folder: None, paths: vec![] });
        }
        use std::os::unix::fs::DirBuilderExt;
        let folder = std::env::temp_dir().join(format!("jarvis-img-{}", uuid::Uuid::new_v4().simple()));
        std::fs::DirBuilder::new().mode(0o700).create(&folder).map_err(|e| e.to_string())?;
        let mut files = Self { folder: Some(folder.clone()), paths: vec![] };
        for (index, image) in images.iter().enumerate() {
            let bytes = base64::engine::general_purpose::STANDARD.decode(image).map_err(|e| e.to_string())?;
            let suffix = if bytes.starts_with(&[0xFF, 0xD8]) { "jpg" } else { "png" };
            let path = folder.join(format!("image{index}.{suffix}"));
            std::fs::write(&path, bytes).map_err(|e| e.to_string())?;
            files.paths.push(path);
        }
        Ok(files)
    }
}

impl Drop for ImageFiles {
    fn drop(&mut self) {
        if let Some(folder) = &self.folder {
            let _ = std::fs::remove_dir_all(folder);
        }
    }
}

impl Cli {
    pub fn new(name: &str, cfg: &ProviderConfig) -> Self {
        Self { name: name.into(), cfg: cfg.clone() }
    }

    fn error(&self, message: impl std::fmt::Display) -> ProviderError {
        ProviderError::new(&self.name, format!("{}: {message}", self.name))
    }

    /// The agent this provider is named after, if any (`[providers.claude]`).
    fn own_agent(&self) -> Option<&'static Agent> {
        agent_for(&self.name)
    }

    fn target(&self, model: &str) -> Result<Target, ProviderError> {
        let raw = match model.trim() {
            "" => self.cfg.models.first().cloned().unwrap_or_else(|| "default".into()),
            m => m.to_string(),
        };
        if !self.cfg.command.is_empty() {
            if raw == "default" && !self.cfg.default_model.is_empty() {
                return Ok((None, self.cfg.default_model.clone()));
            }
            return Ok((None, raw));
        }
        let configured = |agent: &Agent| self.cfg.cli_models.get(agent.name).map(|m| m.trim().to_string()).unwrap_or_default();
        let (head, tail) = split_service(&raw);
        if let Some(agent) = agent_for(&head).filter(|_| !head.contains(' ')) {
            let sub = if tail.is_empty() { configured(agent) } else { tail };
            return Ok((Some(agent), sub));
        }
        if let Some(agent) = self.own_agent() {
            let mut sub = if raw == "default" { String::new() } else { raw };
            if sub.is_empty() {
                sub = Some(configured(agent)).filter(|m| !m.is_empty()).unwrap_or_else(|| self.cfg.default_model.trim().to_string());
            }
            return Ok((Some(agent), sub));
        }
        let names: Vec<&str> = AGENTS.iter().map(|a| a.name).collect();
        Err(self.error(format!("unknown CLI backend {raw:?}; expected one of {}", names.join(", "))))
    }

    fn working_dir(&self) -> PathBuf {
        let wanted = crate::tools::paths::expand(&self.cfg.cwd);
        if !self.cfg.cwd.is_empty() && wanted.is_dir() {
            return wanted;
        }
        std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"))
    }

    fn invocation(&self, model: &str, prompt: &str, cwd: &Path) -> Result<Invocation, ProviderError> {
        let cwd_text = cwd.to_string_lossy();
        let (agent, sub) = self.target(model)?;
        let Some(agent) = agent else {
            let program = &self.cfg.command[0];
            let exe = exec::which(program).or_else(|| Some(PathBuf::from(program)).filter(|p| p.exists()))
                .ok_or_else(|| self.error(format!("CLI binary {program:?} not found on PATH")))?;
            let mut template = self.cfg.command.clone();
            template[0] = exe.to_string_lossy().into();
            let argv = custom_command(&template, prompt, &sub, &cwd_text, &self.cfg.cli_mode);
            return Ok(Invocation { argv, stdin: None, agent: None });
        };
        let exe = agent.binary().ok_or_else(|| self.error(format!("{}: {}", agent.name, agent.missing())))?;
        let argv = agent.command(&exe, &sub, &self.cfg.cli_mode, &cwd_text, &[]);
        Ok(Invocation { argv, stdin: Some(agent.stdin(prompt)), agent: Some(agent) })
    }

    /// Well-known sub-models for the dashboard's picker, with the configured ones first.
    fn catalog(&self) -> Map<String, Value> {
        let entries = |key: &str, extras: Vec<String>| -> Value {
            let known: Vec<Value> = CATALOG.get(key).cloned().unwrap_or_default();
            let mut out: Vec<Value> = vec![];
            for id in extras {
                let id = id.trim().to_string();
                let listed = known.iter().any(|k| k["id"] == id.as_str()) || out.iter().any(|o| o["id"] == id.as_str());
                if !id.is_empty() && id != "default" && !listed {
                    out.push(json!({"id": id, "label": id, "tier": "default"}));
                }
            }
            out.extend(known);
            Value::Array(out)
        };
        let configured = |key: &str| self.cfg.cli_models.get(key).cloned().unwrap_or_default();
        let mut map = Map::new();
        match self.own_agent() {
            Some(agent) => {
                let mut extras = vec![self.cfg.default_model.clone(), configured(agent.name)];
                extras.extend(self.cfg.models.iter().cloned());
                map.insert(self.name.clone(), entries(agent.name, extras));
            }
            None if !self.cfg.command.is_empty() => {
                let mut extras = vec![self.cfg.default_model.clone()];
                extras.extend(self.cfg.models.iter().cloned());
                map.insert(self.name.clone(), entries(&self.name, extras));
            }
            None => {
                for agent in AGENTS {
                    map.insert(agent.name.into(), entries(agent.name, vec![configured(agent.name)]));
                }
            }
        }
        map
    }

    fn presets(&self, catalog: &Map<String, Value>) -> Map<String, Value> {
        catalog
            .iter()
            .map(|(service, entries)| {
                let first = match self.own_agent() {
                    Some(agent) => vec![self.cfg.default_model.clone(), self.cfg.cli_models.get(agent.name).cloned().unwrap_or_default()],
                    None => vec![self.cfg.cli_models.get(service).cloned().unwrap_or_default()],
                };
                let mut ids: Vec<String> = first.into_iter().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
                for entry in entries.as_array().into_iter().flatten() {
                    let id = entry["id"].as_str().unwrap_or("").to_string();
                    if !ids.contains(&id) {
                        ids.push(id);
                    }
                }
                (service.clone(), json!(ids))
            })
            .collect()
    }
}

#[async_trait]
impl Provider for Cli {
    fn kind(&self) -> &'static str {
        "cli"
    }

    fn name(&self) -> &str {
        &self.name
    }

    async fn list_models(&self) -> Result<Vec<String>, ProviderError> {
        if !self.cfg.models.is_empty() {
            return Ok(self.cfg.models.clone());
        }
        if let Some(program) = self.cfg.command.first() {
            return Ok(if exec::which(program).is_some() { vec!["default".into()] } else { vec![] });
        }
        if let Some(agent) = self.own_agent() {
            return Ok(if agent.binary().is_some() { vec!["default".into()] } else { vec![] });
        }
        Ok(AGENTS.iter().filter(|a| a.binary().is_some()).map(|a| a.name.to_string()).collect())
    }

    fn details(&self) -> Option<Map<String, Value>> {
        let catalog = self.catalog();
        let presets = self.presets(&catalog);
        let mut out = Map::new();
        out.insert("cli_models".into(), json!(self.cfg.cli_models));
        out.insert("default_model".into(), json!(self.cfg.default_model));
        out.insert("presets".into(), Value::Object(presets));
        out.insert("catalog".into(), Value::Object(catalog));
        Some(out)
    }

    fn stream(&self, request: Request) -> EventStream {
        let cwd = self.working_dir();
        let timeout = Duration::from_secs_f64(self.cfg.timeout.max(5.0));
        let prepared = ImageFiles::write(&request.messages).map_err(|e| self.error(e)).and_then(|images| {
            let prompt = render_prompt(&request.messages, &request.tools, &images.paths);
            let run = self.invocation(&request.model, &prompt, &cwd)?;
            let lines = Lines::spawn(&run.argv, &cwd, run.stdin, exec::agent_env(&run.argv[0])).map_err(|e| self.error(e))?;
            Ok((images, lines, run.agent))
        });
        let (name, label) = (self.name.clone(), self.name.clone());
        Box::pin(async_stream::stream! {
            let (_images, mut lines, agent) = match prepared {
                Ok(ready) => ready,
                Err(e) => { yield Err(e); return; }
            };
            let fail = |message: String| ProviderError::new(&name, format!("{label}: {message}"));
            let deadline = tokio::time::Instant::now() + timeout;
            let (mut streamed, mut tail) = (false, vec![]);
            loop {
                let line = match tokio::time::timeout_at(deadline, lines.next_line()).await {
                    Err(_) => { yield Err(fail(format!("timed out after {:.0}s", timeout.as_secs_f64()))); return; }
                    Ok(None) => break,
                    Ok(Some(line)) => line,
                };
                let read = match agent {
                    Some(agent) => agent.read_line(&line),
                    None => agents::read_custom(&line),
                };
                tail.push(line);
                if let Some(error) = read.error {
                    yield Err(fail(error));
                    return;
                }
                let piece = read.text.or(read.result.filter(|_| !streamed));
                if let Some(piece) = piece {
                    let joiner = if streamed { agent.map_or("", Agent::joiner) } else { "" };
                    streamed = true;
                    yield Ok(StreamEvent::Delta(format!("{joiner}{piece}")));
                }
            }
            let (code, stderr) = match tokio::time::timeout_at(deadline + Duration::from_secs(1), lines.finish()).await {
                Ok(done) => done,
                Err(_) => { yield Err(fail(format!("timed out after {:.0}s", timeout.as_secs_f64()))); return; }
            };
            if code != 0 && !streamed {
                let last = tail[tail.len().saturating_sub(8)..].join("\n");
                let detail = [stderr.as_str(), last.trim()].into_iter().find(|s| !s.is_empty()).map(String::from).unwrap_or(format!("exit {code}"));
                yield Err(fail(format!("command failed (exit {code}) — {detail}")));
                return;
            }
            yield Ok(StreamEvent::Done(Usage::default()));
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::providers::ToolCall;

    fn cli(name: &str, cfg: ProviderConfig) -> Cli {
        Cli::new(name, &ProviderConfig { kind: "cli".into(), ..cfg })
    }

    #[test]
    fn references_name_the_agent_and_its_model() {
        assert_eq!(split_service("claude/opus"), ("claude".into(), "opus".into()));
        assert_eq!(split_service("claude:opus"), ("claude".into(), "opus".into()));
        assert_eq!(split_service("opencode/openrouter/x"), ("opencode".into(), "openrouter/x".into()));
        assert_eq!(split_service("opencode:openrouter/x"), ("opencode".into(), "openrouter/x".into()));
        let mut cfg = ProviderConfig::default();
        cfg.cli_models.insert("codex".into(), "o3".into());
        let generic = cli("cli", cfg.clone());
        let (agent, sub) = generic.target("codex").unwrap();
        assert_eq!((agent.unwrap().name, sub.as_str()), ("codex", "o3"));
        assert_eq!(generic.target("كلود").unwrap().0.unwrap().name, "claude");
        assert!(generic.target("gpt-5").is_err());
        let named = cli("claude", ProviderConfig { default_model: "sonnet".into(), ..Default::default() });
        assert_eq!(named.target("default").unwrap().1, "sonnet");
        assert_eq!(named.target("opus").unwrap().1, "opus");
    }

    #[test]
    fn custom_templates_drop_an_empty_model_flag() {
        let template: Vec<String> = ["my-ai", "--model", "{model}", "--cwd", "{cwd}"].map(String::from).to_vec();
        assert_eq!(custom_command(&template, "hi", "default", "/w", ""), ["my-ai", "--cwd", "/w", "hi"]);
        assert_eq!(custom_command(&template, "hi", "x", "/w", ""), ["my-ai", "--model", "x", "--cwd", "/w", "hi"]);
    }

    #[test]
    fn the_conversation_becomes_one_prompt() {
        let call = ToolCall { id: "1".into(), name: "get_time".into(), arguments: json!({}), signature: None };
        let messages = vec![
            Message::system("be brief"),
            Message::user("what time is it"),
            Message { role: "assistant".into(), tool_calls: vec![call.clone()], ..Default::default() },
            Message::tool(&call, "10:00"),
        ];
        let tools = [ToolSpec { name: "get_time".into(), description: "time".into(), parameters: Value::Null }];
        let prompt = render_prompt(&messages, &tools, &[]);
        // Exactly what Jarvis renders for the same conversation.
        assert_eq!(prompt, "[System guidance]\nbe brief\n\n## Jarvis local tools\nYou have access to the following \
            Jarvis local tools. If you need one to perform a host or Jarvis action (switching models, volume, timers, \
            memory, etc.), reply ONLY with raw JSON matching {\"name\": \"<tool>\", \"arguments\": {...}} and no extra \
            text. Otherwise reply normally, in the reply language set above.\n- get_time: time (schema: {})\n\n\
            [Conversation history]\nUser: what time is it\nAssistant: get_time\n\n[Tool output (get_time)]\n10:00");
    }

    #[test]
    fn the_picker_lists_configured_models_first() {
        let mut cfg = ProviderConfig::default();
        cfg.cli_models.insert("claude".into(), "my-model".into());
        let details = cli("cli", cfg).details().unwrap();
        let claude = &details["presets"]["claude"];
        assert_eq!(claude[0], "my-model");
        assert_eq!(details["catalog"]["claude"][0]["tier"], "default");
        assert!(details["catalog"]["codex"].as_array().unwrap().len() > 3);
    }

    #[tokio::test]
    async fn a_custom_command_streams_its_lines() {
        use futures::StreamExt;
        let cfg = ProviderConfig { command: ["sh", "-c", "echo one; echo two", "{prompt}"].map(String::from).to_vec(), ..Default::default() };
        let provider = cli("mine", cfg);
        let request = Request { model: "default".into(), messages: vec![Message::user("hi")], tools: vec![], temperature: 0.2, max_tokens: None };
        let events: Vec<_> = provider.stream(request).collect().await;
        let text: String = events.iter().filter_map(|e| match e { Ok(StreamEvent::Delta(d)) => Some(d.as_str()), _ => None }).collect();
        assert_eq!(text, "one\ntwo\n");
        let failing = cli("bad", ProviderConfig { command: ["sh", "-c", "echo oops >&2; exit 3", "{prompt}"].map(String::from).to_vec(), ..Default::default() });
        let request = Request { model: "default".into(), messages: vec![Message::user("hi")], tools: vec![], temperature: 0.2, max_tokens: None };
        let error = failing.stream(request).collect::<Vec<_>>().await.into_iter().find_map(Result::err).unwrap();
        assert!(error.message.contains("command failed (exit 3) — oops"), "{}", error.message);
    }
}
