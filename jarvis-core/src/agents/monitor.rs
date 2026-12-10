//! Watch a web page, a GitHub project's releases or a Python package's advisories.
//!
//! Each watch is checked on its own interval. A change is found by comparing a hash of the
//! normalized text: no model is called unless something really changed, and then only to
//! describe the change in one or two sentences. The same change is reported once. During
//! quiet hours (22:00–07:00) alerts wait and are delivered together afterwards.
//!
//! Kinds:
//! - `page`: a public web page (the same address checks as `web_fetch`);
//! - `release`: `owner/repo` on GitHub, a new latest release;
//! - `advisory`: a Python package installed here, new known vulnerabilities (OSV.dev).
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
use crate::tools::exec::run;
use crate::tools::web::{public_url, web_fetch};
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
    /// page | release | advisory
    pub kind: String,
    pub target: String,
    #[serde(default)]
    pub label: String,
    #[serde(default = "hourly")]
    pub interval_min: i64,
    #[serde(default)]
    pub last_hash: String,
    #[serde(default)]
    pub last_text: String,
    #[serde(default)]
    pub last_check: f64,
    #[serde(default)]
    pub last_change: f64,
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

fn http() -> reqwest::Client {
    reqwest::Client::builder().timeout(Duration::from_secs(20)).user_agent("Jarvis-monitor").build().unwrap_or_default()
}

async fn json_of(request: reqwest::RequestBuilder) -> Result<Value, String> {
    let response = request.send().await.map_err(|e| e.to_string())?;
    if !response.status().is_success() {
        return Err(format!("HTTP {}", response.status().as_u16()));
    }
    response.json().await.map_err(|e| e.to_string())
}

/// The installed version of a Python package, from the system's python3.
async fn python_version(package: &str) -> Result<String, String> {
    let argv = ["python3", "-c", "import importlib.metadata as m, sys; print(m.version(sys.argv[1]))", package].map(String::from);
    let out = run(&argv, Duration::from_secs(20), None, None, None).await;
    match out.stdout.trim() {
        version if out.code == 0 && !version.is_empty() => Ok(version.to_string()),
        _ => Err(format!("{package} is not installed here")),
    }
}

/// What the real watches compare.
pub async fn default_fetch(kind: String, target: String) -> Result<String, String> {
    match kind.as_str() {
        "page" => {
            let text = web_fetch(json!({"url": target})).await?;
            if text.starts_with("error:") { Err(text) } else { Ok(text) }
        }
        "release" => {
            let data = json_of(http().get(format!("https://api.github.com/repos/{target}/releases/latest"))).await?;
            let field = |key: &str| data[key].as_str().unwrap_or("").to_string();
            Ok(format!("{} {} {}", field("tag_name"), field("name"), field("html_url")))
        }
        "advisory" => {
            let installed = python_version(&target).await?;
            let query = json!({"package": {"name": target, "ecosystem": "PyPI"}, "version": installed});
            let data = json_of(http().post("https://api.osv.dev/v1/query").json(&query)).await?;
            let mut ids: Vec<&str> = data["vulns"].as_array().into_iter().flatten().filter_map(|v| v["id"].as_str()).collect();
            ids.sort_unstable();
            let found = if ids.is_empty() { "no known advisories".to_string() } else { ids.join(", ") };
            Ok(format!("{target} {installed}: {found}"))
        }
        other => Err(format!("unknown watch kind {other:?}")),
    }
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
            fetch: Arc::new(|kind, target| Box::pin(default_fetch(kind, target))),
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

    pub async fn add(&self, kind: &str, target: &str, label: &str, interval_min: i64) -> Result<Watch, String> {
        static REPO: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[\w.-]+/[\w.-]+$").unwrap());
        let target = target.trim();
        match kind {
            "page" if !(target.starts_with("http://") || target.starts_with("https://")) => {
                return Err("a page needs an http(s) address".into());
            }
            "page" if !public_url(target).await => return Err("only public web pages can be watched".into()),
            "release" if !REPO.is_match(target) => return Err("a release watch needs owner/repo".into()),
            "page" | "release" | "advisory" => {}
            _ => return Err("kind must be page, release or advisory".into()),
        }
        let watch = Watch {
            id: format!("mon_{}", &uuid::Uuid::new_v4().simple().to_string()[..8]),
            kind: kind.into(),
            target: target.into(),
            label: if label.trim().is_empty() { target.into() } else { label.trim().into() },
            interval_min: interval_min.max(MIN_INTERVAL_MIN),
            last_hash: String::new(),
            last_text: String::new(),
            last_check: 0.0,
            last_change: 0.0,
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
            Ok(text) => normalize(&text),
            Err(reason) => {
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
        Some(json!({"id": watch.id, "label": watch.label, "kind": watch.kind, "target": watch.target, "summary": summary}))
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
        Tool::new("watch_add", "Keep an eye on something and tell me when it changes (راقب): a public web page \
            (kind=page, target=URL), a GitHub project's releases (kind=release, target=owner/repo) or advisories \
            for an installed Python package (kind=advisory, target=package).",
            schema(json!({
                "kind": {"type": "string", "enum": ["page", "release", "advisory"]},
                "target": {"type": "string"},
                "label": {"type": "string"},
                "interval_min": {"type": "integer", "minimum": MIN_INTERVAL_MIN}}), &["kind", "target"]),
            Risk::Safe,
            move |a| {
                let m = m.clone();
                async move {
                    let kind = match arg_str(&a, "kind") { k if k.is_empty() => "page".to_string(), k => k };
                    let interval = match arg_i64(&a, "interval_min", 60) { 0 => 60, n => n };
                    Ok(match m.add(&kind, &arg_str(&a, "target"), &arg_str(&a, "label"), interval).await {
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
        let watch = monitor.add("release", "owner/repo", "", 5).await.unwrap();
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
    async fn targets_are_checked() {
        let dir = tempfile::tempdir().unwrap();
        let monitor = Monitor::new(dir.path(), EventBus::new());
        assert!(monitor.add("page", "ftp://x", "", 60).await.is_err());
        assert!(monitor.add("page", "http://127.0.0.1:8080/", "", 60).await.is_err());
        assert!(monitor.add("release", "not a repo", "", 60).await.is_err());
        assert!(monitor.add("weather", "x", "", 60).await.is_err());
    }
}
