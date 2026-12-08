//! Daily life: notes, reminders, the to-do list and saved modes.
//!
//! Files, in the Python version's layout under the data folder:
//! `workspace/notes/*.md`, `workspace/reminders.json`, `tasks.json`, `modes.json`.

pub mod modes;
pub mod notes;
pub mod reminders;
pub mod store;
pub mod tasks;
mod tools;
pub mod when;

use std::path::Path;
use std::sync::Arc;

use crate::events::EventBus;
use crate::tools::Registry;
use modes::Modes;
use notes::Notes;
use reminders::Reminders;
use store::JsonFile;
use tasks::Tasks;

pub struct Life {
    pub notes: Notes,
    pub reminders: Arc<Reminders>,
    pub tasks: Arc<Tasks>,
    pub modes: Arc<Modes>,
}

impl Life {
    pub fn new(data: &Path, bus: Option<EventBus>) -> Self {
        let workspace = data.join("workspace");
        Self {
            notes: Notes::new(workspace.join("notes")),
            reminders: Arc::new(Reminders::new(JsonFile::new(workspace.join("reminders.json")), bus)),
            tasks: Arc::new(Tasks::new(JsonFile::new(data.join("tasks.json")))),
            modes: Modes::new(JsonFile::new(data.join("modes.json"))),
        }
    }

    /// Adds the life tools, and lets modes watch the calls for "teach me".
    pub fn register(&self, registry: &mut Registry) {
        tools::register(self, registry);
        registry.observe(self.modes.observer());
    }

    /// Once the registry is final: modes replay their steps in it, and reminders start.
    pub fn start(&self, registry: &Arc<Registry>) {
        self.modes.attach(registry);
        self.reminders.start();
    }
}
