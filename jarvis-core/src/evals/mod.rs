//! Model check-up on your kind of requests: which model picks the right tool, answers in
//! the right dialect, keeps facts when summarizing, recalls what it was told.
//!
//! ```text
//! jarvis eval --models ollama/qwen3.5:4b,openrouter/x,cli/agy/gemini-3.8-flash-medium
//! ```
//!
//! Nothing is executed: a tool task only looks at which tool the model *chose*. Every task
//! is scored pass/fail; the table shows the success rate, average seconds and cost per
//! model (cost from `<data>/prices.json`; unknown stays unknown). Results are saved in
//! `<data>/evals/` so a model change can be compared with the last run.
//!
//! Run it when you change models, not on every commit (it calls real models).

pub mod index;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use unicode_normalization::UnicodeNormalization;

use crate::assistant::build_system_prompt;
use crate::config::Settings;
use crate::providers::{text_tool_calls, writes_calls_as_text, Catalog, Message, Usage};
use crate::tools::Registry;

const TASKS: &str = include_str!("tasks.jsonl");
pub const KINDS: [&str; 3] = ["tool", "contains", "arabic"];
const MAX_TOKENS: u32 = 600;
const ANSWER_KEPT: usize = 300;

#[derive(Debug, Clone, Deserialize)]
pub struct Task {
    pub id: String,
    /// tool | contains | arabic
    pub kind: String,
    pub prompt: String,
    /// Tool names; [] or ["none"] = no tool.
    #[serde(default)]
    pub expect: Vec<String>,
    /// Every group: one of its words.
    #[serde(default)]
    pub must: Vec<Vec<String>>,
    #[serde(default)]
    pub must_not: Vec<String>,
    /// A system note (facts to recall).
    #[serde(default)]
    pub context: String,
    #[serde(default)]
    pub group: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Outcome {
    pub task: String,
    pub model: String,
    pub ok: bool,
    pub seconds: f64,
    #[serde(default)]
    pub detail: String,
    #[serde(default)]
    pub cost: Option<f64>,
    /// The start of the reply, to see why a task failed.
    #[serde(default)]
    pub answer: String,
}

impl Outcome {
    fn failed(task: &Task, model: &str, started: Instant, detail: String) -> Self {
        let seconds = started.elapsed().as_secs_f64();
        Self { task: task.id.clone(), model: model.into(), ok: false, seconds, detail, cost: None, answer: String::new() }
    }
}

/// The built-in tasks of these kinds (lines starting with `#` are notes).
pub fn load_tasks(kinds: &[&str]) -> Result<Vec<Task>, String> {
    parse_tasks(TASKS, kinds)
}

fn parse_tasks(text: &str, kinds: &[&str]) -> Result<Vec<Task>, String> {
    let lines = text.lines().map(str::trim).filter(|line| !line.is_empty() && !line.starts_with('#'));
    let tasks: Vec<Task> =
        lines.map(|line| serde_json::from_str(line).map_err(|e| format!("{e}: {line}"))).collect::<Result<_, _>>()?;
    Ok(tasks.into_iter().filter(|task| kinds.contains(&task.kind.as_str())).collect())
}

/// Lower case, no harakat or tatweel, and one spelling for the letters written many ways.
pub fn norm(text: &str) -> String {
    let folded: String = text.nfkc().collect::<String>().to_lowercase();
    folded
        .chars()
        .filter(|c| !matches!(*c as u32, 0x064B..=0x0652 | 0x0640))
        .map(|c| match c {
            'أ' | 'إ' | 'آ' => 'ا',
            'ى' => 'ي',
            'ة' => 'ه',
            'ؤ' => 'و',
            'ئ' => 'ي',
            other => other,
        })
        .collect()
}

/// The share of the letters that are Arabic.
pub fn arabic_share(text: &str) -> f64 {
    let letters: Vec<char> = text.chars().filter(|c| c.is_alphabetic()).collect();
    if letters.is_empty() {
        return 0.0;
    }
    let arabic = letters.iter().filter(|&&c| ('\u{0600}'..='\u{06FF}').contains(&c)).count();
    arabic as f64 / letters.len() as f64
}

/// Pass or fail, and why.
pub fn score(task: &Task, text: &str, tools: &[String]) -> (bool, String) {
    if task.kind == "tool" {
        let wanted: Vec<&String> = task.expect.iter().filter(|t| *t != "none").collect();
        let none_ok = wanted.is_empty() || task.expect.iter().any(|t| t == "none");
        if tools.is_empty() && none_ok {
            return (true, "no tool".into()); // answering directly is allowed
        }
        if wanted.is_empty() {
            return (false, format!("called {tools:?}"));
        }
        let ok = tools.first().is_some_and(|first| wanted.contains(&first));
        let called = if tools.is_empty() { "nothing".into() } else { format!("{tools:?}") };
        return (ok, format!("called {called}"));
    }
    let answer = norm(text);
    let has = |word: &str| answer.contains(&norm(word));
    let missing: Vec<&str> =
        task.must.iter().filter(|group| !group.iter().any(|w| has(w))).filter_map(|g| g.first().map(String::as_str)).collect();
    let banned: Vec<&str> = task.must_not.iter().map(String::as_str).filter(|w| has(w)).collect();
    let ok = missing.is_empty() && banned.is_empty();
    if task.kind == "arabic" {
        let share = arabic_share(text);
        let mut detail = format!("arabic {:.0}%", share * 100.0);
        if !missing.is_empty() {
            detail.push_str(&format!(", missing {missing:?}"));
        }
        return (ok && share >= 0.6, detail);
    }
    let mut detail = String::new();
    if !missing.is_empty() {
        detail = format!("missing {missing:?}");
    }
    if !banned.is_empty() {
        detail = format!("{detail} banned {banned:?}");
    }
    let detail = detail.trim().to_string();
    (ok, if detail.is_empty() { "ok".into() } else { detail })
}

/// Dollars for a call, when the usage log has a price for the model.
fn price(model: &str, usage: Option<Usage>) -> Option<f64> {
    let (log, usage) = (crate::usage::current()?, usage?);
    let (_, table) = log.prices();
    crate::usage::cost(table.get(model), usage.input_tokens, usage.output_tokens, usage.cached_tokens)
}

pub struct Evaluator {
    pub settings: Settings,
    pub catalog: Arc<Catalog>,
    pub registry: Arc<Registry>,
}

impl Evaluator {
    /// One task on one model.
    pub async fn one(&self, model: &str, task: &Task, timeout: Duration) -> Outcome {
        let started = Instant::now();
        let provider = match self.catalog.resolve(model) {
            Ok((provider, _)) => provider,
            Err(e) => return Outcome::failed(task, model, started, format!("error: {e}")),
        };
        let mut system = build_system_prompt(&self.settings);
        if !task.context.is_empty() {
            system.push_str("\n\n");
            system.push_str(&task.context);
        }
        let messages = vec![Message::system(system), Message::user(task.prompt.clone())];
        let specs = if task.kind == "tool" {
            let profile = if writes_calls_as_text(provider.kind()) { "core" } else { "full" };
            self.registry.specs_for(profile, Some(&task.prompt))
        } else {
            vec![]
        };
        let names: Vec<String> = specs.iter().map(|s| s.name.clone()).collect();
        let done = match tokio::time::timeout(timeout, self.catalog.chat(model, messages, specs, MAX_TOKENS)).await {
            Ok(Ok(done)) => done,
            Ok(Err(e)) => {
                let detail: String = format!("error: {e}").chars().take(200).collect();
                return Outcome::failed(task, model, started, detail);
            }
            Err(_) => {
                return Outcome::failed(task, model, started, format!("error: no answer within {} s", timeout.as_secs()));
            }
        };
        let seconds = started.elapsed().as_secs_f64();
        let mut text = done.text;
        let mut calls = done.calls;
        // As Jarvis does: CLI agents and some models write the call as JSON.
        if calls.is_empty() && !names.is_empty() {
            calls = text_tool_calls(&text, |name| names.iter().any(|n| n == name));
            if !calls.is_empty() {
                text.clear();
            }
        }
        let tools: Vec<String> = calls.into_iter().map(|c| c.name).collect();
        let (ok, detail) = score(task, &text, &tools);
        let answer = text.chars().take(ANSWER_KEPT).collect();
        Outcome { task: task.id.clone(), model: model.into(), ok, seconds, detail, cost: price(model, done.usage), answer }
    }

    /// Every task on every model, one at a time (local models share one CPU). `done`
    /// holds what a stopped run already found; `folder` keeps the run as it goes.
    pub async fn run(
        &self,
        models: &[String],
        tasks: &[Task],
        done: Vec<Outcome>,
        folder: Option<&Path>,
        timeout: Duration,
        mut progress: impl FnMut(&Outcome),
    ) -> Vec<Outcome> {
        let mut results = done;
        for model in models {
            for task in tasks {
                if results.iter().any(|r| &r.model == model && r.task == task.id) {
                    continue; // resumed: already checked
                }
                let result = self.one(model, task, timeout).await;
                progress(&result);
                results.push(result);
                if let Some(folder) = folder {
                    // A long run that stops keeps what it found.
                    if let Err(e) = save(folder, &results, "latest.json") {
                        tracing::warn!("saving the eval run: {e}");
                    }
                }
            }
        }
        results
    }
}

fn share(part: &[&Outcome]) -> Option<f64> {
    (!part.is_empty()).then(|| part.iter().filter(|r| r.ok).count() as f64 / part.len() as f64)
}

/// One row per model: success overall and per kind, average seconds, total cost.
pub fn table(results: &[Outcome]) -> Vec<Value> {
    let mut models: Vec<&str> = Vec::new();
    for result in results {
        if !models.contains(&result.model.as_str()) {
            models.push(&result.model);
        }
    }
    models
        .into_iter()
        .map(|model| {
            let mine: Vec<&Outcome> = results.iter().filter(|r| r.model == model).collect();
            let costs: Vec<f64> = mine.iter().filter_map(|r| r.cost).collect();
            let mut row = json!({
                "model": model,
                "tasks": mine.len(),
                "success": share(&mine),
                "seconds": mine.iter().map(|r| r.seconds).sum::<f64>() / mine.len() as f64,
                "cost": (costs.len() == mine.len()).then(|| costs.iter().sum::<f64>()),
            });
            for kind in KINDS {
                let part: Vec<&Outcome> = mine.iter().copied().filter(|r| r.task.starts_with(&kind[..3])).collect();
                row[kind] = json!(share(&part));
            }
            row
        })
        .collect()
}

/// The first `per_kind` tasks of each kind (a quicker, still mixed check).
pub fn sample(tasks: &[Task], per_kind: usize) -> Vec<Task> {
    KINDS.iter().flat_map(|kind| tasks.iter().filter(|t| t.kind == *kind).take(per_kind).cloned()).collect()
}

/// Results of an earlier (possibly stopped) run, to resume it. Errors (a timeout on a
/// busy CPU, a provider down) are dropped so they are asked again.
pub fn load_results(path: &Path) -> Vec<Outcome> {
    let Some(saved) = std::fs::read_to_string(path).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()) else {
        return vec![];
    };
    let results: Vec<Outcome> = serde_json::from_value(saved["results"].clone()).unwrap_or_default();
    results.into_iter().filter(|r| !r.detail.starts_with("error")).collect()
}

/// Write the run to `folder` (named by the time when `name` is empty).
pub fn save(folder: &Path, results: &[Outcome], name: &str) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(folder)?;
    let name = if name.is_empty() { chrono::Local::now().format("%Y-%m-%d-%H%M.json").to_string() } else { name.into() };
    let path = folder.join(name);
    let body = json!({"rows": table(results), "results": results});
    std::fs::write(&path, serde_json::to_string_pretty(&body).unwrap_or_default())?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::permissions::PermissionManager;
    use crate::providers::testing::{calls, says, Scripted};

    fn task(line: &str) -> Task {
        serde_json::from_str(line).unwrap()
    }

    #[test]
    fn the_built_in_tasks_load() {
        let all = load_tasks(&KINDS).unwrap();
        assert_eq!(all.len(), 46);
        assert_eq!(load_tasks(&["arabic"]).unwrap().len(), 6);
        let mixed = sample(&all, 2);
        let kinds: Vec<&str> = mixed.iter().map(|t| t.kind.as_str()).collect();
        assert_eq!(kinds, ["tool", "tool", "contains", "contains", "arabic", "arabic"]);
    }

    #[test]
    fn scores_like_python() {
        let weather = task(r#"{"id": "tool-01", "kind": "tool", "prompt": "x", "expect": ["get_weather"]}"#);
        assert_eq!(score(&weather, "", &["get_weather".into()]), (true, r#"called ["get_weather"]"#.into()));
        assert_eq!(score(&weather, "", &[]), (false, "called nothing".into()));
        let chat = task(r#"{"id": "tool-02", "kind": "tool", "prompt": "x", "expect": ["none"]}"#);
        assert_eq!(score(&chat, "hi", &[]), (true, "no tool".into()));
        assert!(!score(&chat, "", &["run_shell".into()]).0);

        let facts = task(r#"{"id": "con-01", "kind": "contains", "prompt": "x",
                             "must": [["الإثنين", "monday"], ["3"]], "must_not": ["الجمعة"]}"#);
        assert_eq!(score(&facts, "الاثنين الساعة 3", &[]), (true, "ok".into()));
        assert_eq!(score(&facts, "الساعة 3 الجمعة", &[]), (false, r#"missing ["الإثنين"] banned ["الجمعة"]"#.into()));
        let arabic = task(r#"{"id": "ara-01", "kind": "arabic", "prompt": "x"}"#);
        assert_eq!(score(&arabic, "أهلاً بك", &[]), (true, "arabic 100%".into()));
        assert!(!score(&arabic, "hello there my friend ok", &[]).0);
        assert_eq!(norm("مسؤول هيئة إلى"), "مسوول هييه الي");
    }

    #[tokio::test]
    async fn runs_resumes_and_saves() {
        let provider = Scripted::new(vec![calls("get_weather", json!({"city": "Amman"})), says("أهلاً بك")]);
        let mut settings = Settings::default();
        settings.providers.insert("fake".into(), Default::default());
        let registry = Registry::new(PermissionManager::new("balanced", None, 1.0).unwrap(), None);
        let evaluator = Evaluator { settings, catalog: Arc::new(provider.catalog()), registry: Arc::new(registry) };
        let tasks = vec![
            task(r#"{"id": "tool-01", "kind": "tool", "prompt": "weather?", "expect": ["get_weather"]}"#),
            task(r#"{"id": "ara-01", "kind": "arabic", "prompt": "hi"}"#),
        ];
        let folder = tempfile::tempdir().unwrap();
        let mut seen = 0;
        let results = evaluator.run(&["fake/m".into()], &tasks, vec![], Some(folder.path()), Duration::from_secs(5), |_| seen += 1).await;
        assert_eq!((seen, results.iter().all(|r| r.ok)), (2, true));
        let rows = table(&results);
        assert_eq!((rows[0]["success"].as_f64(), rows[0]["contains"].clone()), (Some(1.0), Value::Null));

        let kept = load_results(&folder.path().join("latest.json"));
        assert_eq!(kept, results);
        // Resumed: nothing is asked again (the scripted model has no answer left).
        let again = evaluator.run(&["fake/m".into()], &tasks, kept, None, Duration::from_secs(5), |_| panic!("asked again")).await;
        assert_eq!(again.len(), 2);
        let failed = evaluator.one("fake/m", &tasks[1], Duration::from_secs(5)).await;
        assert!(failed.detail.starts_with("error"));
    }
}
