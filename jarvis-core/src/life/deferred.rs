//! "Do it later": one tool call run at the time you said ("اقفل الشاشة بعد ساعة",
//! "pause the music at 23:00"), kept in `<data>/later.json` so it survives a restart.
//!
//! A reminder only tells you; this does the thing. The question, if the call needs one, is
//! asked now, when you are there, and quotes the time; at that time the call runs as you
//! allowed it. Incognito, the apps list and the audit still apply when it runs.
//! (After Dexter's `schedule_action`.)

use std::sync::{Arc, OnceLock, Weak};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::store::{next_id, JsonFile};
use crate::events::EventBus;
use crate::permissions::Risk;
use crate::tools::{arg_i64, arg_str, schema, Assessment, Registry, Tool};

const CHECK_EVERY: Duration = Duration::from_secs(5);
/// Further ahead than this is a schedule, not "later".
const MOST_AHEAD_S: i64 = 7 * 24 * 3600;
/// A time that passed this long ago while Jarvis was off is not run any more.
const STALE_S: f64 = 600.0;
const MOST_WAITING: usize = 50;
/// Calls that make no sense later, or that would hide another call.
const NEVER: &[&str] = &["do_later", "ui_run", "ui_goal", "ui_click_at", "type_text", "press_keys", "screen_guide"];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Item {
    pub id: i64,
    pub tool: String,
    #[serde(default)]
    pub arguments: Value,
    /// Unix seconds.
    pub at: f64,
    /// What it does, as the question said it.
    #[serde(default)]
    pub said: String,
}

fn now() -> f64 {
    chrono::Utc::now().timestamp_millis() as f64 / 1000.0
}

/// Seconds from now: `delay_seconds`, or the next `at` (HH:MM, local time).
fn seconds_from_now(args: &Value) -> Result<i64, String> {
    let at = arg_str(args, "at");
    let seconds = if at.trim().is_empty() {
        arg_i64(args, "delay_seconds", 0)
    } else {
        crate::tools::system::seconds_until(&at, chrono::Local::now().naive_local())?
    };
    match seconds {
        s if s <= 0 => Err("give delay_seconds (more than 0) or at (HH:MM)".into()),
        s if s > MOST_AHEAD_S => Err("that is more than a week away: use schedule_task".into()),
        s => Ok(s),
    }
}

/// "بعد 5 دقائق" / "الساعة 23:00", for the question.
fn when_said(seconds: i64, at: &str) -> String {
    if !at.trim().is_empty() {
        return format!("الساعة {}", at.trim());
    }
    match seconds {
        s if s < 120 => format!("بعد {s} ثانية"),
        s if s < 7200 => format!("بعد {} دقيقة", (s + 30) / 60),
        s => format!("بعد {:.1} ساعة", s as f64 / 3600.0),
    }
}

/// The waiting calls whose time came, and those it passed long ago, taken out of `items`.
fn take_due(items: &mut Vec<Item>, now: f64) -> (Vec<Item>, Vec<Item>) {
    let (due, waiting): (Vec<Item>, Vec<Item>) = std::mem::take(items).into_iter().partition(|i| i.at <= now);
    *items = waiting;
    due.into_iter().partition(|i| now - i.at <= STALE_S)
}

pub struct Deferred {
    file: JsonFile,
    registry: OnceLock<Weak<Registry>>,
    bus: Option<EventBus>,
}

impl Deferred {
    pub fn new(file: JsonFile, bus: Option<EventBus>) -> Arc<Self> {
        Arc::new(Self { file, registry: OnceLock::new(), bus })
    }

    pub fn attach(&self, registry: &Arc<Registry>) {
        let _ = self.registry.set(Arc::downgrade(registry));
    }

    fn registry(&self) -> Option<Arc<Registry>> {
        self.registry.get().and_then(Weak::upgrade)
    }

    pub fn waiting(&self) -> Vec<Item> {
        let mut items: Vec<Item> = self.file.read();
        items.sort_by(|a, b| a.at.total_cmp(&b.at));
        items
    }

    /// The question for a call that will run later: the call's own, and when.
    fn judge(&self, args: &Value) -> Assessment {
        if arg_str(args, "op") != "create" && !arg_str(args, "op").is_empty() {
            return Assessment::of(Risk::Safe);
        }
        let tool = arg_str(args, "tool");
        let Some(found) = self.registry().and_then(|r| r.tool(&tool)) else { return Assessment::of(Risk::Write) };
        let mut judged = (found.assess)(&args["arguments"]);
        judged.risk = judged.risk.max(Risk::Safe);
        judged
    }

    fn summary(&self, args: &Value) -> String {
        match arg_str(args, "op").as_str() {
            "list" => return "ما ينتظر التنفيذ لاحقاً".into(),
            "cancel" => return "إلغاء أمر مؤجل".into(),
            _ => {}
        }
        let tool = arg_str(args, "tool");
        let what = self.registry().and_then(|r| r.tool(&tool)).map_or(tool, |t| t.describe(&args["arguments"]));
        let when = seconds_from_now(args).map(|s| when_said(s, &arg_str(args, "at"))).unwrap_or_default();
        format!("{what} — {when}").trim_end_matches(" — ").to_string()
    }

    fn create(&self, args: &Value) -> Result<String, String> {
        let tool = arg_str(args, "tool");
        if NEVER.contains(&tool.as_str()) {
            return Err(format!("{tool} cannot be done later"));
        }
        if self.registry().is_some_and(|r| r.tool(&tool).is_none()) {
            return Err(format!("unknown tool {tool:?}"));
        }
        let seconds = seconds_from_now(args)?;
        let arguments = if args["arguments"].is_object() { args["arguments"].clone() } else { json!({}) };
        let said = self.summary(args);
        let item = self
            .file
            .update(|items: &mut Vec<Item>| {
                if items.len() >= MOST_WAITING {
                    return Err(format!("{MOST_WAITING} calls are already waiting"));
                }
                let id = next_id(items, |i| i.id);
                let item = Item { id, tool, arguments, at: now() + seconds as f64, said };
                items.push(item.clone());
                Ok(item)
            })
            .map_err(|e| e.to_string())??;
        let clock = chrono::Local::now() + chrono::Duration::seconds(seconds);
        Ok(format!("#{} will run at {}: {}", item.id, clock.format("%H:%M"), item.said))
    }

    fn list(&self) -> String {
        let lines: Vec<String> = self
            .waiting()
            .iter()
            .map(|i| {
                let at = chrono::DateTime::from_timestamp(i.at as i64, 0).map(|t| t.with_timezone(&chrono::Local).format("%H:%M").to_string());
                format!("#{} at {}: {}", i.id, at.unwrap_or_default(), i.said)
            })
            .collect();
        if lines.is_empty() { "nothing is waiting".into() } else { lines.join("\n") }
    }

    fn cancel(&self, args: &Value) -> Result<String, String> {
        let wanted = arg_i64(args, "id", 0);
        self.file
            .update(|items: &mut Vec<Item>| {
                let index = match (wanted, items.len()) {
                    (0, 1) => 0,
                    (0, 0) => return Err("nothing is waiting".to_string()),
                    (0, _) => return Err("several are waiting: give the id from list".to_string()),
                    (id, _) => items.iter().position(|i| i.id == id).ok_or(format!("nothing waits with id {id}"))?,
                };
                Ok(format!("cancelled: {}", items.remove(index).said))
            })
            .map_err(|e| e.to_string())?
    }

    pub fn start(self: &Arc<Self>) {
        let me = Arc::downgrade(self);
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(CHECK_EVERY).await;
                let Some(deferred) = me.upgrade() else { break };
                deferred.run_due(now()).await;
            }
        });
    }

    async fn run_due(&self, now: f64) {
        let Ok((due, stale)) = self.file.update(|items: &mut Vec<Item>| take_due(items, now)) else { return };
        for item in stale {
            self.publish("later_missed", json!({"text": format!("لم يُنفَّذ لأن جارفيس كان مغلقاً: {}", item.said)}));
        }
        let Some(registry) = self.registry() else { return };
        for item in due {
            let result = registry.execute_approved(&item.tool, item.arguments.clone(), "approved when it was asked for").await;
            let text = if result.ok { format!("نُفِّذ: {}", item.said) } else { format!("لم أستطع: {}", item.said) };
            self.publish("later_done", json!({"id": item.id, "ok": result.ok, "text": text, "output": result.output}));
        }
    }

    fn publish(&self, kind: &str, event: Value) {
        if let Some(bus) = &self.bus {
            bus.publish(kind, event);
        }
    }
}

pub fn register(deferred: &Arc<Deferred>, registry: &mut Registry) {
    let (judge, says, runs) = (deferred.clone(), deferred.clone(), deferred.clone());
    registry.add(
        Tool::new(
            "do_later",
            "Do something LATER instead of now: 'اقفل الشاشة بعد ساعة', 'pause the music at 23:00', 'turn the volume \
             down in 10 minutes'. op create: the tool you WOULD call now and exactly its arguments, with delay_seconds \
             for 'in X' or at (HH:MM, local) for 'at X'; never call that tool as well. A reminder only tells the user; \
             this does the thing. op list: what waits. op cancel: by id from list (or the only one).",
            schema(
                json!({"op": {"type": "string", "enum": ["create", "list", "cancel"]},
                       "tool": {"type": "string"}, "arguments": {"type": "object"},
                       "delay_seconds": {"type": "integer"}, "at": {"type": "string", "description": "HH:MM"},
                       "id": {"type": "integer"}}),
                &["op"],
            ),
            Risk::Safe,
            move |a| {
                let deferred = runs.clone();
                async move {
                    match arg_str(&a, "op").as_str() {
                        "create" | "" => deferred.create(&a),
                        "list" => Ok(deferred.list()),
                        "cancel" => deferred.cancel(&a),
                        other => Err(format!("unknown op {other:?}")),
                    }
                }
            },
        )
        .with_assess(move |a| judge.judge(a))
        .with_summary(move |a| says.summary(a))
        .tags(&["utility"]),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::permissions::PermissionManager;

    /// The calls a test tool was given.
    type Ran = Arc<std::sync::Mutex<Vec<Value>>>;

    fn setup() -> (tempfile::TempDir, Arc<Deferred>, Arc<Registry>, Ran) {
        let dir = tempfile::tempdir().unwrap();
        let deferred = Deferred::new(JsonFile::new(dir.path().join("later.json")), None);
        let mut registry = Registry::new(PermissionManager::new("balanced", None, 1.0).unwrap(), None);
        let ran = Arc::new(std::sync::Mutex::new(vec![]));
        let seen = ran.clone();
        registry.add(Tool::new("lock_screen", "", json!({}), Risk::Safe, move |a| {
            seen.lock().unwrap().push(a);
            async { Ok("locked".to_string()) }
        }));
        registry.add(Tool::new("power", "", json!({}), Risk::Dangerous, |_| async { Ok("off".to_string()) })
            .with_summary(|_| "إطفاء الجهاز".into()));
        register(&deferred, &mut registry);
        let registry = registry.share();
        deferred.attach(&registry);
        (dir, deferred, registry, ran)
    }

    #[test]
    fn when() {
        assert_eq!(seconds_from_now(&json!({"delay_seconds": 90})), Ok(90));
        assert!(seconds_from_now(&json!({})).is_err());
        assert!(seconds_from_now(&json!({"delay_seconds": MOST_AHEAD_S + 1})).is_err());
        assert!(seconds_from_now(&json!({"at": "23:61"})).is_err());
        assert_eq!(when_said(300, ""), "بعد 5 دقيقة");
        assert_eq!(when_said(5400, "22:30"), "الساعة 22:30");
        let item = |id, at| Item { id, tool: "x".into(), arguments: json!({}), at, said: String::new() };
        let mut items = vec![item(1, 100.0), item(2, 1000.0), item(3, 2000.0)];
        let (due, stale) = take_due(&mut items, 1500.0);
        assert_eq!((due[0].id, stale[0].id, items[0].id), (2, 1, 3));
    }

    #[tokio::test]
    async fn the_question_is_asked_now_and_the_call_runs_later() {
        let (_dir, deferred, registry, ran) = setup();
        let later = |tool: &str| json!({"op": "create", "tool": tool, "arguments": {"x": 1}, "delay_seconds": 3600});
        let tool = registry.tool("do_later").unwrap();
        assert_eq!((tool.assess)(&later("power")).risk, Risk::Dangerous, "its own question, now");
        assert_eq!((tool.assess)(&later("lock_screen")).risk, Risk::Safe);
        assert_eq!(tool.describe(&later("power")), "إطفاء الجهاز — بعد 60 دقيقة");
        let made = registry.execute("do_later", later("lock_screen")).await;
        assert!(made.ok && made.output.starts_with("#1 will run at"), "{}", made.output);
        assert!(!registry.execute("do_later", later("nothing")).await.ok);
        assert!(!registry.execute("do_later", later("ui_run")).await.ok);
        assert!(deferred.list().contains("#1 at"));
        deferred.run_due(now()).await;
        assert!(ran.lock().unwrap().is_empty(), "not yet");
        deferred.run_due(now() + 3601.0).await;
        assert_eq!(*ran.lock().unwrap(), vec![json!({"x": 1})]);
        assert_eq!(deferred.list(), "nothing is waiting");
    }

    #[tokio::test]
    async fn cancelling() {
        let (_dir, deferred, registry, ran) = setup();
        let create = json!({"op": "create", "tool": "lock_screen", "delay_seconds": 60});
        registry.execute("do_later", create.clone()).await;
        registry.execute("do_later", create).await;
        assert!(deferred.cancel(&json!({})).unwrap_err().contains("several"));
        assert!(deferred.cancel(&json!({"id": 2})).unwrap().starts_with("cancelled"));
        assert!(deferred.cancel(&json!({})).is_ok());
        deferred.run_due(now() + 120.0).await;
        assert!(ran.lock().unwrap().is_empty());
    }
}
