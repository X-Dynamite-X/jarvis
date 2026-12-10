//! Run tasks on the Hermes worker: start, live events, approvals, steer, stop.
//!
//! Talks to the `/v1/runs` API of the container owned by [`HermesService`]. Every approval
//! Hermes asks for goes through Jarvis's own permission manager and is answered `once` or
//! `deny`, never "always", and in no permission mode silently.
//!
//! Before each task the facts you chose to share go to Hermes's memory, and what Hermes
//! noted comes back as proposals you approve ([`super::bridge`]); when it runs here only.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::{Datelike, Local, NaiveDate};
use futures::StreamExt;
use reqwest::Method;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use tokio::sync::{watch, Notify};

use super::profile::{key_env, model_problem, HermesModel};
use super::{private_write, HermesService, HOST_ALIAS};
use crate::events::{now, EventBus};
use crate::permissions::{Ask, PermissionManager, Risk};
use crate::providers::sse;
use crate::tools::shell_policy::{classify, Level};
use crate::tools::{arg_bool, arg_str, schema, Assessment, Registry, Tool};

const ENDINGS: [&str; 4] = ["completed", "failed", "cancelled", "interrupted"];
const KEEP_RUNS: usize = 100;
const MAX_PROMPT: usize = 8000;
const MAX_OUTPUT: usize = 12_000;
const RECONNECTS: u32 = 5;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);

const TEST_URLS: &[(&str, &str)] = &[
    ("openrouter", "https://openrouter.ai/api/v1"),
    ("anthropic", "https://api.anthropic.com/v1"),
    ("gemini", "https://generativelanguage.googleapis.com/v1beta/openai"),
    ("openai-api", "https://api.openai.com/v1"),
    ("deepseek", "https://api.deepseek.com/v1"),
    ("ollama-cloud", "https://ollama.com/v1"),
];

fn is_final(state: &str) -> bool {
    matches!(state, "done" | "failed" | "stopped")
}

fn clip(text: &str, limit: usize) -> String {
    text.chars().take(limit).collect()
}

/// A JSON value as Python's `str(value or "")` would show it.
fn text(value: &Value) -> String {
    match value {
        Value::Null | Value::Bool(false) => String::new(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

fn first_of(values: &[&Value]) -> String {
    values.iter().map(|v| text(v)).find(|t| !t.is_empty()).unwrap_or_default()
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct HermesRun {
    pub id: String,
    pub prompt: String,
    /// starting | running | waiting | done | failed | stopped
    pub state: String,
    pub activity: String,
    pub output: String,
    pub error: String,
    pub tokens: u64,
    /// The model that answered.
    pub model: String,
    /// It was not the first of the list.
    pub fell_back: bool,
    pub created: f64,
    pub finished: f64,
    /// Apps Jarvis opened for it.
    pub opened: Vec<String>,
    #[serde(skip)]
    remote_id: String,
    #[serde(skip)]
    stop_asked: bool,
}

impl Default for HermesRun {
    fn default() -> Self {
        Self {
            id: String::new(), prompt: String::new(), state: "starting".into(), activity: String::new(),
            output: String::new(), error: String::new(), tokens: 0, model: String::new(), fell_back: false,
            created: now(), finished: 0.0, opened: vec![], remote_id: String::new(), stop_asked: false,
        }
    }
}

impl HermesRun {
    fn from_value(raw: &Value) -> Option<Self> {
        let mut run: Self = serde_json::from_value(raw.clone()).ok()?;
        if run.id.is_empty() {
            return None;
        }
        if !is_final(&run.state) {
            // Jarvis was closed in the middle of it.
            run.state = "failed".into();
            run.error = "توقفت لأن Jarvis أُغلق أثناء المهمة.".into();
        }
        Some(run)
    }
}

/// Models guess the year from their training data; a search for that year finds old news.
pub fn task_instructions(day: NaiveDate) -> String {
    format!(
        "Today is {day}. For anything that changes over time, do not rely on what you remember and do \
         not put an older year in your searches: look for {}, check the date of every page, and prefer \
         the newest official one. If you could not confirm something, say so. Cite only pages you \
         opened. Answer in the language of the task.",
        day.year()
    )
}

/// Say what the user can do about the common provider errors.
pub fn explain(error: &str) -> String {
    if error.contains("per-day") {
        format!("انتهى حد اليوم المجاني لهذا المزود، وكل نماذجه المجانية تتشاركه. أضف نموذجًا من مزود آخر أو انتظر الغد. ({error})")
    } else if error.contains("429") {
        format!("مزود النموذج مشغول أو بلغت حده. جرّب بعد قليل أو اختر نموذجًا آخر. ({error})")
    } else if error.contains("402") {
        format!("مزود النموذج يطلب رصيدًا. ({error})")
    } else if error.contains("401") || error.contains("403") {
        format!("مزود النموذج رفض المفتاح. ({error})")
    } else {
        error.to_string()
    }
}

/// How risky the command looks to Jarvis; never below a write.
fn approval_risk(command: &str) -> Risk {
    if command.is_empty() {
        return Risk::Write;
    }
    match classify(command, None).level {
        Level::Danger | Level::Blocked => Risk::Dangerous,
        _ => Risk::Write,
    }
}

fn lost(error: reqwest::Error) -> String {
    let kind = if error.is_timeout() { "Timeout" } else if error.is_connect() { "ConnectError" } else { "RequestError" };
    format!("انقطع الاتصال بـ Hermes: {kind}")
}

/// Ask one model for one tool call: ok | no_tools | busy | credit | key | missing | error.
pub async fn probe_model(http: &reqwest::Client, entry: &HermesModel) -> Value {
    let mut result = serde_json::to_value(entry).unwrap_or_else(|_| json!({}));
    result["seconds"] = json!(0.0);
    result["detail"] = json!("");
    let problem = model_problem(entry);
    if !problem.is_empty() {
        result["result"] = json!("key");
        result["detail"] = json!(problem);
        return result;
    }
    // From here, "the container's host" is this machine itself.
    let url = TEST_URLS
        .iter()
        .find(|(p, _)| *p == entry.provider)
        .map_or_else(|| entry.base_url.replace(HOST_ALIAS, "127.0.0.1"), |(_, u)| (*u).to_string());
    let key = std::env::var(key_env(&entry.provider)).unwrap_or_default().trim().to_string();
    let body = json!({
        "model": entry.model,
        "messages": [{"role": "user", "content": "Use web_search to find the weather in Oslo."}],
        "tools": [{"type": "function", "function": {
            "name": "web_search", "description": "Search the web",
            "parameters": {"type": "object", "properties": {"query": {"type": "string"}}, "required": ["query"]},
        }}],
    });
    let begun = Instant::now();
    let mut request = http.post(format!("{url}/chat/completions")).json(&body).timeout(Duration::from_secs(60));
    if !key.is_empty() {
        request = request.bearer_auth(key);
    }
    let (verdict, detail) = match request.send().await {
        Err(e) => ("error", if e.is_timeout() { "ReadTimeout".into() } else { "ConnectError".to_string() }),
        Ok(resp) => {
            let status = resp.status().as_u16();
            if status >= 400 {
                let kind = match status { 429 => "busy", 402 => "credit", 401 | 403 => "key", 404 => "missing", _ => "error" };
                (kind, format!("HTTP {status}"))
            } else {
                match resp.json::<Value>().await {
                    Err(_) => ("error", "JSONDecodeError".into()),
                    // OpenRouter reports some provider errors inside a 200.
                    Ok(data) if data["error"].is_object() => {
                        let code = &data["error"]["code"];
                        (if code == 429 { "busy" } else { "error" }, format!("HTTP {}", text(code)))
                    }
                    Ok(data) => {
                        let calls = &data["choices"][0]["message"]["tool_calls"];
                        let some = calls.as_array().is_some_and(|c| !c.is_empty());
                        (if some { "ok" } else { "no_tools" }, String::new())
                    }
                }
            }
        }
    };
    result["seconds"] = json!((begun.elapsed().as_secs_f64() * 10.0).round() / 10.0);
    result["result"] = json!(verdict);
    result["detail"] = json!(detail);
    result
}

/// Handles to a task that is still going.
struct Live {
    stop: Arc<Notify>,
    done: watch::Receiver<bool>,
}

#[derive(Default)]
struct Book {
    runs: BTreeMap<String, HermesRun>,
    /// The state last written to disk, so a line of activity does not rewrite the file.
    saved: HashMap<String, String>,
    live: HashMap<String, Live>,
}

enum Failure {
    TimedOut,
    Said(String),
}

pub struct HermesRuns {
    pub service: Arc<HermesService>,
    permissions: PermissionManager,
    bus: Option<EventBus>,
    incognito: Arc<AtomicBool>,
    book: Mutex<Book>,
    testing: AtomicBool,
    http: reqwest::Client,
    retry_delay: Duration,
    /// The apps the user lets Hermes ask Jarvis to open.
    apps: Option<Arc<crate::tools::apps::AppCatalog>>,
    /// Jarvis's memory, shared one way (none when memory is off).
    bridge: Option<super::bridge::MemoryBridge>,
}

impl HermesRuns {
    pub fn new(service: Arc<HermesService>, registry: &Registry, memory: Option<crate::memory::MemoryStore>) -> Arc<Self> {
        let bridge = memory.map(|m| super::bridge::MemoryBridge::new(m, &service.root.join("data")));
        let runs = Arc::new(Self {
            service, permissions: registry.permissions.clone(), bus: registry.bus.clone(),
            incognito: registry.incognito.clone(), book: Mutex::default(), testing: AtomicBool::new(false),
            http: reqwest::Client::builder().connect_timeout(Duration::from_secs(5)).build().unwrap_or_default(),
            retry_delay: Duration::from_secs(1),
            apps: registry.apps(),
            bridge,
        });
        runs.load();
        runs
    }

    // -- results kept on disk --------------------------------------------------------

    fn file(&self) -> std::path::PathBuf {
        self.service.root.join("runs.json")
    }

    fn load(&self) {
        let Ok(saved) = std::fs::read_to_string(self.file()) else { return };
        let Ok(Value::Array(items)) = serde_json::from_str::<Value>(&saved) else { return };
        let mut book = self.book.lock().unwrap();
        for run in items.iter().filter_map(HermesRun::from_value) {
            book.saved.insert(run.id.clone(), run.state.clone());
            book.runs.insert(run.id.clone(), run);
        }
    }

    fn save(&self, book: &Book) {
        let keep: Vec<&HermesRun> = newest_first(book.runs.values()).into_iter().take(KEEP_RUNS).rev().collect();
        let tmp = self.file().with_extension("tmp");
        let written = private_write(&tmp, &serde_json::to_string(&keep).unwrap_or_default())
            .and_then(|()| std::fs::rename(&tmp, self.file()));
        if let Err(e) = written {
            tracing::warn!("saving hermes results failed: {e}");
        }
    }

    pub fn delete(&self, id: &str) -> Result<(), String> {
        let mut book = self.book.lock().unwrap();
        let state = book.runs.get(id).map(|r| r.state.clone()).ok_or("لا توجد مهمة بهذا الرقم.")?;
        if !is_final(&state) {
            return Err("أوقف المهمة قبل حذفها.".into());
        }
        book.runs.remove(id);
        book.saved.remove(id);
        self.save(&book);
        Ok(())
    }

    // -- daily limit (the cost guard) ------------------------------------------------

    fn today_usage(&self) -> Value {
        let today = Local::now().date_naive().to_string();
        std::fs::read_to_string(self.service.root.join("usage.json"))
            .ok()
            .and_then(|t| serde_json::from_str::<Value>(&t).ok())
            .filter(|data| data["day"] == today.as_str())
            .unwrap_or_else(|| json!({"day": today, "runs": 0, "tokens": 0}))
    }

    fn count(&self, runs: u64, tokens: u64) {
        let mut data = self.today_usage();
        data["runs"] = json!(data["runs"].as_u64().unwrap_or(0) + runs);
        data["tokens"] = json!(data["tokens"].as_u64().unwrap_or(0) + tokens);
        let path = self.service.root.join("usage.json");
        let tmp = path.with_extension("tmp");
        if let Err(e) = private_write(&tmp, &data.to_string()).and_then(|()| std::fs::rename(&tmp, &path)) {
            tracing::warn!("saving hermes usage failed: {e}");
        }
    }

    pub fn usage(&self) -> Value {
        let mut usage = self.today_usage();
        usage["limit"] = json!(self.service.options().daily_runs);
        usage
    }

    // -- control ---------------------------------------------------------------------

    pub fn list(&self) -> Vec<HermesRun> {
        let book = self.book.lock().unwrap();
        newest_first(book.runs.values()).into_iter().take(KEEP_RUNS).cloned().collect()
    }

    pub fn active(&self) -> Option<HermesRun> {
        self.book.lock().unwrap().runs.values().find(|r| !is_final(&r.state)).cloned()
    }

    pub fn latest(&self) -> Option<HermesRun> {
        self.active().or_else(|| newest_first(self.book.lock().unwrap().runs.values()).first().map(|r| (*r).clone()))
    }

    /// The reason a task cannot start now.
    pub fn check(&self) -> Result<(), String> {
        if !self.service.options().enabled {
            return Err("Hermes مطفأ. شغّله من الإعدادات ← Hermes.".into());
        }
        if self.incognito.load(Ordering::Relaxed) {
            return Err("Hermes غير متاح في الوضع الخفي لأنه يحفظ جلساته.".into());
        }
        let problem = self.service.problem();
        if !problem.is_empty() {
            return Err(problem);
        }
        if self.active().is_some() {
            return Err("هناك مهمة Hermes قيد التنفيذ. أوقفها أو انتظر انتهاءها.".into());
        }
        let usage = self.usage();
        let limit = usage["limit"].as_u64().unwrap_or(0);
        if usage["runs"].as_u64().unwrap_or(0) >= limit {
            return Err(format!("وصلت إلى الحد اليومي ({limit} مهام)."));
        }
        Ok(())
    }

    pub fn start(self: &Arc<Self>, prompt: &str) -> Result<HermesRun, String> {
        let prompt = prompt.trim();
        if prompt.is_empty() {
            return Err("اكتب المهمة أولًا.".into());
        }
        if prompt.chars().count() > MAX_PROMPT {
            return Err(format!("المهمة أطول من {MAX_PROMPT} حرف."));
        }
        self.check()?;
        let id = format!("hr_{}", &uuid::Uuid::new_v4().simple().to_string()[..10]);
        let run = HermesRun { id: id.clone(), prompt: prompt.into(), ..HermesRun::default() };
        let stop = Arc::new(Notify::new());
        let (done_tx, done_rx) = watch::channel(false);
        {
            let mut book = self.book.lock().unwrap();
            book.runs.insert(id.clone(), run.clone());
            let old: Vec<String> = newest_first(book.runs.values())
                .into_iter()
                .skip(KEEP_RUNS)
                .filter(|r| is_final(&r.state))
                .map(|r| r.id.clone())
                .collect();
            for gone in old {
                book.runs.remove(&gone);
                book.saved.remove(&gone);
            }
            book.live.insert(id.clone(), Live { stop: stop.clone(), done: done_rx });
        }
        self.count(1, 0);
        tokio::spawn(self.clone().drive(id.clone(), stop, done_tx));
        self.changed(&id);
        Ok(run)
    }

    fn live(&self, id: &str) -> Result<HermesRun, String> {
        match self.book.lock().unwrap().runs.get(id) {
            Some(run) if !is_final(&run.state) => Ok(run.clone()),
            _ => Err("لا توجد مهمة Hermes قيد التنفيذ.".into()),
        }
    }

    pub async fn stop(&self, id: &str) -> Result<HermesRun, String> {
        let run = self.live(id)?;
        self.edit(id, |r| r.stop_asked = true);
        if !run.remote_id.is_empty() {
            let _ = self.call(Method::POST, &format!("/v1/runs/{}/stop", run.remote_id), Some(REQUEST_TIMEOUT)).send().await;
        }
        let stop = self.book.lock().unwrap().live.get(id).map(|l| l.stop.clone());
        if let Some(stop) = stop {
            stop.notify_one();
        }
        Ok(self.wait(id).await.unwrap_or(run))
    }

    pub async fn steer(&self, id: &str, text: &str) -> Result<(), String> {
        let run = self.live(id)?;
        let text = clip(text.trim(), 2000);
        if text.is_empty() {
            return Err("اكتب التوجيه أولًا.".into());
        }
        if run.state != "running" || run.remote_id.is_empty() {
            return Err("المهمة لا تقبل توجيهًا الآن.".into());
        }
        let resp = self
            .call(Method::POST, &format!("/v1/runs/{}/steer", run.remote_id), Some(REQUEST_TIMEOUT))
            .json(&json!({"text": text}))
            .send()
            .await
            .map_err(lost)?;
        if resp.status().as_u16() != 200 {
            return Err("لم يقبل Hermes التوجيه في هذه اللحظة.".into());
        }
        Ok(())
    }

    /// One small request to each model of the list, one after the other.
    pub async fn test_models(&self) -> Result<Vec<Value>, String> {
        if self.testing.swap(true, Ordering::SeqCst) {
            return Err("اختبار النماذج جارٍ.".into());
        }
        let mut results = vec![];
        for entry in &self.service.options().models {
            results.push(probe_model(&self.http, entry).await);
        }
        self.testing.store(false, Ordering::SeqCst);
        Ok(results)
    }

    /// The run once it has ended.
    pub async fn wait(&self, id: &str) -> Option<HermesRun> {
        let done = self.book.lock().unwrap().live.get(id).map(|l| l.done.clone());
        if let Some(mut done) = done {
            let _ = done.wait_for(|finished| *finished).await;
        }
        self.book.lock().unwrap().runs.get(id).cloned()
    }

    /// Stop the running task, then the container (the off switch).
    pub async fn shut_down(&self) {
        if let Some(run) = self.active() {
            let _ = self.stop(&run.id).await;
        }
        self.service.stop().await;
    }

    pub async fn close(&self) {
        if let Some(run) = self.active() {
            let _ = self.stop(&run.id).await;
        }
        self.service.close().await;
    }

    // -- bookkeeping -----------------------------------------------------------------

    fn call(&self, method: Method, path: &str, timeout: Option<Duration>) -> reqwest::RequestBuilder {
        let request = self.http.request(method, format!("{}{path}", self.service.base_url())).bearer_auth(self.service.api_key());
        match timeout {
            Some(limit) => request.timeout(limit),
            None => request,
        }
    }

    fn edit(&self, id: &str, change: impl FnOnce(&mut HermesRun)) {
        if let Some(run) = self.book.lock().unwrap().runs.get_mut(id) {
            change(run);
        }
    }

    fn changed(&self, id: &str) {
        let run = {
            let mut book = self.book.lock().unwrap();
            let Some(run) = book.runs.get(id).cloned() else { return };
            if book.saved.get(id) != Some(&run.state) {
                book.saved.insert(id.into(), run.state.clone());
                self.save(&book);
            }
            run
        };
        if let Some(bus) = &self.bus {
            bus.publish("hermes_run", json!({"run": run, "usage": self.usage()}));
        }
    }

    fn note(&self, id: &str, text: &str) {
        self.edit(id, |run| run.activity = clip(&one_line(text), 200));
        self.changed(id);
    }

    // -- work ------------------------------------------------------------------------

    async fn drive(self: Arc<Self>, id: String, stop: Arc<Notify>, done: watch::Sender<bool>) {
        let work = async {
            self.note(&id, "تشغيل Hermes…");
            self.service.ensure().await.map_err(Failure::Said)?;
            self.share_memory();
            let limit = Duration::from_secs_f64(self.service.cfg.run_timeout);
            let task = async {
                let remote = self.submit(&id).await?;
                self.follow(&id, &remote).await
            };
            match tokio::time::timeout(limit, task).await {
                Ok(result) => result.map_err(Failure::Said),
                Err(_) => Err(Failure::TimedOut),
            }
        };
        let outcome = tokio::select! {
            result = work => Some(result),
            () = stop.notified() => None,
        };
        if matches!(outcome, Some(Err(Failure::TimedOut))) {
            self.abort(&id).await;
        }
        let mut tokens = 0;
        self.edit(&id, |run| {
            match outcome {
                None => run.state = "stopped".into(),
                Some(Err(Failure::TimedOut)) => (run.state, run.error) = ("failed".into(), "انتهت المهلة.".into()),
                Some(Err(Failure::Said(error))) => (run.state, run.error) = ("failed".into(), error),
                Some(Ok(())) => {}
            }
            if !is_final(&run.state) {
                run.state = "failed".into();
            }
            if run.stop_asked {
                (run.state, run.error) = ("stopped".into(), String::new());
            }
            run.finished = now();
            run.activity.clear();
            tokens = run.tokens;
        });
        if tokens > 0 {
            self.count(0, tokens);
        }
        if self.book.lock().unwrap().runs.get(&id).is_some_and(|r| r.state == "done") {
            self.open_requested(&id).await;
        }
        self.collect_memory();
        let state = {
            let mut book = self.book.lock().unwrap();
            // The final record is always written.
            book.saved.remove(&id);
            book.runs.get(&id).map(|r| r.state.clone()).unwrap_or_default()
        };
        self.changed(&id);
        if let Some(bus) = &self.bus {
            bus.publish("hermes_done", json!({"id": id, "state": state}));
        }
        if self.service.options().enabled {
            self.service.sleep_when_idle();
        }
        self.book.lock().unwrap().live.remove(&id);
        let _ = done.send(true);
    }

    /// On another machine its files are not here; nothing is shared then.
    fn bridge(&self) -> Option<&super::bridge::MemoryBridge> {
        self.bridge.as_ref().filter(|_| !self.service.remote())
    }

    fn share_memory(&self) {
        if let Some(Err(e)) = self.bridge().map(|b| b.export()) {
            // A task runs even if sharing failed.
            tracing::warn!("exporting memory to Hermes failed: {e}");
        }
    }

    fn collect_memory(&self) {
        let Some(bridge) = self.bridge() else { return };
        match bridge.import_proposals() {
            Ok(found) if !found.proposed.is_empty() => {
                if let Some(bus) = &self.bus {
                    bus.publish("memory_proposals", json!({"source": "hermes", "ids": found.proposed, "conflicts": found.conflicts}));
                }
            }
            Ok(_) => {}
            Err(e) => tracing::warn!("reading Hermes memory failed: {e}"),
        }
    }

    /// Open what Hermes asked for, only among the apps the user gave it.
    async fn open_requested(&self, id: &str) {
        let mut wanted = vec![];
        self.edit(id, |run| (run.output, wanted) = crate::tools::apps::take_requests(&run.output));
        let Some(apps) = &self.apps else { return };
        for app_id in wanted {
            let Some(app) = apps.get(&app_id).filter(|a| apps.level(a, "hermes") == "open") else {
                self.edit(id, |run| run.opened.push(format!("✕ {app_id}")));
                continue;
            };
            let result = crate::tools::apps::open_app(apps, &app, false).await;
            let mark = if result.is_err() { "✕ " } else { "" };
            self.edit(id, |run| run.opened.push(format!("{mark}{}", app.name)));
            if let Some(bus) = &self.bus {
                let said = result.unwrap_or_else(|e| format!("error: {e}"));
                bus.publish("log", json!({"message": format!("Hermes: {said}")}));
            }
        }
    }

    async fn abort(&self, id: &str) {
        let remote = self.book.lock().unwrap().runs.get(id).map(|r| r.remote_id.clone()).unwrap_or_default();
        if !remote.is_empty() {
            let _ = self.call(Method::POST, &format!("/v1/runs/{remote}/stop"), Some(REQUEST_TIMEOUT)).send().await;
        }
    }

    async fn submit(&self, id: &str) -> Result<String, String> {
        let prompt = self.book.lock().unwrap().runs.get(id).map(|r| r.prompt.clone()).unwrap_or_default();
        let body = json!({
            "input": prompt,
            "instructions": task_instructions(Local::now().date_naive())
                + &self.apps.as_ref().map(|a| a.hermes_note()).unwrap_or_default(),
            "session_id": format!("jarvis-{id}"),
        });
        let resp = self
            .call(Method::POST, "/v1/runs", Some(REQUEST_TIMEOUT))
            // A retried request must never start the task twice.
            .header("Idempotency-Key", id)
            .json(&body)
            .send()
            .await
            .map_err(lost)?;
        let status = resp.status().as_u16();
        if status >= 400 {
            return Err(format!("رفض Hermes المهمة (HTTP {status})."));
        }
        let data: Value = resp.json().await.unwrap_or_default();
        let remote = text(&data["run_id"]);
        if remote.is_empty() {
            return Err("رد Hermes بلا رقم مهمة.".into());
        }
        self.edit(id, |run| {
            run.remote_id = remote.clone();
            run.state = "running".into();
        });
        self.note(id, "بدأ العمل");
        Ok(remote)
    }

    /// Read events until the run ends; fall back to polling if the stream breaks.
    async fn follow(&self, id: &str, remote: &str) -> Result<(), String> {
        let mut seen = HashSet::new();
        for attempt in 1..=RECONNECTS {
            if self.stream(id, remote, &mut seen).await? || self.poll(id, remote, &mut seen).await? {
                return Ok(());
            }
            tokio::time::sleep(self.retry_delay * attempt).await;
        }
        while !self.poll(id, remote, &mut seen).await? {
            tokio::time::sleep((self.retry_delay * 2).max(Duration::from_secs(2))).await;
        }
        Ok(())
    }

    /// True when the run reached its end; a broken stream is not an error.
    async fn stream(&self, id: &str, remote: &str, seen: &mut HashSet<String>) -> Result<bool, String> {
        let Ok(resp) = self.call(Method::GET, &format!("/v1/runs/{remote}/events"), None).send().await else {
            return Ok(false);
        };
        if resp.status().as_u16() >= 400 {
            return Ok(false);
        }
        let lines = sse::lines(resp.bytes_stream());
        futures::pin_mut!(lines);
        while let Some(Ok(line)) = lines.next().await {
            let Some(event) = sse::data(&line).and_then(|d| serde_json::from_str::<Value>(d).ok()) else { continue };
            if event.is_object() && self.handle(id, remote, &event, seen).await? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    async fn poll(&self, id: &str, remote: &str, seen: &mut HashSet<String>) -> Result<bool, String> {
        let resp = self.call(Method::GET, &format!("/v1/runs/{remote}"), Some(REQUEST_TIMEOUT)).send().await.map_err(lost)?;
        let status = resp.status().as_u16();
        if status == 404 {
            return Err("لم يعد Hermes يعرف هذه المهمة.".into());
        }
        if status >= 400 {
            return Ok(false);
        }
        let data: Value = resp.json().await.map_err(lost)?;
        for control in data["pending_controls"].as_array().cloned().unwrap_or_default() {
            let mut event = control.clone();
            event["event"] = json!(format!("{}.request", text(&control["kind"])));
            self.handle(id, remote, &event, seen).await?;
        }
        let status = text(&data["status"]);
        if ENDINGS.contains(&status.as_str()) {
            let mut event = data.clone();
            event["event"] = json!(format!("run.{status}"));
            return self.handle(id, remote, &event, seen).await;
        }
        if status == "unknown" {
            return Err("أُعيد تشغيل Hermes أثناء المهمة ونتيجتها غير معروفة.".into());
        }
        Ok(false)
    }

    /// Apply one event; true when the run reached its end.
    async fn handle(&self, id: &str, remote: &str, event: &Value, seen: &mut HashSet<String>) -> Result<bool, String> {
        let kind = text(&event["event"]);
        match kind.as_str() {
            "tool.started" => self.note(id, &format!("{}: {}", text(&event["tool"]), text(&event["preview"]))),
            "approval.request" => self.approve(id, remote, event, seen).await,
            "clarify.request" => {
                // Nobody is asked in the middle of a background task: let it go on.
                self.note(id, "سؤال من Hermes (تُرك بلا جواب)");
                self.answer(remote, event, seen, "clarify", json!({"answer": "Use your best judgement."})).await;
            }
            _ => {
                let Some(ending) = kind.strip_prefix("run.").filter(|e| ENDINGS.contains(e)) else { return Ok(false) };
                let usage = &event["usage"];
                let model = self.served_model(id, event).await;
                let first = self.service.options().usable_models().first().map(|m| m.model.clone());
                if usage.as_object().is_some_and(|u| !u.is_empty()) {
                    // Hermes's calls go into the same accounting as Jarvis's own.
                    let count = |keys: &[&str]| keys.iter().find_map(|k| usage[*k].as_u64().filter(|n| *n > 0)).unwrap_or(0);
                    let tokens = crate::providers::Usage {
                        input_tokens: count(&["input_tokens", "prompt_tokens"]),
                        output_tokens: count(&["output_tokens", "completion_tokens"]),
                        cached_tokens: count(&["cache_read_tokens"]),
                    };
                    let name = if model.is_empty() { "hermes-agent" } else { model.as_str() };
                    crate::usage::record_usage("hermes", name, "chat", tokens, std::time::Instant::now(), None, false);
                }
                // "completed" with completed:false is a partial answer, not a success.
                let ok = ending == "completed" && event["completed"] != false;
                self.edit(id, |run| {
                    run.tokens = usage["total_tokens"].as_u64().unwrap_or(0);
                    run.fell_back = !model.is_empty() && first.is_some_and(|f| f != model);
                    run.model = clip(&model, 120);
                    run.output = clip(&text(&event["output"]), MAX_OUTPUT);
                    run.state = if ok { "done" } else if ending == "cancelled" { "stopped" } else { "failed" }.into();
                    if run.state == "failed" {
                        let reason = first_of(&[&event["error"], &event["turn_exit_reason"], &json!(kind)]);
                        run.error = explain(&clip(&reason, 300));
                    }
                });
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Which model answered. Hermes may leave it out of the event; its session has it.
    async fn served_model(&self, id: &str, event: &Value) -> String {
        let model = text(&event["runtime"]["model"]);
        if !model.is_empty() {
            return model;
        }
        let asked = self.call(Method::GET, &format!("/api/sessions/jarvis-{id}"), Some(Duration::from_secs(5))).send().await;
        match asked {
            Ok(resp) if resp.status().as_u16() == 200 => {
                resp.json::<Value>().await.map(|data| text(&data["session"]["model"])).unwrap_or_default()
            }
            _ => String::new(),
        }
    }

    async fn approve(&self, id: &str, remote: &str, event: &Value, seen: &mut HashSet<String>) {
        let prompt_id = text(&event["prompt_id"]);
        if prompt_id.is_empty() || seen.contains(&prompt_id) {
            return;
        }
        let command = first_of(&[&event["command"], &event["description"]]);
        self.edit(id, |run| run.state = "waiting".into());
        self.note(id, &format!("ينتظر موافقتك: {command}"));
        let summary = format!(
            "Hermes يريد تنفيذ أمر داخل حاويته: {} — {}",
            clip(&one_line(&command), 300),
            text(&event["description"])
        );
        let arguments = json!({"command": command, "where": "داخل حاوية Hermes"});
        let ask = Ask { always: false, on_screen: true };
        let approved =
            self.permissions.require_with("hermes_approval", &arguments, approval_risk(&command), &summary, ask).await;
        let choice = if approved { "once" } else { "deny" };
        self.answer(remote, event, seen, "approval", json!({"choice": choice})).await;
        self.edit(id, |run| run.state = "running".into());
        self.note(id, if approved { "وافقت على الأمر" } else { "رفضت الأمر" });
    }

    async fn answer(&self, remote: &str, event: &Value, seen: &mut HashSet<String>, route: &str, body: Value) {
        let prompt_id = text(&event["prompt_id"]);
        if prompt_id.is_empty() || !seen.insert(prompt_id.clone()) {
            return;
        }
        let mut payload = json!({"request_id": prompt_id, "execution_generation": event["execution_generation"]});
        payload.as_object_mut().expect("an object").extend(body.as_object().cloned().unwrap_or_default());
        // 409 = already settled or stale: there is nothing left to answer.
        let sent = self.call(Method::POST, &format!("/v1/runs/{remote}/{route}"), Some(REQUEST_TIMEOUT)).json(&payload).send().await;
        if let Err(e) = sent {
            tracing::warn!("answering hermes failed: {e}");
        }
    }
}

fn newest_first<'a>(runs: impl Iterator<Item = &'a HermesRun>) -> Vec<&'a HermesRun> {
    let mut ordered: Vec<&HermesRun> = runs.collect();
    ordered.sort_by(|a, b| b.created.total_cmp(&a.created));
    ordered
}

// -- tools -----------------------------------------------------------------------------

async fn models_tool(runs: &HermesRuns, args: &Value) -> Result<String, String> {
    let mut items = runs.service.options().models;
    let action = Some(arg_str(args, "action")).filter(|a| !a.is_empty()).unwrap_or_else(|| "list".into());
    if action != "list" {
        let wanted = arg_str(args, "model").trim().to_lowercase();
        let found: Vec<usize> =
            (0..items.len()).filter(|&i| !wanted.is_empty() && items[i].model.to_lowercase().contains(&wanted)).collect();
        let exact: Vec<usize> = found.iter().copied().filter(|&i| items[i].model.to_lowercase() == wanted).collect();
        let pick = if exact.is_empty() { &found } else { &exact };
        if pick.len() != 1 {
            let names: Vec<&str> = items.iter().map(|m| m.model.as_str()).collect();
            return Err(format!("name exactly one model of the list: {}", names.join(", ")));
        }
        if runs.active().is_some() {
            return Err("stop the running Hermes task first".into());
        }
        let mut index = pick[0];
        if action == "first" {
            let entry = items.remove(index);
            items.insert(0, entry);
            index = 0;
        }
        items[index].enabled = action != "disable";
        // The list is fixed when the container is created.
        runs.service.stop().await;
        let mut change = Map::new();
        change.insert("models".into(), serde_json::to_value(&items).unwrap_or_default());
        items = runs.service.update_options(&change)?.models;
        runs.service.publish().await;
    }
    if items.is_empty() {
        return Ok("the list is empty; models are added in the settings".into());
    }
    let lines: Vec<String> = items
        .iter()
        .enumerate()
        .map(|(n, m)| format!("{}. {} ({}){}", n + 1, m.model, m.provider, if m.enabled { "" } else { " — off" }))
        .collect();
    Ok(lines.join("\n"))
}

fn status_text(runs: &HermesRuns) -> String {
    if !runs.service.options().enabled {
        return "Hermes is switched off in the settings".into();
    }
    let Some(run) = runs.latest() else { return "no Hermes task yet".into() };
    let mut lines = vec![format!("{} — {}", clip(&run.prompt, 200), run.state)];
    if !run.model.is_empty() {
        lines.push(format!("answered by {}{}", run.model, if run.fell_back { " (fallback)" } else { "" }));
    }
    lines.extend([run.activity, run.error, run.output].into_iter().filter(|l| !l.is_empty()));
    lines.join("\n")
}

/// Chat and voice tools. They explain themselves when Hermes is switched off.
pub fn register(runs: &Arc<HermesRuns>, registry: &mut Registry) {
    let text = || json!({"type": "string"});
    let r = runs.clone();
    registry.add(
        Tool::new(
            "hermes_models",
            "The ranked models of the Hermes agent: list them, put one first, or enable or disable one. \
             When a model cannot answer, Hermes moves to the next.",
            schema(json!({"action": {"type": "string", "enum": ["list", "first", "enable", "disable"]}, "model": text()}), &[]),
            Risk::Write,
            move |args| {
                let r = r.clone();
                async move { models_tool(&r, &args).await }
            },
        )
        .with_assess(|a| Assessment::of(if matches!(arg_str(a, "action").as_str(), "" | "list") { Risk::Read } else { Risk::Write }))
        .with_summary(|a| format!("نماذج Hermes: {} {}", arg_str(a, "action"), clip(&arg_str(a, "model"), 120)))
        .timeout(Some(Duration::from_secs(90)))
        .tags(&["connector"]),
    );
    let r = runs.clone();
    registry.add(
        Tool::new(
            "hermes_run",
            "Hand a long task to the Hermes agent, which works in the background in its own isolated \
             container: multi-step web research, browsing, scripts in its work folder. Not for controlling \
             this computer. Write the prompt in the user's own language, never translated, and include \
             everything it needs to know.",
            schema(json!({"prompt": text()}), &["prompt"]),
            Risk::Write,
            move |args| {
                let r = r.clone();
                async move {
                    let run = r.start(&arg_str(&args, "prompt"))?;
                    Ok(format!(
                        "started Hermes task {} in the background; tell the user it is running and that they can keep talking",
                        run.id
                    ))
                }
            },
        )
        .with_summary(|a| format!("إرسال مهمة إلى Hermes: {}", clip(&arg_str(a, "prompt"), 300)))
        .tags(&["connector"])
        .private(),
    );
    let r = runs.clone();
    registry.add(
        Tool::new("hermes_status", "Progress or result of the current or last Hermes task.", schema(json!({}), &[]), Risk::Read, move |_| {
            let r = r.clone();
            async move { Ok(status_text(&r)) }
        })
        .tags(&["connector"])
        .untrusted(),
    );
    let r = runs.clone();
    registry.add(
        Tool::new(
            "hermes_control",
            "Stop the running Hermes task, or steer it with new guidance.",
            schema(json!({"action": {"type": "string", "enum": ["stop", "steer"]}, "text": text()}), &["action"]),
            Risk::Write,
            move |args| {
                let r = r.clone();
                async move {
                    let Some(run) = r.active() else { return Ok("no Hermes task is running".into()) };
                    if arg_str(&args, "action") == "stop" {
                        r.stop(&run.id).await?;
                        return Ok("the Hermes task was stopped".into());
                    }
                    r.steer(&run.id, &arg_str(&args, "text")).await?;
                    Ok("passed to Hermes".into())
                }
            },
        )
        .with_assess(|a| Assessment::of(if arg_str(a, "action") == "stop" { Risk::Safe } else { Risk::Write }))
        .with_summary(|a| {
            if arg_str(a, "action") == "stop" {
                "إيقاف مهمة Hermes".into()
            } else {
                format!("توجيه Hermes: {}", clip(&arg_str(a, "text"), 200))
            }
        })
        .tags(&["connector"]),
    );
    let r = runs.clone();
    registry.add(
        Tool::new(
            "hermes_power",
            "Switch the Hermes agent on or off (off also stops its container).",
            schema(json!({"on": {"type": "boolean"}}), &["on"]),
            Risk::Dangerous,
            move |args| {
                let r = r.clone();
                async move {
                    let on = arg_bool(&args, "on", false);
                    let mut change = Map::new();
                    change.insert("enabled".into(), json!(on));
                    r.service.update_options(&change)?;
                    if on {
                        r.service.publish().await;
                        let problem = r.service.problem();
                        return Ok(if problem.is_empty() { "Hermes is on; it starts when there is a task".into() } else { problem });
                    }
                    r.shut_down().await;
                    Ok("Hermes is off".into())
                }
            },
        )
        .with_assess(|a| Assessment::of(if arg_bool(a, "on", false) { Risk::Dangerous } else { Risk::Safe }))
        .with_summary(|a| if arg_bool(a, "on", false) { "تشغيل Hermes".into() } else { "إطفاء Hermes".into() })
        .timeout(Some(Duration::from_secs(90)))
        .tags(&["connector"]),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn instructions_name_this_year() {
        let day = NaiveDate::from_ymd_opt(2026, 12, 9).unwrap();
        let text = task_instructions(day);
        assert!(text.starts_with("Today is 2026-12-09.") && text.contains("look for 2026,"));
    }

    #[test]
    fn provider_errors_are_explained() {
        assert!(explain("HTTP 429 per-day limit").starts_with("انتهى حد اليوم"));
        assert!(explain("HTTP 401").starts_with("مزود النموذج رفض المفتاح"));
        assert_eq!(explain("boom"), "boom");
    }

    #[test]
    fn approvals_are_never_below_a_write() {
        assert_eq!(approval_risk(""), Risk::Write);
        assert_eq!(approval_risk("ls /work"), Risk::Write);
        assert_eq!(approval_risk("rm -rf /"), Risk::Dangerous);
    }

    #[test]
    fn unfinished_runs_are_failed_on_load() {
        let run = HermesRun::from_value(&json!({"id": "hr_1", "prompt": "x", "state": "running", "created": 1.0})).unwrap();
        assert_eq!(run.state, "failed");
        assert!(HermesRun::from_value(&json!({"prompt": "no id"})).is_none());
        let saved = serde_json::to_value(&run).unwrap();
        assert!(saved.get("remote_id").is_none() && saved.get("stop_asked").is_none());
    }
}
