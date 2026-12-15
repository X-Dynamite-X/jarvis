//! "Two hours without a pause": a reminder to rest, counted from real use of the keyboard
//! and mouse. Five quiet minutes are a rest and start the count again.
//!
//! Only the time since the last key or movement is read (X11's screensaver counter), never
//! which key. Nothing is said during a game or focus mode; it waits for their end.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use x11rb::connection::Connection;
use x11rb::protocol::screensaver::ConnectionExt;

use super::proactive::Proactive;
use super::store::JsonFile;
use crate::config::Settings;
use crate::events::EventBus;
use crate::permissions::Risk;
use crate::tools::system::notify_send;
use crate::tools::{schema, Registry, Tool};

const MINUTE: Duration = Duration::from_secs(60);
const REST_MINUTES: u64 = 5;
/// After a reminder that was passed over.
const AGAIN_MINUTES: u64 = 30;
const DEFAULT_MINUTES: u64 = 120;

#[derive(Default, Serialize, Deserialize)]
struct Saved {
    /// None until the user chose: then `[breaks] after_minutes`.
    minutes: Option<u64>,
}

/// Counts worked minutes; says when a reminder is due.
#[derive(Default)]
struct Count {
    worked: u64,
    next: u64,
}

impl Count {
    /// One more minute went by. `limit` 0 = never.
    fn minute(&mut self, idle_minutes: u64, limit: u64, busy: bool) -> Option<u64> {
        if idle_minutes >= REST_MINUTES {
            *self = Self::default();
            return None;
        }
        self.worked += 1;
        if limit == 0 || busy || self.worked < limit.max(self.next) {
            return None;
        }
        self.next = self.worked + AGAIN_MINUTES;
        Some(self.worked)
    }
}

/// Minutes since the last key or mouse movement; None without X11.
fn idle_minutes() -> Option<u64> {
    let (connection, screen) = x11rb::connect(None).ok()?;
    let root = connection.setup().roots.get(screen)?.root;
    let info = connection.screensaver_query_info(root).ok()?.reply().ok()?;
    Some(u64::from(info.ms_since_user_input) / 60_000)
}

fn span(minutes: u64) -> String {
    match (minutes / 60, minutes % 60) {
        (0, m) => format!("{m} دقيقة"),
        (1, 0) => "ساعة".into(),
        (2, 0) => "ساعتين".into(),
        (h, 0) => format!("{h} ساعات"),
        (1, m) => format!("ساعة و{m} دقيقة"),
        (2, m) => format!("ساعتين و{m} دقيقة"),
        (h, m) => format!("{h} ساعات و{m} دقيقة"),
    }
}

pub struct Breaks {
    file: JsonFile,
    default: u64,
}

impl Breaks {
    pub fn new(data: &Path, settings: &Settings) -> Arc<Self> {
        let default = settings.raw.get("breaks").and_then(|b| b.get("after_minutes")).and_then(|m| m.as_integer())
            .map_or(DEFAULT_MINUTES, |m| m.max(0) as u64);
        Arc::new(Self { file: JsonFile::new(data.join("breaks.json")), default })
    }

    /// Remind after so many minutes; 0 = never. Less than a quarter of an hour would only nag.
    pub fn set(&self, minutes: u64) -> Result<(), String> {
        let minutes = if minutes == 0 { 0 } else { minutes.clamp(15, 600) };
        self.file.write(&Saved { minutes: Some(minutes) }).map_err(|e| e.to_string())
    }

    pub fn limit(&self) -> u64 {
        self.file.read::<Saved>().minutes.unwrap_or(self.default)
    }

    pub fn start(self: &Arc<Self>, proactive: Arc<Proactive>, bus: EventBus) {
        let me = self.clone();
        tokio::spawn(async move {
            let mut count = Count::default();
            loop {
                tokio::time::sleep(MINUTE).await;
                let Ok(Some(idle)) = tokio::task::spawn_blocking(idle_minutes).await else { continue };
                if let Some(worked) = count.minute(idle, me.limit(), proactive.busy()) {
                    let text = format!("أنت تعمل منذ {} دون توقف. خذ استراحة قصيرة.", span(worked));
                    let _ = notify_send("Jarvis", &text).await;
                    bus.publish("break_reminder", json!({"minutes": worked, "text": text}));
                }
            }
        });
    }
}

pub fn register(breaks: &Arc<Breaks>, registry: &mut Registry) {
    let breaks = breaks.clone();
    registry.add(
        Tool::new("break_reminder", "Reminders to rest after working a long time without a pause: set after how many minutes (0 = never), or leave \
            minutes out to see the setting.",
            schema(json!({"minutes": {"type": "integer", "minimum": 0, "maximum": 600}}), &[]), Risk::Safe,
            move |a: Value| {
                let breaks = breaks.clone();
                async move {
                    if let Some(minutes) = a["minutes"].as_u64() {
                        breaks.set(minutes)?;
                    }
                    Ok(match breaks.limit() { 0 => "break reminders are off".into(), m => format!("a break reminder after {m} minutes without a pause") })
                }
            })
            .tags(&["proactive"]),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_work_not_time() {
        let mut count = Count::default();
        let mut said: Vec<u64> = (0..100).filter_map(|_| count.minute(0, 60, false)).collect();
        assert_eq!(said, [60, 90]);
        assert!(count.minute(REST_MINUTES, 60, false).is_none());
        said = (0..59).filter_map(|_| count.minute(4, 60, false)).collect();
        assert!(said.is_empty(), "a rest starts the count again");
        assert!(count.minute(0, 60, true).is_none(), "not while playing");
        assert_eq!(count.minute(0, 60, false), Some(61));
        assert!((0..500).all(|_| Count::default().minute(0, 0, false).is_none()));
        assert_eq!(span(125), "ساعتين و5 دقيقة");
    }
}
