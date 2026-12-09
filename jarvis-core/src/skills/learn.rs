//! A learning loop: a task that went well becomes a skill draft you may accept.
//!
//! After a task run that ended `done` (checked on the machine, not on the model's word) and
//! that took more than five tool calls, or in which you had to answer a question, the model
//! that did it writes a short skill: when to use it, the steps, the mistakes it ran into,
//! how to check the result. Nothing is saved until you read it and accept it.
//!
//! Never from a task that read outside text (a web page, an e-mail, a file someone else
//! wrote, an MCP server): a hostile page could otherwise plant "how to do it" for later.
//! Never in incognito. Keys are masked and your home folder becomes `~` before saving.
//!
//! Accepted skills are ordinary instruction skills (`<data>/skills/<name>/SKILL.md`,
//! `origin: jarvis`) and are measured: uses, successes, last use, and the number of tool
//! calls a run needs with the skill against the run it was learned from.
//!
//! The curator (weekly, when Jarvis is idle) archives learned skills unused for 60 days into
//! `<data>/skills_archive` and lists pairs that look alike so you can merge them. It never
//! deletes anything.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock};

use regex::Regex;
use serde_json::{json, Map, Value};

use super::def::{parse_skill, render_skill, SkillDef};
use super::tools::Skills;
use crate::agents::runs::{TaskRun, Trace};
use crate::connectors::hermes::private_write;
use crate::events::{now, EventBus};
use crate::permissions::Risk;
use crate::providers::{Catalog, Message};
use crate::redact::redact;
use crate::tools::{arg_str, Assessment, Registry, Tool};

const MIN_CALLS: usize = 5;
const UNUSED_DAYS: f64 = 60.0;
const CURATE_EVERY: f64 = 7.0 * 86400.0;
const SIMILAR: f64 = 0.6;
const MAX_DRAFTS: usize = 20;

static NOT_SLUG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[^a-z0-9_]+").expect("valid"));
static WORD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\w+").expect("valid"));
static OBJECT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)\{.*\}").expect("valid"));

const DRAFT_PROMPT: &str = r#"A task was just completed successfully. Write a reusable skill from it, so the
same kind of task goes faster next time. Use what really happened below, not general advice.

Goal: {goal}
Steps and what was reported:
{steps}
Tools used, in order: {tools}
Questions the user had to answer: {questions}
How the result was checked: {evidence}

Answer with ONE JSON object and nothing else:
{"name": "short_snake_case_name", "description": "one sentence: what it does and when",
  "triggers": ["3 to 6 words or short phrases that ask for it, in the user's language"],
  "when": "when to use it", "steps": ["..."], "pitfalls": ["mistakes met and how to avoid them"],
  "check": "how to verify the result"}
No secrets, no personal names, no absolute paths of this computer, no one-off values.
Write in the language of the goal."#;

/// "" when the run is worth a skill draft, else the reason it is not.
pub fn why_not(state: &str, trace: &Trace, incognito: bool) -> &'static str {
    if state != "done" {
        "the run was not verified as done"
    } else if incognito {
        "incognito"
    } else if trace.calls.iter().any(|c| c.untrusted) {
        "the run read outside text"
    } else if trace.calls.len() <= MIN_CALLS && trace.questions.is_empty() {
        "too simple"
    } else {
        ""
    }
}

pub fn slug(text: &str) -> String {
    let lowered = text.to_lowercase();
    let name: String = NOT_SLUG.replace_all(&lowered, "_").trim_matches('_').chars().take(39).collect();
    if name.chars().next().is_some_and(|c| c.is_ascii_alphabetic()) {
        name
    } else {
        format!("learned_{name}").chars().take(39).collect()
    }
}

/// Keys masked, and the home folder written as `~`.
pub fn clean(text: &str) -> String {
    let text = redact(text);
    match dirs::home_dir().map(|h| h.to_string_lossy().into_owned()) {
        Some(home) if !home.is_empty() && home != "/" => text.replace(&home, "~"),
        _ => text,
    }
}

fn words(text: &str) -> BTreeSet<String> {
    let lowered = text.to_lowercase();
    WORD.find_iter(&lowered).map(|m| m.as_str().to_string()).filter(|w| w.chars().count() > 2).collect()
}

/// How alike two texts are, by their words (0 to 1).
pub fn similarity(a: &str, b: &str) -> f64 {
    let (wa, wb) = (words(a), words(b));
    wa.intersection(&wb).count() as f64 / wa.union(&wb).count().max(1) as f64
}

fn first_object(text: &str) -> Result<Map<String, Value>, String> {
    OBJECT
        .find(text)
        .and_then(|m| serde_json::from_str::<Value>(m.as_str()).ok())
        .and_then(|v| v.as_object().cloned())
        .ok_or_else(|| "the model did not answer with a JSON object".into())
}

/// The skill the model's answer describes, written as instructions.
fn skill_from(data: &Map<String, Value>, goal: &str) -> Result<SkillDef, String> {
    let line = |key: &str| data.get(key).and_then(Value::as_str).filter(|s| !s.is_empty()).map(clean);
    let items = |key: &str| -> Vec<String> {
        let raw = match data.get(key) {
            Some(Value::Array(list)) => list.clone(),
            Some(Value::Null) | None => vec![],
            Some(one) => vec![one.clone()],
        };
        raw.iter()
            .filter(|v| !v.is_null() && *v != "" && *v != &json!(false))
            .map(|v| clean(&v.as_str().map_or_else(|| v.to_string(), String::from)).chars().take(300).collect())
            .take(12)
            .collect()
    };
    let cut = |text: String, n: usize| -> String { text.chars().take(n).collect() };
    let mut parts = vec![format!("Use when: {}", cut(line("when").unwrap_or_else(|| clean(goal)), 400)), String::new(), "Steps:".into()];
    parts.extend(items("steps").iter().enumerate().map(|(n, s)| format!("{}. {s}", n + 1)));
    let pitfalls = items("pitfalls");
    if !pitfalls.is_empty() {
        parts.extend([String::new(), "Mistakes to avoid:".into()]);
        parts.extend(pitfalls.iter().map(|p| format!("- {p}")));
    }
    parts.extend([String::new(), format!("Check the result: {}", cut(line("check").unwrap_or_else(|| "-".into()), 400))]);
    let name = slug(data.get("name").and_then(Value::as_str).filter(|s| !s.is_empty()).unwrap_or(goal));
    let triggers: Vec<String> = items("triggers").iter().map(|t| cut(t.clone(), 60)).take(8).collect();
    SkillDef::from_value(&json!({
        "name": name,
        "description": cut(line("description").unwrap_or_else(|| clean(goal)), 300),
        "kind": "instructions", "risk": "read", "origin": "jarvis",
        "triggers": triggers, "instructions": parts.join("\n"),
    }))
}

pub struct SkillLearner {
    data: PathBuf,
    catalog: Arc<Catalog>,
    skills: Arc<Skills>,
    bus: Option<EventBus>,
    incognito: Arc<AtomicBool>,
}

impl SkillLearner {
    pub fn new(data: PathBuf, catalog: Arc<Catalog>, skills: Arc<Skills>, registry: &Registry) -> Arc<Self> {
        Arc::new(Self { data, catalog, skills, bus: registry.bus.clone(), incognito: registry.incognito.clone() })
    }

    fn drafts_dir(&self) -> PathBuf {
        self.data.join("skill_drafts")
    }

    fn stats_file(&self) -> PathBuf {
        self.data.join("learned_skills.json")
    }

    fn write(path: &std::path::Path, text: &str) -> Result<(), String> {
        let tmp = path.with_extension("tmp");
        private_write(&tmp, text).and_then(|()| std::fs::rename(&tmp, path)).map_err(|e| e.to_string())
    }

    pub fn stats(&self) -> Value {
        let mut raw: Value = std::fs::read_to_string(self.stats_file())
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .filter(Value::is_object)
            .unwrap_or_else(|| json!({}));
        if !raw["skills"].is_object() {
            raw["skills"] = json!({});
        }
        if raw.get("curated").is_none() {
            raw["curated"] = json!(0.0);
        }
        raw
    }

    fn save_stats(&self, stats: &Value) -> Result<(), String> {
        Self::write(&self.stats_file(), &serde_json::to_string_pretty(stats).unwrap_or_default())
    }

    // -- drafts --------------------------------------------------------------------

    pub fn drafts(&self) -> Vec<Value> {
        let Ok(entries) = std::fs::read_dir(self.drafts_dir()) else { return vec![] };
        let mut drafts: Vec<Value> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|x| x == "json"))
            .filter_map(|p| std::fs::read_to_string(p).ok())
            .filter_map(|t| serde_json::from_str(&t).ok())
            .collect();
        drafts.sort_by(|a: &Value, b| b["created"].as_f64().unwrap_or(0.0).total_cmp(&a["created"].as_f64().unwrap_or(0.0)));
        drafts
    }

    fn draft(&self, name: &str) -> Result<Value, String> {
        let wrong = || format!("no skill draft named {name}");
        if slug(name) != name {
            return Err(wrong());
        }
        std::fs::read_to_string(self.drafts_dir().join(format!("{name}.json")))
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .ok_or_else(wrong)
    }

    /// Ask the model for a draft; None when the run is not worth one.
    pub async fn propose(&self, run: &TaskRun, trace: &Trace) -> Result<Option<Value>, String> {
        let reason = why_not(&run.state, trace, self.incognito.load(Ordering::Relaxed));
        if !reason.is_empty() {
            tracing::debug!("no skill draft for {}: {reason}", run.id);
            return Ok(None);
        }
        if self.drafts().len() >= MAX_DRAFTS {
            return Ok(None);
        }
        let steps: Vec<String> = run.steps.iter().map(|s| format!("- {}: {}", s.text, s.note)).collect();
        let tools: Vec<&str> = trace.calls.iter().map(|c| c.name.as_str()).collect();
        let or_dash = |text: String, dash: &str| if text.is_empty() { dash.to_string() } else { text };
        let prompt = DRAFT_PROMPT
            .replace("{goal}", &run.goal)
            .replace("{steps}", &or_dash(steps.join("\n"), "-"))
            .replace("{tools}", &or_dash(tools.join(", "), "-"))
            .replace("{questions}", &or_dash(trace.questions.join("; "), "none"))
            .replace("{evidence}", &or_dash(run.evidence.clone(), "-"));
        let answer = self.catalog.complete(&run.model, vec![Message::user(clean(&prompt))], 900).await.map_err(|e| e.to_string())?;
        let skill = skill_from(&first_object(&answer)?, &run.goal)?;
        if self.skills.manager.store.get(&skill.name).is_some() {
            return Ok(None); // already a skill of that name: the curator's job, not a new draft
        }
        let draft = json!({
            "name": skill.name, "description": skill.description, "text": render_skill(&skill), "run": run.id,
            "goal": clean(&run.goal).chars().take(300).collect::<String>(), "calls": trace.calls.len(), "created": now(),
        });
        Self::write(&self.drafts_dir().join(format!("{}.json", skill.name)), &draft.to_string())?;
        if let Some(bus) = &self.bus {
            bus.publish("skill_draft", json!({"name": skill.name, "description": skill.description}));
        }
        Ok(Some(draft))
    }

    /// Save the draft (or the edited `text` of it) as a skill.
    pub fn accept(&self, name: &str, text: &str) -> Result<PathBuf, String> {
        let draft = self.draft(name)?;
        let mut skill = parse_skill(if text.trim().is_empty() { draft["text"].as_str().unwrap_or("") } else { text })?;
        skill.origin = "jarvis".into();
        let folder = self.skills.manager.store.save(&skill, false)?;
        let mut stats = self.stats();
        stats["skills"][&skill.name] = json!({
            "accepted": now(), "uses": 0, "successes": 0, "last_used": 0.0,
            "calls_before": draft["calls"].as_u64().unwrap_or(0), "calls_with": [],
        });
        self.save_stats(&stats)?;
        let _ = std::fs::remove_file(self.drafts_dir().join(format!("{name}.json")));
        self.skills.reload();
        Ok(folder)
    }

    pub fn reject(&self, name: &str) -> bool {
        self.draft(name).is_ok() && std::fs::remove_file(self.drafts_dir().join(format!("{name}.json"))).is_ok()
    }

    // -- measuring -----------------------------------------------------------------

    /// Count a finished run for every learned skill it used.
    pub fn record(&self, state: &str, trace: &Trace, at: f64) -> Vec<String> {
        let mut stats = self.stats();
        let used: BTreeSet<&str> = trace.calls.iter().filter_map(|c| c.name.strip_prefix("skill_")).collect();
        let hit: Vec<String> = used.into_iter().filter(|n| stats["skills"].get(n).is_some()).map(String::from).collect();
        for name in &hit {
            let entry = &mut stats["skills"][name];
            entry["uses"] = json!(entry["uses"].as_u64().unwrap_or(0) + 1);
            entry["successes"] = json!(entry["successes"].as_u64().unwrap_or(0) + u64::from(state == "done"));
            entry["last_used"] = json!(at);
            let mut calls: Vec<Value> = entry["calls_with"].as_array().cloned().unwrap_or_default();
            calls.push(json!(trace.calls.len()));
            let skip = calls.len().saturating_sub(20);
            entry["calls_with"] = json!(calls[skip..]);
        }
        if !hit.is_empty() {
            if let Err(e) = self.save_stats(&stats) {
                tracing::warn!("saving learned skill stats failed: {e}");
            }
        }
        hit
    }

    pub fn report(&self) -> Vec<Value> {
        let stats = self.stats();
        stats["skills"]
            .as_object()
            .into_iter()
            .flatten()
            .map(|(name, entry)| {
                let calls: Vec<f64> = entry["calls_with"].as_array().into_iter().flatten().filter_map(Value::as_f64).collect();
                let average = (!calls.is_empty()).then(|| calls.iter().sum::<f64>() / calls.len() as f64);
                let before = entry["calls_before"].as_f64().unwrap_or(0.0);
                let uses = entry["uses"].as_f64().unwrap_or(0.0);
                json!({
                    "name": name, "uses": entry["uses"].as_u64().unwrap_or(0),
                    "success_rate": (uses > 0.0).then(|| entry["successes"].as_f64().unwrap_or(0.0) / uses),
                    "last_used": entry["last_used"].as_f64().unwrap_or(0.0), "calls_before": before,
                    "calls_with": average,
                    "saved_calls": average.filter(|_| before > 0.0).map(|a| before - a),
                })
            })
            .collect()
    }

    // -- curator -------------------------------------------------------------------

    pub fn due(&self, at: f64) -> bool {
        at - self.stats()["curated"].as_f64().unwrap_or(0.0) >= CURATE_EVERY
    }

    /// Archive unused learned skills and list look-alikes. Never deletes.
    pub fn curate(&self, at: f64) -> Result<Value, String> {
        let mut stats = self.stats();
        let mut archived = vec![];
        let learned = stats["skills"].as_object().cloned().unwrap_or_default();
        for (name, entry) in learned {
            let last = entry["last_used"].as_f64().unwrap_or(0.0).max(entry["accepted"].as_f64().unwrap_or(0.0));
            if at - last < UNUSED_DAYS * 86400.0 {
                continue;
            }
            if let Some((_, folder)) = self.skills.manager.store.get(&name) {
                let archive = self.data.join("skills_archive");
                std::fs::create_dir_all(&archive).map_err(|e| e.to_string())?;
                let base = folder.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                let mut target = archive.join(&base);
                if target.exists() {
                    target = archive.join(format!("{base}-{}", at as i64));
                }
                std::fs::rename(&folder, &target).map_err(|e| e.to_string())?;
            }
            let mut entry = entry;
            entry["archived"] = json!(at);
            stats["skills"].as_object_mut().expect("an object").remove(&name);
            if !stats["archived"].is_object() {
                stats["archived"] = json!({});
            }
            stats["archived"][&name] = entry;
            archived.push(name);
        }
        let mut live: Vec<(String, String)> = self
            .skills
            .manager
            .store
            .load()
            .skills
            .into_iter()
            .filter(|(s, _)| s.origin == "jarvis")
            .map(|(s, _)| (s.name.clone(), format!("{} {}", s.description, s.instructions)))
            .collect();
        live.sort();
        let mut similar = vec![];
        for (i, (a, text_a)) in live.iter().enumerate() {
            for (b, text_b) in &live[i + 1..] {
                if similarity(text_a, text_b) >= SIMILAR {
                    similar.push(json!([a, b]));
                }
            }
        }
        stats["curated"] = json!(at);
        stats["similar"] = json!(similar);
        self.save_stats(&stats)?;
        if !archived.is_empty() {
            self.skills.reload();
        }
        Ok(json!({"archived": archived, "similar": similar}))
    }

    /// What the task runner calls after each finished run.
    pub fn learner(self: &Arc<Self>) -> crate::agents::runs::Learner {
        let me = self.clone();
        Arc::new(move |run: TaskRun, trace: Trace| {
            let me = me.clone();
            Box::pin(async move {
                me.record(&run.state, &trace, now());
                if let Err(e) = me.propose(&run, &trace).await {
                    tracing::warn!("skill draft failed: {e}");
                }
            })
        })
    }
}

fn list(learner: &SkillLearner) -> String {
    let mut lines: Vec<String> =
        learner.drafts().iter().map(|d| format!("draft {}: {}", text(&d["name"]), text(&d["description"]))).collect();
    for row in learner.report() {
        let saves = row["saved_calls"].as_f64().filter(|s| *s != 0.0).map(|s| format!(", saves {s:.1} tool calls")).unwrap_or_default();
        lines.push(format!("skill {}: used {}x{saves}", text(&row["name"]), row["uses"]));
    }
    if lines.is_empty() {
        "no skill drafts and no learned skills yet".into()
    } else {
        lines.join("\n")
    }
}

fn text(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_string()
}

pub fn register(learner: &Arc<SkillLearner>, registry: &mut Registry) {
    let l = learner.clone();
    let shown = learner.clone();
    registry.add(
        Tool::new(
            "learned_skills",
            "Skill drafts Jarvis wrote after tasks that went well, and the skills already learned with how \
             much they help. list, show a draft, accept it (the user reads it in the confirmation) or reject it.",
            json!({"type": "object", "properties": {
                "action": {"type": "string", "enum": ["list", "show", "accept", "reject"]},
                "name": {"type": "string"},
            }}),
            Risk::Safe,
            move |args| {
                let l = l.clone();
                async move {
                    let name = arg_str(&args, "name");
                    match arg_str(&args, "action").as_str() {
                        "" | "list" => Ok(list(&l)),
                        "show" => Ok(text(&l.draft(&name)?["text"])),
                        "accept" => l.accept(&name, "").map(|_| format!("skill {name} saved; it is used from now on")),
                        "reject" => Ok(if l.reject(&name) { "draft removed" } else { "no such draft" }.into()),
                        _ => Err("unknown action".into()),
                    }
                }
            },
        )
        .with_assess(|a| Assessment::of(if arg_str(a, "action") == "accept" { Risk::Write } else { Risk::Safe }))
        .with_summary(move |a| {
            let name = arg_str(a, "name");
            if arg_str(a, "action") == "accept" {
                if let Ok(draft) = shown.draft(&name) {
                    // The user reads the whole skill before it is saved.
                    return format!("حفظ مهارة متعلَّمة: {name}\n\n{}", text(&draft["text"]).chars().take(1500).collect::<String>());
                }
            }
            format!("المهارات المتعلَّمة: {} {name}", arg_str(a, "action"))
        })
        .tags(&["skills"]),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::runs::Call;

    fn fixture() -> Value {
        serde_json::from_str(include_str!("../../tests/data/skills_cases.json")).unwrap()
    }

    fn trace(calls: usize, untrusted: bool) -> Trace {
        let calls = (0..calls).map(|i| Call { name: format!("t{i}"), ok: true, untrusted: untrusted && i == 0 }).collect();
        Trace { calls, questions: vec![] }
    }

    #[test]
    fn names_and_likeness_match_jarvis() {
        let fixture = fixture();
        for (text, expected) in fixture["slug"].as_object().unwrap() {
            assert_eq!(slug(text), expected.as_str().unwrap(), "{text}");
        }
        for case in fixture["similarity"].as_array().unwrap() {
            let got = similarity(case[0].as_str().unwrap(), case[1].as_str().unwrap());
            assert!((got - case[2].as_f64().unwrap()).abs() < 1e-9, "{case}");
        }
    }

    #[test]
    fn only_verified_runs_of_our_own_text_teach() {
        assert_eq!(why_not("done", &trace(6, false), false), "");
        assert_eq!(why_not("failed", &trace(6, false), false), "the run was not verified as done");
        assert_eq!(why_not("done", &trace(6, true), false), "the run read outside text");
        assert_eq!(why_not("done", &trace(6, false), true), "incognito");
        assert_eq!(why_not("done", &trace(3, false), false), "too simple");
        let mut asked = trace(2, false);
        asked.questions.push("which folder?".into());
        assert_eq!(why_not("done", &asked, false), "");
    }

    #[test]
    fn a_draft_is_a_text_skill_with_its_steps() {
        let answer = r#"Sure: {"name": "Rename Photos", "description": "Rename photos by date", "triggers": ["rename photos"],
            "steps": ["list them", "rename"], "pitfalls": [], "check": "count the files"}"#;
        let skill = skill_from(&first_object(answer).unwrap(), "rename my photos").unwrap();
        assert_eq!((skill.name.as_str(), skill.kind.as_str(), skill.risk.as_str()), ("rename_photos", "instructions", "read"));
        assert_eq!(skill.instructions, "Use when: rename my photos\n\nSteps:\n1. list them\n2. rename\n\nCheck the result: count the files");
        assert!(first_object("no json here").is_err());
    }
}
