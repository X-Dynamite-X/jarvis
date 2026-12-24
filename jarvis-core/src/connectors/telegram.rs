//! Talk to Jarvis from Telegram: a private bot that only answers its owner.
//!
//! Setup (`[telegram]` in config/jarvis.toml):
//!
//! - `TELEGRAM_BOT_TOKEN` in `.env`, from @BotFather; never in the config file;
//! - `TELEGRAM_ALLOWED_USERS` in `.env`, your numeric Telegram id(s), comma separated.
//!
//! Without both the bridge does not start. Messages from anyone else, and from groups, are
//! ignored without a reply (a reply would tell a stranger the bot is alive).
//!
//! The bot has its own conversation (surface `telegram`) with the same tools, memory and
//! permission rules as the dashboard. When a tool needs approval, the question appears on
//! the dashboard as usual and in Telegram with two buttons. Dangerous actions are approved
//! on the dashboard only: a phone in someone else's hand must not be able to wipe a disk.
//!
//! Pictures are looked at and voice notes are transcribed (by `[voice] stt_engine`) and
//! answered like text. `/status`, `/screen`, `/camera` and `/lock` act at once, without a
//! model; a picture of the screen or from the camera asks for approval like any other
//! action that shares something.
//!
//! Jarvis can also write first: reminders, page/release alerts, scheduled jobs and the
//! morning briefing are sent to you (`notify` in `[telegram]`), and the `telegram_send`
//! tool lets any conversation send you a report or a file. It only ever writes to the
//! owner ids.
//!
//! It uses long polling (no open port, no webhook) and never writes the token to a log.

use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::path::{Path, PathBuf};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{json, Value};
use tokio::sync::broadcast::error::RecvError;
use tokio::task::JoinHandle;

use crate::assistant::{Assistant, UserTurn};
use crate::events::{now, EventBus};
use crate::permissions::{PermissionManager, Risk, REMOTE};
use crate::tools::screen::{capture_to_file, picture_for_vision, CaptureTarget};
use crate::tools::{arg_str, schema, Assessment, Registry, Tool};
use crate::voice::listen::{transcribe, Ears};

pub const API: &str = "https://api.telegram.org";
/// Telegram's limit is 4096 characters.
const MAX_MESSAGE: usize = 4000;
const POLL_SECONDS: u64 = 50;
const APPROVE: &str = "ok";
const DENY: &str = "no";
/// Bots may upload up to 50 MB.
const MAX_FILE: u64 = 49 * 1024 * 1024;
/// Bots may download up to 20 MB.
const MAX_DOWNLOAD: i64 = 20 * 1024 * 1024;
/// Which events reach the phone without being asked (names as in `[telegram] notify`).
pub const NOTICES: &[(&str, &str)] = &[
    ("reminder", "reminder"),
    ("monitor", "monitor_alert"),
    ("schedule", "schedule_done"),
    ("schedule_stopped", "schedule_stopped"),
    ("digest", "digest_ready"),
    ("research", "research_done"),
    ("meeting", "meeting_done"),
    ("heat", "hardware_hot"),
];
const HELP: &str = "أنا Jarvis. اكتب لي ما تريد.\nأفهم الصور والرسائل الصوتية أيضًا.\n\n/status — حالة الجهاز\n/screen — صورة الشاشة\n/camera — صورة من الكاميرا\n/lock — قفل الشاشة\n/new — محادثة جديدة\n/help — هذه الرسالة";

/// The owner ids in `TELEGRAM_ALLOWED_USERS`; anything that is not a number is ignored.
pub fn allowed_users(raw: &str) -> BTreeSet<i64> {
    raw.replace(';', ",")
        .split(',')
        .map(str::trim)
        .filter(|part| {
            let digits = part.strip_prefix('-').unwrap_or(part);
            !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit())
        })
        .filter_map(|part| part.parse().ok())
        .collect()
}

/// What a bus event says on the phone; empty = nothing to send.
pub fn notice_text(event: &Value) -> String {
    let field = |key: &str| arg_str(event, key);
    let text = match event["type"].as_str().unwrap_or("") {
        "reminder" => format!("⏰ تذكير: {}", field("text")),
        "monitor_alert" => {
            let label = [field("label"), field("target")].into_iter().find(|s| !s.is_empty()).unwrap_or_default();
            format!("🔔 تغيّر في {label}\n{}\n{}", field("summary"), field("target"))
        }
        "schedule_done" => {
            let mark = if matches!(field("state").as_str(), "done" | "done_unverified") { "✅" } else { "⚠" };
            let goal = Some(field("goal")).filter(|g| !g.is_empty()).unwrap_or_else(|| "مهمة مجدولة".into());
            format!("{mark} {goal}\n{}", field("summary"))
        }
        "schedule_stopped" => {
            return format!("⛔ أوقفت المهمة المجدولة بعد فشل متكرر: {}\n{}", field("goal"), field("reason"));
        }
        "digest_ready" => format!("☀ موجز الصباح\n{}", field("written")),
        "research_done" => match field("state").as_str() {
            "done" => format!("🔎 انتهى البحث: {}\n{}", field("question"), field("path")),
            "failed" => format!("⚠ تعذّر البحث: {}\n{}", field("question"), field("error")),
            _ => String::new(),
        },
        "meeting_done" if field("state") == "done" => format!("📝 {}\n{}", field("title"), field("summary")),
        "meeting_done" => format!("⚠ تعذّرت كتابة الاجتماع: {}\n{}", field("title"), field("error")),
        "hardware_hot" => format!("🌡 {}", field("text")),
        _ => String::new(),
    };
    text.trim().to_string()
}

/// Cut a long reply at line ends, never mid-word when it can help it.
pub fn split_message(text: &str, limit: usize) -> Vec<String> {
    let mut rest: Vec<char> = text.trim().chars().collect();
    let mut parts = Vec::new();
    while rest.len() > limit {
        let last = |c: char| rest[..limit].iter().rposition(|&x| x == c).filter(|&i| i >= limit / 2);
        let cut = last('\n').or_else(|| last(' ')).unwrap_or(limit);
        parts.push(rest[..cut].iter().collect::<String>().trim_end().to_string());
        rest = rest[cut..].iter().collect::<String>().trim_start().chars().collect();
    }
    if !rest.is_empty() {
        parts.push(rest.into_iter().collect());
    }
    parts
}

/// The conversation the bot talks to.
#[async_trait]
pub trait Chat: Send + Sync {
    /// `pictures`: base64, sent with the text.
    async fn ask(&self, text: &str, pictures: Vec<String>) -> Result<String, String>;
    async fn new_conversation(&self);
}

#[async_trait]
impl Chat for Assistant {
    async fn ask(&self, text: &str, pictures: Vec<String>) -> Result<String, String> {
        let turn = UserTurn { text: text.into(), images: pictures, ..UserTurn::default() };
        self.ask_turn(turn, None, false).await.map_err(|e| e.to_string())
    }

    async fn new_conversation(&self) {
        Assistant::new_conversation(self, "Telegram").await;
    }
}

/// The events of those `NOTICES`.
fn events_of(names: &[String]) -> BTreeSet<&'static str> {
    NOTICES.iter().filter(|(name, _)| names.iter().any(|n| n == name)).map(|&(_, event)| event).collect()
}

/// How a file is shown in the chat.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Media {
    Document,
    Photo,
}

impl Media {
    /// The method that sends it, and the field it goes in.
    fn method(self) -> (&'static str, &'static str) {
        match self {
            Self::Document => ("sendDocument", "document"),
            Self::Photo => ("sendPhoto", "photo"),
        }
    }
}

/// The Bot API. Every error it returns has the token hidden.
#[async_trait]
pub trait Api: Send + Sync {
    async fn call(&self, method: &str, params: Value, timeout: Duration) -> Result<Value, String>;
    async fn send_media(&self, chat: i64, media: Media, name: &str, data: Vec<u8>, caption: &str) -> Result<(), String>;
    /// The content of a file someone sent.
    async fn download(&self, file_id: &str) -> Result<Vec<u8>, String>;
    /// `text` with the token taken out.
    fn hide(&self, text: &str) -> String;
}

pub struct HttpApi {
    client: reqwest::Client,
    base: String,
    token: String,
}

impl HttpApi {
    pub fn new(base: &str, token: &str) -> Self {
        Self { client: reqwest::Client::new(), base: base.trim_end_matches('/').into(), token: token.into() }
    }

    fn url(&self, method: &str) -> String {
        format!("{}/bot{}/{method}", self.base, self.token)
    }

    /// The `result` of a Bot API answer, or its description.
    async fn result(&self, method: &str, response: reqwest::Result<reqwest::Response>) -> Result<Value, String> {
        let failed = |e: reqwest::Error| self.hide(&format!("{method}: {e}"));
        let data: Value = response.map_err(failed)?.json().await.map_err(failed)?;
        if data["ok"].as_bool() != Some(true) {
            let reason = data["description"].as_str().unwrap_or("failed");
            return Err(self.hide(&format!("{method}: {reason}")));
        }
        Ok(data["result"].clone())
    }
}

#[async_trait]
impl Api for HttpApi {
    async fn call(&self, method: &str, params: Value, timeout: Duration) -> Result<Value, String> {
        let response = self.client.post(self.url(method)).json(&params).timeout(timeout).send().await;
        self.result(method, response).await
    }

    async fn send_media(&self, chat: i64, media: Media, name: &str, data: Vec<u8>, caption: &str) -> Result<(), String> {
        let (method, field) = media.method();
        let form = reqwest::multipart::Form::new()
            .text("chat_id", chat.to_string())
            .text("caption", caption.chars().take(1000).collect::<String>())
            .part(field, reqwest::multipart::Part::bytes(data).file_name(name.to_string()));
        let response =
            self.client.post(self.url(method)).multipart(form).timeout(Duration::from_secs(120)).send().await;
        self.result(method, response).await.map(drop)
    }

    async fn download(&self, file_id: &str) -> Result<Vec<u8>, String> {
        let file = self.call("getFile", json!({"file_id": file_id}), Duration::from_secs(30)).await?;
        let path = file["file_path"].as_str().ok_or("getFile: no path")?;
        let failed = |e: reqwest::Error| self.hide(&format!("download: {e}"));
        let url = format!("{}/file/bot{}/{path}", self.base, self.token);
        let response = self.client.get(url).timeout(Duration::from_secs(120)).send().await.map_err(failed)?;
        Ok(response.error_for_status().map_err(failed)?.bytes().await.map_err(failed)?.to_vec())
    }

    fn hide(&self, text: &str) -> String {
        if self.token.is_empty() { text.into() } else { text.replace(&self.token, "<token>") }
    }
}

/// What the bot does at the computer itself, without a model.
pub struct Desk {
    pub registry: Arc<Registry>,
    pub ears: Ears,
    /// The webcam's device.
    pub camera: String,
}

/// What the owner wants, from one message.
#[derive(Debug, PartialEq)]
enum Order {
    Ask(String),
    /// file id, caption
    Picture(String, String),
    /// file id
    Voice(String),
    Status,
    Screen,
    Camera,
    Lock,
}

/// A file in a message: its id, unless it is too large for a bot.
fn file_id(file: &Value) -> Result<String, &'static str> {
    if file["file_size"].as_i64().unwrap_or(0) > MAX_DOWNLOAD {
        return Err("الملف أكبر من 20 ميغابايت، ولا يسمح تيليجرام للبوتات بتنزيله.");
    }
    Ok(arg_str(file, "file_id"))
}

fn order(message: &Value) -> Result<Order, &'static str> {
    let caption = arg_str(message, "caption").trim().to_string();
    // The last size is the largest.
    if let Some(photo) = message["photo"].as_array().and_then(|sizes| sizes.last()) {
        return Ok(Order::Picture(file_id(photo)?, caption));
    }
    let document = &message["document"];
    if document["mime_type"].as_str().is_some_and(|kind| kind.starts_with("image/")) {
        return Ok(Order::Picture(file_id(document)?, caption));
    }
    if let Some(sound) = ["voice", "audio"].iter().map(|kind| &message[*kind]).find(|sound| sound.is_object()) {
        return Ok(Order::Voice(file_id(sound)?));
    }
    let text = arg_str(message, "text").trim().to_string();
    if text.is_empty() {
        return Err("أفهم النص والصور والرسائل الصوتية فقط.");
    }
    Ok(match command(&text).as_str() {
        "/status" => Order::Status,
        "/screen" => Order::Screen,
        "/camera" => Order::Camera,
        "/lock" => Order::Lock,
        _ => Order::Ask(text),
    })
}

/// "/Help@my_bot now" → "/help".
fn command(text: &str) -> String {
    text.split_whitespace().next().unwrap_or("").split('@').next().unwrap_or("").to_lowercase()
}

#[derive(Default)]
struct State {
    offset: i64,
    started_at: f64,
    username: String,
    online: bool,
    /// The turn in flight, and its chat.
    turn: Option<JoinHandle<()>>,
    chat: Option<i64>,
    /// Confirm id → (chat, message) of the question with the buttons.
    asked: HashMap<String, (i64, i64)>,
    tasks: Vec<JoinHandle<()>>,
}

pub struct TelegramBot {
    api: Arc<dyn Api>,
    allowed: BTreeSet<i64>,
    chat: Arc<dyn Chat>,
    permissions: Option<PermissionManager>,
    bus: EventBus,
    /// Events sent unasked.
    notify_events: RwLock<BTreeSet<&'static str>>,
    desk: OnceLock<Desk>,
    state: Mutex<State>,
}

impl TelegramBot {
    pub fn new(
        api: Arc<dyn Api>,
        allowed: BTreeSet<i64>,
        chat: Arc<dyn Chat>,
        permissions: Option<PermissionManager>,
        bus: EventBus,
        notify: &[String],
    ) -> Arc<Self> {
        let notify_events = RwLock::new(events_of(notify));
        Arc::new(Self { api, allowed, chat, permissions, bus, notify_events, desk: OnceLock::new(), state: Mutex::default() })
    }

    /// The bot, when both the token and the owner ids are in the environment.
    pub fn from_env(
        chat: Arc<dyn Chat>,
        permissions: Option<PermissionManager>,
        bus: EventBus,
        notify: &[String],
    ) -> Option<Arc<Self>> {
        let token = std::env::var("TELEGRAM_BOT_TOKEN").unwrap_or_default();
        let token = token.trim().trim_matches(|c| c == '\'' || c == '"');
        let allowed = allowed_users(&std::env::var("TELEGRAM_ALLOWED_USERS").unwrap_or_default());
        if token.is_empty() || allowed.is_empty() {
            return None;
        }
        Some(Self::new(Arc::new(HttpApi::new(API, token)), allowed, chat, permissions, bus, notify))
    }

    /// Change what is sent unasked (names of `NOTICES`).
    pub fn set_notify(&self, names: &[String]) {
        *self.notify_events.write().unwrap() = events_of(names);
    }

    /// Whether Telegram answered the last time it was asked.
    pub fn online(&self) -> bool {
        self.state.lock().unwrap().online
    }

    /// Give the bot its desk; without one it only talks.
    pub fn attach(&self, desk: Desk) {
        let _ = self.desk.set(desk);
    }

    pub fn username(&self) -> String {
        self.state.lock().unwrap().username.clone()
    }

    async fn call(&self, method: &str, params: Value) -> Result<Value, String> {
        self.api.call(method, params, Duration::from_secs(30)).await
    }

    /// Send `text` in as many messages as it takes; the id of the last one.
    async fn send(&self, chat: i64, text: &str, extra: Value) -> Result<Option<i64>, String> {
        let mut parts = split_message(text, MAX_MESSAGE);
        if parts.is_empty() {
            parts.push("…".into());
        }
        let mut extra = extra;
        let mut last = None;
        for part in parts {
            let mut params = json!({"chat_id": chat, "text": part});
            if let (Some(params), Some(extra)) = (params.as_object_mut(), extra.as_object()) {
                params.extend(extra.clone());
            }
            last = self.call("sendMessage", params).await?["message_id"].as_i64();
            // The buttons go on the first part only.
            if let Some(extra) = extra.as_object_mut() {
                extra.remove("reply_markup");
            }
        }
        Ok(last)
    }

    // -- lifecycle -----------------------------------------------------------------------
    pub async fn start(self: &Arc<Self>) -> Result<(), String> {
        let me = self.call("getMe", json!({})).await?;
        // Skip what piled up while Jarvis was off: an old order should not run now.
        let pending = self.call("getUpdates", json!({"offset": -1, "timeout": 0})).await?;
        let username = arg_str(&me, "username");
        {
            let mut state = self.state.lock().unwrap();
            if let Some(last) = pending.as_array().and_then(|list| list.last()) {
                state.offset = last["update_id"].as_i64().unwrap_or(0) + 1;
            }
            state.started_at = now();
            state.username = username.clone();
            state.online = true;
            state.tasks.push(tokio::spawn(self.clone().poll()));
            state.tasks.push(tokio::spawn(self.clone().watch_confirms()));
            state.tasks.push(tokio::spawn(self.clone().watch_notices()));
        }
        tracing::info!("telegram bot @{username} ready for {} user(s)", self.allowed.len());
        self.bus.publish("log", json!({"message": format!("Telegram: @{username} متصل")}));
        Ok(())
    }

    pub fn close(&self) {
        let mut state = self.state.lock().unwrap();
        let turn = state.turn.take();
        for task in state.tasks.drain(..).chain(turn) {
            task.abort();
        }
    }

    async fn poll(self: Arc<Self>) {
        let mut delay = Duration::from_secs(1);
        loop {
            let offset = self.state.lock().unwrap().offset;
            let params = json!({"offset": offset, "timeout": POLL_SECONDS,
                                "allowed_updates": ["message", "callback_query"]});
            let answer = self.api.call("getUpdates", params, Duration::from_secs(POLL_SECONDS + 10)).await;
            self.state.lock().unwrap().online = answer.is_ok();
            let updates = match answer {
                Ok(updates) => updates,
                Err(e) => {
                    tracing::warn!("telegram poll: {e}");
                    tokio::time::sleep(delay).await;
                    delay = (delay * 2).min(Duration::from_secs(60));
                    continue;
                }
            };
            delay = Duration::from_secs(1);
            for update in updates.as_array().into_iter().flatten() {
                let id = update["update_id"].as_i64().unwrap_or(0);
                {
                    let mut state = self.state.lock().unwrap();
                    state.offset = state.offset.max(id + 1);
                }
                // One bad update must not stop the bot.
                if let Err(e) = self.handle(update).await {
                    tracing::warn!("telegram update failed: {e}");
                }
            }
        }
    }

    // -- updates -------------------------------------------------------------------------
    fn owner(&self, user: &Value) -> bool {
        user["id"].as_i64().is_some_and(|id| self.allowed.contains(&id))
    }

    pub async fn handle(self: &Arc<Self>, update: &Value) -> Result<(), String> {
        if update["callback_query"].is_object() {
            return self.on_button(&update["callback_query"]).await;
        }
        let message = &update["message"];
        if !self.owner(&message["from"]) || message["chat"]["type"] != "private" {
            return Ok(()); // silence: strangers learn nothing
        }
        let date = message["date"].as_f64().unwrap_or(0.0);
        if date > 0.0 && date < self.state.lock().unwrap().started_at - 120.0 {
            return Ok(());
        }
        let Some(chat) = message["chat"]["id"].as_i64() else { return Ok(()) };
        match command(&arg_str(message, "text")).as_str() {
            "/start" | "/help" => return self.send(chat, HELP, json!({})).await.map(drop),
            "/new" => {
                self.chat.new_conversation().await;
                return self.send(chat, "بدأت محادثة جديدة.", json!({})).await.map(drop);
            }
            _ => {}
        }
        let order = match order(message) {
            Ok(order) => order,
            Err(reason) => return self.send(chat, reason, json!({})).await.map(drop),
        };
        let busy = self.state.lock().unwrap().turn.as_ref().is_some_and(|turn| !turn.is_finished());
        if busy {
            return self.send(chat, "لحظة، ما زلت أعمل على رسالتك السابقة.", json!({})).await.map(drop);
        }
        let turn = tokio::spawn(self.clone().answer(chat, order));
        self.state.lock().unwrap().turn = Some(turn);
        Ok(())
    }

    async fn answer(self: Arc<Self>, chat: i64, order: Order) {
        self.state.lock().unwrap().chat = Some(chat);
        let typing = tokio::spawn(self.clone().typing(chat));
        // This turn only: dangerous actions wait for the screen.
        let reply = REMOTE.scope((), self.carry_out(chat, order)).await;
        typing.abort();
        self.state.lock().unwrap().chat = None;
        let reply = reply.unwrap_or_else(|e| {
            // Tell the owner instead of going quiet.
            format!("تعذّر الرد: {}", self.api.hide(&e).chars().take(500).collect::<String>())
        });
        if reply.is_empty() {
            return; // a picture was the answer
        }
        if let Err(e) = self.send(chat, &reply, json!({})).await {
            tracing::warn!("telegram reply: {e}");
        }
    }

    async fn carry_out(&self, chat: i64, order: Order) -> Result<String, String> {
        let desk = || self.desk.get().ok_or("هذا الأمر غير متاح الآن");
        match order {
            Order::Ask(text) => self.chat.ask(&text, vec![]).await,
            Order::Picture(file, caption) => {
                let (_folder, path) = self.fetch(&file).await?;
                let picture = picture_for_vision(&path).await?;
                self.chat.ask(if caption.is_empty() { "ما في هذه الصورة؟" } else { &caption }, vec![picture]).await
            }
            Order::Voice(file) => {
                let hear = (desk()?.ears)()?;
                let (_folder, path) = self.fetch(&file).await?;
                let said = transcribe(&path, &hear).await?.into_iter().map(|(_, text)| text).collect::<Vec<_>>().join(" ");
                if said.is_empty() {
                    return Ok("لم أسمع كلامًا في الرسالة.".into());
                }
                // Shown first: a misheard order should be seen.
                self.send(chat, &format!("🎙 {said}"), json!({})).await?;
                self.chat.ask(&said, vec![]).await
            }
            Order::Status => {
                let registry = &desk()?.registry;
                let mut parts = vec![];
                for tool in ["system_info", "battery_status", "hardware_status"] {
                    let result = registry.execute(tool, json!({})).await;
                    if result.ok {
                        parts.push(result.output);
                    }
                }
                Ok(parts.join("\n\n"))
            }
            Order::Lock => {
                let result = desk()?.registry.execute("lock_screen", json!({})).await;
                if result.ok { Ok("🔒 قُفلت الشاشة.".into()) } else { Err(result.output) }
            }
            Order::Screen => {
                desk()?;
                self.allow("telegram_screen", "إرسال صورة الشاشة إلى تيليجرام").await?;
                let folder = tempfile::tempdir().map_err(|e| e.to_string())?;
                let path = folder.path().join("screen.png");
                capture_to_file(&path, &CaptureTarget::Full).await?;
                self.show(chat, &path).await
            }
            Order::Camera => {
                let camera = &desk()?.camera;
                self.allow("telegram_camera", "التقاط صورة من الكاميرا وإرسالها إلى تيليجرام").await?;
                let (_folder, path) = crate::tools::camera::snapshot(camera).await?;
                self.show(chat, &path).await
            }
        }
    }

    /// Ask as a tool that shares something would.
    async fn allow(&self, what: &str, summary: &str) -> Result<(), String> {
        let permissions = self.permissions.as_ref().ok_or("لا يمكن طلب الموافقة الآن")?;
        if permissions.require(what, &json!({}), Risk::Write, summary).await { Ok(()) } else { Err("لم تتم الموافقة".into()) }
    }

    async fn show(&self, chat: i64, picture: &Path) -> Result<String, String> {
        let data = tokio::fs::read(picture).await.map_err(|e| e.to_string())?;
        let name = picture.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        self.api.send_media(chat, Media::Photo, &name, data, "").await.map(|()| String::new())
    }

    /// A file the owner sent, in a folder of its own (gone when the handle is dropped).
    async fn fetch(&self, file_id: &str) -> Result<(tempfile::TempDir, PathBuf), String> {
        let data = self.api.download(file_id).await?;
        let folder = tempfile::tempdir().map_err(|e| e.to_string())?;
        let path = folder.path().join("received");
        tokio::fs::write(&path, data).await.map_err(|e| e.to_string())?;
        Ok((folder, path))
    }

    async fn typing(self: Arc<Self>, chat: i64) {
        while self.call("sendChatAction", json!({"chat_id": chat, "action": "typing"})).await.is_ok() {
            tokio::time::sleep(Duration::from_millis(4500)).await;
        }
    }

    // -- writing first -------------------------------------------------------------------
    /// Send `text` to every owner; how many got it.
    pub async fn notify(&self, text: &str) -> usize {
        let mut sent = 0;
        for &owner in &self.allowed {
            match self.send(owner, text, json!({})).await {
                Ok(_) => sent += 1,
                Err(e) => tracing::warn!("telegram notify: {e}"),
            }
        }
        sent
    }

    /// Send a file to every owner; how many got it.
    pub async fn send_file(&self, path: &Path, caption: &str) -> usize {
        self.share(Media::Document, path, caption).await
    }

    /// The same, shown as a picture.
    pub async fn send_photo(&self, path: &Path, caption: &str) -> usize {
        self.share(Media::Photo, path, caption).await
    }

    async fn share(&self, media: Media, path: &Path, caption: &str) -> usize {
        let Ok(data) = tokio::fs::read(path).await else { return 0 };
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let mut sent = 0;
        for &owner in &self.allowed {
            match self.api.send_media(owner, media, &name, data.clone(), caption).await {
                Ok(()) => sent += 1,
                Err(e) => tracing::warn!("telegram file: {e}"),
            }
        }
        sent
    }

    async fn watch_notices(self: Arc<Self>) {
        let mut events = self.bus.subscribe();
        loop {
            let event = match events.recv().await {
                Ok(event) => event,
                Err(RecvError::Lagged(_)) => continue,
                Err(RecvError::Closed) => return,
            };
            let wanted = event["type"].as_str().is_some_and(|kind| self.notify_events.read().unwrap().contains(kind));
            let text = if wanted { notice_text(&event) } else { String::new() };
            if !text.is_empty() {
                self.notify(&text).await;
            }
        }
    }

    // -- approvals -----------------------------------------------------------------------
    async fn watch_confirms(self: Arc<Self>) {
        let Some(mut events) = self.permissions.as_ref().and_then(|p| p.bus()).map(EventBus::subscribe) else {
            return;
        };
        loop {
            let event = match events.recv().await {
                Ok(event) => event,
                Err(RecvError::Lagged(_)) => continue,
                Err(RecvError::Closed) => return,
            };
            let id = arg_str(&event, "id");
            match event["type"].as_str() {
                Some("confirm_request") => {
                    let chat = self.state.lock().unwrap().chat;
                    if let Some(chat) = chat {
                        if let Err(e) = self.ask(chat, &event).await {
                            tracing::warn!("telegram question: {e}");
                        }
                    }
                }
                Some("confirm_result") => {
                    let asked = self.state.lock().unwrap().asked.remove(&id);
                    if let Some((chat, message)) = asked {
                        let verdict = if event["approved"] == true { "✅ وافقت" } else { "❌ رُفض" };
                        let cleared = json!({"chat_id": chat, "message_id": message,
                                             "reply_markup": {"inline_keyboard": []}});
                        if self.call("editMessageReplyMarkup", cleared).await.is_ok() {
                            let reply = json!({"chat_id": chat, "text": verdict, "reply_to_message_id": message});
                            let _ = self.call("sendMessage", reply).await;
                        }
                    }
                }
                _ => {}
            }
        }
    }

    async fn ask(&self, chat: i64, event: &Value) -> Result<(), String> {
        let summary = Some(arg_str(event, "summary")).filter(|s| !s.is_empty()).unwrap_or_else(|| arg_str(event, "tool"));
        let summary: String = summary.chars().take(1500).collect();
        if event["risk"] == "danger" {
            return self.send(chat, &format!("⚠ إجراء خطير ينتظر موافقتك على الشاشة:\n{summary}"), json!({})).await.map(drop);
        }
        let id = arg_str(event, "id");
        let label = Some(arg_str(event, "risk_label")).filter(|s| !s.is_empty()).unwrap_or_else(|| arg_str(event, "risk"));
        let buttons = json!({"inline_keyboard": [[
            {"text": "✅ موافقة", "callback_data": format!("{APPROVE}:{id}")},
            {"text": "❌ رفض", "callback_data": format!("{DENY}:{id}")},
        ]]});
        let message = self.send(chat, &format!("يحتاج موافقتك ({label}):\n{summary}"), json!({"reply_markup": buttons})).await?;
        if let Some(message) = message {
            self.state.lock().unwrap().asked.insert(id, (chat, message));
        }
        Ok(())
    }

    async fn on_button(&self, query: &Value) -> Result<(), String> {
        let mut answer = "انتهت صلاحية هذا الطلب";
        let data = arg_str(query, "data");
        let (verb, request_id) = data.split_once(':').unwrap_or((data.as_str(), ""));
        if let Some(permissions) = self.permissions.as_ref().filter(|_| self.owner(&query["from"])) {
            let waiting = permissions.pending().into_iter().find(|item| item.id == request_id);
            // A dangerous action is answered on the screen only, whatever the button says.
            if waiting.is_some_and(|item| item.risk != "danger") && [APPROVE, DENY].contains(&verb) {
                permissions.resolve_by(request_id, verb == APPROVE, "telegram");
                answer = "تم";
            }
        }
        let _ = self.call("answerCallbackQuery", json!({"callback_query_id": query["id"], "text": answer})).await;
        Ok(())
    }
}

/// Where the running bot is kept, for the tool (empty while Telegram is not connected).
pub type BotSlot = Arc<RwLock<Option<Arc<TelegramBot>>>>;

/// `telegram_send`: send the owner a message (or a file) on Telegram.
pub fn register(registry: &mut Registry, slot: BotSlot) {
    registry.add(
        Tool::new(
            "telegram_send",
            "Send the user a message on their phone via Telegram (أرسل لي على تيليجرام): a report, a \
             summary, a reminder, or a file (file_path). Only ever reaches the user themselves. Write \
             the full report in text.",
            schema(
                json!({"text": {"type": "string", "description": "the message, or the file caption"},
                       "file_path": {"type": "string", "description": "optional file to send"}}),
                &[],
            ),
            Risk::Safe,
            move |arguments| send_tool(slot.clone(), arguments),
        )
        // A file leaves the machine: asked about in the balanced mode. Text to yourself is not.
        .with_assess(|a| Assessment::of(if arg_str(a, "file_path").trim().is_empty() { Risk::Safe } else { Risk::Write }))
        .tags(&["connector"]),
    );
}

async fn send_tool(slot: BotSlot, arguments: Value) -> Result<String, String> {
    let bot = slot.read().unwrap().clone().ok_or(
        "Telegram is not connected — put TELEGRAM_BOT_TOKEN and TELEGRAM_ALLOWED_USERS in .env and restart Jarvis",
    )?;
    let text = arg_str(&arguments, "text").trim().to_string();
    let raw = arg_str(&arguments, "file_path").trim().to_string();
    if !raw.is_empty() {
        let path = crate::tools::paths::expand(&raw);
        let size = std::fs::metadata(&path).ok().filter(|m| m.is_file()).map(|m| m.len());
        let size = size.ok_or_else(|| format!("no such file: {}", path.display()))?;
        if size > MAX_FILE {
            return Err("the file is over Telegram's 50 MB limit".into());
        }
        if bot.send_file(&path, &text).await == 0 {
            return Err("Telegram did not take the file".into());
        }
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        return Ok(format!("sent {name} on Telegram"));
    }
    if text.is_empty() {
        return Err("text is required".into());
    }
    if bot.notify(&text).await == 0 {
        return Err("Telegram did not take the message".into());
    }
    Ok("sent on Telegram".into())
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use futures::future::BoxFuture;
    use tokio::sync::Notify;

    use super::*;

    const TOKEN: &str = "123456:SECRET-token-value-abcdefghijk";
    const OWNER: i64 = 1690590023;

    #[derive(Default)]
    struct FakeApi {
        calls: Mutex<Vec<(String, Value)>>,
    }

    impl FakeApi {
        fn sent(&self) -> Vec<String> {
            let calls = self.calls.lock().unwrap();
            calls.iter().filter(|(m, _)| m == "sendMessage").map(|(_, b)| arg_str(b, "text")).collect()
        }

        fn with_buttons(&self) -> Option<Value> {
            let calls = self.calls.lock().unwrap();
            calls.iter().find(|(m, b)| m == "sendMessage" && b.get("reply_markup").is_some()).map(|(_, b)| b.clone())
        }
    }

    #[async_trait]
    impl Api for FakeApi {
        async fn call(&self, method: &str, params: Value, _: Duration) -> Result<Value, String> {
            let mut calls = self.calls.lock().unwrap();
            calls.push((method.into(), params));
            Ok(match method {
                "sendMessage" => json!({"message_id": calls.len()}),
                "getMe" => json!({"username": "my_bot"}),
                "getUpdates" => json!([]),
                _ => json!(true),
            })
        }

        async fn send_media(&self, chat: i64, media: Media, name: &str, _: Vec<u8>, caption: &str) -> Result<(), String> {
            let call = json!({"chat_id": chat, "name": name, "caption": caption});
            self.calls.lock().unwrap().push((media.method().0.into(), call));
            Ok(())
        }

        async fn download(&self, file_id: &str) -> Result<Vec<u8>, String> {
            match file_id {
                "picture" => {
                    let mut png = std::io::Cursor::new(vec![]);
                    image::RgbImage::new(4, 4).write_to(&mut png, image::ImageFormat::Png).unwrap();
                    Ok(png.into_inner())
                }
                "voice" => Ok(crate::voice::stt::wav_bytes(&(0..16_000).map(|i| if i / 20 % 2 == 0 { 3000 } else { -3000 }).collect::<Vec<i16>>())),
                _ => Err("getFile: no such file".into()),
            }
        }

        fn hide(&self, text: &str) -> String {
            text.replace(TOKEN, "<token>")
        }
    }

    type Reply = Arc<dyn Fn(String) -> BoxFuture<'static, Result<String, String>> + Send + Sync>;

    struct FakeChat {
        reply: Reply,
        asked: Mutex<Vec<String>>,
        pictures: AtomicUsize,
        new: AtomicUsize,
    }

    impl FakeChat {
        fn replying(reply: Reply) -> Arc<Self> {
            Arc::new(Self { reply, asked: Mutex::default(), pictures: AtomicUsize::new(0), new: AtomicUsize::new(0) })
        }

        fn saying(text: &'static str) -> Arc<Self> {
            Self::replying(Arc::new(move |_| Box::pin(async move { Ok(text.to_string()) })))
        }
    }

    #[async_trait]
    impl Chat for FakeChat {
        async fn ask(&self, text: &str, pictures: Vec<String>) -> Result<String, String> {
            self.pictures.fetch_add(pictures.len(), Ordering::SeqCst);
            self.asked.lock().unwrap().push(text.into());
            (self.reply)(text.into()).await
        }

        async fn new_conversation(&self) {
            self.new.fetch_add(1, Ordering::SeqCst);
        }
    }

    fn make_bot(chat: Arc<FakeChat>, permissions: Option<PermissionManager>) -> (Arc<TelegramBot>, Arc<FakeApi>) {
        let api = Arc::new(FakeApi::default());
        let bot = TelegramBot::new(api.clone(), BTreeSet::from([OWNER]), chat, permissions, EventBus::new(), &[]);
        bot.state.lock().unwrap().started_at = 1000.0;
        (bot, api)
    }

    fn message(text: &str, user: i64, chat_type: &str, date: i64) -> Value {
        json!({"update_id": 1, "message": {"from": {"id": user}, "chat": {"id": user, "type": chat_type},
                                           "date": date, "text": text}})
    }

    fn from_owner(text: &str) -> Value {
        message(text, OWNER, "private", 1000)
    }

    async fn finish_turn(bot: &TelegramBot) {
        let turn = bot.state.lock().unwrap().turn.take();
        turn.expect("a turn").await.unwrap();
    }

    /// Wait (up to a second) until `done` holds.
    async fn until(done: impl Fn() -> bool) {
        for _ in 0..100 {
            if done() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    #[test]
    fn parses_ids_and_splits_messages() {
        assert_eq!(allowed_users("1690590023, 42 ;x, -100"), BTreeSet::from([1690590023, 42, -100]));
        assert!(allowed_users("my_jarvis_k4q_bot").is_empty());
        assert!(allowed_users("").is_empty());

        let text = format!("{}\n", "سطر طويل ".repeat(50)).repeat(30);
        let parts = split_message(&text, 500);
        assert!(parts.iter().all(|p| p.chars().count() <= 500));
        let squeeze = |t: &str| t.replace(['\n', ' '], "");
        assert_eq!(squeeze(&parts.concat()), squeeze(&text));
        assert!(split_message("   ", 500).is_empty());
    }

    #[test]
    fn notice_texts() {
        assert!(notice_text(&json!({"type": "reminder", "text": "اشترِ خبزًا"})).contains("اشترِ خبزًا"));
        let alert = notice_text(&json!({"type": "monitor_alert", "label": "uv", "summary": "New: 0.9", "target": "x"}));
        assert!(alert.contains("uv") && alert.contains("0.9"));
        let done = json!({"type": "schedule_done", "goal": "تقرير", "state": "done", "summary": "تم"});
        assert!(notice_text(&done).starts_with("✅ تقرير"));
        let failed = json!({"type": "schedule_done", "goal": "تقرير", "state": "failed", "summary": "تم"});
        assert!(notice_text(&failed).starts_with('⚠'));
        assert!(notice_text(&json!({"type": "digest_ready", "written": "# اليوم"})).contains("موجز"));
        assert_eq!(notice_text(&json!({"type": "tool_call"})), "");
    }

    #[tokio::test]
    async fn owner_gets_an_answer_and_strangers_nothing() {
        let chat = FakeChat::saying("مرحبا يا سيدي");
        let (bot, api) = make_bot(chat.clone(), None);
        bot.handle(&from_owner("hi")).await.unwrap();
        finish_turn(&bot).await;
        assert_eq!(*chat.asked.lock().unwrap(), ["hi"]);
        assert_eq!(api.sent(), ["مرحبا يا سيدي"]);

        let chat = FakeChat::saying("x");
        let (bot, api) = make_bot(chat.clone(), None);
        for update in [message("hi", 999, "private", 1000), message("hi", OWNER, "group", 1000), message("hi", OWNER, "private", 10)] {
            bot.handle(&update).await.unwrap();
        }
        assert!(bot.state.lock().unwrap().turn.is_none());
        assert!(chat.asked.lock().unwrap().is_empty());
        assert!(api.sent().is_empty()); // not even a refusal
    }

    #[tokio::test]
    async fn commands() {
        let chat = FakeChat::saying("x");
        let (bot, api) = make_bot(chat.clone(), None);
        bot.handle(&from_owner("/new")).await.unwrap();
        bot.handle(&from_owner("/help@my_bot")).await.unwrap();
        assert_eq!(chat.new.load(Ordering::SeqCst), 1);
        assert!(chat.asked.lock().unwrap().is_empty());
        let sent = api.sent();
        assert!(sent[0].contains("محادثة جديدة") && sent[1].contains("/new"));
    }

    fn owner_sends(what: Value) -> Value {
        let mut update = from_owner("");
        update["message"].as_object_mut().unwrap().extend(what.as_object().unwrap().clone());
        update
    }

    fn desk() -> Desk {
        let mut registry = Registry::new(PermissionManager::new("balanced", None, 5.0).unwrap(), None);
        registry.add(Tool::new("battery_status", "", schema(json!({}), &[]), Risk::Read, |_| async { Ok("battery 80%".into()) }));
        registry.add(Tool::new("lock_screen", "", schema(json!({}), &[]), Risk::Safe, |_| async { Err("no locker".into()) }));
        Desk {
            registry: registry.share(),
            ears: Arc::new(|| Ok(Arc::new(|_| Box::pin(async { Ok("كم الساعة".into()) })))),
            camera: "/dev/no-camera".into(),
        }
    }

    #[test]
    fn orders_are_read_from_messages() {
        let photo = json!({"photo": [{"file_id": "small"}, {"file_id": "large"}], "caption": " شو هاد؟ "});
        assert_eq!(order(&photo), Ok(Order::Picture("large".into(), "شو هاد؟".into())));
        assert_eq!(order(&json!({"document": {"file_id": "d", "mime_type": "image/png"}})), Ok(Order::Picture("d".into(), String::new())));
        assert_eq!(order(&json!({"voice": {"file_id": "v", "file_size": 900}})), Ok(Order::Voice("v".into())));
        assert!(order(&json!({"audio": {"file_id": "v", "file_size": MAX_DOWNLOAD + 1}})).is_err());
        assert!(order(&json!({"sticker": {}})).is_err());
        assert_eq!(order(&json!({"text": "/Lock@my_bot"})), Ok(Order::Lock));
        assert_eq!(order(&json!({"text": "lock it"})), Ok(Order::Ask("lock it".into())));
    }

    #[tokio::test]
    async fn pictures_and_voice_notes_are_answered() {
        let chat = FakeChat::saying("تم");
        let (bot, api) = make_bot(chat.clone(), None);
        bot.attach(desk());
        bot.handle(&owner_sends(json!({"photo": [{"file_id": "picture"}]}))).await.unwrap();
        finish_turn(&bot).await;
        assert_eq!(chat.pictures.load(Ordering::SeqCst), 1);
        if crate::tools::exec::which("ffmpeg").is_some() {
            bot.handle(&owner_sends(json!({"voice": {"file_id": "voice"}}))).await.unwrap();
            finish_turn(&bot).await;
            assert_eq!(chat.asked.lock().unwrap().last().unwrap(), "كم الساعة");
            assert_eq!(api.sent(), ["تم", "🎙 كم الساعة", "تم"]);
        }
    }

    #[tokio::test]
    async fn desk_commands_need_no_model_and_pictures_need_approval() {
        let chat = FakeChat::saying("x");
        let permissions = PermissionManager::new("balanced", Some(EventBus::new()), 5.0).unwrap();
        let (bot, api) = make_bot(chat.clone(), Some(permissions.clone()));
        bot.attach(desk());
        bot.handle(&from_owner("/status")).await.unwrap();
        finish_turn(&bot).await;
        bot.handle(&from_owner("/lock")).await.unwrap();
        finish_turn(&bot).await;
        assert_eq!(api.sent()[0], "battery 80%");
        assert!(api.sent()[1].contains("no locker"), "a lock that failed is not called a lock");

        bot.handle(&from_owner("/screen")).await.unwrap();
        until(|| !permissions.pending().is_empty()).await;
        permissions.resolve(&permissions.pending()[0].id, false);
        finish_turn(&bot).await;
        assert!(api.calls.lock().unwrap().iter().all(|(method, _)| method != "sendPhoto"));
        assert!(chat.asked.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn errors_never_show_the_token() {
        let chat = FakeChat::replying(Arc::new(|_| Box::pin(async { Err(format!("boom {TOKEN}")) })));
        let (bot, api) = make_bot(chat, None);
        bot.handle(&from_owner("hi")).await.unwrap();
        finish_turn(&bot).await;
        let sent = api.sent();
        assert!(!sent[0].contains(TOKEN) && sent[0].contains("تعذّر"));

        // A failed request names its URL, which holds the token.
        let error = HttpApi::new("http://127.0.0.1:1", TOKEN).call("getMe", json!({}), Duration::from_secs(5)).await;
        let error = error.unwrap_err();
        assert!(error.starts_with("getMe") && !error.contains(TOKEN), "{error}");
    }

    #[tokio::test]
    async fn one_turn_at_a_time() {
        let gate = Arc::new(Notify::new());
        let opened = gate.clone();
        let chat = FakeChat::replying(Arc::new(move |_| {
            let gate = opened.clone();
            Box::pin(async move {
                gate.notified().await;
                Ok("done".into())
            })
        }));
        let (bot, api) = make_bot(chat, None);
        bot.handle(&from_owner("first")).await.unwrap();
        bot.handle(&from_owner("second")).await.unwrap();
        gate.notify_one();
        finish_turn(&bot).await;
        let sent = api.sent();
        assert!(sent[0].contains("لحظة"));
        assert_eq!(sent.last().unwrap(), "done");
    }

    /// A turn whose tool needs `risk`; the bot forwards the question.
    async fn approval_flow(risk: Risk) -> (Arc<TelegramBot>, Arc<FakeApi>, PermissionManager, Arc<Mutex<Option<bool>>>) {
        let permissions = PermissionManager::new("balanced", Some(EventBus::new()), 5.0).unwrap();
        let outcome = Arc::new(Mutex::new(None));
        let (asker, result) = (permissions.clone(), outcome.clone());
        let chat = FakeChat::replying(Arc::new(move |_| {
            let (asker, result) = (asker.clone(), result.clone());
            Box::pin(async move {
                let approved = asker.require("write_file", &json!({"path": "x"}), risk, "write x").await;
                *result.lock().unwrap() = Some(approved);
                Ok("ok".into())
            })
        }));
        let (bot, api) = make_bot(chat, Some(permissions.clone()));
        bot.state.lock().unwrap().tasks.push(tokio::spawn(bot.clone().watch_confirms()));
        tokio::task::yield_now().await;
        bot.handle(&from_owner("write it")).await.unwrap();
        until(|| !permissions.pending().is_empty()).await;
        until(|| api.with_buttons().is_some() || api.sent().iter().any(|t| t.contains("الشاشة"))).await;
        (bot, api, permissions, outcome)
    }

    fn press(data: &str, user: i64) -> Value {
        json!({"update_id": 2, "callback_query": {"id": "q", "from": {"id": user}, "data": data}})
    }

    #[tokio::test]
    async fn owner_approves_from_telegram() {
        let (bot, api, permissions, outcome) = approval_flow(Risk::Write).await;
        let asked = api.with_buttons().expect("a question with buttons");
        let data = arg_str(&asked["reply_markup"]["inline_keyboard"][0][0], "callback_data");
        // A stranger pressing the button does nothing.
        bot.handle(&press(&data, 5)).await.unwrap();
        assert!(!permissions.pending().is_empty());
        bot.handle(&press(&data, OWNER)).await.unwrap();
        finish_turn(&bot).await;
        assert_eq!(*outcome.lock().unwrap(), Some(true));
        bot.close();
    }

    #[tokio::test]
    async fn danger_is_approved_on_screen_only() {
        let (bot, api, permissions, outcome) = approval_flow(Risk::Dangerous).await;
        assert!(api.sent().iter().any(|t| t.contains("الشاشة")));
        assert!(api.with_buttons().is_none());
        let id = permissions.pending()[0].id.clone();
        bot.handle(&press(&format!("ok:{id}"), OWNER)).await.unwrap();
        assert!(!permissions.pending().is_empty()); // a forged button press cannot approve it
        permissions.resolve(&id, false);
        finish_turn(&bot).await;
        assert_eq!(*outcome.lock().unwrap(), Some(false));
        bot.close();
    }

    #[tokio::test]
    async fn remote_danger_is_never_auto_approved_even_in_full_mode() {
        let permissions = PermissionManager::new("full", Some(EventBus::new()), 1.0).unwrap();
        assert!(permissions.require("rm", &json!({}), Risk::Dangerous, "").await); // at the desk
        REMOTE
            .scope((), async {
                assert!(!permissions.require("rm", &json!({}), Risk::Dangerous, "").await);
                assert!(permissions.require("w", &json!({}), Risk::Write, "").await);
            })
            .await;
    }

    #[tokio::test]
    async fn start_skips_old_updates() {
        let (bot, api) = make_bot(FakeChat::saying("x"), None);
        bot.start().await.unwrap();
        bot.close();
        let calls = api.calls.lock().unwrap();
        assert!(calls.contains(&("getUpdates".into(), json!({"offset": -1, "timeout": 0}))));
        assert_eq!(bot.username(), "my_bot");
    }

    #[tokio::test]
    async fn events_reach_the_owner_unasked() {
        let api = Arc::new(FakeApi::default());
        let bot = TelegramBot::new(api.clone(), BTreeSet::from([OWNER]), FakeChat::saying("x"), None, EventBus::new(), &["reminder".into()]);
        let watching = tokio::spawn(bot.clone().watch_notices());
        tokio::task::yield_now().await;
        bot.bus.publish("reminder", json!({"text": "موعد الطبيب"}));
        bot.bus.publish("tool_call", json!({"name": "x"})); // not a notice
        until(|| !api.sent().is_empty()).await;
        watching.abort();
        assert_eq!(api.sent(), ["⏰ تذكير: موعد الطبيب"]);
        let calls = api.calls.lock().unwrap();
        assert!(calls.iter().filter(|(m, _)| m == "sendMessage").all(|(_, b)| b["chat_id"] == OWNER));
    }

    #[tokio::test]
    async fn telegram_send_tool() {
        let mut registry = Registry::new(PermissionManager::new("balanced", None, 5.0).unwrap(), None);
        let slot = BotSlot::default();
        register(&mut registry, slot.clone());
        let tool = registry.tools["telegram_send"].clone();
        assert_eq!((tool.assess)(&json!({"text": "hi"})).risk, Risk::Safe);
        assert_eq!((tool.assess)(&json!({"file_path": "/x"})).risk, Risk::Write); // a file leaves the machine

        let run = |args: Value| (tool.handler)(args);
        assert!(run(json!({"text": "hi"})).await.unwrap_err().contains("not connected"));
        let (bot, api) = make_bot(FakeChat::saying("x"), None);
        *slot.write().unwrap() = Some(bot);
        assert_eq!(run(json!({"text": "التقرير: كل شيء بخير"})).await.unwrap(), "sent on Telegram");
        assert_eq!(api.sent(), ["التقرير: كل شيء بخير"]);
        assert!(run(json!({})).await.unwrap_err().contains("required"));
        let folder = tempfile::tempdir().unwrap();
        let missing = folder.path().join("nope");
        assert!(run(json!({"file_path": missing})).await.unwrap_err().contains("no such file"));

        let report = folder.path().join("report.md");
        std::fs::write(&report, "# report").unwrap();
        assert!(run(json!({"file_path": report, "text": "هذا"})).await.unwrap().contains("sent report.md"));
        assert_eq!(api.calls.lock().unwrap().last().unwrap().0, "sendDocument");
    }
}
