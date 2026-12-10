//! Scheduled jobs: "every Sunday at 8 am, summarise my week" runs a task by itself.
//!
//! A schedule is a goal and a time rule (a cron line, an interval, or a single moment),
//! kept in `<data>/schedules.json` (0600) with its time zone, so it survives restarts and
//! daylight-saving changes. Each run is an ordinary task run.
//!
//! Safety, because nobody is watching:
//! - only reading and safe actions run, even in "full" mode; anything else is refused and
//!   kept on the schedule as a request you can approve by running the job yourself;
//! - a question from the task is not waited for;
//! - after 3 failures in a row the schedule stops;
//! - one run at a time, and a missed time runs once at start-up or is skipped, as you
//!   chose; several missed times are merged into one run.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use chrono::{DateTime, Datelike, FixedOffset, Local, NaiveDateTime, TimeZone, Timelike, Utc};
use chrono_tz::Tz;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::runs::{state, TaskRunner};
use crate::events::{now, EventBus};
use crate::life::store::JsonFile;
use crate::life::when::parse_when;
use crate::permissions::{Risk, UNATTENDED};
use crate::tools::{arg_str, schema, Registry, Tool};

const TICK: Duration = Duration::from_secs(30);
/// Later than this after its time means "missed".
const GRACE_S: f64 = 120.0;
const MAX_FAILURES: u32 = 3;
const BUSY_RETRY_S: f64 = 300.0;
const KEEP_WAITING: usize = 20;

// ---------------------------------------------------------------------------
// Time zones
// ---------------------------------------------------------------------------

/// The machine's time zone name (`Asia/Amman`…), or "UTC".
pub fn local_zone() -> String {
    if let Ok(tz) = std::env::var("TZ") {
        let tz = tz.trim_start_matches(':').trim().to_string();
        if !tz.is_empty() {
            return tz;
        }
    }
    if let Ok(target) = std::fs::canonicalize("/etc/localtime") {
        if let Some((_, name)) = target.to_string_lossy().split_once("zoneinfo/") {
            return name.to_string();
        }
    }
    std::fs::read_to_string("/etc/timezone")
        .map(|s| s.trim().to_string())
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "UTC".into())
}

fn zone(name: &str) -> Tz {
    name.parse().unwrap_or(Tz::UTC)
}

/// A wall-clock time in `tz`. In the autumn overlap the first (summer) time is meant;
/// in the spring gap the offset from before the change, as Python's zoneinfo does.
fn localize(wall: NaiveDateTime, tz: Tz) -> DateTime<FixedOffset> {
    use chrono::offset::LocalResult;
    match tz.from_local_datetime(&wall) {
        LocalResult::Single(t) | LocalResult::Ambiguous(t, _) => t.fixed_offset(),
        LocalResult::None => {
            let before = tz.offset_from_utc_datetime(&(wall - chrono::Duration::hours(3)));
            let offset = chrono::Offset::fix(&before);
            offset.from_local_datetime(&wall).single().expect("a fixed offset has no gaps")
        }
    }
}

// ---------------------------------------------------------------------------
// Cron
// ---------------------------------------------------------------------------

const RANGES: [(u32, u32); 5] = [(0, 59), (0, 23), (1, 31), (1, 12), (0, 6)];

fn cron_field(text: &str, low: u32, high: u32) -> Result<BTreeSet<u32>, String> {
    // The weekday field also accepts 7 for Sunday.
    let high = if (low, high) == (0, 6) { 7 } else { high };
    let mut values = BTreeSet::new();
    for part in text.split(',') {
        let (range, step) = match part.split_once('/') {
            Some((range, step)) => (range, step.parse::<u32>().map_err(|_| format!("bad cron step {step:?}"))?),
            None => (part, 1),
        };
        if step < 1 {
            return Err("cron step must be ≥ 1".into());
        }
        let number = |s: &str| s.parse::<u32>().map_err(|_| format!("bad cron value {part:?}"));
        let (start, end) = match range {
            "*" | "" => (low, if high == 7 { 6 } else { high }),
            _ => match range.split_once('-') {
                Some((a, b)) => (number(a)?, number(b)?),
                None => (number(range)?, number(range)?),
            },
        };
        if start < low || end > high || start > end {
            return Err(format!("cron value {part:?} outside {low}-{high}"));
        }
        values.extend((start..=end).step_by(step as usize));
    }
    Ok(values)
}

/// minute, hour, day of month, month, weekday (Sunday = 0).
pub fn parse_cron(line: &str) -> Result<[BTreeSet<u32>; 5], String> {
    let parts: Vec<&str> = line.split_whitespace().collect();
    if parts.len() != 5 {
        return Err("cron needs 5 fields: minute hour day month weekday".into());
    }
    let mut fields: [BTreeSet<u32>; 5] = Default::default();
    for (i, (part, (low, high))) in parts.iter().zip(RANGES).enumerate() {
        fields[i] = cron_field(part, low, high)?;
    }
    fields[4] = fields[4].iter().map(|d| d % 7).collect();
    Ok(fields)
}

/// The next wall-clock time in `zone` matching `line`, strictly after `after`.
pub fn next_cron(line: &str, after: DateTime<Utc>, zone_name: &str) -> Result<DateTime<FixedOffset>, String> {
    let [minute, hour, day, month, weekday] = parse_cron(line)?;
    let tz = zone(zone_name);
    let start = after.with_timezone(&tz).naive_local();
    let mut t = start.with_second(0).and_then(|t| t.with_nanosecond(0)).unwrap_or(start) + chrono::Duration::minutes(1);
    let limit = t + chrono::Duration::days(366);
    let midnight = |date: chrono::NaiveDate| date.and_hms_opt(0, 0, 0).expect("midnight exists");
    while t < limit {
        if !month.contains(&t.month()) {
            let (y, m) = if t.month() == 12 { (t.year() + 1, 1) } else { (t.year(), t.month() + 1) };
            t = midnight(chrono::NaiveDate::from_ymd_opt(y, m, 1).expect("the first of a month exists"));
        } else if !day.contains(&t.day()) || !weekday.contains(&t.weekday().num_days_from_sunday()) {
            t = midnight(t.date() + chrono::Duration::days(1));
        } else if !hour.contains(&t.hour()) {
            t = t.with_minute(0).expect("minute 0 exists") + chrono::Duration::hours(1);
        } else if !minute.contains(&t.minute()) {
            t += chrono::Duration::minutes(1);
        } else {
            return Ok(localize(t, tz));
        }
    }
    Err("this cron line never matches".into())
}

// ---------------------------------------------------------------------------
// Rules written in words
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub enum Rule {
    Cron(String),
    EveryMinutes(i64),
    /// A single run, as a local ISO time without offset.
    Once(String),
}

static EVERY_N: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^\s*(?:every|كل)\s+(\d+)\s*(minutes?|mins?|hours?|دقائق|دقيقة|دقيقه|ساعات|ساعة|ساعه)").unwrap()
});
static EVERY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^\s*(?:every|each|كل)\s+").unwrap());
static EVERY_WORD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^\s*(?:every|each|كل)\s+\S+").unwrap());
static TIME: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)(\d{1,2})(?::(\d{2}))?\s*(am|pm|ص|م|صباحا|صباحًا|مساء|مساءً)?").unwrap());
const PM: [&str; 4] = ["pm", "م", "مساء", "مساءً"];
const ENGLISH_DAYS: [&str; 7] = ["sunday", "monday", "tuesday", "wednesday", "thursday", "friday", "saturday"];

/// An Arabic weekday word: «الخميس», «خميس», «وأربعاء»… «أحد» alone also means "one",
/// so Sunday needs its «ال», or to follow «كل» («كل أحد»).
fn arabic_day(token: &str, after_every: bool) -> Option<u32> {
    let (definite, bare) = match token.strip_prefix("وال").or_else(|| token.strip_prefix("ال")) {
        Some(rest) => (true, rest),
        None => (false, token.strip_prefix('و').unwrap_or(token)),
    };
    let day = match bare {
        "أحد" | "احد" => 0,
        "إثنين" | "اثنين" => 1,
        "ثلاثاء" => 2,
        "أربعاء" | "اربعاء" => 3,
        "خميس" => 4,
        "جمعة" | "جمعه" => 5,
        "سبت" => 6,
        _ => return None,
    };
    (day != 0 || definite || after_every).then_some(day)
}

fn weekdays(text: &str) -> BTreeSet<u32> {
    let lowered = text.to_lowercase();
    let english = (0..7u32).filter(|&d| lowered.contains(ENGLISH_DAYS[d as usize]));
    let words: Vec<&str> = lowered.split_whitespace().collect();
    let arabic = words.iter().enumerate().filter_map(|(i, word)| arabic_day(word, i > 0 && words[i - 1] == "كل"));
    english.chain(arabic).collect()
}

/// «كل يوم الساعة 8 صباحًا» → cron `0 8 * * *`; «بعد ساعتين» → once.
pub fn rule_from_text(text: &str, now: NaiveDateTime) -> Result<Rule, String> {
    let clean: String = text
        .chars()
        .map(|c| match c {
            '٠'..='٩' => char::from_digit(c as u32 - '٠' as u32, 10).unwrap_or(c),
            _ => c,
        })
        .collect();
    let clean = clean.trim();
    if let Some(found) = EVERY_N.captures(clean) {
        let amount: i64 = found[1].parse().map_err(|_| "the number is too large")?;
        let unit = found[2].to_lowercase();
        let hours = unit.starts_with("hour") || unit.starts_with("ساع");
        return Ok(Rule::EveryMinutes((amount * if hours { 60 } else { 1 }).max(5)));
    }
    if EVERY.is_match(clean) {
        let lowered = clean.to_lowercase();
        let days = weekdays(clean);
        let (mut hour, mut minute) = (8u32, 0u32);
        if let Some(when) = TIME.captures(&EVERY_WORD.replace(clean, "")) {
            hour = when[1].parse().unwrap_or(99);
            minute = when.get(2).map_or(0, |m| m.as_str().parse().unwrap_or(99));
            if when.get(3).is_some_and(|m| PM.contains(&m.as_str().to_lowercase().as_str())) && hour < 12 {
                hour += 12;
            }
        }
        if hour >= 24 || minute >= 60 {
            return Err("time out of range".into());
        }
        if ["hour", "ساعة كل", "every hour", "كل ساعة", "كل ساعه"].iter().any(|w| lowered.contains(w)) {
            return Ok(Rule::EveryMinutes(60));
        }
        let weekday = if days.is_empty() {
            "*".to_string()
        } else {
            days.iter().map(u32::to_string).collect::<Vec<_>>().join(",")
        };
        return Ok(Rule::Cron(format!("{minute} {hour} * * {weekday}")));
    }
    match parse_when(clean, now).0 {
        Some(moment) => Ok(Rule::Once(moment.format("%Y-%m-%dT%H:%M:%S").to_string())),
        None => Err("could not read a time from that".into()),
    }
}

// ---------------------------------------------------------------------------
// Schedules
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Schedule {
    pub id: String,
    pub goal: String,
    #[serde(default)]
    pub cron: String,
    #[serde(default)]
    pub every_minutes: i64,
    /// ISO time for a single run.
    #[serde(default)]
    pub once: String,
    #[serde(default = "local_zone")]
    pub zone: String,
    /// "once" = run once at start-up if missed, "skip" = wait for the next time.
    #[serde(default = "missed_once")]
    pub missed: String,
    #[serde(default = "yes")]
    pub enabled: bool,
    #[serde(default)]
    pub next_run: f64,
    #[serde(default)]
    pub last_run: f64,
    #[serde(default)]
    pub last_state: String,
    #[serde(default)]
    pub last_summary: String,
    #[serde(default)]
    pub failures: u32,
    /// Calls refused while nobody was watching; approve them by running the job by hand.
    #[serde(default)]
    pub waiting: Vec<Value>,
    #[serde(default)]
    pub created: f64,
}

fn missed_once() -> String {
    "once".into()
}

fn yes() -> bool {
    true
}

impl Schedule {
    pub fn rule(&self) -> String {
        if !self.cron.is_empty() {
            format!("cron {} ({})", self.cron, self.zone)
        } else if self.every_minutes > 0 {
            format!("every {} min", self.every_minutes)
        } else {
            format!("once at {}", self.once)
        }
    }

    /// The next time as a Unix time; 0 when a single run's time has passed.
    pub fn compute_next(&self, after: DateTime<Utc>) -> Result<f64, String> {
        if !self.cron.is_empty() {
            return Ok(next_cron(&self.cron, after, &self.zone)?.timestamp() as f64);
        }
        if self.every_minutes > 0 {
            return Ok((after + chrono::Duration::minutes(self.every_minutes)).timestamp() as f64);
        }
        let moment = match DateTime::parse_from_rfc3339(&self.once) {
            Ok(aware) => aware,
            Err(_) => {
                let naive = NaiveDateTime::parse_from_str(&self.once, "%Y-%m-%dT%H:%M:%S")
                    .map_err(|_| format!("bad time {:?}", self.once))?;
                localize(naive, zone(&self.zone))
            }
        };
        Ok(if moment > after { moment.timestamp() as f64 } else { 0.0 })
    }

    /// As the dashboard shows it: the saved fields and the rule in words.
    pub fn shown(&self) -> Value {
        let mut data = serde_json::to_value(self).unwrap_or_default();
        data["rule"] = json!(self.rule());
        data
    }
}

#[derive(Default, Serialize, Deserialize)]
struct Saved {
    #[serde(default)]
    schedules: Vec<Value>,
}

pub struct Scheduler {
    file: JsonFile,
    runner: Arc<TaskRunner>,
    bus: EventBus,
    schedules: Mutex<BTreeMap<String, Schedule>>,
    /// One scheduled run at a time.
    busy: tokio::sync::Mutex<()>,
    clock: Mutex<Option<tokio::task::JoinHandle<()>>>,
    budget: crate::config::BudgetConfig,
}

fn utc_now() -> DateTime<Utc> {
    Utc::now()
}

impl Scheduler {
    pub fn new(data: &std::path::Path, runner: Arc<TaskRunner>, bus: EventBus, budget: crate::config::BudgetConfig) -> Arc<Self> {
        let file = JsonFile::new(data.join("schedules.json"));
        let schedules = file
            .read::<Saved>()
            .schedules
            .into_iter()
            .filter_map(|item| serde_json::from_value::<Schedule>(item).ok())
            .map(|s| (s.id.clone(), s))
            .collect();
        Arc::new(Self {
            file,
            runner,
            bus,
            schedules: Mutex::new(schedules),
            busy: tokio::sync::Mutex::new(()),
            clock: Mutex::new(None),
            budget,
        })
    }

    fn save(&self, schedules: &BTreeMap<String, Schedule>) {
        let saved = json!({"schedules": schedules.values().collect::<Vec<_>>()});
        if let Err(e) = self.file.write(&saved) {
            tracing::warn!("saving schedules failed: {e}");
        }
        self.bus.publish("schedules_changed", json!({"count": schedules.len()}));
    }

    /// Change one schedule and save; None when there is no such schedule.
    fn change<R>(&self, id: &str, edit: impl FnOnce(&mut Schedule) -> R) -> Option<R> {
        let mut schedules = self.schedules.lock().unwrap();
        let result = edit(schedules.get_mut(id)?);
        self.save(&schedules);
        Some(result)
    }

    pub fn get(&self, id: &str) -> Option<Schedule> {
        self.schedules.lock().unwrap().get(id).cloned()
    }

    pub fn list(&self) -> Vec<Schedule> {
        let mut all: Vec<Schedule> = self.schedules.lock().unwrap().values().cloned().collect();
        all.sort_by(|a, b| a.next_run.total_cmp(&b.next_run));
        all
    }

    pub fn add(&self, goal: &str, when: &str, missed: &str) -> Result<Schedule, String> {
        static CRON: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[\d*,/\- ]+$").unwrap());
        let goal = goal.split_whitespace().collect::<Vec<_>>().join(" ");
        if goal.is_empty() {
            return Err("goal is required".into());
        }
        let when = when.trim();
        let rule = if when.split_whitespace().count() == 5 && CRON.is_match(when) {
            Rule::Cron(when.into())
        } else {
            rule_from_text(when, Local::now().naive_local())?
        };
        let mut schedule = Schedule {
            id: format!("sch_{}", &uuid::Uuid::new_v4().simple().to_string()[..8]),
            goal: goal.chars().take(500).collect(),
            cron: String::new(),
            every_minutes: 0,
            once: String::new(),
            zone: local_zone(),
            missed: if missed == "skip" { "skip" } else { "once" }.into(),
            enabled: true,
            next_run: 0.0,
            last_run: 0.0,
            last_state: String::new(),
            last_summary: String::new(),
            failures: 0,
            waiting: vec![],
            created: now(),
        };
        match rule {
            Rule::Cron(line) => schedule.cron = line,
            Rule::EveryMinutes(minutes) => schedule.every_minutes = minutes,
            Rule::Once(moment) => schedule.once = moment,
        }
        schedule.next_run = schedule.compute_next(utc_now())?;
        if schedule.next_run == 0.0 {
            return Err("that time has already passed".into());
        }
        let mut schedules = self.schedules.lock().unwrap();
        schedules.insert(schedule.id.clone(), schedule.clone());
        self.save(&schedules);
        Ok(schedule)
    }

    pub fn remove(&self, id: &str) -> bool {
        let mut schedules = self.schedules.lock().unwrap();
        let found = schedules.remove(id).is_some();
        if found {
            self.save(&schedules);
        }
        found
    }

    pub fn set_enabled(&self, id: &str, enabled: bool) -> Option<Schedule> {
        self.change(id, |s| {
            s.enabled = enabled;
            if enabled {
                s.failures = 0;
                s.next_run = s.compute_next(utc_now()).unwrap_or(0.0);
            }
            s.clone()
        })
    }

    // ------------------------------------------------------------------ running

    pub fn start(self: &Arc<Self>) {
        let mut clock = self.clock.lock().unwrap();
        if clock.as_ref().is_some_and(|c| !c.is_finished()) {
            return;
        }
        self.catch_up(now());
        let me = Arc::downgrade(self);
        *clock = Some(tokio::spawn(async move {
            while let Some(scheduler) = me.upgrade() {
                scheduler.tick(now()).await;
                drop(scheduler);
                tokio::time::sleep(TICK).await;
            }
        }));
    }

    pub fn close(&self) {
        if let Some(clock) = self.clock.lock().unwrap().take() {
            clock.abort();
        }
    }

    /// At start-up: missed times run once (merged) or are skipped.
    fn catch_up(&self, now: f64) {
        let mut schedules = self.schedules.lock().unwrap();
        for s in schedules.values_mut().filter(|s| s.enabled && s.next_run > 0.0 && s.next_run < now - GRACE_S) {
            s.next_run = if s.missed == "skip" {
                s.compute_next(utc_now()).unwrap_or(0.0)
            } else {
                now // one run for all the missed times; a missed single run still happens
            };
        }
        self.save(&schedules);
    }

    /// Run what is due. Returns the ids that were started.
    pub async fn tick(&self, now: f64) -> Vec<String> {
        let due: Vec<String> = self
            .schedules
            .lock()
            .unwrap()
            .values()
            .filter(|s| s.enabled && s.next_run > 0.0 && s.next_run <= now)
            .map(|s| s.id.clone())
            .collect();
        let mut started = vec![];
        for id in due {
            if self.run_now(&id, false).await == Ok(true) {
                started.push(id);
            }
        }
        started
    }

    /// Run a job now. `manual`: you started it, so the usual questions apply; otherwise it
    /// runs unattended. False when it could not start.
    pub async fn run_now(&self, id: &str, manual: bool) -> Result<bool, String> {
        let goal = self.get(id).ok_or("no such schedule")?.goal;
        let busy = self.busy.try_lock();
        if busy.is_err() || self.runner.active().is_some() {
            // Someone else is working: try again a little later.
            self.change(id, |s| s.next_run = now() + BUSY_RETRY_S);
            return Ok(false);
        }
        let spend = crate::budget::status(&self.budget);
        if spend.over() && !manual {
            self.finish(id, "skipped", &format!("budget: {}", spend.reason), false);
            return Ok(false);
        }
        let waiting = Arc::new(Mutex::new(vec![]));
        let started = if manual {
            self.runner.start(&goal, "")
        } else {
            UNATTENDED.sync_scope(waiting.clone(), || self.runner.start(&goal, ""))
        };
        let run = match started {
            Ok(run) => run,
            Err(e) => {
                self.finish(id, state::FAILED, &e.chars().take(300).collect::<String>(), true);
                return Ok(false);
            }
        };
        self.change(id, |s| s.last_run = now());
        self.bus.publish("schedule_run", json!({"id": id, "run": run.id, "goal": goal}));
        let done = self.runner.wait(&run.id).await.unwrap_or(run);
        let waiting = std::mem::take(&mut *waiting.lock().unwrap());
        let mut summary = done.summary.clone();
        if !waiting.is_empty() {
            summary.push_str(&format!("\n({} actions wait for your approval)", waiting.len()));
        }
        let kept = waiting[waiting.len().saturating_sub(KEEP_WAITING)..].to_vec();
        self.change(id, |s| s.waiting = kept);
        let ok = done.state == state::DONE || done.state == state::UNVERIFIED;
        self.finish(id, &done.state, &summary, !ok);
        Ok(true)
    }

    fn finish(&self, id: &str, outcome: &str, summary: &str, failed: bool) {
        let summary: String = summary.chars().take(600).collect();
        let Some(goal) = self.change(id, |s| {
            s.last_state = outcome.into();
            s.last_summary = summary.clone();
            s.failures = if failed { s.failures + 1 } else { 0 };
            if s.failures >= MAX_FAILURES {
                s.enabled = false;
                self.bus.publish("schedule_stopped", json!({"id": s.id, "goal": s.goal,
                    "reason": summary.chars().take(200).collect::<String>()}));
            }
            if !s.once.is_empty() && !failed {
                s.enabled = false;
                s.next_run = 0.0;
            } else if s.enabled {
                s.next_run = s.compute_next(utc_now()).unwrap_or(0.0);
            }
            s.goal.clone()
        }) else {
            return;
        };
        self.bus.publish("schedule_done", json!({"id": id, "goal": goal, "state": outcome,
            "summary": summary.chars().take(1500).collect::<String>()}));
    }
}

// ---------------------------------------------------------------------------
// Chat tools
// ---------------------------------------------------------------------------

fn local_time(unix: f64, format: &str) -> String {
    Local.timestamp_opt(unix as i64, 0).single().map_or_else(|| "—".into(), |t| t.format(format).to_string())
}

fn listing(schedules: &[Schedule]) -> String {
    if schedules.is_empty() {
        return "no scheduled jobs".into();
    }
    schedules
        .iter()
        .map(|s| {
            let next = if s.next_run > 0.0 { local_time(s.next_run, "%a %d %b %H:%M") } else { "—".into() };
            let off = if s.enabled { "" } else { " (off)" };
            let last = if s.last_state.is_empty() { String::new() } else { format!(" — last: {}", s.last_state) };
            let goal: String = s.goal.chars().take(80).collect();
            format!("{}{off}: {goal} — {} — next {next}{last}", s.id, s.rule())
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn register(scheduler: &Arc<Scheduler>, registry: &mut Registry) {
    let s = scheduler.clone();
    registry.add(
        Tool::new("schedule_task", "Schedule a task to run later or repeatedly by itself (جدولة مهمة): \
            e.g. when='every sunday 8am', 'كل يوم الساعة 9', 'every 30 minutes', 'tomorrow 7pm', or a cron \
            line. Runs unattended: reading/safe actions only.",
            schema(json!({
                "goal": {"type": "string", "description": "what the task should do"},
                "when": {"type": "string"},
                "missed": {"type": "string", "enum": ["once", "skip"]}}), &["goal", "when"]),
            Risk::Write,
            move |a| {
                let s = s.clone();
                async move {
                    let missed = arg_str(&a, "missed");
                    let item = match s.add(&arg_str(&a, "goal"), &arg_str(&a, "when"), &missed) {
                        Ok(item) => item,
                        Err(e) => return Ok(format!("error: {e}")),
                    };
                    Ok(format!(
                        "scheduled {}: {} — {}; first run {}. It runs unattended: only reading and safe \
                         actions; anything else waits for your approval.",
                        item.id, item.goal, item.rule(), local_time(item.next_run, "%Y-%m-%d %H:%M")
                    ))
                }
            })
            .with_summary(|a| format!("جدولة مهمة: {} — {}", arg_str(a, "goal"), arg_str(a, "when")))
            .tags(&["tasks"]),
    );
    let s = scheduler.clone();
    registry.add(
        Tool::new("list_schedules", "List scheduled tasks and when they run next (المهام المجدولة).",
            schema(json!({}), &[]), Risk::Read,
            move |_| {
                let s = s.clone();
                async move { Ok(listing(&s.list())) }
            })
            .tags(&["tasks"]),
    );
    let s = scheduler.clone();
    registry.add(
        Tool::new("remove_schedule", "Delete a scheduled task by id.",
            schema(json!({"id": {"type": "string"}}), &["id"]), Risk::Write,
            move |a| {
                let s = s.clone();
                async move {
                    let id = arg_str(&a, "id");
                    Ok(if s.remove(&id) { format!("removed {id}") } else { format!("no schedule {id:?}") })
                }
            })
            .tags(&["tasks"]),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule_json(rule: &Result<Rule, String>) -> Value {
        match rule {
            Ok(Rule::Cron(line)) => json!({"cron": line}),
            Ok(Rule::EveryMinutes(m)) => json!({"every_minutes": m}),
            Ok(Rule::Once(t)) => json!({"once": t}),
            Err(e) => json!({"error": e}),
        }
    }

    #[test]
    fn matches_python() {
        let cases: Value = serde_json::from_str(include_str!("../../tests/data/schedule_cases.json")).unwrap();
        let now = NaiveDateTime::parse_from_str("2026-12-09 10:00", "%Y-%m-%d %H:%M").unwrap();
        let mut wrong = vec![];
        for case in cases["rules"].as_array().unwrap() {
            let got = rule_json(&rule_from_text(case["text"].as_str().unwrap(), now));
            if got != case["rule"] {
                wrong.push(format!("{}: got {got}, want {}", case["text"], case["rule"]));
            }
        }
        for case in cases["crons"].as_array().unwrap() {
            let after = DateTime::parse_from_rfc3339(case["after"].as_str().unwrap()).unwrap().with_timezone(&Utc);
            let got = next_cron(case["line"].as_str().unwrap(), after, case["zone"].as_str().unwrap())
                .map_or_else(|_| "error".to_string(), |t| t.to_rfc3339_opts(chrono::SecondsFormat::Secs, false));
            if got != case["next"].as_str().unwrap() {
                wrong.push(format!("{} after {} in {}: got {got}, want {}", case["line"], case["after"], case["zone"], case["next"]));
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    #[test]
    fn arabic_days_need_a_real_day_word() {
        assert_eq!(arabic_day("الخميس", false), Some(4));
        assert_eq!(arabic_day("وأربعاء", false), Some(3));
        assert_eq!(arabic_day("الأحد", false), Some(0));
        assert_eq!(arabic_day("واحد", false), None);
        assert_eq!(arabic_day("أحد", false), None);
        let now = NaiveDateTime::parse_from_str("2026-12-09 10:00", "%Y-%m-%d %H:%M").unwrap();
        assert_eq!(rule_from_text("كل أحد الساعة 8 صباحا", now), Ok(Rule::Cron("0 8 * * 0".into())));
        assert_eq!(rule_from_text("كل يوم الساعة واحد", now), Ok(Rule::Cron("0 8 * * *".into())));
        assert!(parse_cron("0 8 * * 8").is_err());
        assert!(parse_cron("0 8 * *").is_err());
    }

    #[tokio::test]
    async fn unattended_runs_keep_changes_for_approval() {
        use crate::permissions::PermissionManager;
        use crate::providers::testing::{calls, says, Scripted};
        let dir = tempfile::tempdir().unwrap();
        let provider = Scripted::new(vec![
            says("{\"steps\": [\"touch it\"]}"),
            calls("touch", json!({})),
            says("FAILED: the change needs approval"),
        ]);
        let bus = EventBus::new();
        // Even "full" mode does not let a job nobody watches change things.
        let mut registry = Registry::new(PermissionManager::new("full", None, 1.0).unwrap(), Some(bus.clone()));
        registry.add(Tool::new("touch", "", json!({}), Risk::Write, |_| async { Ok("made".to_string()) }));
        let runner = TaskRunner::new(dir.path(), Arc::new(provider.catalog()), &registry, "fake/m", 500);
        let _registry = registry.share();
        let scheduler = Scheduler::new(dir.path(), runner, bus, Default::default());
        let job = scheduler.add("touch the file", "every 30 minutes", "once").unwrap();
        assert_eq!(scheduler.run_now(&job.id, false).await, Ok(true));
        let job = scheduler.get(&job.id).unwrap();
        assert_eq!((job.last_state.as_str(), job.failures), ("failed", 1));
        assert_eq!(job.waiting.len(), 1);
        assert_eq!(job.waiting[0]["tool"], "touch");
        assert!(job.last_summary.ends_with("(1 actions wait for your approval)"), "{}", job.last_summary);
        let seen = provider.seen.lock().unwrap();
        assert_eq!(seen[2].messages.last().unwrap().content, "unattended: waits for your approval");
        drop(seen);
        // Saved, and read back by a new scheduler.
        let again = Scheduler::new(dir.path(), TaskRunner::new(dir.path(), Arc::new(provider.catalog()),
            &Registry::new(PermissionManager::new("full", None, 1.0).unwrap(), None), "fake/m", 500), EventBus::new(), Default::default());
        assert_eq!(again.get(&job.id).unwrap().waiting.len(), 1);
    }

    #[test]
    fn single_runs_and_intervals() {
        let after = DateTime::parse_from_rfc3339("2026-12-09T10:00:00+00:00").unwrap().with_timezone(&Utc);
        let mut s: Schedule = serde_json::from_value(json!({"id": "s", "goal": "g", "zone": "UTC", "every_minutes": 30})).unwrap();
        assert_eq!(s.compute_next(after).unwrap(), after.timestamp() as f64 + 1800.0);
        assert_eq!(s.rule(), "every 30 min");
        s.every_minutes = 0;
        s.once = "2026-12-09T09:00:00".into();
        assert_eq!(s.compute_next(after).unwrap(), 0.0, "passed");
        s.once = "2026-12-10T09:00:00".into();
        assert_eq!(s.compute_next(after).unwrap(), after.timestamp() as f64 + 23.0 * 3600.0);
    }
}
