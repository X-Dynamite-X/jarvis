//! A memory bridge with one owner: Jarvis keeps the memory, Hermes only suggests.
//!
//! Hermes keeps two small files in its home, `memories/USER.md` (about the user) and
//! `memories/MEMORY.md` (its own notes). Two memories written at the same time drift
//! apart and copy each other's mistakes, so the flow is one way and visible:
//!
//! Export (Jarvis → Hermes), before every Hermes task: only the facts you tagged
//! `hermes` in the memory map, from the core layer, written over `USER.md`. Never a fact
//! tagged `private` (health, money, other people), even if it is also tagged `hermes`.
//! Because the file is rewritten every time, a fact you change or delete in Jarvis changes
//! or disappears there too.
//!
//! Import (Hermes → Jarvis), after every Hermes task: whatever Hermes added to either file
//! that Jarvis did not put there arrives as a proposal: archived, out of every answer,
//! tagged `hermes-proposal`, until you restore it in the memory map. When Hermes rewrote
//! one of the exported facts, the proposal shows both versions and you choose.

use std::collections::HashSet;
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use regex::Regex;
use serde_json::Value;

use crate::memory::MemoryStore;

pub const SHARE_TAG: &str = "hermes";
pub const PRIVATE_TAG: &str = "private";
pub const PROPOSAL_TAG: &str = "hermes-proposal";
/// What Hermes keeps of USER.md.
const USER_LIMIT: usize = 1375;
const MEMORY_FILES: &[&str] = &["USER.md", "MEMORY.md"];
/// Per task: a flood is more likely an attack than a lesson.
const MAX_PROPOSALS: usize = 20;
const MAX_ENTRY: usize = 500;
const HEADER: &str = "<!-- Written by Jarvis before each task. Facts the user chose to share. -->";
const SENT: &str = ".jarvis-sent";

static BULLET: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s*(?:[-*•]|§|\d+[.)])\s*").expect("valid"));
static BLOCKS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\n\s*§\s*\n|\n").expect("valid"));

fn tags_of(fact: &Value) -> HashSet<String> {
    fact["tags"].as_str().unwrap_or("").split(',').map(|t| t.trim().to_lowercase()).filter(|t| !t.is_empty()).collect()
}

pub fn shareable(fact: &Value) -> bool {
    let tags = tags_of(fact);
    tags.contains(SHARE_TAG) && !tags.contains(PRIVATE_TAG) && fact["tier"] == "core"
}

/// The separate facts of a memory file: one per line or per `§` block.
pub fn entries(text: &str) -> Vec<String> {
    BLOCKS
        .split(text)
        .map(|block| BULLET.replace(block, "").split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|line| !line.is_empty() && !line.starts_with("<!--") && !line.starts_with('#'))
        .map(|line| line.chars().take(MAX_ENTRY).collect())
        .collect()
}

/// Shared words over all words, case ignored.
fn similar(a: &str, b: &str) -> f64 {
    let words = |s: &str| s.to_lowercase().split_whitespace().map(String::from).collect::<HashSet<_>>();
    let (wa, wb) = (words(a), words(b));
    wa.intersection(&wb).count() as f64 / wa.union(&wb).count().max(1) as f64
}

#[derive(Debug, Default, PartialEq)]
pub struct Imported {
    pub proposed: Vec<i64>,
    pub conflicts: usize,
    pub skipped: usize,
}

pub struct MemoryBridge {
    memory: MemoryStore,
    folder: PathBuf,
}

impl MemoryBridge {
    /// `home`: Hermes's home folder (`<data>/hermes/data`, its `/opt/data`).
    pub fn new(memory: MemoryStore, home: &Path) -> Self {
        Self { memory, folder: home.join("memories") }
    }

    /// The facts to share, oldest first, as many as Hermes keeps whole.
    pub fn shared_facts(&self) -> anyhow::Result<Vec<String>> {
        let mut chosen: Vec<Value> = self.memory.list_facts(5000, 0)?.into_iter().filter(shareable).collect();
        chosen.sort_by_key(|f| f["id"].as_i64().unwrap_or(0));
        let (mut out, mut used) = (Vec::new(), 0);
        for fact in chosen {
            let line = fact["text"].as_str().unwrap_or("").split_whitespace().collect::<Vec<_>>().join(" ");
            // Hermes would cut it anyway; better to leave the newest out whole.
            if used + line.len() + 3 > USER_LIMIT - HEADER.len() {
                break;
            }
            used += line.len() + 3;
            out.push(line);
        }
        Ok(out)
    }

    fn write(&self, name: &str, text: &str) -> std::io::Result<()> {
        std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&self.folder)?;
        let path = self.folder.join(name);
        let part = self.folder.join(format!("{name}.part"));
        let _ = std::fs::remove_file(&part);
        let mut file = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&part)?;
        file.write_all(text.as_bytes())?;
        std::fs::rename(part, path)
    }

    fn read(&self, name: &str) -> String {
        std::fs::read_to_string(self.folder.join(name)).unwrap_or_default()
    }

    /// Write USER.md from the shared facts; returns what was written.
    pub fn export(&self) -> anyhow::Result<Vec<String>> {
        let facts = self.shared_facts()?;
        let body: String = facts.iter().map(|line| format!("- {line}\n")).collect();
        self.write("USER.md", &format!("{HEADER}\n{body}"))?;
        self.write(SENT, &format!("{}\n", facts.join("\n")))?;
        Ok(facts)
    }

    /// Turn what Hermes wrote into proposals waiting for the user.
    pub fn import_proposals(&self) -> anyhow::Result<Imported> {
        let mut result = Imported::default();
        let sent = entries(&self.read(SENT));
        let mut seen: HashSet<String> = sent.iter().cloned().collect();
        for name in MEMORY_FILES {
            for entry in entries(&self.read(name)) {
                if !seen.insert(entry.clone()) {
                    continue;
                }
                if result.proposed.len() >= MAX_PROPOSALS {
                    result.skipped += 1;
                    continue;
                }
                let closest = sent.iter().max_by(|a, b| similar(a, &entry).total_cmp(&similar(b, &entry)));
                let text = match closest.filter(|c| similar(c, &entry) >= 0.5) {
                    Some(mine) => {
                        // Hermes changed one of your facts: both versions, you decide.
                        result.conflicts += 1;
                        format!("{entry} (Hermes changed your fact: «{mine}»)")
                    }
                    None => entry,
                };
                let text: String = text.chars().take(MAX_ENTRY).collect();
                let (id, created) = self.memory.add_fact(&text, PROPOSAL_TAG, "hermes", "archive")?;
                if created {
                    result.proposed.push(id);
                }
            }
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bridge() -> (tempfile::TempDir, MemoryStore, MemoryBridge) {
        let folder = tempfile::tempdir().unwrap();
        let memory = MemoryStore::open(&folder.path().join("memory.db"), 5).unwrap();
        let bridge = MemoryBridge::new(memory.clone(), &folder.path().join("home"));
        (folder, memory, bridge)
    }

    #[test]
    fn only_shared_core_facts_leave_jarvis() {
        let (folder, memory, bridge) = bridge();
        memory.add_fact("I write Rust", "hermes, work", "user", "core").unwrap();
        memory.add_fact("my blood type is O+", "hermes,private", "user", "core").unwrap();
        memory.add_fact("not shared", "work", "user", "core").unwrap();
        memory.add_fact("lunch at one", "hermes", "user", "working").unwrap();
        assert_eq!(bridge.export().unwrap(), vec!["I write Rust".to_string()]);
        let user = std::fs::read_to_string(folder.path().join("home/memories/USER.md")).unwrap();
        assert_eq!(user, format!("{HEADER}\n- I write Rust\n"));
    }

    #[test]
    fn what_hermes_adds_comes_back_as_archived_proposals() {
        let (folder, memory, bridge) = bridge();
        memory.add_fact("I work at Acme in Berlin", "hermes", "user", "core").unwrap();
        bridge.export().unwrap();
        let notes = folder.path().join("home/memories");
        std::fs::write(notes.join("USER.md"), format!("{HEADER}\n- I work at Acme in Hamburg\n")).unwrap();
        std::fs::write(notes.join("MEMORY.md"), "# notes\n§\nprefers short answers\n§\nI work at Acme in Berlin\n").unwrap();
        let found = bridge.import_proposals().unwrap();
        assert_eq!((found.proposed.len(), found.conflicts, found.skipped), (2, 1, 0));
        let facts = memory.search_facts("Acme Hamburg short answers", 10, true).unwrap();
        let texts: Vec<&str> = facts.iter().map(|f| f["text"].as_str().unwrap()).collect();
        assert!(texts.contains(&"I work at Acme in Hamburg (Hermes changed your fact: «I work at Acme in Berlin»)"), "{texts:?}");
        assert!(texts.contains(&"prefers short answers"));
        assert!(facts.iter().filter(|f| f["source"] == "hermes").all(|f| f["tier"] == "archive" && f["tags"] == PROPOSAL_TAG));
        // Read again: nothing new.
        assert!(bridge.import_proposals().unwrap().proposed.is_empty());
    }

    #[test]
    fn entries_split_lines_and_blocks() {
        assert_eq!(entries("<!-- c -->\n# head\n- one\n2) two  words\n§\n• three\n\n"), vec!["one", "two words", "three"]);
    }
}
