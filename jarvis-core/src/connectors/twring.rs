//! Twring: call Jarvis from the phone, and let Jarvis ring you back.
//!
//! Twring is a phone app plus a small connector (`twring-connect.mjs`) that dials *out*
//! from this computer, so nothing here is exposed.
//!
//! - Incoming calls: the connector runs `scripts/twring_turn.py` once per spoken turn. That
//!   script posts the words to `POST /api/twring/turn` on the running dashboard, which
//!   answers with a plain-text stream that Twring speaks as it arrives.
//! - Outgoing: the `twring_ring` and `twring_message` tools run the connector's `ring` and
//!   `message` commands, so Jarvis can call your phone when a job is done or it needs you.
//!
//! Calls use their own conversation (surface `twring`), like Telegram does.

use std::collections::{BTreeSet, HashMap};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{json, Value};
use tokio::sync::broadcast::error::RecvError;
use tokio::task::JoinHandle;

use crate::config::TwringConfig;
use crate::events::EventBus;
use crate::permissions::Risk;
use crate::tools::{arg_str, paths, schema, Assessment, Registry, Tool};

use super::telegram::{notice_text, NOTICES};

/// Added to the system prompt of the call conversation. Twring strips markdown, so on a
/// call it must not be written at all.
pub const CALL_NOTE: &str = "
## Twring phone calls
This conversation reaches the owner through the Twring app on their phone.
- A turn that starts with [Twring message] was typed in the Twring chat: answer in normal
  written text there; markdown is fine.
- Every other turn is a live phone call: each word you write is spoken aloud as you write it.
  Answer in one to three short spoken sentences, in the owner's language and dialect. No
  markdown, lists, emoji, links, code, IDs or long numbers. One question at a time, and end
  your reply on it. Before anything costly or hard to undo, read the key detail back.
- Stay on the line until they say goodbye. Only then give a short goodbye and end that reply
  with ⟪hangup⟫ (Twring removes it and hangs up).
- Notes in square brackets at the start of a turn come from Twring, not from the owner:
  follow them, never read them aloud.
";
pub const TEXT_TURN_TAG: &str = "[Twring message]";
const MAX_RING_CHARS: usize = 140;
const DEFAULT_CONNECTOR: &str = "~/.local/share/jarvis/twring/twring-connect.mjs";
/// The connector's exit codes for a ring.
const RING_RESULTS: &[(i32, &str)] = &[
    (0, "the owner answered"),
    (2, "Twring refused the ring (do not disturb, quiet hours, another call, or too many rings)"),
    (3, "the owner declined"),
    (4, "the owner missed the call"),
    (5, "the ring was cancelled"),
];
/// An approval nobody answered: ring before it times out (90 s).
const CONFIRM_RING_AFTER: Duration = Duration::from_secs(20);
const OUTPUT_TAIL: usize = 400;

/// Where the connector is: the config, else `TWRING_CONNECTOR`, else the default place.
pub fn connector_path(configured: &str) -> PathBuf {
    let from_env = std::env::var("TWRING_CONNECTOR").unwrap_or_default();
    let raw = [configured, from_env.as_str()].into_iter().find(|s| !s.is_empty()).unwrap_or(DEFAULT_CONNECTOR);
    paths::expand(raw)
}

/// One line of at most 140 characters: Twring cuts longer ones mid-word.
pub fn ring_text(reason: &str) -> String {
    let line = reason.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= MAX_RING_CHARS {
        return line;
    }
    let head: String = line.chars().take(MAX_RING_CHARS - 1).collect();
    let cut = head.rsplit_once(' ').map_or(head.as_str(), |(before, _)| before);
    format!("{cut}…")
}

/// The connector's pairing file (`~/.config/cord-connect/config.json`).
fn pairing_file() -> PathBuf {
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| dirs::home_dir().map(|home| home.join(".config")))
        .unwrap_or_default();
    config.join("cord-connect").join("config.json")
}

/// The id the paired connector gave Jarvis (the agent running scripts/twring_turn.py).
///
/// Rings must name it: without `--agent` the connector rings as its *first* agent, which
/// may be Claude Code, and answering would then talk to Claude instead of Jarvis.
pub fn jarvis_agent_id(pairing: &Path) -> String {
    let Some(config) = std::fs::read_to_string(pairing).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok())
    else {
        return String::new();
    };
    let runs_turn = |agent: &&Value| {
        agent["args"].as_array().into_iter().flatten().any(|arg| arg.as_str().is_some_and(|a| a.ends_with("twring_turn.py")))
    };
    config["agents"].as_array().into_iter().flatten().find(runs_turn).map(|agent| arg_str(agent, "id")).unwrap_or_default()
}

/// The owner's phone, as Jarvis reaches it on its own.
#[async_trait]
pub trait Phone: Send + Sync {
    async fn ring(&self, reason: &str, wait: bool) -> Result<String, String>;
    async fn message(&self, text: &str, files: &[PathBuf]) -> Result<String, String>;
}

/// Runs the paired connector's `ring` / `message` commands, as the Jarvis agent.
pub struct TwringLink {
    pub connector: PathBuf,
    node: String,
    timeout: Duration,
    agent: String,
    pairing: PathBuf,
}

impl TwringLink {
    pub fn new(connector: &str, agent: &str) -> Self {
        let node = crate::tools::exec::which("node").map_or_else(|| "node".into(), |p| p.to_string_lossy().into_owned());
        Self {
            connector: connector_path(connector),
            node,
            timeout: Duration::from_secs(60),
            agent: agent.into(),
            pairing: pairing_file(),
        }
    }

    /// Read on use: pairing (or re-pairing) may happen while Jarvis runs.
    pub fn agent(&self) -> String {
        if self.agent.is_empty() { jarvis_agent_id(&self.pairing) } else { self.agent.clone() }
    }

    fn as_jarvis(&self) -> Vec<String> {
        let agent = self.agent();
        if agent.is_empty() { vec![] } else { vec!["--agent".into(), agent] }
    }

    pub fn ready(&self) -> bool {
        self.connector.is_file()
    }

    /// The exit code and the end of what it printed (both streams, in order).
    async fn run(&self, args: &[String]) -> Result<(i32, String), String> {
        if !self.ready() {
            return Err(format!("Twring connector not found at {}: run scripts/twring_setup.sh", self.connector.display()));
        }
        let (mut reader, writer) = std::io::pipe().map_err(|e| e.to_string())?;
        let mut child = {
            // Text goes as one argv item: never through a shell.
            let mut command = tokio::process::Command::new(&self.node);
            command.arg(&self.connector).args(args).stdin(Stdio::null()).kill_on_drop(true);
            command.stdout(writer.try_clone().map_err(|e| e.to_string())?).stderr(writer);
            command.spawn().map_err(|e| format!("cannot start node: {e}"))?
        }; // the command, and its copies of the pipe's end, are gone: the pipe ends with the child
        let reading = tokio::task::spawn_blocking(move || {
            let mut out = Vec::new();
            let _ = reader.read_to_end(&mut out);
            out
        });
        let code = match tokio::time::timeout(self.timeout, child.wait()).await {
            Ok(status) => status.map_err(|e| e.to_string())?.code().unwrap_or(0),
            Err(_) => {
                let _ = child.kill().await;
                return Err("the Twring connector did not answer in time".into());
            }
        };
        let out = reading.await.unwrap_or_default();
        let text = String::from_utf8_lossy(&out).trim().to_string();
        let skip = text.chars().count().saturating_sub(OUTPUT_TAIL);
        Ok((code, text.chars().skip(skip).collect()))
    }
}

#[async_trait]
impl Phone for TwringLink {
    async fn ring(&self, reason: &str, wait: bool) -> Result<String, String> {
        let line = ring_text(reason);
        if line.is_empty() {
            return Err("a ring needs a reason".into());
        }
        let mut args = vec!["ring".to_string(), line];
        args.extend(self.as_jarvis());
        if wait {
            args.push("--wait".into());
        }
        let (code, out) = self.run(&args).await?;
        if code == 0 {
            return Ok(if wait { RING_RESULTS[0].1 } else { "the phone is ringing" }.into());
        }
        match RING_RESULTS.iter().find(|(c, _)| *c == code) {
            Some((_, said)) if out.is_empty() => Ok(said.to_string()),
            Some((_, said)) => Ok(format!("{said}: {out}")),
            None if out.is_empty() => Err(format!("ring failed (exit {code})")),
            None => Err(out),
        }
    }

    async fn message(&self, text: &str, files: &[PathBuf]) -> Result<String, String> {
        let mut args = vec!["message".to_string()];
        args.extend(self.as_jarvis());
        for path in files {
            args.extend(["--file".into(), path.to_string_lossy().into_owned()]);
        }
        if !text.is_empty() {
            args.push(text.into());
        }
        let (code, out) = self.run(&args).await?;
        if code != 0 {
            return Err(if out.is_empty() { format!("message failed (exit {code})") } else { out });
        }
        Ok("sent to your Twring chat".into())
    }
}

const OFF: &str = "Twring is off (twring.enabled = false)";

/// `twring_ring` calls the owner's phone; `twring_message` writes in their Twring chat.
/// `link` is None while Twring is switched off.
pub fn register(registry: &mut Registry, link: Option<Arc<TwringLink>>) {
    let ringer = link.clone();
    registry.add(
        Tool::new(
            "twring_ring",
            "Ring the user's phone through Twring (اتصل بي / رنّ عليّ): a real call. Use only when a \
             task they asked for finished and they wanted a call, when you are blocked on a decision \
             only they can make, or when something they asked you to watch needs them now. Never for \
             routine progress or to chat. reason: one spoken sentence, max 140 characters, that makes \
             sense alone; it is said when they answer. details: optional longer text put in their \
             Twring chat.",
            schema(
                json!({"reason": {"type": "string", "description": "why you ring, ≤140 chars"},
                       "details": {"type": "string", "description": "optional longer text"},
                       "wait": {"type": "boolean", "description": "wait until they answer, decline or miss (30 s)"}}),
                &["reason"],
            ),
            Risk::Safe,
            move |arguments| ring_tool(ringer.clone(), arguments),
        )
        .tags(&["connector"]),
    );
    registry.add(
        Tool::new(
            "twring_message",
            "Put a message (or a file) in the user's Twring chat on their phone, without ringing: \
             results, summaries, anything that can wait or must be read.",
            schema(
                json!({"text": {"type": "string", "description": "the message, or the file caption"},
                       "file_path": {"type": "string", "description": "optional file to send"}}),
                &[],
            ),
            Risk::Safe,
            move |arguments| message_tool(link.clone(), arguments),
        )
        // A file leaves the machine: asked about in the balanced mode. Text to yourself is not.
        .with_assess(|a| Assessment::of(if arg_str(a, "file_path").trim().is_empty() { Risk::Safe } else { Risk::Write }))
        .tags(&["connector"]),
    );
}

async fn ring_tool(link: Option<Arc<TwringLink>>, arguments: Value) -> Result<String, String> {
    let link = link.ok_or(OFF)?;
    let got = link.ring(&arg_str(&arguments, "reason"), arguments["wait"] == true).await?;
    let details = arg_str(&arguments, "details").trim().to_string();
    if !details.is_empty() {
        let _ = link.message(&details, &[]).await;
    }
    Ok(got)
}

async fn message_tool(link: Option<Arc<TwringLink>>, arguments: Value) -> Result<String, String> {
    let link = link.ok_or(OFF)?;
    let text = arg_str(&arguments, "text").trim().to_string();
    let raw = arg_str(&arguments, "file_path").trim().to_string();
    let mut files = Vec::new();
    if !raw.is_empty() {
        let path = paths::expand(&raw);
        if !path.is_file() {
            return Err(format!("no such file: {}", path.display()));
        }
        files.push(path);
    }
    if text.is_empty() && files.is_empty() {
        return Err("text is required".into());
    }
    link.message(&text, &files).await
}

/// First line of a notice, without the emoji the chat version starts with.
fn spoken(text: &str) -> String {
    let line = text.lines().map(str::trim).find(|line| !line.is_empty()).unwrap_or("");
    line.trim_start_matches(['⏰', '🔔', '✅', '⚠', '⛔', '☀', '🔎', ' ']).trim().to_string()
}

/// Rings the owner (or writes in their Twring chat) when Jarvis has news on its own.
pub struct TwringNotifier {
    phone: Arc<dyn Phone>,
    bus: EventBus,
    ring_events: BTreeSet<&'static str>,
    message_events: BTreeSet<&'static str>,
    ring_confirms: bool,
    confirm_after: Duration,
    /// The approvals waiting, each with the ring that comes if nobody answers.
    pending: Mutex<HashMap<String, JoinHandle<()>>>,
    task: Mutex<Option<JoinHandle<()>>>,
}

impl TwringNotifier {
    pub fn new(phone: Arc<dyn Phone>, bus: EventBus, config: &TwringConfig) -> Arc<Self> {
        Self::with_delay(phone, bus, &config.ring, &config.message, CONFIRM_RING_AFTER)
    }

    fn with_delay(phone: Arc<dyn Phone>, bus: EventBus, ring: &[String], message: &[String], confirm_after: Duration) -> Arc<Self> {
        let events = |names: &[String]| {
            NOTICES.iter().filter(|(name, _)| names.iter().any(|n| n == name)).map(|&(_, event)| event).collect()
        };
        Arc::new(Self {
            phone,
            bus,
            ring_events: events(ring),
            message_events: events(message),
            ring_confirms: ring.iter().any(|n| n == "confirm"),
            confirm_after,
            pending: Mutex::default(),
            task: Mutex::default(),
        })
    }

    pub fn start(self: &Arc<Self>) {
        let mut task = self.task.lock().unwrap();
        if task.is_none() {
            // Subscribed now, so nothing published after `start` is missed.
            let events = self.bus.subscribe();
            *task = Some(tokio::spawn(self.clone().watch(events)));
        }
    }

    pub fn close(&self) {
        for (_, ring) in self.pending.lock().unwrap().drain() {
            ring.abort();
        }
        if let Some(task) = self.task.lock().unwrap().take() {
            task.abort();
        }
    }

    async fn watch(self: Arc<Self>, mut events: tokio::sync::broadcast::Receiver<Value>) {
        loop {
            let event = match events.recv().await {
                Ok(event) => event,
                Err(RecvError::Lagged(_)) => continue,
                Err(RecvError::Closed) => return,
            };
            let kind = event["type"].as_str().unwrap_or("");
            let id = arg_str(&event, "id");
            match kind {
                "confirm_request" if self.ring_confirms && !id.is_empty() => {
                    if let std::collections::hash_map::Entry::Vacant(waiting) = self.pending.lock().unwrap().entry(id) {
                        waiting.insert(tokio::spawn(self.clone().ring_confirm(event)));
                    }
                }
                "confirm_result" => {
                    if let Some(ring) = self.pending.lock().unwrap().remove(&id) {
                        ring.abort();
                    }
                }
                _ if self.ring_events.contains(kind) || self.message_events.contains(kind) => {
                    let text = notice_text(&event);
                    if !text.is_empty() {
                        self.deliver(&text, self.ring_events.contains(kind)).await;
                    }
                }
                _ => {}
            }
        }
    }

    async fn deliver(&self, text: &str, ring: bool) {
        let sent = async {
            if !ring {
                return self.phone.message(text, &[]).await.map(drop);
            }
            if text.trim().contains('\n') {
                // More than the ring can say: the rest in the chat.
                self.phone.message(text, &[]).await?;
            }
            if self.phone.ring(&spoken(text), false).await?.starts_with("Twring refused") {
                self.phone.message(text, &[]).await?;
            }
            Ok(())
        };
        if let Err(e) = sent.await {
            self.bus.publish("log", json!({"message": format!("Twring: {e}")}));
        }
    }

    async fn ring_confirm(self: Arc<Self>, event: Value) {
        tokio::time::sleep(self.confirm_after).await;
        let what = ["summary", "tool"].map(|key| arg_str(&event, key)).into_iter().find(|s| !s.is_empty());
        let what = what.unwrap_or_else(|| "an action".into());
        self.deliver(&format!("Jarvis is waiting for your OK: {what}"), true).await;
        self.pending.lock().unwrap().remove(&arg_str(&event, "id"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A stand-in for twring-connect.mjs that records its arguments.
    fn fake_connector(folder: &Path, exit_code: i32) -> PathBuf {
        let script = folder.join("twring-connect.mjs");
        let log = folder.join("args.txt");
        std::fs::write(
            &script,
            format!(
                "import fs from 'node:fs';\nfs.writeFileSync({:?}, JSON.stringify(process.argv.slice(2)));\n\
                 console.error('said on stderr');\nprocess.exit({exit_code});\n",
                log.to_string_lossy()
            ),
        )
        .unwrap();
        script
    }

    fn link(folder: &Path, exit_code: i32) -> TwringLink {
        let mut link = TwringLink::new(&fake_connector(folder, exit_code).to_string_lossy(), "");
        link.pairing = folder.join("none.json");
        link
    }

    fn args(folder: &Path) -> Value {
        serde_json::from_str(&std::fs::read_to_string(folder.join("args.txt")).unwrap()).unwrap()
    }

    #[test]
    fn ring_text_is_one_short_line() {
        assert_eq!(ring_text("  The tests\n pass.  "), "The tests pass.");
        let long = ring_text(&"word ".repeat(60));
        assert!(long.chars().count() <= 140 && long.ends_with('…'));
        assert_eq!(spoken("⏰ تذكير: اجتماع\nmore"), "تذكير: اجتماع");
    }

    #[tokio::test]
    async fn ring_and_message_run_the_connector() {
        let folder = tempfile::tempdir().unwrap();
        let link = link(folder.path(), 0);
        assert_eq!(link.ring("Backup finished; 3 files failed.", false).await.unwrap(), "the phone is ringing");
        assert_eq!(args(folder.path()), json!(["ring", "Backup finished; 3 files failed."]));
        assert_eq!(link.message("hello; $(rm -rf ~)", &[]).await.unwrap(), "sent to your Twring chat");
        assert_eq!(args(folder.path()), json!(["message", "hello; $(rm -rf ~)"]));

        let declined = self::link(folder.path(), 3).ring("x", true).await.unwrap();
        assert_eq!(declined, "the owner declined: said on stderr");
    }

    #[tokio::test]
    async fn rings_as_the_jarvis_agent_not_the_first_one() {
        let folder = tempfile::tempdir().unwrap();
        let pairing = folder.path().join("config.json");
        let agents = json!({"token": "secret", "agents": [
            {"id": "claude-code", "command": "claude", "args": []},
            {"id": "custom", "command": "python3", "args": ["/x/scripts/twring_turn.py"]}]});
        std::fs::write(&pairing, agents.to_string()).unwrap();
        let mut link = link(folder.path(), 0);
        link.pairing = pairing;
        assert_eq!(link.agent(), "custom");
        link.ring("Done.", false).await.unwrap();
        assert_eq!(args(folder.path()), json!(["ring", "Done.", "--agent", "custom"]));
        link.message("hi", &[]).await.unwrap();
        assert_eq!(args(folder.path()), json!(["message", "--agent", "custom", "hi"]));
        assert_eq!(TwringLink::new("", "jarvis2").agent(), "jarvis2");
    }

    #[tokio::test]
    async fn tools_without_a_connector_or_switched_off() {
        let folder = tempfile::tempdir().unwrap();
        let permissions = crate::permissions::PermissionManager::new("balanced", None, 5.0).unwrap();
        let mut registry = Registry::new(permissions.clone(), None);
        let missing = folder.path().join("missing.mjs");
        register(&mut registry, Some(Arc::new(TwringLink::new(&missing.to_string_lossy(), ""))));
        let out = (registry.tools["twring_ring"].handler)(json!({"reason": "hi"})).await.unwrap_err();
        assert!(out.contains("twring_setup.sh"), "{out}");
        assert_eq!((registry.tools["twring_message"].assess)(&json!({"file_path": "/x"})).risk, Risk::Write);

        let mut off = Registry::new(permissions, None);
        register(&mut off, None);
        assert!((off.tools["twring_message"].handler)(json!({"text": "hi"})).await.unwrap_err().contains("off"));
    }

    #[derive(Default)]
    struct FakePhone {
        refuse: bool,
        calls: Mutex<Vec<(&'static str, String)>>,
    }

    #[async_trait]
    impl Phone for FakePhone {
        async fn ring(&self, reason: &str, _: bool) -> Result<String, String> {
            self.calls.lock().unwrap().push(("ring", reason.into()));
            Ok(if self.refuse { "Twring refused the ring" } else { "the phone is ringing" }.into())
        }

        async fn message(&self, text: &str, _: &[PathBuf]) -> Result<String, String> {
            self.calls.lock().unwrap().push(("message", text.into()));
            Ok("sent".into())
        }
    }

    fn notifier(phone: &Arc<FakePhone>, confirm_after: Duration) -> (Arc<TwringNotifier>, EventBus) {
        let bus = EventBus::new();
        let config = TwringConfig::default();
        let notifier = TwringNotifier::with_delay(phone.clone(), bus.clone(), &config.ring, &config.message, confirm_after);
        notifier.start();
        (notifier, bus)
    }

    async fn settle() {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    #[tokio::test]
    async fn rings_for_reminders_and_messages_digests() {
        let phone = Arc::new(FakePhone::default());
        let (notifier, bus) = notifier(&phone, CONFIRM_RING_AFTER);
        bus.publish("reminder", json!({"text": "اجتماع الساعة 3"}));
        bus.publish("digest_ready", json!({"written": "الطقس مشمس"}));
        bus.publish("user_text", json!({"text": "ignored"}));
        settle().await;
        notifier.close();
        let calls = phone.calls.lock().unwrap();
        assert!(calls.contains(&("ring", "تذكير: اجتماع الساعة 3".into())));
        assert!(calls.iter().any(|(kind, text)| *kind == "message" && text.contains("الطقس")));
        assert_eq!(calls.len(), 2);
    }

    #[tokio::test]
    async fn rings_for_an_unanswered_approval_only() {
        let phone = Arc::new(FakePhone::default());
        let (notifier, bus) = notifier(&phone, Duration::from_millis(30));
        bus.publish("confirm_request", json!({"id": "a", "summary": "delete old logs"}));
        bus.publish("confirm_request", json!({"id": "b", "summary": "send email"}));
        bus.publish("confirm_result", json!({"id": "b", "approved": true}));
        tokio::time::sleep(Duration::from_millis(120)).await;
        notifier.close();
        assert_eq!(*phone.calls.lock().unwrap(), [("ring", "Jarvis is waiting for your OK: delete old logs".into())]);
    }

    #[tokio::test]
    async fn a_refused_ring_falls_back_to_a_message() {
        let phone = Arc::new(FakePhone { refuse: true, ..Default::default() });
        let (notifier, bus) = notifier(&phone, CONFIRM_RING_AFTER);
        bus.publish("reminder", json!({"text": "اشرب ماء"}));
        settle().await;
        notifier.close();
        let kinds: Vec<_> = phone.calls.lock().unwrap().iter().map(|(kind, _)| *kind).collect();
        assert_eq!(kinds, ["ring", "message"]);
    }
}
