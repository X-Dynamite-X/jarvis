//! Watch things on the web and tell when they change: pages, sites, prices, news… The
//! kinds, how each is read and when it is news are in [`super::watches`].
//!
//! Each watch is checked on its own interval. For text (pages, releases, advisories) a
//! change is found by comparing a hash of the normalized text: no model is called unless
//! something really changed, and then only to describe the change in one or two sentences.
//! The same change is reported once. During quiet hours (22:00–07:00) alerts wait and are
//! delivered together afterwards.
//!
//! Watches live in `<data>/monitors.json` (0600), in the Python version's layout.

use std::collections::BTreeMap;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use chrono::{Local, TimeZone, Timelike};
use futures::future::BoxFuture;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::events::{now, EventBus};
use crate::life::store::JsonFile;
use crate::permissions::Risk;
use super::watches::{self, News};
use crate::tools::{arg_i64, arg_str, schema, Registry, Tool};

const TICK: Duration = Duration::from_secs(60);
const MIN_INTERVAL_MIN: i64 = 15;
/// Hours: from, to.
const QUIET: (u32, u32) = (22, 7);
const MAX_ERRORS: u32 = 5;
const KEEP_TEXT: usize = 20_000;
const DESCRIBE_TEXT: usize = 6_000;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Watch {
    pub id: String,
    /// One of `watches::KINDS`.
    pub kind: String,
    pub target: String,
    #[serde(default)]
    pub label: String,
    #[serde(default = "hourly")]
    pub interval_min: i64,
    /// Percent a price must move by (`price`, `coin`, `stock`); 0 = the kind's own.
    #[serde(default)]
    pub threshold: f64,
    #[serde(default)]
    pub last_hash: String,
    #[serde(default)]
    pub last_text: String,
    #[serde(default)]
    pub last_check: f64,
    #[serde(default)]
    pub last_change: f64,
    /// What was told last.
    #[serde(default)]
    pub last_summary: String,
    #[serde(default)]
    pub errors: u32,
    #[serde(default = "yes")]
    pub enabled: bool,
    #[serde(default)]
    pub created: f64,
}

fn hourly() -> i64 {
    60
}

fn yes() -> bool {
    true
}

/// The text a watch compares: (kind, target) → text.
pub type Fetch = Arc<dyn Fn(String, String) -> BoxFuture<'static, Result<String, String>> + Send + Sync>;
/// One or two sentences on a change: (label, before, after) → text.
pub type Describe = Arc<dyn Fn(String, String, String) -> BoxFuture<'static, String> + Send + Sync>;

/// Clock times and whitespace change on every load: they are not news.
fn normalize(text: &str) -> String {
    static CLOCK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b\d{1,2}:\d{2}(:\d{2})?\b").unwrap());
    static SPACE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s+").unwrap());
    SPACE.replace_all(&CLOCK.replace_all(text, ""), " ").trim().to_string()
}

fn cut(text: &str, limit: usize) -> String {
    text.chars().take(limit).collect()
}

/// The sentences of `after` that are not in `before` (in order, by longest common run).
fn added_sentences(before: &str, after: &str) -> Vec<String> {
    let (old, new): (Vec<&str>, Vec<&str>) = (before.split(". ").collect(), after.split(". ").collect());
    let mut common = vec![vec![0usize; new.len() + 1]; old.len() + 1];
    for i in (0..old.len()).rev() {
        for j in (0..new.len()).rev() {
            common[i][j] = if old[i] == new[j] { common[i + 1][j + 1] + 1 } else { common[i + 1][j].max(common[i][j + 1]) };
        }
    }
    let (mut i, mut j, mut added) = (0, 0, vec![]);
    while j < new.len() {
        if i < old.len() && old[i] == new[j] {
            i += 1;
            j += 1;
        } else if i < old.len() && common[i + 1][j] >= common[i][j + 1] {
            i += 1;
        } else {
            added.push(new[j].to_string());
            j += 1;
        }
    }
    added
}

fn alert(watch: &Watch, summary: &str) -> Value {
    json!({"id": watch.id, "label": watch.label, "kind": watch.kind, "target": watch.target, "summary": summary})
}

pub struct Monitor {
    file: JsonFile,
    bus: EventBus,
    fetch: Fetch,
    describe: Option<Describe>,
    quiet: (u32, u32),
    watches: Mutex<BTreeMap<String, Watch>>,
    /// Alerts kept during quiet hours.
    held: Mutex<Vec<Value>>,
    clock: Mutex<Option<tokio::task::JoinHandle<()>>>,
}

#[derive(Default, Serialize, Deserialize)]
struct Saved {
    #[serde(default)]
    watches: Vec<Value>,
}

impl Monitor {
    pub fn new(data: &std::path::Path, bus: EventBus) -> Self {
        let file = JsonFile::new(data.join("monitors.json"));
        let watches = file
            .read::<Saved>()
            .watches
            .into_iter()
            .filter_map(|w| serde_json::from_value::<Watch>(w).ok())
            .map(|w| (w.id.clone(), w))
            .collect();
        Self {
            file,
            bus,
            fetch: Arc::new(|kind, target| Box::pin(watches::fetch(kind, target))),
            describe: None,
            quiet: QUIET,
            watches: Mutex::new(watches),
            held: Mutex::default(),
            clock: Mutex::default(),
        }
    }

    pub fn with_fetch(mut self, fetch: Fetch) -> Self {
        self.fetch = fetch;
        self
    }

    pub fn with_describe(mut self, describe: Describe) -> Self {
        self.describe = Some(describe);
        self
    }

    pub fn with_quiet_hours(mut self, from: u32, to: u32) -> Self {
        self.quiet = (from, to);
        self
    }

    fn save(&self, watches: &BTreeMap<String, Watch>) {
        if let Err(e) = self.file.write(&json!({"watches": watches.values().collect::<Vec<_>>()})) {
            tracing::warn!("saving watches failed: {e}");
        }
    }

    pub fn list(&self) -> Vec<Watch> {
        self.watches.lock().unwrap().values().cloned().collect()
    }

    /// `interval_min` and `threshold` 0 = the kind's own.
    pub async fn add(&self, kind: &str, target: &str, label: &str, interval_min: i64, threshold: f64) -> Result<Watch, String> {
        let target = target.trim();
        watches::check_target(kind, target).await?;
        let interval_min = if interval_min > 0 { interval_min } else { watches::usual_interval(kind) };
        let watch = Watch {
            id: format!("mon_{}", &uuid::Uuid::new_v4().simple().to_string()[..8]),
            kind: kind.into(),
            target: target.into(),
            label: if label.trim().is_empty() { target.into() } else { label.trim().into() },
            interval_min: interval_min.max(MIN_INTERVAL_MIN),
            threshold: threshold.clamp(0.0, 90.0),
            last_hash: String::new(),
            last_text: String::new(),
            last_check: 0.0,
            last_change: 0.0,
            last_summary: String::new(),
            errors: 0,
            enabled: true,
            created: now(),
        };
        let mut watches = self.watches.lock().unwrap();
        watches.insert(watch.id.clone(), watch.clone());
        self.save(&watches);
        Ok(watch)
    }

    pub fn remove(&self, id: &str) -> bool {
        let mut watches = self.watches.lock().unwrap();
        let found = watches.remove(id).is_some();
        if found {
            self.save(&watches);
        }
        found
    }

    fn change<R>(&self, id: &str, edit: impl FnOnce(&mut Watch) -> R) -> Option<R> {
        let mut watches = self.watches.lock().unwrap();
        let result = edit(watches.get_mut(id)?);
        self.save(&watches);
        Some(result)
    }

    fn quiet_at(&self, hour: u32) -> bool {
        let (from, to) = self.quiet;
        if from > to { hour >= from || hour < to } else { (from..to).contains(&hour) }
    }

    /// Look once. The alert, when the content really changed.
    pub async fn check(&self, id: &str, at: f64) -> Option<Value> {
        let watch = self.change(id, |w| {
            w.last_check = at;
            w.clone()
        })?;
        let text = match (self.fetch)(watch.kind.clone(), watch.target.clone()).await {
            Ok(text) if watches::is_prose(&watch.kind) => normalize(&text),
            Ok(text) => text,
            Err(reason) => {
                // An evening without internet is not the watch's fault.
                if !watches::online().await {
                    return None;
                }
                // One bad watch never stops the others; five in a row stop this one.
                self.change(id, |w| {
                    w.errors += 1;
                    if w.errors >= MAX_ERRORS {
                        w.enabled = false;
                        self.bus.publish("monitor_stopped", json!({"id": w.id, "label": w.label, "reason": cut(&reason, 200)}));
                    }
                });
                return None;
            }
        };
        if !watches::is_prose(&watch.kind) {
            return self.judge(&watch, &text);
        }
        let digest = format!("{:x}", Sha256::digest(text.as_bytes()));
        let before = watch.last_text.clone();
        let first = watch.last_hash.is_empty();
        let changed = self.change(id, |w| {
            w.errors = 0;
            if w.last_hash == digest {
                return false;
            }
            if !first {
                w.last_change = now();
            }
            w.last_hash = digest.clone();
            w.last_text = cut(&text, KEEP_TEXT);
            !first // the first look only remembers
        })?;
        if !changed {
            return None;
        }
        let mut summary = match &self.describe {
            Some(describe) => describe(watch.label.clone(), cut(&before, DESCRIBE_TEXT), cut(&text, DESCRIBE_TEXT)).await,
            None => String::new(),
        };
        if summary.is_empty() {
            let added = added_sentences(&before, &text);
            summary = if added.is_empty() { "The content changed.".into() } else { format!("New: {}", cut(&added.join(". "), 300)) };
        }
        self.change(id, |w| w.last_summary = summary.clone());
        Some(alert(&watch, &summary))
    }

    /// For the kinds whose news is found by rule: remember, and tell what is worth telling.
    fn judge(&self, watch: &Watch, text: &str) -> Option<Value> {
        let before = (!watch.last_text.is_empty()).then_some(watch.last_text.as_str());
        let News { remember, tell } = watches::judge(&watch.kind, before, text, watch.threshold);
        self.change(&watch.id, |w| {
            w.errors = 0;
            w.last_text = cut(&remember, KEEP_TEXT);
            if let Some(summary) = &tell {
                w.last_change = now();
                w.last_summary = summary.clone();
            }
        })?;
        tell.map(|summary| alert(watch, &summary))
    }

    /// Check what is due; out of quiet hours, publish the alerts (with those held).
    pub async fn tick(&self, at: f64) -> Vec<Value> {
        let due: Vec<String> = self
            .list()
            .into_iter()
            .filter(|w| w.enabled && at - w.last_check >= (w.interval_min * 60) as f64)
            .map(|w| w.id)
            .collect();
        let mut alerts = vec![];
        for id in due {
            alerts.extend(self.check(&id, at).await);
        }
        let hour = Local.timestamp_opt(at as i64, 0).single().map_or(12, |t| t.hour());
        let mut held = self.held.lock().unwrap();
        if self.quiet_at(hour) {
            held.extend(alerts);
            return vec![];
        }
        let out: Vec<Value> = held.drain(..).chain(alerts).collect();
        for alert in &out {
            self.bus.publish("monitor_alert", alert.clone());
        }
        out
    }

    pub fn start(self: &Arc<Self>) {
        let mut clock = self.clock.lock().unwrap();
        if clock.as_ref().is_some_and(|c| !c.is_finished()) {
            return;
        }
        let me = Arc::downgrade(self);
        *clock = Some(tokio::spawn(async move {
            while let Some(monitor) = me.upgrade() {
                crate::usage::with_role("monitor", monitor.tick(now())).await;
                drop(monitor);
                tokio::time::sleep(TICK).await;
            }
        }));
    }

    pub fn close(&self) {
        if let Some(clock) = self.clock.lock().unwrap().take() {
            clock.abort();
        }
    }
}

pub fn register(monitor: &Arc<Monitor>, registry: &mut Registry) {
    let m = monitor.clone();
    registry.add(
        Tool::new("watch_add", "Keep an eye on something and tell me when it changes (راقب). kind and target: page (URL: its text changes); \
            site (URL: it goes down or comes back); price (a product's URL: the price drops); news (a topic: new headlines); \
            coin (bitcoin) or stock (AAPL): the price moves by threshold percent; ci (owner/repo: GitHub Actions fails or recovers); \
            release (owner/repo: a new GitHub release); advisory (an installed Python package: new vulnerabilities).",
            schema(json!({
                "kind": {"type": "string", "enum": watches::KINDS},
                "target": {"type": "string"},
                "label": {"type": "string"},
                "threshold": {"type": "number", "description": "percent, for price, coin and stock"},
                "interval_min": {"type": "integer", "minimum": MIN_INTERVAL_MIN}}), &["kind", "target"]),
            Risk::Safe,
            move |a| {
                let m = m.clone();
                async move {
                    let kind = match arg_str(&a, "kind") { k if k.is_empty() => "page".to_string(), k => k };
                    let (interval, threshold) = (arg_i64(&a, "interval_min", 0), a["threshold"].as_f64().unwrap_or(0.0));
                    Ok(match m.add(&kind, &arg_str(&a, "target"), &arg_str(&a, "label"), interval, threshold).await {
                        Ok(w) => format!("watching {} ({}) every {} min: {}", w.label, w.kind, w.interval_min, w.id),
                        Err(e) => format!("error: {e}"),
                    })
                }
            })
            .tags(&["web"]),
    );
    let m = monitor.clone();
    registry.add(
        Tool::new("watch_list", "List what Jarvis is watching for changes.", schema(json!({}), &[]), Risk::Read,
            move |_| {
                let m = m.clone();
                async move {
                    let watches = m.list();
                    if watches.is_empty() {
                        return Ok("nothing is being watched".into());
                    }
                    Ok(watches
                        .iter()
                        .map(|w| format!("{}{}: {} {} every {} min", w.id, if w.enabled { "" } else { " (off)" }, w.kind, w.target, w.interval_min))
                        .collect::<Vec<_>>()
                        .join("\n"))
                }
            }),
    );
    let m = monitor.clone();
    registry.add(
        Tool::new("watch_remove", "Stop watching something (by id).", schema(json!({"id": {"type": "string"}}), &["id"]),
            Risk::Safe,
            move |a| {
                let m = m.clone();
                async move {
                    let id = arg_str(&a, "id");
                    Ok(if m.remove(&id) { format!("stopped watching {id}") } else { format!("no watch {id:?}") })
                }
            }),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn noise_is_ignored_and_new_sentences_are_found() {
        assert_eq!(normalize("Updated 12:30:01\n  today  "), "Updated today");
        assert_eq!(added_sentences("A. B. C", "A. X. B. C. D"), vec!["X", "D"]);
        assert!(added_sentences("A. B", "A").is_empty());
    }

    #[tokio::test]
    async fn a_change_is_reported_once_and_quiet_hours_hold_it() {
        let dir = tempfile::tempdir().unwrap();
        let page = Arc::new(Mutex::new("Version 1. Stable".to_string()));
        let shown = page.clone();
        let fetch: Fetch = Arc::new(move |_, _| {
            let text = shown.lock().unwrap().clone();
            Box::pin(async move { Ok(text) })
        });
        // Quiet all day: alerts are held until the hours change.
        let monitor = Monitor::new(dir.path(), EventBus::new()).with_fetch(fetch).with_quiet_hours(0, 24);
        let watch = monitor.add("release", "owner/repo", "", 5, 0.0).await.unwrap();
        assert_eq!(watch.interval_min, 15, "at least every 15 minutes");
        assert!(monitor.check(&watch.id, 1.0).await.is_none(), "the first look only remembers");
        *page.lock().unwrap() = "Version 1. Stable. Version 2 is out".into();
        let alert = monitor.check(&watch.id, 2.0).await.unwrap();
        assert_eq!(alert["summary"], "New: Version 2 is out");
        assert!(monitor.check(&watch.id, 3.0).await.is_none(), "reported once");
        *page.lock().unwrap() = "Version 3".into();
        assert!(monitor.tick(10_000.0).await.is_empty(), "held in quiet hours");
        assert_eq!(monitor.held.lock().unwrap().len(), 1);
        let again = Monitor::new(dir.path(), EventBus::new());
        assert_eq!(again.list()[0].last_text, "Version 3");
    }

    #[tokio::test]
    async fn a_price_is_told_by_rule() {
        let dir = tempfile::tempdir().unwrap();
        let price = Arc::new(Mutex::new("100 USD"));
        let shown = price.clone();
        let fetch: Fetch = Arc::new(move |_, _| {
            let text = shown.lock().unwrap().to_string();
            Box::pin(async move { Ok(text) })
        });
        let monitor = Monitor::new(dir.path(), EventBus::new()).with_fetch(fetch);
        let watch = monitor.add("coin", "bitcoin", "", 0, 0.0).await.unwrap();
        assert!(monitor.check(&watch.id, 1.0).await.is_none());
        *price.lock().unwrap() = "103 USD";
        assert!(monitor.check(&watch.id, 2.0).await.is_none(), "under 5%");
        *price.lock().unwrap() = "106 USD";
        assert!(monitor.check(&watch.id, 3.0).await.unwrap()["summary"].as_str().unwrap().contains("+6.0%"));
        assert!(monitor.check(&watch.id, 4.0).await.is_none(), "told once");
    }

    #[tokio::test]
    async fn targets_are_checked() {
        let dir = tempfile::tempdir().unwrap();
        let monitor = Monitor::new(dir.path(), EventBus::new());
        assert!(monitor.add("page", "ftp://x", "", 60, 0.0).await.is_err());
        assert!(monitor.add("page", "http://127.0.0.1:8080/", "", 60, 0.0).await.is_err());
        assert!(monitor.add("release", "not a repo", "", 60, 0.0).await.is_err());
        assert!(monitor.add("weather", "x", "", 60, 0.0).await.is_err());
    }
}
