//! A mode can start by itself: when you say its phrase ("وقت الدراسة"), or when something
//! happens on the computer (Jarvis starts, the charger or the headphones go in or out, an
//! app opens). Kept in `<data>/mode_triggers.json`.
//!
//! A phrase is taken only as the whole sentence, without a model. The steps are the mode's
//! own: harmless desktop calls, each through the permission engine as usual.
//! (After Dexter's routines.)

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::{Arc, Weak};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::json;

use super::modes::Modes;
use super::store::JsonFile;
use crate::events::EventBus;
use crate::permissions::Risk;
use crate::tools::apps::AppCatalog;
use crate::tools::{arg_bool, arg_str, schema, Registry, Tool};

const LOOK_EVERY: Duration = Duration::from_secs(5);
/// The desktop needs a moment after Jarvis starts with it.
const STARTUP_AFTER: Duration = Duration::from_secs(20);
pub const EVENTS: &[&str] = &["startup", "charger_in", "charger_out", "headphones_in", "headphones_out"];
const APP: &str = "app:";

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Trigger {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub phrase: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub event: String,
}

type AllTriggers = BTreeMap<String, Trigger>;

/// What the computer is like now; None where it cannot be told.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Facts {
    pub charger: Option<bool>,
    pub headphones: Option<bool>,
    /// The apps with a window.
    pub apps: Option<BTreeSet<String>>,
}

/// The events between two looks. Something first seen is not a change.
pub fn events(before: &Facts, now: &Facts) -> Vec<String> {
    let mut found = vec![];
    let mut flip = |was: Option<bool>, is: Option<bool>, on: &str, off: &str| {
        if let (Some(was), Some(is)) = (was, is) {
            if was != is {
                found.push(if is { on } else { off }.to_string());
            }
        }
    };
    flip(before.charger, now.charger, "charger_in", "charger_out");
    flip(before.headphones, now.headphones, "headphones_in", "headphones_out");
    if let (Some(was), Some(is)) = (&before.apps, &now.apps) {
        found.extend(is.difference(was).map(|id| format!("{APP}{id}")));
    }
    found
}

pub struct Triggers {
    file: JsonFile,
    modes: Arc<Modes>,
    bus: Option<EventBus>,
}

impl Triggers {
    pub fn new(file: JsonFile, modes: Arc<Modes>, bus: Option<EventBus>) -> Arc<Self> {
        Arc::new(Self { file, modes, bus })
    }

    pub fn all(&self) -> AllTriggers {
        self.file.read()
    }

    /// The mode whose phrase is this whole sentence.
    pub fn phrase_mode(&self, text: &str) -> Option<String> {
        let said = crate::instant::plain(text);
        let all = self.all();
        let found = all.iter().find(|(_, t)| !t.phrase.is_empty() && crate::instant::plain(&t.phrase) == said);
        found.map(|(mode, _)| mode.clone())
    }

    fn modes_for(&self, event: &str) -> Vec<String> {
        self.all().into_iter().filter(|(_, t)| t.event == event).map(|(mode, _)| mode).collect()
    }

    /// Set, change or clear the trigger of a saved mode.
    pub fn set(&self, mode: &str, phrase: &str, event: &str, clear: bool) -> Result<String, String> {
        let mode = self.modes.saved_name(mode).ok_or(format!("no mode called {mode:?}"))?;
        if clear {
            self.file.update(|all: &mut AllTriggers| all.remove(&mode)).map_err(|e| e.to_string())?;
            return Ok(format!("mode {mode} starts only when asked now"));
        }
        let phrase: String = phrase.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(60).collect();
        if !event.is_empty() && !EVENTS.contains(&event) && !event.starts_with(APP) {
            return Err(format!("event must be one of {}, or an app", EVENTS.join(", ")));
        }
        if phrase.is_empty() && event.is_empty() {
            return Err("give a phrase, an event or an app".into());
        }
        if !phrase.is_empty() {
            let taken = self.phrase_mode(&phrase).filter(|other| *other != mode);
            if let Some(other) = taken {
                return Err(format!("mode {other} already starts with that phrase"));
            }
        }
        let trigger = self
            .file
            .update(|all: &mut AllTriggers| {
                let trigger = all.entry(mode.clone()).or_default();
                if !phrase.is_empty() {
                    trigger.phrase = phrase.clone();
                }
                if !event.is_empty() {
                    trigger.event = event.to_string();
                }
                trigger.clone()
            })
            .map_err(|e| e.to_string())?;
        Ok(format!("mode {mode} starts {}", shown(&trigger)))
    }

    /// Watch the computer and start the modes its events name.
    pub fn start(self: &Arc<Self>, catalog: Option<Arc<AppCatalog>>) {
        if cfg!(test) {
            return;
        }
        let me = Arc::downgrade(self);
        tokio::spawn(async move {
            tokio::time::sleep(STARTUP_AFTER).await;
            if !fire(&me, "startup").await {
                return;
            }
            let mut before = look(catalog.as_deref()).await;
            loop {
                tokio::time::sleep(LOOK_EVERY).await;
                let now = look(catalog.as_deref()).await;
                for event in events(&before, &now) {
                    if !fire(&me, &event).await {
                        return;
                    }
                }
                before = now;
            }
        });
    }

    async fn run(&self, event: &str) {
        for mode in self.modes_for(event) {
            let done = self.modes.run(&mode).await;
            if let Some(bus) = &self.bus {
                bus.publish("mode_triggered", json!({"mode": mode, "event": event, "result": done}));
            }
        }
    }
}

/// False once Jarvis is closing.
async fn fire(triggers: &Weak<Triggers>, event: &str) -> bool {
    let Some(triggers) = triggers.upgrade() else { return false };
    triggers.run(event).await;
    true
}

fn shown(trigger: &Trigger) -> String {
    let mut ways = vec![];
    if !trigger.phrase.is_empty() {
        ways.push(format!("when you say {:?}", trigger.phrase));
    }
    if !trigger.event.is_empty() {
        ways.push(format!("on {}", trigger.event));
    }
    ways.join(" and ")
}

async fn look(catalog: Option<&AppCatalog>) -> Facts {
    let headphones = tokio::task::spawn_blocking(|| crate::voice::aec::private_output("")).await.ok();
    let apps = match catalog {
        Some(catalog) => {
            let windows = crate::tools::apps::windows().await;
            Some(windows.iter().filter_map(|w| catalog.owners(&w.wm_class).into_iter().next().map(|a| a.id)).collect())
        }
        None => None,
    };
    Facts { charger: charger(Path::new("/sys/class/power_supply")), headphones, apps }
}

/// Whether mains power is in, from the kernel's power supplies.
fn charger(supplies: &Path) -> Option<bool> {
    let entries = std::fs::read_dir(supplies).ok()?;
    let read = |path: std::path::PathBuf| std::fs::read_to_string(path).map(|t| t.trim().to_string()).unwrap_or_default();
    entries
        .flatten()
        .map(|entry| entry.path())
        .find(|dir| read(dir.join("type")) == "Mains")
        .map(|dir| read(dir.join("online")) == "1")
}

pub fn register(triggers: &Arc<Triggers>, registry: &mut Registry) {
    // The apps list is made after the life tools: it is looked up when the tool runs.
    let tools = registry.later();
    let me = triggers.clone();
    registry.add(
        Tool::new(
            "mode_trigger",
            "Make a saved mode start by itself: when the user says a phrase ('لما قول وقت الدراسة شغّل وضع الدراسة'), \
             or on an event: startup (Jarvis starts with the computer), charger_in, charger_out, headphones_in, \
             headphones_out, or when an app opens (app). clear removes it. With no name: list the triggers.",
            schema(
                json!({"name": {"type": "string", "description": "the saved mode"},
                       "phrase": {"type": "string"}, "event": {"type": "string", "enum": EVENTS},
                       "app": {"type": "string", "description": "an installed app, by its name"},
                       "clear": {"type": "boolean"}}),
                &[],
            ),
            Risk::Safe,
            move |a| {
                let (triggers, catalog) = (me.clone(), tools.get().and_then(|r| r.apps()));
                async move {
                    let name = arg_str(&a, "name");
                    if name.is_empty() {
                        let all = triggers.all();
                        let lines: Vec<String> = all.iter().map(|(mode, t)| format!("{mode}: starts {}", shown(t))).collect();
                        return Ok(if lines.is_empty() { "no mode starts by itself".into() } else { lines.join("\n") });
                    }
                    let mut event = arg_str(&a, "event");
                    let app = arg_str(&a, "app");
                    if !app.is_empty() {
                        let found = catalog.as_ref().and_then(|c| c.named(&app)).ok_or(format!("no installed app is called {app:?}"))?;
                        event = format!("{APP}{}", found.id);
                    }
                    triggers.set(&name, &arg_str(&a, "phrase"), &event, arg_bool(&a, "clear", false))
                }
            },
        )
        .with_summary(|a| format!("تشغيل وضع {} تلقائياً", arg_str(a, "name")))
        .tags(&["modes"]),
    );
    let phrases = Arc::downgrade(triggers);
    registry.set_phrases(Arc::new(move |text: &str| phrases.upgrade()?.phrase_mode(text)));
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::modes::Step;

    fn setup() -> (tempfile::TempDir, Arc<Triggers>) {
        let dir = tempfile::tempdir().unwrap();
        let modes = Modes::new(JsonFile::new(dir.path().join("modes.json")));
        modes.save("الدراسة", vec![Step { tool: "set_volume".into(), arguments: json!({"level": 20}) }]).unwrap();
        modes.save("work", vec![Step { tool: "mute_audio".into(), arguments: json!({}) }]).unwrap();
        let triggers = Triggers::new(JsonFile::new(dir.path().join("t.json")), modes, None);
        (dir, triggers)
    }

    #[test]
    fn phrases_and_events() {
        let (_dir, triggers) = setup();
        assert!(triggers.set("nothing", "x", "", false).is_err());
        assert!(triggers.set("work", "", "", false).is_err());
        assert!(triggers.set("work", "", "lunch", false).is_err());
        assert_eq!(triggers.set("وضع الدراسة", "وقت الدراسة", "", false).unwrap(), "mode الدراسة starts when you say \"وقت الدراسة\"");
        assert!(triggers.set("work", "وقت الدراسة", "", false).unwrap_err().contains("already"));
        triggers.set("work", "", "headphones_in", false).unwrap();
        assert_eq!(triggers.phrase_mode("يا جارفيس، وقتُ الدراسة!").as_deref(), Some("الدراسة"));
        assert_eq!(triggers.phrase_mode("وقت الدراسة بكرا"), None, "the whole sentence only");
        assert_eq!(triggers.modes_for("headphones_in"), ["work"]);
        triggers.set("work", "", "", true).unwrap();
        assert!(triggers.modes_for("headphones_in").is_empty());
    }

    #[test]
    fn what_changed() {
        let apps = |ids: &[&str]| Some(ids.iter().map(|s| s.to_string()).collect());
        let before = Facts { charger: Some(true), headphones: None, apps: apps(&["code"]) };
        let now = Facts { charger: Some(false), headphones: Some(true), apps: apps(&["code", "vlc"]) };
        assert_eq!(events(&before, &now), ["charger_out", "app:vlc"], "headphones were not known before");
        assert!(events(&now, &now).is_empty());
    }

    #[test]
    fn mains_power() {
        let dir = tempfile::tempdir().unwrap();
        for (name, kind, online) in [("BAT0", "Battery", ""), ("AC", "Mains", "1")] {
            std::fs::create_dir(dir.path().join(name)).unwrap();
            std::fs::write(dir.path().join(name).join("type"), format!("{kind}\n")).unwrap();
            std::fs::write(dir.path().join(name).join("online"), online).unwrap();
        }
        assert_eq!(charger(dir.path()), Some(true));
        assert_eq!(charger(&dir.path().join("none")), None);
    }
}
