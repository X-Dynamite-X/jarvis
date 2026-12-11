//! Proactive offers: one useful suggestion at the right time, silence otherwise.
//!
//! Off until the user turns it on. A check reads only the title of the active window,
//! locally. It never captures the screen by itself: when the title hints at an error and
//! a local screen reader is set, the text is read on this machine; anything that needs a
//! model is only an offer the user has to accept.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use chrono::Local;
use futures::future::BoxFuture;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::reminders::Reminders;
use crate::events::EventBus;

pub const INTERVALS: &[u64] = &[30, 60, 120];

/// Hold desktop notifications (Xfce, GNOME) or let them through again; what was done.
async fn do_not_disturb(on: bool) -> String {
    let value = if on { "true" } else { "false" };
    let tries: [(&str, Vec<&str>); 2] = [
        ("xfconf-query", vec!["-c", "xfce4-notifyd", "-p", "/do-not-disturb", "-n", "-t", "bool", "-s", value]),
        // GNOME shows banners when *not* in do-not-disturb.
        ("gsettings", vec!["set", "org.gnome.desktop.notifications", "show-banners", if on { "false" } else { "true" }]),
    ];
    for (program, args) in tries {
        if crate::tools::exec::which(program).is_none() {
            continue;
        }
        let done = tokio::process::Command::new(program).args(&args).output().await;
        if done.is_ok_and(|out| out.status.success()) {
            return format!("desktop notifications {}", if on { "held" } else { "back on" });
        }
    }
    "desktop notifications unchanged (no Xfce or GNOME setting found)".into()
}
/// Between two offers.
const QUIET: Duration = Duration::from_secs(15 * 60);
/// After "not now", for the same kind.
const SNOOZE: Duration = Duration::from_secs(2 * 60 * 60);
const CHECKIN_AHEAD_MINUTES: i64 = 20;

fn pattern(text: &str) -> Regex {
    Regex::new(text).expect("a valid built-in pattern")
}

static DISTRACTION: LazyLock<Regex> = LazyLock::new(|| pattern(
    r"(?i)youtube|netflix|shahid|شاهد|tiktok|instagram|facebook|reddit|twitch|\bx\.com|/ X$|twitter|9gag|disney\+|anghami|steam",
));
static MEETING: LazyLock<Regex> = LazyLock::new(|| pattern(r"(?i)zoom meeting|google meet|meet\.google|microsoft teams|jitsi|webex"));
static DOCUMENT: LazyLock<Regex> = LazyLock::new(|| pattern(r"(?i)\.(pdf|docx?|pptx?|xlsx?)\b"));
static CODE: LazyLock<Regex> = LazyLock::new(|| pattern(r"(?i)terminal|konsole|alacritty|xterm|visual studio code|— code|pycharm|vim"));
static ERROR: LazyLock<Regex> = LazyLock::new(|| pattern(
    r"(?m)Traceback \(most recent|^\s*\w*(?:Error|Exception):|error\[E\d+|fatal:|command not found|npm ERR!|FAILED ",
));
static ERROR_LINE: LazyLock<Regex> = LazyLock::new(|| pattern(r"(?m)^\s*[\w.]*(?:Error|Exception)\b:? .*$|^.*\bfatal: .*$"));
static GAME_CLASS: LazyLock<Regex> = LazyLock::new(|| pattern(r"(?i)steam_app|gamescope|\.exe$|lutris|retroarch|minecraft|factorio|dota"));

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Window {
    pub title: String,
    pub wm_class: String,
    pub fullscreen: bool,
}

impl Window {
    pub fn is_game(&self) -> bool {
        self.fullscreen && GAME_CLASS.is_match(&self.wm_class)
    }
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Offer {
    pub kind: String,
    pub text: String,
    /// Sent to the assistant only if the user accepts.
    pub action: String,
    pub id: String,
}

impl Offer {
    fn new(kind: &str, text: impl Into<String>, action: impl Into<String>) -> Self {
        Self { kind: kind.into(), text: text.into(), action: action.into(), id: String::new() }
    }
}

/// The active window's title, class and full-screen state (X11: xdotool and xprop).
pub async fn active_window() -> Window {
    use crate::tools::system::cmd;
    let id = cmd(&["xdotool", "getactivewindow"], 5, None).await;
    if id.code != 0 || id.stdout.trim().is_empty() {
        return Window::default();
    }
    let props = cmd(&["xprop", "-id", id.stdout.trim(), "_NET_WM_NAME", "WM_NAME", "WM_CLASS", "_NET_WM_STATE"], 5, None).await;
    parse_props(&props.stdout)
}

pub fn parse_props(props: &str) -> Window {
    let value = |name: &str| {
        props
            .lines()
            .find(|line| line.starts_with(name) && line.split_once(" = ").is_some_and(|(key, _)| !key[name.len()..].contains(' ')))
            .and_then(|line| line.split_once(" = "))
            .map_or(String::new(), |(_, v)| v.to_string())
    };
    let title = match value("_NET_WM_NAME") { t if t.is_empty() => value("WM_NAME"), t => t };
    Window {
        title: title.trim().trim_matches('"').replace("\\\"", "\""),
        wm_class: value("WM_CLASS").replace('"', ""),
        fullscreen: value("_NET_WM_STATE").contains("_NET_WM_STATE_FULLSCREEN"),
    }
}

pub type WindowReader = Arc<dyn Fn() -> BoxFuture<'static, Window> + Send + Sync>;
/// Reads the text on the screen, on this machine (OCR).
pub type ScreenText = Arc<dyn Fn() -> BoxFuture<'static, Result<String, String>> + Send + Sync>;

#[derive(Debug, Serialize, Deserialize)]
struct Saved {
    #[serde(default)]
    enabled: bool,
    #[serde(default = "default_interval")]
    interval: u64,
}

fn default_interval() -> u64 {
    60
}

#[derive(Default)]
struct State {
    enabled: bool,
    interval: u64,
    gaming: bool,
    gaming_manual: bool,
    pending: Option<Offer>,
    last_offer: Option<Instant>,
    snoozed: HashMap<String, Instant>,
    checked_in: HashSet<String>,
    last_title: String,
    /// Focus mode: no offers, desktop notifications held, until then.
    focus_until: Option<Instant>,
}

pub struct Proactive {
    path: PathBuf,
    bus: EventBus,
    reminders: Arc<Reminders>,
    incognito: Arc<AtomicBool>,
    window: WindowReader,
    screen_text: Option<ScreenText>,
    /// Told when a game starts or ends (seen on screen, or gaming mode turned on or off).
    on_gaming: Option<Box<dyn Fn(bool) + Send + Sync>>,
    /// "Your usual": offered when nothing on screen calls for an offer.
    habits: Option<Arc<super::habits::Habits>>,
    state: Mutex<State>,
}

impl Proactive {
    pub fn new(path: PathBuf, bus: EventBus, reminders: Arc<Reminders>, incognito: Arc<AtomicBool>) -> Self {
        let saved: Option<Saved> = std::fs::read_to_string(&path).ok().and_then(|t| serde_json::from_str(&t).ok());
        let (enabled, interval) = saved.map_or((false, 60), |s| (s.enabled, s.interval));
        let interval = if INTERVALS.contains(&interval) { interval } else { 60 };
        Self {
            path,
            bus,
            reminders,
            incognito,
            window: Arc::new(|| Box::pin(active_window())),
            screen_text: None,
            on_gaming: None,
            habits: None,
            state: Mutex::new(State { enabled, interval, ..State::default() }),
        }
    }

    pub fn with_window(mut self, window: WindowReader) -> Self {
        self.window = window;
        self
    }

    pub fn with_screen_text(mut self, read: ScreenText) -> Self {
        self.screen_text = Some(read);
        self
    }

    pub fn with_habits(mut self, habits: Arc<super::habits::Habits>) -> Self {
        self.habits = Some(habits);
        self
    }

    pub fn on_gaming(mut self, tell: impl Fn(bool) + Send + Sync + 'static) -> Self {
        self.on_gaming = Some(Box::new(tell));
        self
    }

    /// A game started or ended: say so on the bus and to `on_gaming`.
    fn gaming_changed(&self) {
        let playing = {
            let s = self.state.lock().unwrap();
            s.gaming || s.gaming_manual
        };
        if let Some(tell) = &self.on_gaming {
            tell(playing);
        }
        self.bus.publish("proactive", self.state());
    }

    pub fn state(&self) -> serde_json::Value {
        let s = self.state.lock().unwrap();
        let focus_left = s.focus_until.map(|until| until.saturating_duration_since(Instant::now()).as_secs()).filter(|left| *left > 0);
        json!({"enabled": s.enabled, "interval": s.interval, "gaming": s.gaming || s.gaming_manual,
               "gaming_manual": s.gaming_manual, "offer": s.pending, "focus_seconds_left": focus_left})
    }

    /// Focus mode for `minutes` (on), or off now: offers wait and the desktop holds its
    /// notifications. It ends by itself. What the desktop said is returned.
    pub async fn focus(self: &Arc<Self>, on: bool, minutes: u64) -> String {
        let until = on.then(|| Instant::now() + Duration::from_secs(minutes.max(1) * 60));
        {
            let mut s = self.state.lock().unwrap();
            s.focus_until = until;
            if on {
                s.pending = None;
            }
        }
        let desktop = do_not_disturb(on).await;
        self.bus.publish("proactive", self.state());
        if let Some(until) = until {
            let me = self.clone();
            tokio::spawn(async move {
                tokio::time::sleep_until(until.into()).await;
                // Only this focus ends here: a newer one keeps going.
                let ended = me.state.lock().unwrap().focus_until == Some(until);
                if ended {
                    me.end_focus().await;
                    let _ = tokio::process::Command::new("notify-send")
                        .args(["-a", "Jarvis", "Jarvis", "Focus time is over — انتهى وقت التركيز"])
                        .status()
                        .await;
                }
            });
        }
        desktop
    }

    async fn end_focus(&self) {
        self.state.lock().unwrap().focus_until = None;
        do_not_disturb(false).await;
        self.bus.publish("proactive", self.state());
    }

    /// Playing, or focusing: no interruptions.
    pub fn busy(&self) -> bool {
        let s = self.state.lock().unwrap();
        s.gaming || s.gaming_manual || s.focus_until.is_some_and(|until| Instant::now() < until)
    }

    fn focused(&self, now: Instant) -> bool {
        self.state.lock().unwrap().focus_until.is_some_and(|until| now < until)
    }

    pub fn configure(&self, enabled: Option<bool>, interval: Option<u64>, gaming: Option<bool>) -> Result<serde_json::Value, String> {
        {
            let mut s = self.state.lock().unwrap();
            if let Some(interval) = interval {
                if !INTERVALS.contains(&interval) {
                    return Err("interval must be 30, 60 or 120 seconds".into());
                }
                s.interval = interval;
            }
            if let Some(enabled) = enabled {
                s.enabled = enabled;
                if !enabled {
                    s.pending = None;
                }
            }
            if let Some(gaming) = gaming {
                s.gaming_manual = gaming;
                if let Some(tell) = &self.on_gaming {
                    tell(s.gaming || gaming);
                }
            }
            let saved = json!({"enabled": s.enabled, "interval": s.interval}).to_string();
            if let Some(parent) = self.path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            std::fs::write(&self.path, saved).map_err(|e| e.to_string())?;
        }
        let state = self.state();
        self.bus.publish("proactive", state.clone());
        Ok(state)
    }

    /// One look at the active window: an offer, when one fits and it is the right time.
    pub async fn check(&self, now: Instant) -> Option<Offer> {
        if !self.state.lock().unwrap().enabled || self.incognito.load(Ordering::Relaxed) || self.focused(now) {
            return None;
        }
        let window = (self.window)().await;
        let changed_gaming = {
            let mut s = self.state.lock().unwrap();
            let was = std::mem::replace(&mut s.gaming, window.is_game());
            was != s.gaming
        };
        if changed_gaming {
            self.gaming_changed();
        }
        {
            let s = self.state.lock().unwrap();
            let quiet = s.last_offer.is_some_and(|at| now.duration_since(at) < QUIET);
            if s.gaming || s.gaming_manual || s.pending.is_some() || quiet {
                return None;
            }
        }
        let mut offer = match self.think(&window).await {
            Some(offer) => offer,
            None => self.usual()?,
        };
        let mut s = self.state.lock().unwrap();
        if s.snoozed.get(&offer.kind).is_some_and(|until| now < *until) {
            return None;
        }
        offer.id = format!("offer_{}", &uuid::Uuid::new_v4().simple().to_string()[..8]);
        s.pending = Some(offer.clone());
        s.last_offer = Some(now);
        drop(s);
        self.bus.publish("offer", serde_json::to_value(&offer).unwrap_or_default());
        Some(offer)
    }

    async fn think(&self, window: &Window) -> Option<Offer> {
        let title = window.title.as_str();
        if title.is_empty() {
            return None;
        }
        if DISTRACTION.is_match(title) {
            return self.check_in();
        }
        let changed = {
            let mut s = self.state.lock().unwrap();
            let changed = s.last_title != title;
            s.last_title = title.to_string();
            changed
        };
        if changed && MEETING.is_match(title) {
            return Some(Offer::new("meeting", "يبدو أنك في اجتماع. هل أجهّز ملاحظة لتسجيل النقاط؟",
                "أنشئ ملاحظة بعنوان ملاحظات الاجتماع بتاريخ اليوم."));
        }
        if CODE.is_match(title) {
            if let Some(offer) = self.error_on_screen().await {
                return Some(offer);
            }
        }
        if changed && DOCUMENT.is_match(title) {
            return Some(Offer::new("document", "فتحت مستندًا. هل ألخّصه لك؟", "لخّص المستند المفتوح في النافذة النشطة."));
        }
        None
    }

    async fn error_on_screen(&self) -> Option<Offer> {
        let text = (self.screen_text.as_ref()?)().await.ok()?;
        let error = ERROR.find(&text)?;
        // The line that names the error says more than "Traceback (most recent".
        let named = ERROR_LINE.find_iter(&text).last().map_or(error.as_str(), |m| m.as_str());
        let line: String = named.trim().chars().take(80).collect();
        Some(Offer::new("error", format!("أرى خطأ على الشاشة ({line}). هل أشرحه؟"),
            "اقرأ نص الشاشة واشرح الخطأ الظاهر فيها واقترح إصلاحًا."))
    }

    /// Something you usually do at about this time and have not done yet today.
    fn usual(&self) -> Option<Offer> {
        let usual = self.habits.as_ref()?.due(Local::now().naive_local())?;
        Some(Offer::new("usual", usual.text(), usual.action()))
    }

    /// While distracted: a reminder due within 20 minutes, once per reminder.
    fn check_in(&self) -> Option<Offer> {
        let now = Local::now().fixed_offset();
        let ahead = now + chrono::Duration::minutes(CHECKIN_AHEAD_MINUTES);
        let mut s = self.state.lock().unwrap();
        for item in self.reminders.list(false) {
            let Some(due) = item.due_at() else { continue };
            let key = format!("{}@{}", item.id, item.due);
            if s.checked_in.contains(&key) || !(now < due && due <= ahead) {
                continue;
            }
            s.checked_in.insert(key);
            let minutes = ((due - now).num_seconds() as f64 / 60.0).round().max(1.0);
            return Some(Offer::new("checkin", format!("باقي {minutes} دقيقة على «{}». نرجع للعمل؟", item.text),
                format!("ساعدني أبدأ الآن بهذا: {}", item.text)));
        }
        None
    }

    /// The action to run when accepted, or "" when declined (then that kind rests).
    pub fn respond(&self, offer_id: &str, accept: bool, now: Instant) -> Result<String, String> {
        let offer = {
            let mut s = self.state.lock().unwrap();
            if s.pending.as_ref().is_none_or(|o| o.id != offer_id) {
                return Err("this offer is no longer open".into());
            }
            let offer = s.pending.take().unwrap_or_else(|| Offer::new("", "", ""));
            if !accept {
                s.snoozed.insert(offer.kind.clone(), now + SNOOZE);
            }
            offer
        };
        self.bus.publish("offer_closed", json!({"id": offer_id, "accepted": accept}));
        Ok(if accept { offer.action } else { String::new() })
    }

    pub fn start(self: &Arc<Self>) {
        let me = Arc::downgrade(self);
        tokio::spawn(async move {
            while let Some(interval) = me.upgrade().map(|p| p.state.lock().unwrap().interval) {
                tokio::time::sleep(Duration::from_secs(interval)).await;
                let Some(proactive) = me.upgrade() else { break };
                proactive.check(Instant::now()).await;
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::life::reminders::Repeat;
    use crate::life::store::JsonFile;

    fn setup(title: &'static str) -> (tempfile::TempDir, Proactive, Arc<Reminders>) {
        let dir = tempfile::tempdir().unwrap();
        let reminders = Arc::new(Reminders::new(JsonFile::new(dir.path().join("r.json")), None));
        let proactive = Proactive::new(dir.path().join("proactive.json"), EventBus::new(), reminders.clone(), Arc::default())
            .with_window(Arc::new(move || Box::pin(async move { Window { title: title.into(), ..Window::default() } })));
        (dir, proactive, reminders)
    }

    #[test]
    fn window_properties() {
        let props = "_NET_WM_NAME(UTF8_STRING) = \"report.pdf — Okular\"\nWM_CLASS(STRING) = \"okular\", \"okular\"\n_NET_WM_STATE(ATOM) = _NET_WM_STATE_FULLSCREEN\n";
        let window = parse_props(props);
        assert_eq!(window.title, "report.pdf — Okular");
        assert_eq!(window.wm_class, "okular, okular");
        assert!(window.fullscreen && !window.is_game());
        assert!(Window { wm_class: "steam_app_123".into(), fullscreen: true, ..Window::default() }.is_game());
    }

    #[tokio::test]
    async fn offers_only_when_on_and_quiet() {
        let (_dir, proactive, _) = setup("report.pdf — Okular");
        let now = Instant::now();
        assert!(proactive.check(now).await.is_none()); // off
        proactive.configure(Some(true), Some(30), None).unwrap();
        assert!(proactive.configure(None, Some(45), None).is_err());
        let offer = proactive.check(now).await.unwrap();
        assert_eq!(offer.kind, "document");
        assert!(proactive.check(now).await.is_none()); // one at a time
        assert_eq!(proactive.respond(&offer.id, false, now).unwrap(), "");
        assert!(proactive.respond(&offer.id, true, now).is_err());
        assert!(proactive.check(now + Duration::from_secs(60)).await.is_none()); // quiet time
    }

    #[tokio::test]
    async fn no_offers_while_focusing() {
        // The state is set directly: focus() would change this desktop's notifications.
        let (_dir, proactive, _) = setup("report.pdf — Okular");
        proactive.configure(Some(true), Some(30), None).unwrap();
        let now = Instant::now();
        proactive.state.lock().unwrap().focus_until = Some(now + Duration::from_secs(600));
        assert!(proactive.check(now).await.is_none());
        assert!(proactive.state()["focus_seconds_left"].as_u64().is_some_and(|left| left > 500));
        assert!(proactive.check(now + Duration::from_secs(601)).await.is_some()); // it ended
    }

    #[tokio::test]
    async fn a_game_is_told_when_it_starts_and_ends() {
        let dir = tempfile::tempdir().unwrap();
        let reminders = Arc::new(Reminders::new(JsonFile::new(dir.path().join("r.json")), None));
        let game = Arc::new(AtomicBool::new(true));
        let playing = Arc::new(AtomicBool::new(false));
        let (shown, told) = (game.clone(), playing.clone());
        let proactive = Proactive::new(dir.path().join("proactive.json"), EventBus::new(), reminders, Arc::default())
            .with_window(Arc::new(move || {
                let game = shown.load(Ordering::Relaxed);
                Box::pin(async move { Window { wm_class: if game { "steam_app_1".into() } else { "okular".into() }, fullscreen: true, ..Window::default() } })
            }))
            .on_gaming(move |on| told.store(on, Ordering::Relaxed));
        proactive.configure(Some(true), None, None).unwrap();
        proactive.check(Instant::now()).await;
        assert!(playing.load(Ordering::Relaxed));
        game.store(false, Ordering::Relaxed);
        proactive.check(Instant::now()).await;
        assert!(!playing.load(Ordering::Relaxed));
        // Gaming mode turned on by hand counts too.
        proactive.configure(None, None, Some(true)).unwrap();
        assert!(playing.load(Ordering::Relaxed));
    }

    #[tokio::test]
    async fn your_usual_when_nothing_else_fits() {
        let (dir, proactive, _) = setup("Terminal");
        let file = JsonFile::new(dir.path().join("habits.json"));
        let now = Local::now().naive_local();
        let done: Vec<super::super::habits::Done> = (1..=3)
            .map(|days| super::super::habits::Done { tool: "open_app".into(), target: "spotify".into(), at: now - chrono::Duration::days(days) })
            .collect();
        file.write(&done).unwrap();
        let proactive = proactive.with_habits(Arc::new(super::super::habits::Habits::new(file, Arc::default())));
        proactive.configure(Some(true), None, None).unwrap();
        let offer = proactive.check(Instant::now()).await.unwrap();
        assert_eq!(offer.kind, "usual");
        assert_eq!(offer.action, "افتح تطبيق spotify.");
    }

    #[tokio::test]
    async fn checkin_while_distracted() {
        let (_dir, proactive, reminders) = setup("Funny cats - YouTube");
        proactive.configure(Some(true), None, None).unwrap();
        let soon = Local::now().naive_local() + chrono::Duration::minutes(10);
        reminders.add("study", soon, Repeat::Never).unwrap();
        let offer = proactive.check(Instant::now()).await.unwrap();
        assert_eq!(offer.kind, "checkin");
        assert!(offer.text.contains("study"));
        assert!(proactive.respond(&offer.id, true, Instant::now()).unwrap().contains("study"));
    }
}
