//! Saved modes ("your usual"): apps, links, window layout and settings under one name,
//! in `<data>/modes.json`.
//!
//! A mode is a list of ordinary tool calls, replayed without any model. Each call still
//! goes through the permission engine, and only harmless desktop tools can be in a mode.
//! "Teach me" records the allowed calls that succeed until it is told it is done.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex, OnceLock, Weak};
use std::time::Duration;

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::store::JsonFile;
use crate::tools::{Observer, Registry, ToolResult};

pub const ALLOWED: &[&str] = &[
    "arrange_windows", "focus_window", "media_control", "mute_audio", "notify", "open_app", "open_url",
    "set_brightness", "set_radio", "set_volume", "spotify_play",
];
const MAX_STEPS: usize = 25;
/// Windows opened just before need a moment before they can be arranged.
const SETTLE_BEFORE_ARRANGING: Duration = Duration::from_millis(2500);

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Step {
    pub tool: String,
    #[serde(default = "empty_object")]
    pub arguments: Value,
}

fn empty_object() -> Value {
    json!({})
}

pub type AllModes = BTreeMap<String, Vec<Step>>;

#[derive(Default)]
struct Lesson {
    name: String,
    steps: Vec<Step>,
}

pub struct Modes {
    file: JsonFile,
    registry: OnceLock<Weak<Registry>>,
    lesson: Mutex<Lesson>,
    replaying: AtomicBool,
}

impl Modes {
    pub fn new(file: JsonFile) -> Arc<Self> {
        Arc::new(Self { file, registry: OnceLock::new(), lesson: Mutex::default(), replaying: AtomicBool::new(false) })
    }

    /// The registry the steps run in; it holds the mode tools, so it is set once it exists.
    pub fn attach(&self, registry: &Arc<Registry>) {
        let _ = self.registry.set(Arc::downgrade(registry));
    }

    /// Watches the tool calls while a mode is being taught.
    pub fn observer(self: &Arc<Self>) -> Observer {
        let me = Arc::downgrade(self);
        Arc::new(move |name: &str, arguments: &Value, result: &ToolResult| {
            if let Some(modes) = me.upgrade() {
                modes.observe(name, arguments, result);
            }
        })
    }

    pub fn all(&self) -> AllModes {
        self.file.read()
    }

    /// The name without "وضع" / "mode" around it.
    pub fn clean_name(name: &str) -> Result<String, String> {
        static AROUND: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^(?:وضع|mode)\s+|\s+mode$").unwrap());
        let spaced = name.split_whitespace().collect::<Vec<_>>().join(" ");
        let name: String = AROUND.replace_all(&spaced, "").chars().take(40).collect();
        if name.is_empty() {
            return Err("a mode needs a name".into());
        }
        Ok(name)
    }

    pub fn save(&self, name: &str, steps: Vec<Step>) -> Result<Vec<Step>, String> {
        let name = Self::clean_name(name)?;
        if let Some(step) = steps.iter().find(|s| !ALLOWED.contains(&s.tool.as_str())) {
            let tool = if step.tool.is_empty() { "this step" } else { &step.tool };
            return Err(format!("{tool} cannot be part of a mode"));
        }
        if steps.is_empty() {
            return Err("a mode needs at least one step".into());
        }
        let steps: Vec<Step> = steps
            .into_iter()
            .take(MAX_STEPS)
            .map(|s| Step { arguments: if s.arguments.is_object() { s.arguments } else { empty_object() }, ..s })
            .collect();
        let saved = steps.clone();
        self.file.update(|modes: &mut AllModes| modes.insert(name, steps)).map_err(|e| e.to_string())?;
        Ok(saved)
    }

    pub fn delete(&self, name: &str) -> bool {
        self.file
            .update(|modes: &mut AllModes| match find(name, modes) {
                Some(key) => modes.remove(&key).is_some(),
                None => false,
            })
            .unwrap_or(false)
    }

    /// The saved name a spoken one means.
    pub fn saved_name(&self, name: &str) -> Option<String> {
        find(name, &self.all())
    }

    /// The mode being taught, if any.
    pub fn recording(&self) -> String {
        self.lesson.lock().unwrap().name.clone()
    }

    pub fn start_recording(&self, name: &str) -> Result<String, String> {
        let name = Self::clean_name(name)?;
        *self.lesson.lock().unwrap() = Lesson { name: name.clone(), steps: vec![] };
        Ok(name)
    }

    pub fn stop_recording(&self) -> Result<Vec<Step>, String> {
        let lesson = std::mem::take(&mut *self.lesson.lock().unwrap());
        if lesson.name.is_empty() {
            return Err("no mode is being taught".into());
        }
        self.save(&lesson.name, lesson.steps)
    }

    fn observe(&self, name: &str, arguments: &Value, result: &ToolResult) {
        if self.replaying.load(Ordering::Relaxed) || !result.ok || !ALLOWED.contains(&name) {
            return;
        }
        let mut lesson = self.lesson.lock().unwrap();
        if !lesson.name.is_empty() {
            lesson.steps.push(Step { tool: name.into(), arguments: arguments.clone() });
        }
    }

    pub async fn run(&self, name: &str) -> String {
        let modes = self.all();
        let Some(key) = find(name, &modes) else {
            let saved = modes.keys().cloned().collect::<Vec<_>>().join(", ");
            return format!("error: no mode called {name:?}. Saved: {}", if saved.is_empty() { "none" } else { &saved });
        };
        let Some(registry) = self.registry.get().and_then(Weak::upgrade) else {
            return "error: the tools are not ready".into();
        };
        self.replaying.store(true, Ordering::Relaxed);
        let mut lines = vec![];
        for step in &modes[&key] {
            // The file can be edited by hand: check again before running.
            if !ALLOWED.contains(&step.tool.as_str()) {
                lines.push(format!("skipped {}", step.tool));
                continue;
            }
            if step.tool == "arrange_windows" {
                tokio::time::sleep(SETTLE_BEFORE_ARRANGING).await;
            }
            let result = registry.execute(&step.tool, step.arguments.clone()).await;
            lines.push(format!("{}: {}", if result.ok { "ok" } else { "failed" }, step.tool));
        }
        self.replaying.store(false, Ordering::Relaxed);
        format!("mode {key}: {}", lines.join(", "))
    }
}

/// The saved name a spoken name means: any case, with or without "ال".
fn find(name: &str, modes: &AllModes) -> Option<String> {
    let wanted = Modes::clean_name(name).ok()?.to_lowercase();
    let bare = wanted.strip_prefix("ال").unwrap_or(&wanted).to_string();
    modes.keys().find(|k| k.to_lowercase() == wanted).or_else(|| modes.keys().find(|k| k.to_lowercase() == bare)).cloned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::permissions::{PermissionManager, Risk};
    use crate::tools::Tool;

    fn step(tool: &str) -> Step {
        Step { tool: tool.into(), arguments: json!({"level": 30}) }
    }

    #[test]
    fn names_and_saving() {
        let dir = tempfile::tempdir().unwrap();
        let modes = Modes::new(JsonFile::new(dir.path().join("modes.json")));
        assert_eq!(Modes::clean_name("وضع  الدراسة").unwrap(), "الدراسة");
        assert_eq!(Modes::clean_name("Work mode").unwrap(), "Work");
        assert!(modes.save("x", vec![step("run_shell")]).is_err());
        assert!(modes.save("x", vec![]).is_err());
        modes.save("دراسة", vec![step("set_volume")]).unwrap();
        assert_eq!(find("وضع الدراسة", &modes.all()).as_deref(), Some("دراسة"));
        assert!(modes.delete("الدراسة"));
        assert!(modes.all().is_empty());
    }

    #[tokio::test]
    async fn teach_then_replay() {
        let dir = tempfile::tempdir().unwrap();
        let modes = Modes::new(JsonFile::new(dir.path().join("modes.json")));
        let mut registry = Registry::new(PermissionManager::new("balanced", None, 1.0).unwrap(), None);
        registry.add(Tool::new("set_volume", "", json!({}), Risk::Safe, |_| async { Ok("ok".into()) }));
        registry.add(Tool::new("get_time", "", json!({}), Risk::Read, |_| async { Ok("now".into()) }));
        registry.observe(modes.observer());
        let registry = Arc::new(registry);
        modes.attach(&registry);

        modes.start_recording("work").unwrap();
        registry.execute("set_volume", json!({"level": 30})).await;
        registry.execute("get_time", json!({})).await;
        assert_eq!(modes.stop_recording().unwrap(), vec![step("set_volume")]);
        assert_eq!(modes.run("Work").await, "mode work: ok: set_volume");
        assert!(modes.run("nope").await.starts_with("error"));
    }
}
