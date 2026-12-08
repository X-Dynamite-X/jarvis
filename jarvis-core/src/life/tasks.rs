//! The to-do list in `<data>/tasks.json`.

use serde::{Deserialize, Serialize};

use super::store::{next_id, JsonFile};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Task {
    pub id: i64,
    pub text: String,
    #[serde(default)]
    pub due: String,
    #[serde(default)]
    pub done: bool,
    #[serde(default)]
    pub created: String,
}

impl Task {
    pub fn line(&self) -> String {
        let mark = if self.done { "✓" } else { "•" };
        let due = if self.due.is_empty() { String::new() } else { format!(" (موعد: {})", self.due) };
        format!("{mark} #{} {}{due}", self.id, self.text)
    }
}

pub struct Tasks {
    file: JsonFile,
}

impl Tasks {
    pub fn new(file: JsonFile) -> Self {
        Self { file }
    }

    pub fn add(&self, text: &str, due: &str) -> Result<Task, String> {
        let text = text.trim();
        if text.is_empty() {
            return Err("text is required".into());
        }
        let created = chrono::Local::now().format("%Y-%m-%dT%H:%M").to_string();
        self.file
            .update(|tasks: &mut Vec<Task>| {
                let task = Task { id: next_id(tasks, |t| t.id), text: text.into(), due: due.trim().into(), done: false, created };
                tasks.push(task.clone());
                task
            })
            .map_err(|e| e.to_string())
    }

    pub fn list(&self, include_done: bool) -> Vec<Task> {
        self.file.read::<Vec<Task>>().into_iter().filter(|t| include_done || !t.done).collect()
    }

    /// Mark the task done, or take it off the list with `remove`.
    pub fn complete(&self, id: i64, remove: bool) -> Option<Task> {
        self.file
            .update(|tasks: &mut Vec<Task>| {
                let index = tasks.iter().position(|t| t.id == id)?;
                if remove {
                    return Some(tasks.remove(index));
                }
                tasks[index].done = true;
                Some(tasks[index].clone())
            })
            .ok()
            .flatten()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn add_complete_remove() {
        let dir = tempfile::tempdir().unwrap();
        let tasks = Tasks::new(JsonFile::new(dir.path().join("tasks.json")));
        let first = tasks.add("buy bread", "").unwrap();
        let second = tasks.add("call Sam", "Friday").unwrap();
        assert!(tasks.add("  ", "").is_err());
        assert_eq!(second.line(), "• #2 call Sam (موعد: Friday)");
        assert!(tasks.complete(first.id, false).unwrap().done);
        assert_eq!(tasks.list(false).len(), 1);
        assert_eq!(tasks.complete(second.id, true).unwrap().text, "call Sam");
        assert_eq!(tasks.list(true).len(), 1);
        assert!(tasks.complete(99, false).is_none());
    }
}
