//! "Your usual": what you often do at about this time of day (open an app, a site, a mode),
//! offered when the time comes round and you have not done it yet today.
//!
//! The tool calls are kept in `habits.json`, on this machine only, for two weeks; nothing
//! is kept while incognito. An action becomes a habit once it was done on three different
//! days at about the same time (half an hour either side).

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use chrono::{Local, NaiveDate, NaiveDateTime, Timelike};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::store::JsonFile;
use crate::tools::{arg_str, Observer, ToolResult};

/// The calls worth offering again.
const WATCHED: &[&str] = &["open_app", "open_url", "run_mode"];
/// How far back the habits are looked for.
const DAYS: i64 = 14;
/// Days on which it was done, for it to be a habit.
const MIN_DAYS: usize = 3;
/// About the same time: this many minutes either side.
const NEAR_MINUTES: i64 = 30;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Done {
    pub tool: String,
    /// The app, address or mode.
    pub target: String,
    pub at: NaiveDateTime,
}

/// A habit due now.
#[derive(Debug, Clone, PartialEq)]
pub struct Usual {
    pub tool: String,
    pub target: String,
    /// On how many of the last days it was done at this time.
    pub days: usize,
}

impl Usual {
    /// The offer, as the other offers are worded.
    pub fn text(&self) -> String {
        match self.tool.as_str() {
            "open_url" => format!("عادةً تفتح {} في هذا الوقت. أفتحه؟", host(&self.target)),
            "run_mode" => format!("عادةً تشغّل وضع {} في هذا الوقت. أشغّله؟", self.target),
            _ => format!("عادةً تفتح {} في هذا الوقت. أفتحه؟", self.target),
        }
    }

    /// Sent to the assistant if accepted.
    pub fn action(&self) -> String {
        match self.tool.as_str() {
            "open_url" => format!("افتح الرابط {}", self.target),
            "run_mode" => format!("شغّل وضع {}.", self.target),
            _ => format!("افتح تطبيق {}.", self.target),
        }
    }
}

fn host(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    let host = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    host.strip_prefix("www.").unwrap_or(host)
}

/// What a watched call did, as kept: the app and mode by name, the address whole.
fn target(tool: &str, arguments: &Value) -> Option<String> {
    let key = if tool == "open_url" { "url" } else { "name" };
    let target = arg_str(arguments, key).trim().to_string();
    let target = if tool == "open_url" { target } else { target.to_lowercase() };
    (!target.is_empty()).then_some(target)
}

/// Minutes between two times of day, the short way round midnight.
fn minutes_apart(a: NaiveDateTime, b: NaiveDateTime) -> i64 {
    let minutes = |t: NaiveDateTime| i64::from(t.hour() * 60 + t.minute());
    let apart = (minutes(a) - minutes(b)).abs();
    apart.min(24 * 60 - apart)
}

/// The habit due at `now`, if any: done at about this time on enough of the last days, and
/// not yet today. The most regular one wins.
pub fn usual_at(done: &[Done], now: NaiveDateTime) -> Option<Usual> {
    let today = now.date();
    let since = now - chrono::Duration::days(DAYS);
    let mut days: BTreeMap<(&str, &str), BTreeSet<NaiveDate>> = BTreeMap::new();
    let mut today_done: HashSet<(&str, &str)> = HashSet::new();
    for item in done.iter().filter(|item| item.at > since && item.at <= now) {
        let key = (item.tool.as_str(), item.target.as_str());
        if item.at.date() == today {
            today_done.insert(key);
        } else if minutes_apart(item.at, now) <= NEAR_MINUTES {
            days.entry(key).or_default().insert(item.at.date());
        }
    }
    days.into_iter()
        .filter(|(key, dates)| dates.len() >= MIN_DAYS && !today_done.contains(key))
        .max_by_key(|(_, dates)| (dates.len(), dates.last().copied()))
        .map(|((tool, target), dates)| Usual { tool: tool.into(), target: target.into(), days: dates.len() })
}

pub struct Habits {
    file: JsonFile,
    incognito: Arc<AtomicBool>,
    /// "tool|target|day": offered once a day at most.
    offered: Mutex<HashSet<String>>,
}

impl Habits {
    pub fn new(file: JsonFile, incognito: Arc<AtomicBool>) -> Self {
        Self { file, incognito, offered: Mutex::default() }
    }

    /// Watches the registry's calls and keeps the ones worth offering again.
    pub fn observer(self: &Arc<Self>) -> Observer {
        let me = Arc::downgrade(self);
        Arc::new(move |name: &str, arguments: &Value, result: &ToolResult| {
            if let Some(habits) = me.upgrade() {
                if result.ok {
                    habits.record(name, arguments, Local::now().naive_local());
                }
            }
        })
    }

    fn record(&self, tool: &str, arguments: &Value, at: NaiveDateTime) {
        if !WATCHED.contains(&tool) || self.incognito.load(Ordering::Relaxed) {
            return;
        }
        let Some(target) = target(tool, arguments) else { return };
        let since = at - chrono::Duration::days(DAYS);
        let kept = self.file.update(|done: &mut Vec<Done>| {
            done.retain(|item| item.at > since);
            done.push(Done { tool: tool.into(), target, at });
        });
        if let Err(e) = kept {
            tracing::warn!("habits: {e}");
        }
    }

    /// The habit to offer now, once a day each.
    pub fn due(&self, now: NaiveDateTime) -> Option<Usual> {
        let usual = usual_at(&self.file.read::<Vec<Done>>(), now)?;
        let key = format!("{}|{}|{}", usual.tool, usual.target, now.date());
        self.offered.lock().unwrap().insert(key).then_some(usual)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn at(day: u32, hour: u32, minute: u32) -> NaiveDateTime {
        NaiveDate::from_ymd_opt(2026, 12, day).unwrap().and_hms_opt(hour, minute, 0).unwrap()
    }

    fn spotify(day: u32, hour: u32, minute: u32) -> Done {
        Done { tool: "open_app".into(), target: "spotify".into(), at: at(day, hour, minute) }
    }

    #[test]
    fn a_habit_is_three_days_at_about_this_time() {
        let done = vec![spotify(7, 9, 5), spotify(8, 8, 50), spotify(9, 9, 20)];
        let usual = usual_at(&done, at(10, 9, 10)).unwrap();
        assert_eq!((usual.target.as_str(), usual.days), ("spotify", 3));
        assert_eq!(usual.action(), "افتح تطبيق spotify.");
        // Another time of day, two days only, or already done today: nothing.
        assert!(usual_at(&done, at(10, 14, 0)).is_none());
        assert!(usual_at(&done[..2], at(10, 9, 10)).is_none());
        let mut today = done.clone();
        today.push(spotify(10, 7, 0));
        assert!(usual_at(&today, at(10, 9, 10)).is_none());
        // Two weeks back at most.
        assert!(usual_at(&done, at(30, 9, 10)).is_none());
    }

    #[test]
    fn about_the_same_time_reaches_over_midnight() {
        assert_eq!(minutes_apart(at(1, 23, 50), at(2, 0, 10)), 20);
        let late = |day| Done { tool: "run_mode".into(), target: "نوم".into(), at: at(day, 23, 55) };
        let usual = usual_at(&[late(6), late(7), late(8)], at(10, 0, 5)).unwrap();
        assert_eq!(usual.text(), "عادةً تشغّل وضع نوم في هذا الوقت. أشغّله؟");
    }

    #[test]
    fn only_watched_calls_are_kept_and_offered_once_a_day() {
        let dir = tempfile::tempdir().unwrap();
        let incognito = Arc::new(AtomicBool::new(false));
        let habits = Habits::new(JsonFile::new(dir.path().join("habits.json")), incognito.clone());
        for day in 7..10 {
            habits.record("open_url", &json!({"url": "https://www.youtube.com/feed"}), at(day, 20, 0));
            habits.record("shell", &json!({"command": "ls"}), at(day, 20, 0));
        }
        incognito.store(true, Ordering::Relaxed);
        habits.record("open_app", &json!({"name": "Steam"}), at(9, 20, 0));
        let kept: Vec<Done> = habits.file.read();
        assert_eq!(kept.len(), 3);
        let usual = habits.due(at(10, 20, 15)).unwrap();
        assert_eq!(usual.text(), "عادةً تفتح youtube.com في هذا الوقت. أفتحه؟");
        assert!(habits.due(at(10, 20, 20)).is_none()); // once a day
    }
}
