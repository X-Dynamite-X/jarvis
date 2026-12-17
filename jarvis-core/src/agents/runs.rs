//! Task runs: a goal becomes a checklist, is worked through step by step, then checked.
//!
//! A run never says "done" on the model's word alone. The last phase looks at the machine
//! with read-only tools; without such evidence the run ends as `done_unverified`.
//! Runs are kept in `task_runs.json`, in the Python version's layout.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex, OnceLock};

use futures::future::BoxFuture;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::sync::{oneshot, watch, Notify};

use crate::events::{now, EventBus};
use crate::life::store::JsonFile;
use crate::loop_guard::{LoopGuard, Verdict};
use crate::permissions::{unattended, Risk, UNATTENDED};
use crate::providers::{Catalog, Message, ToolCall, ToolSpec};
use crate::quick::QuickModel;
use crate::tools::{arg_str, schema, Later, Registry, Tool};

const MAX_STEPS: usize = 6;
/// Tool rounds per step.
const MAX_ROUNDS: usize = 8;
const MAX_OUTPUT: usize = 6_000;
const KEEP_RUNS: usize = 30;
const NOTE: usize = 400;
const INTERRUPTED: &str = "توقفت لأن Jarvis أُغلق أثناء التنفيذ. اضغط «أكمل» لمتابعتها.";
/// The chat tools that steer runs: a run does not get them itself.
pub const RUN_TOOLS: [&str; 4] = ["start_task", "task_status", "task_control", "task_answer"];
const ASK: &str = "task_ask";

const PLAN_PROMPT: &str = "Turn the goal into the shortest possible checklist (1 to {limit} steps,
usually 1 to 3). Each step is an outcome (\"count the files\", \"write the report\"), reached with
direct tools for files, commands, documents and the web. Never plan opening a terminal, typing
commands by hand or closing windows. No step for checking the result: that is automatic.
Answer with ONE JSON object and nothing else: {\"steps\": [\"...\", \"...\"]}
Write the steps in the language of the goal.

Goal: {goal}";

const WORK_PROMPT: &str = "You carry out one task for the user with tools, step by step.
Goal: {goal}
Checklist:
{checklist}

Work ONLY on step {number}: {step}
Use tools to do it. When the step is finished answer in one or two sentences with what you did.
If it cannot be done, answer with FAILED: and the reason. Never claim something you did not do.";

const VERIFY_PROMPT: &str = "A task was carried out. Check on the machine whether the goal was really reached.
Goal: {goal}
What was reported:
{report}

Use the read-only tools to look (list folders, read files, system state…), then answer with ONE
JSON object: {\"verified\": true|false, \"evidence\": \"what you saw\"}. verified must be false when you
could not look.";

const RECHECK_PROMPT: &str = "Jarvis was closed while it was doing one step of a task. Before doing the
step again (which could do it twice), look on the machine whether it was already done.
Goal: {goal}
The step: {step}

Use the read-only tools to look, then answer with ONE JSON object:
{\"done\": true|false, \"evidence\": \"what you saw\"}. done must be false when you could not look.";

/// A run's state, as the dashboard shows it.
pub mod state {
    pub const PLANNING: &str = "planning";
    pub const RUNNING: &str = "running";
    pub const PAUSED: &str = "paused";
    pub const WAITING: &str = "waiting";
    pub const VERIFYING: &str = "verifying";
    pub const DONE: &str = "done";
    pub const UNVERIFIED: &str = "done_unverified";
    pub const FAILED: &str = "failed";
    pub const CANCELLED: &str = "cancelled";
    /// Jarvis stopped in the middle; it waits for you to continue it.
    pub const INTERRUPTED: &str = "interrupted";
    pub const FINAL: [&str; 5] = [DONE, UNVERIFIED, FAILED, CANCELLED, INTERRUPTED];

    pub fn is_final(state: &str) -> bool {
        FINAL.contains(&state)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Step {
    pub text: String,
    /// todo | doing | done | failed
    #[serde(default = "todo")]
    pub state: String,
    #[serde(default)]
    pub note: String,
}

fn todo() -> String {
    "todo".into()
}

impl Step {
    fn new(text: &str) -> Self {
        Self { text: text.into(), state: todo(), note: String::new() }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TaskRun {
    pub id: String,
    pub goal: String,
    pub model: String,
    pub state: String,
    #[serde(default)]
    pub steps: Vec<Step>,
    #[serde(default)]
    pub question: String,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub evidence: String,
    #[serde(default)]
    pub created: f64,
    #[serde(default)]
    pub finished: f64,
}

/// One tool call of a run, for the learning loop.
#[derive(Debug, Clone, Serialize)]
pub struct Call {
    pub name: String,
    pub ok: bool,
    pub untrusted: bool,
}

/// What a run did, for the learning loop to look at.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Trace {
    pub calls: Vec<Call>,
    pub questions: Vec<String>,
}

/// Told about each finished run (not about interrupted ones).
pub type Learner = Arc<dyn Fn(TaskRun, Trace) -> BoxFuture<'static, ()> + Send + Sync>;

/// The handles of a run in progress; not saved.
struct Live {
    stop: Arc<Notify>,
    resume: watch::Sender<bool>,
    finished: watch::Sender<bool>,
    answer: Option<oneshot::Sender<String>>,
    before_pause: String,
    trace: Trace,
}

impl Live {
    fn new() -> Self {
        Self {
            stop: Arc::new(Notify::new()),
            resume: watch::Sender::new(true),
            finished: watch::Sender::new(false),
            answer: None,
            before_pause: state::RUNNING.into(),
            trace: Trace::default(),
        }
    }
}

#[derive(Default)]
struct Book {
    runs: BTreeMap<String, TaskRun>,
    live: HashMap<String, Live>,
    /// Started in incognito: never written to disk.
    hidden: HashSet<String>,
}

impl Book {
    fn newest_first(&self) -> Vec<&TaskRun> {
        let mut runs: Vec<&TaskRun> = self.runs.values().collect();
        runs.sort_by(|a, b| b.created.total_cmp(&a.created));
        runs
    }

    fn active(&self) -> Option<&TaskRun> {
        self.newest_first().into_iter().find(|r| !state::is_final(&r.state))
    }
}

/// The first JSON object in a model's answer.
pub fn parse_json(text: &str) -> Result<serde_json::Map<String, Value>, String> {
    static OBJECT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)\{.*\}").unwrap());
    OBJECT
        .find(text)
        .and_then(|m| serde_json::from_str::<Value>(m.as_str()).ok())
        .and_then(|v| v.as_object().cloned())
        .ok_or_else(|| "the model did not answer with a JSON object".into())
}

fn cut(text: &str, limit: usize) -> String {
    text.chars().take(limit).collect()
}

fn fill(template: &str, values: &[(&str, &str)]) -> String {
    values.iter().fold(template.to_string(), |text, (key, value)| text.replace(&format!("{{{key}}}"), value))
}

/// How a run's work ended before its last phase.
enum Ended {
    Stopped,
    Failed(String),
}

pub struct TaskRunner {
    catalog: Arc<Catalog>,
    tools: Later,
    bus: EventBus,
    default_model: String,
    max_tokens: u32,
    incognito: Arc<AtomicBool>,
    file: JsonFile,
    book: Mutex<Book>,
    closing: AtomicBool,
    learner: OnceLock<Learner>,
}

impl TaskRunner {
    pub fn new(data: &std::path::Path, catalog: Arc<Catalog>, registry: &Registry, default_model: &str, max_tokens: u32) -> Arc<Self> {
        let file = JsonFile::new(data.join("task_runs.json"));
        let mut book = Book::default();
        for item in file.read::<Vec<Value>>() {
            let Ok(mut run) = serde_json::from_value::<TaskRun>(item) else { continue };
            if !state::is_final(&run.state) {
                // Its finished steps are kept: "continue" carries on from where it stopped.
                run.state = state::INTERRUPTED.into();
                run.question.clear();
                run.summary = INTERRUPTED.into();
            }
            book.runs.insert(run.id.clone(), run);
        }
        Arc::new(Self {
            catalog,
            tools: registry.later(),
            bus: registry.bus.clone().unwrap_or_default(),
            default_model: default_model.into(),
            max_tokens,
            incognito: registry.incognito.clone(),
            file,
            book: Mutex::new(book),
            closing: AtomicBool::new(false),
            learner: OnceLock::new(),
        })
    }

    /// Set when the learning loop is on.
    pub fn set_learner(&self, learner: Learner) {
        let _ = self.learner.set(learner);
    }

    // ------------------------------------------------------------------ the record

    fn save(&self, book: &Book) {
        let mut keep: Vec<&TaskRun> = book.runs.values().filter(|r| !book.hidden.contains(&r.id)).collect();
        keep.sort_by(|a, b| a.created.total_cmp(&b.created));
        let keep = &keep[keep.len().saturating_sub(KEEP_RUNS)..];
        if let Err(e) = self.file.write(&keep) {
            tracing::warn!("saving task runs failed: {e}");
        }
    }

    /// Change a run, save the list and tell the dashboard.
    fn change<R>(&self, id: &str, edit: impl FnOnce(&mut TaskRun) -> R) -> Option<R> {
        let mut book = self.book.lock().unwrap();
        let run = book.runs.get_mut(id)?;
        let result = edit(run);
        let shown = serde_json::to_value(&*run).unwrap_or_default();
        self.save(&book);
        drop(book);
        self.bus.publish("task_run", json!({"run": shown}));
        Some(result)
    }

    fn snapshot(&self, id: &str) -> Option<TaskRun> {
        self.book.lock().unwrap().runs.get(id).cloned()
    }

    pub fn list(&self) -> Vec<TaskRun> {
        self.book.lock().unwrap().newest_first().into_iter().take(KEEP_RUNS).cloned().collect()
    }

    pub fn get(&self, id: &str) -> Option<TaskRun> {
        self.snapshot(id)
    }

    pub fn active(&self) -> Option<TaskRun> {
        self.book.lock().unwrap().active().cloned()
    }

    /// The running task, else the newest one.
    pub fn latest(&self) -> Option<TaskRun> {
        let book = self.book.lock().unwrap();
        book.active().or_else(|| book.newest_first().first().copied()).cloned()
    }

    // ------------------------------------------------------------------ control

    pub fn start(self: &Arc<Self>, goal: &str, model: &str) -> Result<TaskRun, String> {
        let goal = goal.split_whitespace().collect::<Vec<_>>().join(" ");
        if goal.is_empty() {
            return Err("goal is required".into());
        }
        let reference = if model.trim().is_empty() { self.default_model.clone() } else { model.trim().to_string() };
        self.catalog.resolve(&reference).map_err(|e| e.to_string())?;
        let run = TaskRun {
            id: format!("run_{}", &uuid::Uuid::new_v4().simple().to_string()[..8]),
            goal: cut(&goal, 500),
            model: reference,
            state: state::PLANNING.into(),
            steps: vec![],
            question: String::new(),
            summary: String::new(),
            evidence: String::new(),
            created: now(),
            finished: 0.0,
        };
        {
            let mut book = self.book.lock().unwrap();
            if book.active().is_some() {
                return Err("another task is still running".into());
            }
            if self.incognito.load(Ordering::Relaxed) {
                book.hidden.insert(run.id.clone());
            }
            book.runs.insert(run.id.clone(), run.clone());
        }
        self.launch(&run.id, false);
        Ok(run)
    }

    /// Continue a task Jarvis was closed in the middle of: finished steps are not redone.
    pub fn carry_on(self: &Arc<Self>, id: &str) -> Result<TaskRun, String> {
        {
            let book = self.book.lock().unwrap();
            let run = book.runs.get(id).filter(|r| r.state == state::INTERRUPTED).ok_or("this task was not interrupted")?;
            if book.active().is_some() {
                return Err("another task is still running".into());
            }
            self.catalog.resolve(&run.model).map_err(|e| e.to_string())?;
        }
        self.change(id, |run| {
            run.state = state::RUNNING.into();
            run.summary.clear();
            run.finished = 0.0;
        });
        self.launch(id, true);
        Ok(self.snapshot(id).expect("the run exists"))
    }

    fn launch(self: &Arc<Self>, id: &str, resuming: bool) {
        let live = Live::new();
        let stop = live.stop.clone();
        self.book.lock().unwrap().live.insert(id.into(), live);
        self.change(id, |_| ());
        let work = crate::usage::with_role("task", self.clone().drive(id.to_string(), resuming, stop));
        // A run started by an unattended job stays unattended.
        match unattended() {
            Some(deferred) => tokio::spawn(UNATTENDED.scope(deferred, work)),
            None => tokio::spawn(work),
        };
    }

    /// The run in progress with this id: its live handles, under the lock.
    fn with_live<R>(&self, id: &str, act: impl FnOnce(&mut TaskRun, &mut Live) -> R) -> Result<R, String> {
        let mut book = self.book.lock().unwrap();
        let Book { runs, live, .. } = &mut *book;
        match (runs.get_mut(id), live.get_mut(id)) {
            (Some(run), Some(live)) if !state::is_final(&run.state) => Ok(act(run, live)),
            _ => Err("no running task with this id".into()),
        }
    }

    pub fn pause(&self, id: &str) -> Result<TaskRun, String> {
        self.with_live(id, |run, live| {
            if run.state != state::PAUSED {
                live.before_pause = std::mem::replace(&mut run.state, state::PAUSED.into());
                live.resume.send_replace(false);
            }
        })?;
        self.change(id, |run| run.clone()).ok_or_else(|| "no running task with this id".into())
    }

    pub fn resume(&self, id: &str) -> Result<TaskRun, String> {
        self.with_live(id, |run, live| {
            if run.state == state::PAUSED {
                run.state = live.before_pause.clone();
                live.resume.send_replace(true);
            }
        })?;
        self.change(id, |run| run.clone()).ok_or_else(|| "no running task with this id".into())
    }

    pub fn cancel(&self, id: &str) -> Result<TaskRun, String> {
        self.with_live(id, |run, live| {
            live.stop.notify_one();
            run.clone()
        })
    }

    pub fn answer(&self, id: &str, text: &str) -> Result<TaskRun, String> {
        self.with_live(id, |run, live| {
            let sender = live.answer.take().ok_or("the task is not waiting for an answer")?;
            let _ = sender.send(text.trim().to_string());
            Ok(run.clone())
        })?
    }

    /// Wait until the run reaches a final state.
    pub async fn wait(&self, id: &str) -> Option<TaskRun> {
        let finished = self.book.lock().unwrap().live.get(id).map(|l| l.finished.subscribe());
        if let Some(mut finished) = finished {
            let _ = finished.wait_for(|done| *done).await;
        }
        self.snapshot(id)
    }

    /// Stop every run so that it can be continued after the restart.
    pub async fn close(&self) {
        self.closing.store(true, Ordering::Relaxed);
        let running: Vec<String> = {
            let book = self.book.lock().unwrap();
            book.live.iter().filter(|(id, _)| book.runs.get(*id).is_some_and(|r| !state::is_final(&r.state)))
                .map(|(id, live)| {
                    live.stop.notify_one();
                    id.clone()
                })
                .collect()
        };
        for id in running {
            self.wait(&id).await;
        }
    }

    // ------------------------------------------------------------------ work

    async fn drive(self: Arc<Self>, id: String, resuming: bool, stop: Arc<Notify>) {
        let outcome = tokio::select! {
            result = self.work_through(&id, resuming) => result.map_err(Ended::Failed),
            () = stop.notified() => Err(Ended::Stopped),
        };
        let closing = self.closing.load(Ordering::Relaxed);
        let finished = self.change(&id, |run| {
            match outcome {
                Ok(()) => {}
                Err(Ended::Stopped) if closing => {
                    run.state = state::INTERRUPTED.into();
                    run.summary = INTERRUPTED.into();
                }
                Err(Ended::Stopped) => run.state = state::CANCELLED.into(),
                Err(Ended::Failed(reason)) => {
                    tracing::warn!("task run failed: {reason}");
                    run.state = state::FAILED.into();
                    run.summary = cut(&reason, NOTE);
                }
            }
            run.question.clear();
            run.finished = now();
            if run.state != state::INTERRUPTED {
                for step in run.steps.iter_mut().filter(|s| s.state == "doing") {
                    step.state = "failed".into();
                }
            }
            run.clone()
        });
        let trace = {
            let mut book = self.book.lock().unwrap();
            book.live.get_mut(&id).map(|live| {
                live.finished.send_replace(true);
                live.answer = None;
                std::mem::take(&mut live.trace)
            })
        };
        if let (Some(run), Some(trace), Some(learner)) = (finished, trace, self.learner.get()) {
            if run.state != state::INTERRUPTED {
                tokio::spawn(learner(run, trace));
            }
        }
    }

    async fn work_through(&self, id: &str, resuming: bool) -> Result<(), String> {
        let run = self.snapshot(id).ok_or("the run is gone")?;
        if !resuming || run.steps.is_empty() {
            self.plan(&run).await?;
        }
        let count = self.snapshot(id).map_or(0, |r| r.steps.len());
        for index in 0..count {
            let step = self.snapshot(id).ok_or("the run is gone")?.steps[index].clone();
            if step.state == "done" {
                continue; // finished before Jarvis was closed
            }
            self.checkpoint(id).await;
            self.change(id, |run| run.state = state::RUNNING.into());
            if step.state == "doing" && self.already_done(id, &step).await {
                self.change(id, |run| run.steps[index].state = "done".into());
                continue;
            }
            self.change(id, |run| run.steps[index].state = "doing".into());
            let report = self.work(id, index).await?;
            let failed = report.is_empty() || report.to_uppercase().starts_with("FAILED");
            let note = if report.is_empty() { "no answer".to_string() } else { cut(&report, NOTE) };
            self.change(id, |run| {
                run.steps[index].state = (if failed { "failed" } else { "done" }).into();
                run.steps[index].note = note.clone();
                if failed {
                    run.state = state::FAILED.into();
                    run.summary = note.clone();
                }
            });
            if failed {
                return Ok(());
            }
        }
        self.checkpoint(id).await;
        self.change(id, |run| run.state = state::VERIFYING.into());
        let (verified, evidence) = self.verify(id).await?;
        self.change(id, |run| {
            run.state = (if verified { state::DONE } else { state::UNVERIFIED }).into();
            run.summary = run.steps.last().map(|s| s.note.clone()).unwrap_or_default();
            run.evidence = evidence;
        });
        Ok(())
    }

    /// Wait here while the run is paused.
    async fn checkpoint(&self, id: &str) {
        let resume = self.book.lock().unwrap().live.get(id).map(|l| l.resume.subscribe());
        if let Some(mut resume) = resume {
            let _ = resume.wait_for(|go| *go).await;
        }
    }

    async fn plan(&self, run: &TaskRun) -> Result<(), String> {
        let prompt = fill(PLAN_PROMPT, &[("goal", &run.goal), ("limit", &MAX_STEPS.to_string())]);
        let reply = self.catalog.complete(&run.model, vec![Message::user(prompt)], 700).await.map_err(|e| e.to_string())?;
        let texts: Vec<String> = parse_json(&reply)
            .ok()
            .and_then(|o| o.get("steps").and_then(Value::as_array).cloned())
            .unwrap_or_default()
            .iter()
            .map(|s| {
                let text = s.as_str().map_or_else(|| s.to_string(), String::from);
                text.split_whitespace().collect::<Vec<_>>().join(" ")
            })
            .filter(|t| !t.is_empty())
            .collect();
        let mut steps: Vec<Step> = texts.iter().map(|t| Step::new(&cut(t, 200))).take(MAX_STEPS).collect();
        if steps.is_empty() {
            steps.push(Step::new(&run.goal));
        }
        self.change(&run.id, |run| run.steps = steps);
        Ok(())
    }

    fn registry(&self) -> Result<Arc<Registry>, String> {
        self.tools.get().ok_or_else(|| "the tools are not ready".into())
    }

    fn specs(&self, model: &str, query: &str) -> Result<Vec<ToolSpec>, String> {
        let registry = self.registry()?;
        let profile = match self.catalog.resolve(model) {
            // A coding agent works through a task by itself: it is shown every tool.
            Ok((provider, _)) if provider.kind() != "cli" => self.catalog.tools_profile(provider.as_ref(), "auto"),
            _ => "full",
        };
        Ok(registry.specs_for(profile, Some(query)).into_iter().filter(|s| !RUN_TOOLS.contains(&s.name.as_str())).collect())
    }

    /// Tools that only look: reading tools, and the shell (each command is checked).
    fn read_specs(&self, model: &str, query: &str) -> Result<Vec<ToolSpec>, String> {
        let registry = self.registry()?;
        Ok(self
            .specs(model, query)?
            .into_iter()
            .filter(|s| {
                ["run_shell", "read_file", "search_text"].contains(&s.name.as_str())
                    || registry.tool(&s.name).is_some_and(|t| (t.assess)(&json!({})).risk == Risk::Read)
            })
            .collect())
    }

    async fn work(&self, id: &str, index: usize) -> Result<String, String> {
        let run = self.snapshot(id).ok_or("the run is gone")?;
        let step = &run.steps[index];
        let checklist = run
            .steps
            .iter()
            .enumerate()
            .map(|(i, s)| {
                let mark = if s.state == "done" { "x" } else { " " };
                let note = if s.note.is_empty() { String::new() } else { format!(" — {}", s.note) };
                format!("{}. [{mark}] {}{note}", i + 1, s.text)
            })
            .collect::<Vec<_>>()
            .join("\n");
        let system = fill(WORK_PROMPT, &[
            ("goal", &run.goal),
            ("checklist", &checklist),
            ("number", &(index + 1).to_string()),
            ("step", &step.text),
        ]);
        let mut specs = self.specs(&run.model, &format!("{} {}", run.goal, step.text))?;
        specs.push(ToolSpec {
            name: ASK.into(),
            description: "Ask the user one question when the task cannot continue without the answer.".into(),
            parameters: schema(json!({"question": {"type": "string"}}), &["question"]),
        });
        let (reply, worked) = self.tool_loop(&run, &system, &step.text, specs, false).await?;
        if reply.is_empty() && worked > 0 {
            // Small models often stop silently after the tools ran. The final check decides.
            return Ok(format!("({worked} tool calls done, no report)"));
        }
        Ok(reply)
    }

    /// Was the step that was running when Jarvis closed finished after all?
    async fn already_done(&self, id: &str, step: &Step) -> bool {
        let Some(run) = self.snapshot(id) else { return false };
        let Ok(specs) = self.read_specs(&run.model, &format!("{} list read file folder {}", run.goal, step.text)) else {
            return false;
        };
        if specs.is_empty() {
            return false;
        }
        let system = fill(RECHECK_PROMPT, &[("goal", &run.goal), ("step", &step.text)]);
        let Ok((reply, looked)) = self.tool_loop(&run, &system, "Look now.", specs, true).await else { return false };
        let Ok(result) = parse_json(&reply) else { return false };
        if result.get("done") == Some(&Value::Bool(true)) && looked > 0 {
            let evidence = result.get("evidence").and_then(Value::as_str).unwrap_or("");
            let index = run.steps.iter().position(|s| s == step).unwrap_or(0);
            self.change(id, |run| run.steps[index].note = cut(&format!("تمّت قبل الإغلاق: {evidence}"), NOTE));
            return true;
        }
        false
    }

    async fn verify(&self, id: &str) -> Result<(bool, String), String> {
        let run = self.snapshot(id).ok_or("the run is gone")?;
        let report = run.steps.iter().map(|s| format!("- {}: {}", s.text, s.note)).collect::<Vec<_>>().join("\n");
        let specs = self.read_specs(&run.model, &format!("{} list read file folder {report}", run.goal))?;
        if specs.is_empty() {
            return Ok((false, "no read-only tool fits this goal".into()));
        }
        let system = fill(VERIFY_PROMPT, &[("goal", &run.goal), ("report", &report)]);
        let (reply, looked) = self.tool_loop(&run, &system, "Check it now.", specs, true).await?;
        let Ok(result) = parse_json(&reply) else {
            return Ok((false, "the check gave no clear answer".into()));
        };
        let evidence = cut(result.get("evidence").and_then(Value::as_str).unwrap_or(""), NOTE);
        // Believing needs looking: a verdict without one successful read is not evidence.
        Ok((result.get("verified") == Some(&Value::Bool(true)) && looked > 0, evidence))
    }

    /// Model turns and tool calls until the model answers in words; (answer, successful calls).
    async fn tool_loop(&self, run: &TaskRun, system: &str, request: &str, specs: Vec<ToolSpec>, read_only: bool) -> Result<(String, usize), String> {
        let allowed: HashSet<String> = specs.iter().map(|s| s.name.clone()).collect();
        let mut messages = vec![Message::system(system), Message::user(request)];
        let mut successes = 0;
        // Nobody watches a task run: a call going in circles is refused, not just noted.
        let mut guard = LoopGuard::new(true);
        for _ in 0..MAX_ROUNDS {
            self.checkpoint(&run.id).await;
            let done = self.catalog.chat(&run.model, messages.clone(), specs.clone(), self.max_tokens).await.map_err(|e| e.to_string())?;
            if done.calls.is_empty() {
                return Ok((done.text.trim().to_string(), successes));
            }
            messages.push(Message { role: "assistant".into(), content: done.text, tool_calls: done.calls.clone(), ..Default::default() });
            for call in &done.calls {
                self.checkpoint(&run.id).await;
                let (output, ok) = match guard.check(&call.name, &call.arguments) {
                    Verdict::Block(note) => (format!("error: {note}"), false),
                    Verdict::Warn(note) => {
                        let (output, ok) = self.call(run, call, &allowed, read_only).await;
                        (format!("{output}\n\n({note})"), ok)
                    }
                    Verdict::Ok => self.call(run, call, &allowed, read_only).await,
                };
                successes += usize::from(ok);
                messages.push(Message::tool(call, cut(&output, MAX_OUTPUT)));
            }
        }
        Ok(("FAILED: too many tool calls without finishing".into(), successes))
    }

    async fn call(&self, run: &TaskRun, call: &ToolCall, allowed: &HashSet<String>, read_only: bool) -> (String, bool) {
        if !allowed.contains(&call.name) {
            return (format!("error: {} is not available here", call.name), false);
        }
        if call.name == ASK {
            return (self.ask(&run.id, &arg_str(&call.arguments, "question")).await, false);
        }
        let Ok(registry) = self.registry() else { return ("error: the tools are not ready".into(), false) };
        let Some(tool) = registry.tool(&call.name) else { return (format!("error: unknown tool {}", call.name), false) };
        if read_only && (tool.assess)(&call.arguments).risk != Risk::Read {
            return ("error: only read-only calls are allowed while checking".into(), false);
        }
        let untrusted = tool.untrusted_output;
        let result = registry.execute(&call.name, call.arguments.clone()).await;
        if !read_only {
            let _ = self.with_live(&run.id, |_, live| {
                live.trace.calls.push(Call { name: call.name.clone(), ok: result.ok, untrusted });
            });
        }
        (result.for_model(), result.ok)
    }

    async fn ask(&self, id: &str, question: &str) -> String {
        let question = question.trim();
        if question.is_empty() {
            return "error: question is required".into();
        }
        if unattended().is_some() {
            return format!(
                "Nobody is here to answer (scheduled job). Continue with what is safe and note the open \
                 question in your final report: {}",
                cut(question, 200)
            );
        }
        let (sender, receiver) = oneshot::channel();
        let Ok(before) = self.with_live(id, |run, live| {
            live.answer = Some(sender);
            std::mem::replace(&mut run.state, state::WAITING.into())
        }) else {
            return "error: the task is gone".into();
        };
        self.change(id, |run| run.question = cut(question, NOTE));
        let answer = receiver.await.unwrap_or_default();
        let _ = self.with_live(id, |run, live| {
            live.trace.questions.push(cut(question, 200));
            run.question.clear();
            if run.state == state::PAUSED {
                // Paused while waiting: continue as before the question.
                live.before_pause = before.clone();
            } else {
                run.state = before.clone();
            }
        });
        self.change(id, |_| ());
        let answer = if answer.is_empty() { "(nothing)".to_string() } else { answer };
        format!("The user answered: {answer}")
    }
}

// ---------------------------------------------------------------------------
// Chat tools
// ---------------------------------------------------------------------------

fn status_text(run: &TaskRun) -> String {
    let mut lines = vec![format!("{} — {}", run.goal, run.state)];
    for step in &run.steps {
        let mark = match step.state.as_str() {
            "done" => "x",
            "doing" => "~",
            "failed" => "!",
            _ => " ",
        };
        lines.push(format!("[{mark}] {}", step.text));
    }
    if !run.question.is_empty() {
        lines.push(format!("waiting for your answer: {}", run.question));
    }
    if run.state == state::UNVERIFIED {
        lines.push("carried out, but the result could not be confirmed".into());
    }
    lines.join("\n")
}

fn control(runner: &Arc<TaskRunner>, action: &str) -> String {
    if action == "continue" {
        let stopped = runner.list().into_iter().find(|r| r.state == state::INTERRUPTED);
        let Some(run) = stopped else { return "no interrupted task to continue".into() };
        return match runner.carry_on(&run.id) {
            Ok(_) => format!("continuing: {}", run.goal),
            Err(e) => format!("error: {e}"),
        };
    }
    let Some(run) = runner.active() else { return "no task is running".into() };
    let done = match action {
        "pause" => runner.pause(&run.id),
        "resume" => runner.resume(&run.id),
        "cancel" => runner.cancel(&run.id),
        _ => return "action must be pause, resume or cancel".into(),
    };
    match done {
        Ok(_) => format!("task {action} done"),
        Err(e) => format!("error: {e}"),
    }
}

/// Chat tools to start and steer task runs, on the conversation's active model.
pub fn register(runner: &Arc<TaskRunner>, model: Arc<QuickModel>, registry: &mut Registry) {
    let r = runner.clone();
    registry.add(
        Tool::new("start_task", "Start a multi-step task that runs in the background with a checklist and a \
            final check. Use it for work that needs several actions.",
            schema(json!({"goal": {"type": "string"}}), &["goal"]), Risk::Safe,
            move |a| {
                let (r, model) = (r.clone(), model.clone());
                async move {
                    let run = r.start(&arg_str(&a, "goal"), &model.reference())?;
                    Ok(format!("started task {}; its checklist and progress are on the task card", run.id))
                }
            })
            .with_summary(|a| format!("بدء مهمة: {}", arg_str(a, "goal")))
            .tags(&["task"]),
    );
    let r = runner.clone();
    registry.add(
        Tool::new("task_status", "Progress of the current or last background task.", schema(json!({}), &[]), Risk::Read,
            move |_| {
                let r = r.clone();
                async move { Ok(r.latest().map_or_else(|| "no tasks yet".into(), |run| status_text(&run))) }
            })
            .tags(&["task"]),
    );
    let r = runner.clone();
    registry.add(
        Tool::new("task_control", "Pause, resume or cancel the running background task.",
            schema(json!({"action": {"type": "string", "enum": ["pause", "resume", "cancel", "continue"]}}), &["action"]),
            Risk::Safe,
            move |a| {
                let r = r.clone();
                async move { Ok(control(&r, &arg_str(&a, "action"))) }
            })
            .tags(&["task"]),
    );
    let r = runner.clone();
    registry.add(
        Tool::new("task_answer", "Pass the user's answer to the question a background task asked.",
            schema(json!({"answer": {"type": "string"}}), &["answer"]), Risk::Safe,
            move |a| {
                let r = r.clone();
                async move {
                    let Some(run) = r.active() else { return Ok("no task is running".into()) };
                    r.answer(&run.id, &arg_str(&a, "answer"))?;
                    Ok("answer passed to the task".into())
                }
            })
            .tags(&["task"]),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::permissions::PermissionManager;
    use crate::providers::testing::{calls, says, Scripted};
    use crate::providers::StreamEvent;
    use std::time::Duration;

    struct Setup {
        runner: Arc<TaskRunner>,
        _registry: Arc<Registry>,
        provider: Arc<Scripted>,
        dir: tempfile::TempDir,
    }

    fn setup(rounds: Vec<Vec<StreamEvent>>) -> Setup {
        let dir = tempfile::tempdir().unwrap();
        let provider = Scripted::new(rounds);
        let mut registry = Registry::new(PermissionManager::new("full", None, 1.0).unwrap(), Some(EventBus::new()));
        registry.add(Tool::new("touch", "make the file", json!({}), Risk::Write, |_| async { Ok("made".to_string()) }));
        registry.add(Tool::new("look", "look at the file", json!({}), Risk::Read, |_| async { Ok("it is there".to_string()) }));
        let runner = TaskRunner::new(dir.path(), Arc::new(provider.catalog()), &registry, "fake/m", 500);
        let registry = registry.share();
        Setup { runner, _registry: registry, provider, dir }
    }

    async fn until(runner: &TaskRunner, id: &str, wanted: &str) {
        for _ in 0..200 {
            if runner.get(id).is_some_and(|r| r.state == wanted) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        panic!("the run never became {wanted}: {:?}", runner.get(id));
    }

    #[tokio::test]
    async fn a_run_is_planned_worked_and_verified() {
        let s = setup(vec![
            says("{\"steps\": [\"make the file\"]}"),
            calls("touch", json!({})),
            says("made the file"),
            calls("look", json!({})),
            says("{\"verified\": true, \"evidence\": \"saw it\"}"),
        ]);
        let run = s.runner.start("make a file", "").unwrap();
        assert!(s.runner.start("another", "").is_err(), "one task at a time");
        let run = s.runner.wait(&run.id).await.unwrap();
        assert_eq!(run.state, "done", "{run:?}");
        assert_eq!(run.steps, vec![Step { text: "make the file".into(), state: "done".into(), note: "made the file".into() }]);
        assert_eq!((run.summary.as_str(), run.evidence.as_str()), ("made the file", "saw it"));
        // The checking phase only gets tools that look.
        let seen = s.provider.seen.lock().unwrap();
        let names: Vec<&str> = seen[3].tools.iter().map(|t| t.name.as_str()).collect();
        assert!(names.contains(&"look") && !names.contains(&"touch"), "{names:?}");
        let saved: Vec<Value> = serde_json::from_str(&std::fs::read_to_string(s.dir.path().join("task_runs.json")).unwrap()).unwrap();
        assert_eq!(saved[0]["state"], "done");
    }

    #[tokio::test]
    async fn a_verdict_without_looking_is_not_evidence() {
        let s = setup(vec![
            says("{\"steps\": [\"x\"]}"),
            says("done it"),
            says("{\"verified\": true, \"evidence\": \"trust me\"}"),
        ]);
        let run = s.runner.start("x", "").unwrap();
        assert_eq!(s.runner.wait(&run.id).await.unwrap().state, "done_unverified");
    }

    #[tokio::test]
    async fn a_failed_step_ends_the_run() {
        let s = setup(vec![says("not json"), says("FAILED: no disk")]);
        let run = s.runner.start("write a report", "").unwrap();
        let run = s.runner.wait(&run.id).await.unwrap();
        assert_eq!(run.steps[0].text, "write a report", "the goal is the plan when none came");
        assert_eq!((run.state.as_str(), run.summary.as_str()), ("failed", "FAILED: no disk"));
    }

    #[tokio::test]
    async fn questions_wait_for_the_answer_and_cancel_stops() {
        let s = setup(vec![
            says("{\"steps\": [\"a\"]}"),
            calls(ASK, json!({"question": "which folder?"})),
            calls(ASK, json!({"question": "sure?"})),
        ]);
        let run = s.runner.start("a", "").unwrap();
        until(&s.runner, &run.id, "waiting").await;
        assert_eq!(s.runner.get(&run.id).unwrap().question, "which folder?");
        s.runner.answer(&run.id, "Documents").unwrap();
        for _ in 0..200 {
            if s.provider.seen.lock().unwrap().len() == 3 && s.runner.get(&run.id).unwrap().state == "waiting" {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        let asked = s.provider.seen.lock().unwrap()[2].messages.last().unwrap().content.clone();
        assert_eq!(asked, "The user answered: Documents");
        s.runner.pause(&run.id).unwrap();
        assert_eq!(s.runner.get(&run.id).unwrap().state, "paused");
        s.runner.cancel(&run.id).unwrap();
        let run = s.runner.wait(&run.id).await.unwrap();
        assert_eq!(run.state, "cancelled");
        assert_eq!(run.steps[0].state, "failed");
        assert!(run.question.is_empty());
    }

    #[tokio::test]
    async fn closing_interrupts_and_a_restart_can_carry_on() {
        let s = setup(vec![says("{\"steps\": [\"a\", \"b\"]}"), calls(ASK, json!({"question": "?"}))]);
        let run = s.runner.start("two steps", "").unwrap();
        until(&s.runner, &run.id, "waiting").await;
        s.runner.close().await;
        let stopped = s.runner.get(&run.id).unwrap();
        assert_eq!(stopped.state, "interrupted");
        assert_eq!(stopped.steps[0].state, "doing", "kept for the check after the restart");

        let again = setup(vec![]);
        std::fs::copy(s.dir.path().join("task_runs.json"), again.dir.path().join("task_runs.json")).unwrap();
        let reloaded = TaskRunner::new(again.dir.path(), Arc::new(again.provider.catalog()), &Registry::new(
            PermissionManager::new("full", None, 1.0).unwrap(), None), "fake/m", 500);
        assert_eq!(reloaded.get(&run.id).unwrap().state, "interrupted");
        assert!(reloaded.active().is_none());
    }

    #[test]
    fn json_is_found_inside_prose() {
        let found = parse_json("Sure: {\"steps\": [\"a\", \"b\"]} done").unwrap();
        assert_eq!(found["steps"], json!(["a", "b"]));
        assert!(parse_json("no json here").is_err());
        assert!(parse_json("[1, 2]").is_err());
    }

    #[test]
    fn status_marks_steps() {
        let run = TaskRun {
            id: "run_1".into(),
            goal: "g".into(),
            model: "m".into(),
            state: state::UNVERIFIED.into(),
            steps: vec![
                Step { text: "a".into(), state: "done".into(), note: String::new() },
                Step { text: "b".into(), state: "doing".into(), note: String::new() },
                Step::new("c"),
            ],
            question: "why?".into(),
            summary: String::new(),
            evidence: String::new(),
            created: 0.0,
            finished: 0.0,
        };
        assert_eq!(status_text(&run), "g — done_unverified\n[x] a\n[~] b\n[ ] c\nwaiting for your answer: why?\n\
            carried out, but the result could not be confirmed");
    }
}
