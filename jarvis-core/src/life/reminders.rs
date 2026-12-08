//! Reminders in `<data>/workspace/reminders.json`. They survive restarts; one whose time
//! passed while Jarvis was off is announced at start-up.

use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, FixedOffset, Local, NaiveDateTime, TimeZone};
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::store::{next_id, JsonFile};
use crate::events::EventBus;

const DUE_FORMAT: &str = "%Y-%m-%dT%H:%M%:z";
const CHECK_EVERY: Duration = Duration::from_secs(15);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Repeat {
    #[default]
    #[serde(rename = "")]
    Never,
    Daily,
    Weekly,
}

impl Repeat {
    pub fn parse(text: &str) -> Result<Self, String> {
        match text.trim() {
            "" => Ok(Self::Never),
            "daily" => Ok(Self::Daily),
            "weekly" => Ok(Self::Weekly),
            _ => Err("repeat must be daily or weekly".into()),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Never => "",
            Self::Daily => "daily",
            Self::Weekly => "weekly",
        }
    }

    fn step(self) -> Option<chrono::Duration> {
        match self {
            Self::Never => None,
            Self::Daily => Some(chrono::Duration::days(1)),
            Self::Weekly => Some(chrono::Duration::days(7)),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Reminder {
    pub id: i64,
    pub text: String,
    /// `2026-11-24T17:30+02:00`, as the Python version writes it.
    pub due: String,
    #[serde(default)]
    pub repeat: Repeat,
    #[serde(default)]
    pub done: bool,
}

impl Reminder {
    pub fn due_at(&self) -> Option<DateTime<FixedOffset>> {
        DateTime::parse_from_str(&self.due, DUE_FORMAT)
            .or_else(|_| DateTime::parse_from_rfc3339(&self.due))
            .ok()
    }

    pub fn line(&self) -> String {
        let when = self.due.replace('T', " ").chars().take(16).collect::<String>();
        let repeat = match self.repeat {
            Repeat::Never => String::new(),
            other => format!(" ({})", other.as_str()),
        };
        format!("#{} {when} {}{repeat}", self.id, self.text)
    }
}

/// A local wall-clock time as it is stored.
pub fn format_due(moment: NaiveDateTime) -> String {
    let local = Local.from_local_datetime(&moment).earliest().unwrap_or_else(|| Local.from_utc_datetime(&moment));
    local.format(DUE_FORMAT).to_string()
}

pub struct Reminders {
    file: JsonFile,
    bus: Option<EventBus>,
}

impl Reminders {
    pub fn new(file: JsonFile, bus: Option<EventBus>) -> Self {
        Self { file, bus }
    }

    fn changed(&self) {
        if let Some(bus) = &self.bus {
            bus.publish("reminders_changed", json!({}));
        }
    }

    pub fn add(&self, text: &str, due: NaiveDateTime, repeat: Repeat) -> Result<Reminder, String> {
        let text: String = text.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(300).collect();
        if text.is_empty() {
            return Err("what should I remind you of?".into());
        }
        let item = self
            .file
            .update(|items: &mut Vec<Reminder>| {
                let item = Reminder { id: next_id(items, |i| i.id), text, due: format_due(due), repeat, done: false };
                items.push(item.clone());
                item
            })
            .map_err(|e| e.to_string())?;
        self.changed();
        Ok(item)
    }

    /// The open reminders (all of them with `include_done`), soonest first.
    pub fn list(&self, include_done: bool) -> Vec<Reminder> {
        let mut items: Vec<Reminder> = self.file.read::<Vec<Reminder>>().into_iter().filter(|i| include_done || !i.done).collect();
        items.sort_by_key(Reminder::due_at);
        items
    }

    pub fn remove(&self, id: i64) -> bool {
        let removed = self
            .file
            .update(|items: &mut Vec<Reminder>| {
                let before = items.len();
                items.retain(|i| i.id != id);
                before != items.len()
            })
            .unwrap_or(false);
        if removed {
            self.changed();
        }
        removed
    }

    pub fn snooze(&self, id: i64, minutes: i64) -> Option<Reminder> {
        let due = format_due(Local::now().naive_local() + chrono::Duration::minutes(minutes.max(1)));
        self.file
            .update(|items: &mut Vec<Reminder>| {
                let item = items.iter_mut().find(|i| i.id == id)?;
                item.due = due;
                item.done = false;
                Some(item.clone())
            })
            .ok()
            .flatten()
    }

    /// Reminders whose time came; each is handed out exactly once. A repeating one moves
    /// to its next time after now.
    pub fn take_due(&self, now: DateTime<FixedOffset>) -> Vec<Reminder> {
        self.file
            .update(|items: &mut Vec<Reminder>| {
                let mut fired = vec![];
                for item in items.iter_mut().filter(|i| !i.done) {
                    let Some(mut moment) = item.due_at() else { continue };
                    if moment > now {
                        continue;
                    }
                    fired.push(item.clone());
                    match item.repeat.step() {
                        Some(step) => {
                            while moment <= now {
                                moment += step;
                            }
                            item.due = moment.format(DUE_FORMAT).to_string();
                        }
                        None => item.done = true,
                    }
                }
                fired
            })
            .unwrap_or_default()
    }

    /// Check every few seconds and announce what is due: an event and a desktop notice.
    pub fn start(self: &Arc<Self>) {
        let me = Arc::downgrade(self);
        tokio::spawn(async move {
            loop {
                let Some(reminders) = me.upgrade() else { break };
                for item in reminders.take_due(Local::now().fixed_offset()) {
                    reminders.announce(&item).await;
                }
                drop(reminders);
                tokio::time::sleep(CHECK_EVERY).await;
            }
        });
    }

    async fn announce(&self, item: &Reminder) {
        if let Some(bus) = &self.bus {
            bus.publish("reminder", serde_json::to_value(item).unwrap_or_default());
        }
        let _ = crate::tools::system::notify_send("⏰ تذكير", &item.text).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> (tempfile::TempDir, Reminders) {
        let dir = tempfile::tempdir().unwrap();
        let reminders = Reminders::new(JsonFile::new(dir.path().join("reminders.json")), None);
        (dir, reminders)
    }

    #[test]
    fn fires_once_and_repeats() {
        let (_dir, reminders) = store();
        let soon = Local::now().naive_local() + chrono::Duration::minutes(5);
        let once = reminders.add("  call   mum ", soon, Repeat::Never).unwrap();
        let daily = reminders.add("pills", soon, Repeat::Daily).unwrap();
        assert_eq!(once.text, "call mum");
        assert!(reminders.add(" ", soon, Repeat::Never).is_err());

        let later = Local::now().fixed_offset() + chrono::Duration::minutes(10);
        assert_eq!(reminders.take_due(later).len(), 2);
        assert!(reminders.take_due(later).is_empty());
        let open = reminders.list(false);
        assert_eq!(open.len(), 1);
        assert_eq!(open[0].id, daily.id);
        assert!(open[0].due_at().unwrap() > later);
    }

    #[test]
    fn python_layout_snooze_remove() {
        let (_dir, reminders) = store();
        std::fs::write(reminders.file.path(), r#"[{"id": 3, "text": "x", "due": "2026-11-24T17:30+02:00", "repeat": "", "done": false}]"#).unwrap();
        assert_eq!(reminders.list(false)[0].line(), "#3 2026-11-24 17:30 x");
        assert!(reminders.snooze(3, 10).is_some());
        assert!(reminders.remove(3));
        assert!(!reminders.remove(3));
    }
}
