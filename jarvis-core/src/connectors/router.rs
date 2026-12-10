//! Which agent does what: Jarvis, a coding agent, or Hermes.
//!
//! Agents chosen by a model's mood cost money and give random results, so the choice
//! follows plain rules, and the confirmation says which agent and why:
//!
//! - this computer, the voice, apps, reminders, files here → Jarvis itself
//! - code in a repository → a coding agent (the first one installed)
//! - long web research, browsing, reports with sources → Hermes
//!
//! Agents that are not installed are passed over; past the spending cap or in "local only"
//! mode the cloud agents are too, and Jarvis answers. Naming an agent ("with codex",
//! "خلّي هيرمس") always wins when that agent is available. The rules are checked against
//! Jarvis's own sample requests (`tests/data/router_cases.json`).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use serde_json::{json, Value};
use unicode_normalization::UnicodeNormalization;

use super::agents::agent_for;
use crate::config::BudgetConfig;
use crate::permissions::Risk;
use crate::tools::{arg_str, schema, Assessment, Registry, Tool};

pub const JARVIS: &str = "jarvis";

struct Entry {
    key: &'static str,
    label: &'static str,
    /// The tool that runs it ("" for Jarvis itself).
    tool: &'static str,
    cloud: bool,
    /// Names people say for it, in both languages.
    names: &'static [&'static str],
}

/// In the order a named agent is looked for.
const ENTRIES: &[Entry] = &[
    Entry { key: "claude", label: "Claude Code", tool: "claude_code_run", cloud: true, names: &["claude", "كلود", "كلاود"] },
    Entry { key: "codex", label: "Codex", tool: "codex_run", cloud: true, names: &["codex", "كودكس", "كوديكس"] },
    Entry { key: "opencode", label: "OpenCode", tool: "opencode_run", cloud: true, names: &["opencode", "open code", "اوبن كود"] },
    Entry { key: "antigravity", label: "Antigravity", tool: "antigravity_run", cloud: true, names: &["antigravity", "agy", "انتي جرافيتي", "انتيجرافيتي"] },
    Entry { key: "hermes", label: "Hermes", tool: "hermes_run", cloud: true, names: &["hermes", "هيرمس", "هرمس", "هيرميس"] },
    Entry { key: "jarvis", label: "Jarvis", tool: "", cloud: false, names: &["jarvis", "جارفيس", "انت بنفسك", "بنفسك"] },
];

/// Coding agents, in the order they are tried for code.
const CODERS: &[&str] = &["claude", "codex", "opencode", "antigravity"];

const DEVICE: &[&str] = &[
    "افتح", "سكر", "اقفل", "شغل", "صوت", "الصوت", "شاشه", "الشاشه", "نافذه", "النافذه",
    "ذكرني", "تذكير", "منبه", "ملاحظه", "دفتر", "حاسوب", "الكمبيوتر", "اللابتوب", "جهازي",
    "بلوتوث", "واي فاي", "سطوع", "تطبيق", "برنامج على", "مجلد", "تنزيلات", "التنزيلات",
    "open the", "close the", "volume", "screen", "window", "remind me", "reminder",
    "take a note", "my laptop", "my computer", "brightness", "bluetooth", "wifi",
    "downloads folder",
];
const CODE: &[&str] = &[
    "كود", "الكود", "برمج", "برمجه", "داله", "الداله", "مستودع", "المستودع", "ريبو", "خطا في",
    "باغ", "bug", "اختبارات", "الاختبارات", "refactor", "ريفاكتور", "كلاس", "commit", "كوميت",
    "pull request", "pr ", "repo", "repository", "function", "class ", "unit test", "tests",
    "compile", "stack trace", "traceback", "typescript", "python", "بايثون", "جافاسكربت",
    "javascript", "rust", "golang", "api endpoint", "endpoint", "migration", "lint", "ruff",
    "pytest", "npm", "build fails", "البناء", "سكربت", "script", ".py", ".ts", ".js", "src/",
];
const RESEARCH: &[&str] = &[
    "ابحث", "بحث", "دور على", "دورلي", "قارن", "مقارنه", "مصادر", "مصدر", "تقرير", "اخبار",
    "الاخبار", "تصفح", "موقع", "المواقع", "اسعار", "أسعار", "مراجعات", "research", "search the",
    "look up", "find out", "compare", "sources", "report on", "browse", "website", "prices",
    "reviews", "news about", "latest on", "summarize the web",
];
const LONG: &[&str] = &["مفصل", "شامل", "معمق", "بالتفصيل", "detailed", "in depth", "thorough", "comprehensive"];

fn entry(key: &str) -> &'static Entry {
    ENTRIES.iter().find(|e| e.key == key).expect("a known agent")
}

/// Lower case, no harakat or tatweel, one alef, ه for ة and ي for ى: dialect spellings match.
pub fn normalize(text: &str) -> String {
    text.nfkc()
        .collect::<String>()
        .to_lowercase()
        .chars()
        .filter(|c| !matches!(*c as u32, 0x064B..=0x0652 | 0x0640))
        .map(|c| match c {
            'أ' | 'إ' | 'آ' => 'ا',
            'ة' => 'ه',
            'ى' => 'ي',
            other => other,
        })
        .collect()
}

fn hits(text: &str, words: &[&str]) -> usize {
    words.iter().filter(|w| text.contains(&normalize(w))).count()
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// `name` stands alone in `text`, not inside a longer word.
fn whole_word(text: &str, name: &str) -> bool {
    text.match_indices(name).any(|(at, _)| {
        let before = text[..at].chars().next_back();
        let after = text[at + name.len()..].chars().next();
        !before.is_some_and(is_word) && !after.is_some_and(is_word)
    })
}

/// The agent the request names, "" when none.
pub fn named_agent(text: &str) -> &'static str {
    let padded = format!(" {} ", normalize(text));
    ENTRIES
        .iter()
        .find(|e| e.names.iter().any(|name| whole_word(&padded, &normalize(name))))
        .map_or("", |e| e.key)
}

/// (device | code | research | general, why)
pub fn kind_of(text: &str) -> (&'static str, &'static str) {
    let clean = format!(" {} ", normalize(text));
    let (code, research, device) = (hits(&clean, CODE), hits(&clean, RESEARCH), hits(&clean, DEVICE));
    if code > 0 && code >= research {
        return ("code", "مهمة كود في مستودع");
    }
    // "search my laptop for the invoice" is about this computer, not the web.
    if research > 0 && (device == 0 || hits(&clean, LONG) > 0) {
        return ("research", "بحث على الويب يحتاج وقتًا ومصادر");
    }
    if device > 0 {
        return ("device", "تخص هذا الجهاز أو الصوت");
    }
    ("general", "سؤال أو مهمة عامة")
}

#[derive(Debug, Clone, PartialEq)]
pub struct Route {
    pub agent: &'static str,
    pub reason: String,
    /// Agents passed over, and why.
    pub skipped: BTreeMap<String, String>,
}

impl Route {
    pub fn label(&self) -> &'static str {
        entry(self.agent).label
    }

    pub fn tool(&self) -> &'static str {
        entry(self.agent).tool
    }
}

/// What rules out the cloud agents right now.
#[derive(Debug, Clone, Copy, Default)]
pub struct Limits {
    pub over_budget: bool,
    pub local_only: bool,
}

/// Choose the agent for `text` among `available` (Jarvis is always available).
pub fn route(text: &str, available: &BTreeSet<String>, limits: Limits) -> Route {
    let mut skipped = BTreeMap::new();
    let mut usable = BTreeSet::from([JARVIS]);
    for agent in ENTRIES.iter().filter(|e| e.key != JARVIS) {
        let why = if !available.contains(agent.key) {
            "غير متاح"
        } else if limits.local_only && agent.cloud {
            "الوضع محلي فقط"
        } else if limits.over_budget && agent.cloud {
            "تجاوز الميزانية"
        } else {
            usable.insert(agent.key);
            continue;
        };
        skipped.insert(agent.key.to_string(), why.to_string());
    }
    let chosen = |agent: &'static str, reason: String| Route { agent, reason, skipped: skipped.clone() };

    let wanted = named_agent(text);
    if !wanted.is_empty() {
        if usable.contains(wanted) {
            return chosen(wanted, "طلبته بالاسم".into());
        }
        let why = skipped.get(wanted).map_or("غير متاح", String::as_str);
        return chosen(JARVIS, format!("طلبت {} لكنه {why}", entry(wanted).label));
    }
    let (kind, why) = kind_of(text);
    match kind {
        "code" => match CODERS.iter().find(|c| usable.contains(*c)) {
            Some(coder) => chosen(coder, why.into()),
            None => chosen(JARVIS, format!("{why}، ولا يوجد وكيل برمجة متاح")),
        },
        "research" if usable.contains("hermes") => chosen("hermes", why.into()),
        "research" => chosen(JARVIS, format!("{why}، وHermes غير متاح")),
        _ => chosen(JARVIS, why.into()),
    }
}

/// Agents whose tool is registered and whose program is installed.
fn installed(registry: &Registry) -> BTreeSet<String> {
    ENTRIES
        .iter()
        .filter(|e| e.key != JARVIS && registry.tools.contains_key(e.tool))
        // Hermes registers its tool only while it is switched on.
        .filter(|e| e.key == "hermes" || agent_for(e.key).is_some_and(|a| a.binary().is_some()))
        .map(|e| e.key.to_string())
        .collect()
}

fn decide(registry: &Registry, args: &Value, budget: &BudgetConfig) -> Route {
    let prompt = arg_str(args, "prompt");
    let hint = arg_str(args, "agent");
    let text = if hint.is_empty() { prompt } else { format!("{hint} {prompt}") };
    let over_budget = budget.over == "local" && crate::budget::status(budget).over();
    route(&text, &installed(registry), Limits { over_budget, ..Limits::default() })
}

/// What the chosen agent's tool gets: Hermes works on the web, not in a folder.
fn forwarded(args: &Value, chosen: &Route) -> Value {
    let mut out = json!({"prompt": arg_str(args, "prompt")});
    let cwd = arg_str(args, "cwd");
    if chosen.agent != "hermes" && !cwd.is_empty() {
        out["cwd"] = json!(cwd);
    }
    out
}

pub fn register(registry: &mut Registry, budget: BudgetConfig) {
    let later = registry.later();
    let (assess_with, summary_with, run_with) = (later.clone(), later.clone(), later);
    let budget = Arc::new(budget);
    let (assess_budget, summary_budget, run_budget) = (budget.clone(), budget.clone(), budget);
    registry.add(
        Tool::new("delegate_task", "Hand a task to the right agent by fixed rules: this computer and voice \
            stay with Jarvis, code in a repository goes to a coding agent, long web research to Hermes. \
            Use it when the user does not name a specific agent tool. Put a name in 'agent' only if the \
            user said one.",
            schema(json!({
                "prompt": {"type": "string"},
                "cwd": {"type": "string", "description": "repository folder for code"},
                "agent": {"type": "string", "description": "only if the user named one"},
            }), &["prompt"]),
            Risk::Safe,
            move |args| {
                let (later, budget) = (run_with.clone(), run_budget.clone());
                async move {
                    let registry = later.get().ok_or("the tools are not ready")?;
                    let chosen = decide(&registry, &args, &budget);
                    let Some(tool) = registry.tools.get(chosen.tool()) else {
                        return Ok(format!("route: Jarvis itself ({}). Do the task yourself with your own tools; \
                            do not delegate it.", chosen.reason));
                    };
                    // This call's own confirmation already named the agent and the task.
                    let result = (tool.handler)(forwarded(&args, &chosen)).await?;
                    Ok(format!("route: {} ({})\n{result}", chosen.label(), chosen.reason))
                }
            },
        )
        // As risky as the agent it hands the task to.
        .with_assess(move |args| {
            let Some(registry) = assess_with.get() else { return Assessment::of(Risk::Safe) };
            let chosen = decide(&registry, args, &assess_budget);
            match registry.tools.get(chosen.tool()) {
                Some(tool) => (tool.assess)(&forwarded(args, &chosen)),
                None => Assessment::of(Risk::Safe),
            }
        })
        .with_summary(move |args| {
            let Some(registry) = summary_with.get() else { return String::new() };
            let chosen = decide(&registry, args, &summary_budget);
            format!(
                "تنفيذ عبر {} — السبب: {}. لتغييره قل اسم الوكيل (مثل «بـ codex» أو «خلّي هيرمس»).\nالمهمة: {}",
                chosen.label(), chosen.reason, arg_str(args, "prompt").chars().take(300).collect::<String>(),
            )
        })
        .timeout(None)
        .tags(&["connector"])
        .untrusted(),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::permissions::PermissionManager;

    #[test]
    fn routes_match_jarvis_on_its_samples() {
        let fixture: Value = serde_json::from_str(include_str!("../../tests/data/router_cases.json")).unwrap();
        let setups = fixture["setups"].as_object().unwrap();
        let mut checked = 0;
        for case in fixture["cases"].as_array().unwrap() {
            let text = case["text"].as_str().unwrap();
            assert_eq!(named_agent(text), case["named"], "named: {text}");
            assert_eq!(kind_of(text), (case["kind"].as_str().unwrap(), case["why"].as_str().unwrap()), "kind: {text}");
            for (name, setup) in setups {
                let available = setup["available"].as_array().unwrap().iter().map(|a| a.as_str().unwrap().to_string()).collect();
                let limits = Limits { over_budget: setup["over_budget"] == true, local_only: setup["local_only"] == true };
                let got = route(text, &available, limits);
                let want = &case["routes"][name];
                assert_eq!(got.agent, want["agent"], "{name}: {text}");
                assert_eq!(got.reason, want["reason"], "{name}: {text}");
                assert_eq!(json!(got.skipped), want["skipped"], "{name}: {text}");
                checked += 1;
            }
        }
        assert!(checked >= 200);
    }

    #[test]
    fn names_need_whole_words() {
        assert_eq!(named_agent("خلي هيرمس يبحث"), "hermes");
        assert_eq!(named_agent("use Codex please"), "codex");
        assert_eq!(named_agent("the codexes of history"), "");
    }

    #[tokio::test]
    async fn the_tool_keeps_local_work_with_jarvis() {
        let mut registry = Registry::new(PermissionManager::new("balanced", None, 5.0).unwrap(), None);
        register(&mut registry, Default::default());
        let registry = registry.share();
        let tool = &registry.tools["delegate_task"];
        let local = json!({"prompt": "علّي الصوت"});
        assert_eq!((tool.assess)(&local).risk, Risk::Safe);
        assert!(tool.describe(&local).contains("تنفيذ عبر Jarvis"));
        let out = registry.execute("delegate_task", local).await;
        assert!(out.output.contains("Jarvis itself (تخص هذا الجهاز أو الصوت)"), "{}", out.output);
        let to_hermes = Route { agent: "hermes", reason: String::new(), skipped: BTreeMap::new() };
        assert_eq!(forwarded(&json!({"prompt": "x", "cwd": "/r"}), &to_hermes), json!({"prompt": "x"}));
    }
}
