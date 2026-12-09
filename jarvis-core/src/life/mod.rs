//! Daily life: notes, reminders, the to-do list, saved modes, Google Calendar and Gmail,
//! the morning digest and proactive offers.
//!
//! Files, in the Python version's layout under the data folder:
//! `workspace/notes/*.md`, `workspace/reminders.json`, `tasks.json`, `modes.json`,
//! `proactive.json`, `digest/<day>.json`.

pub mod calendar;
mod day_tools;
pub mod digest;
mod google_tools;
pub mod inbox;
pub mod modes;
pub mod notes;
pub mod proactive;
pub mod reminders;
pub mod store;
pub mod tasks;
mod tools;
pub mod when;

use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use crate::config::Settings;
use crate::events::EventBus;
use crate::quick::QuickModel;
use crate::tools::Registry;
use calendar::Calendar;
use digest::{Digest, Renderer};
use inbox::Inbox;
use modes::Modes;
use notes::Notes;
use proactive::Proactive;
use reminders::Reminders;
use store::JsonFile;
use tasks::Tasks;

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
    /// None when `[calendar] enabled = false`.
    pub calendar: Option<Arc<Calendar>>,
    pub inbox: Arc<Inbox>,
    pub digest: Arc<Digest>,
    pub proactive: Arc<Proactive>,
}

impl Life {
    pub fn new(needs: Needs) -> Self {
        let Needs { data, settings, bus, model, incognito, render } = needs;
        let workspace = data.join("workspace");
        let notes = Notes::new(workspace.join("notes"));
        let reminders = Arc::new(Reminders::new(JsonFile::new(workspace.join("reminders.json")), Some(bus.clone())));
        let tasks = Arc::new(Tasks::new(JsonFile::new(data.join("tasks.json"))));
        let calendar = settings.calendar.enabled.then(|| Arc::new(Calendar::new(settings.calendar.write)));
        let inbox = Arc::new(Inbox::new(model.clone(), notes.clone(), reminders.clone(), tasks.clone(), &settings.app.language));
        let sources = day_tools::digest_sources(calendar.clone(), reminders.clone(), tasks.clone(), inbox.clone(), &settings.digest.city);
        let mut digest = Digest::new(data, bus.clone(), model, settings.digest.clone()).with_sources(sources);
        if let Some(render) = render {
            digest = digest.with_renderer(render);
        }
        Self {
            proactive: Arc::new(Proactive::new(data.join("proactive.json"), bus, reminders.clone(), incognito)),
            modes: Modes::new(JsonFile::new(data.join("modes.json"))),
            digest: Arc::new(digest),
            notes,
            reminders,
            tasks,
            calendar,
            inbox,
        }
    }

    /// Adds the life tools, and lets modes watch the calls for "teach me".
    pub fn register(&self, registry: &mut Registry) {
        tools::register(self, registry);
        registry.observe(self.modes.observer());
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
        self.reminders.start();
        self.proactive.start();
        if self.digest.config().enabled {
            self.digest.start();
        }
    }
}
