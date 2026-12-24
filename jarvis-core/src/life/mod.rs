//! Daily life: notes, reminders, the to-do list, saved modes, Google Calendar and Gmail,
//! the morning digest and proactive offers.
//!
//! Files, in the Python version's layout under the data folder:
//! `workspace/notes/*.md` (or the Obsidian vault's Notes folder), `workspace/reminders.json`, `tasks.json`, `modes.json`,
//! `proactive.json`, `habits.json`, `digest/<day>.json`.

pub mod breaks;
pub mod calendar;
pub mod deferred;
mod day_tools;
pub mod digest;
mod google_tools;
pub mod habits;
pub mod inbox;
pub mod meetings;
pub mod modes;
pub mod notes;
pub mod proactive;
pub mod reminders;
pub mod store;
pub mod tasks;
pub mod triggers;
mod tools;
pub mod when;

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use serde_json::json;

use crate::config::Settings;
use crate::events::EventBus;
use crate::quick::QuickModel;
use crate::tools::Registry;
use calendar::Calendar;
use deferred::Deferred;
use digest::{Digest, Renderer};
use habits::Habits;
use inbox::Inbox;
use modes::Modes;
use notes::Notes;
use proactive::Proactive;
use reminders::Reminders;
use store::JsonFile;
use tasks::Tasks;
use triggers::Triggers;

/// What life needs from the rest of Jarvis.
pub struct Needs<'a> {
    pub data: &'a Path,
    pub settings: &'a Settings,
    pub bus: EventBus,
    pub model: Arc<QuickModel>,
    /// The registry's incognito switch: no proactive looks while it is on.
    pub incognito: Arc<AtomicBool>,
    /// Turns the digest into audio, when a voice is available.
    pub render: Option<Renderer>,
}

pub struct Life {
    pub notes: Notes,
    pub reminders: Arc<Reminders>,
    pub tasks: Arc<Tasks>,
    pub modes: Arc<Modes>,
    /// Calls that run later (`do_later`).
    pub deferred: Arc<Deferred>,
    /// Phrases and events that start a mode.
    pub triggers: Arc<Triggers>,
    /// None when `[calendar] enabled = false`.
    pub calendar: Option<Arc<Calendar>>,
    pub inbox: Arc<Inbox>,
    pub digest: Arc<Digest>,
    pub proactive: Arc<Proactive>,
    /// What you usually do at about this time, learnt from your tool calls.
    pub habits: Arc<Habits>,
    bus: EventBus,
    incognito: Arc<AtomicBool>,
    /// `[inbox] watch_minutes`: how often new mail is sorted on its own; 0 = never.
    watch_minutes: u64,
}

impl Life {
    pub fn new(needs: Needs) -> Self {
        let Needs { data, settings, bus, model, incognito, render } = needs;
        let workspace = data.join("workspace");
        let notes = Notes::new(settings.notes_path(data));
        let reminders = Arc::new(Reminders::new(JsonFile::new(workspace.join("reminders.json")), Some(bus.clone())));
        let tasks = Arc::new(Tasks::new(JsonFile::new(data.join("tasks.json"))));
        let calendar = settings.calendar.enabled.then(|| Arc::new(Calendar::new(settings.calendar.write)));
        let inbox = Arc::new(Inbox::new(model.clone(), notes.clone(), reminders.clone(), tasks.clone(), &settings.app.language));
        let sources = day_tools::digest_sources(calendar.clone(), reminders.clone(), tasks.clone(), inbox.clone(), &settings.digest.city);
        let mut digest = Digest::new(data, bus.clone(), model, settings.digest.clone()).with_sources(sources);
        if let Some(render) = render {
            digest = digest.with_renderer(render);
        }
        let habits = Arc::new(Habits::new(JsonFile::new(data.join("habits.json")), incognito.clone()));
        let modes = Modes::new(JsonFile::new(data.join("modes.json")));
        let triggers = Triggers::new(JsonFile::new(data.join("mode_triggers.json")), modes.clone(), Some(bus.clone()));
        Self {
            // While a game is played the assistant speaks as its gaming buddy.
            proactive: Arc::new(
                Proactive::new(data.join("proactive.json"), bus.clone(), reminders.clone(), incognito.clone())
                    .on_gaming(|playing| {
                        crate::voice::identity::set_gaming(playing);
                        crate::tools::power_profile::game(playing);
                    })
                    .with_habits(habits.clone()),
            ),
            habits,
            modes,
            triggers,
            deferred: Deferred::new(JsonFile::new(data.join("later.json")), Some(bus.clone())),
            digest: Arc::new(digest),
            notes,
            reminders,
            tasks,
            calendar,
            inbox,
            bus,
            incognito,
            watch_minutes: settings.raw.get("inbox").and_then(|i| i.get("watch_minutes")).and_then(|m| m.as_integer()).unwrap_or(0).max(0) as u64,
        }
    }

    /// Adds the life tools, and lets modes watch the calls for "teach me".
    pub fn register(&self, registry: &mut Registry) {
        tools::register(self, registry);
        deferred::register(&self.deferred, registry);
        triggers::register(&self.triggers, registry);
        registry.observe(self.modes.observer());
        registry.observe(self.habits.observer());
        if let Some(calendar) = &self.calendar {
            google_tools::register_calendar(calendar, registry);
        }
        google_tools::register_inbox(&self.inbox, registry);
        day_tools::register_digest(&self.digest, registry);
        day_tools::register_proactive(&self.proactive, registry);
    }

    /// Once the registry is final: modes replay their steps in it, and the background
    /// work starts (reminders, proactive looks, and the digest when it is on).
    pub fn start(&self, registry: &Arc<Registry>) {
        self.modes.attach(registry);
        self.deferred.attach(registry);
        self.deferred.start();
        self.triggers.start(registry.apps());
        self.reminders.start();
        self.proactive.start();
        if self.digest.config().enabled {
            self.digest.start();
        }
        if self.watch_minutes > 0 {
            self.watch_inbox();
        }
    }

    /// Every `watch_minutes`, today's new mail is sorted, and new suggestions are shown on
    /// the mail card and in a desktop notice. Not while incognito, playing or focusing, nor
    /// before Gmail is connected.
    fn watch_inbox(&self) {
        let (inbox, proactive, bus, incognito) = (self.inbox.clone(), self.proactive.clone(), self.bus.clone(), self.incognito.clone());
        let every = Duration::from_secs(self.watch_minutes * 60);
        tokio::spawn(async move {
            // The first look soon after starting, then on the clock.
            tokio::time::sleep(Duration::from_secs(60)).await;
            loop {
                let connected = inbox.gmail.google.status().await["connected"] == true;
                if connected && !incognito.load(Ordering::Relaxed) && !proactive.busy() {
                    match inbox.sort_new().await {
                        Ok(found) if !found.is_empty() => {
                            let notice = inbox.notice(found.len());
                            bus.publish("inbox", json!({"proposals": inbox.proposals(), "notice": notice}));
                            let _ = tokio::process::Command::new("notify-send").args(["-a", "Jarvis", "Jarvis", &notice]).status().await;
                        }
                        Ok(_) => {}
                        Err(e) => tracing::warn!("inbox watch: {}", e.message),
                    }
                }
                tokio::time::sleep(every).await;
            }
        });
    }
}
