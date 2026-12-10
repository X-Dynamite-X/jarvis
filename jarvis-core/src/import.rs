//! One-time import from the Python Jarvis (~/.local/share/jarvis): memory (a consistent
//! SQLite copy, safe while it runs), the saved profile, your own skills, and the daily
//! life files (notes, reminders, tasks, modes). Nothing in its folder is changed.

use std::path::Path;

use std::os::unix::fs::PermissionsExt;

use anyhow::{Context, Result};

fn copy_tree(from: &Path, to: &Path) -> std::io::Result<usize> {
    let mut count = 0;
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            count += copy_tree(&entry.path(), &target)?;
        } else if entry.file_type()?.is_file() {
            std::fs::copy(entry.path(), &target)?;
            count += 1;
        }
    }
    Ok(count)
}

/// Copy one file unless it is already there; `None` when the source has none.
fn copy_file_once(from: &Path, to: &Path, label: &str, force: bool) -> Result<Option<String>> {
    if !from.is_file() {
        return Ok(None);
    }
    if to.exists() && !force {
        return Ok(Some(format!("{label}: already there (use --force to replace it)")));
    }
    std::fs::copy(from, to)?;
    std::fs::set_permissions(to, std::fs::Permissions::from_mode(0o600))?;
    Ok(Some(format!("{label}: copied")))
}

pub fn from_jarvis(source: &Path, target: &Path, force: bool) -> Result<String> {
    if !source.is_dir() {
        anyhow::bail!("{} is not a folder", source.display());
    }
    std::fs::create_dir_all(target)?;
    std::fs::set_permissions(target, std::fs::Permissions::from_mode(0o700))?;
    let mut report = vec![];

    let memory_from = source.join("memory.db");
    let memory_to = target.join("memory.db");
    if memory_from.is_file() {
        if memory_to.exists() && !force {
            report.push("memory: already imported (use --force to replace it)".to_string());
        } else {
            let tmp = target.join("memory.db.importing");
            let _ = std::fs::remove_file(&tmp);
            let src = rusqlite::Connection::open_with_flags(&memory_from, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
                .context("opening Jarvis's memory")?;
            // VACUUM INTO writes a consistent copy even while Jarvis is writing.
            src.execute("VACUUM INTO ?", [tmp.to_string_lossy().to_string()])?;
            drop(src);
            for suffix in ["", "-wal", "-shm"] {
                let _ = std::fs::remove_file(format!("{}{suffix}", memory_to.display()));
            }
            std::fs::rename(&tmp, &memory_to)?;
            std::fs::set_permissions(&memory_to, std::fs::Permissions::from_mode(0o600))?;
            let store = crate::memory::MemoryStore::open(&memory_to, 5)?;
            let stats = store.stats()?;
            report.push(format!("memory: {} facts, {} conversations, {} messages",
                stats["facts"], stats["conversations"], stats["turns"]));
        }
    }

    for (name, label) in [("profile.json", "profile"), ("tasks.json", "tasks"), ("modes.json", "modes"),
                          ("proactive.json", "proactive settings"), ("schedules.json", "schedules"),
                          ("task_runs.json", "task runs"), ("monitors.json", "watches"),
                          ("agents_history.json", "agent history")] {
        if let Some(line) = copy_file_once(&source.join(name), &target.join(name), label, force)? {
            report.push(line);
        }
    }

    // Notes and reminders.
    let workspace_from = source.join("workspace");
    let workspace_to = target.join("workspace");
    if workspace_from.is_dir() {
        if workspace_to.exists() && !force {
            report.push("notes and reminders: already there (use --force to replace them)".into());
        } else {
            let n = copy_tree(&workspace_from, &workspace_to)?;
            report.push(format!("notes and reminders: {n} files copied"));
        }
    }

    let research_from = source.join("research");
    if research_from.is_dir() {
        let n = copy_tree(&research_from, &target.join("research"))?;
        report.push(format!("research reports: {n} files copied"));
    }

    let skills_from = source.join("skills");
    if skills_from.is_dir() {
        let n = copy_tree(&skills_from, &target.join("skills"))?;
        report.push(format!("skills: {n} files copied"));
    }
    if report.is_empty() {
        report.push("nothing to import".into());
    }
    Ok(report.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn imports_a_jarvis_folder() {
        let python = tempfile::tempdir().unwrap();
        let rust = tempfile::tempdir().unwrap();
        {
            let m = crate::memory::MemoryStore::open(&python.path().join("memory.db"), 5).unwrap();
            m.add_fact("I live in Amman", "", "user", "core").unwrap();
        }
        std::fs::write(python.path().join("profile.json"), r#"{"ai": {"model": "ollama/x"}}"#).unwrap();
        std::fs::create_dir_all(python.path().join("skills/s1")).unwrap();
        std::fs::write(python.path().join("skills/s1/SKILL.md"), "x").unwrap();
        std::fs::write(python.path().join("tasks.json"), "[]").unwrap();
        std::fs::create_dir_all(python.path().join("workspace/notes")).unwrap();
        std::fs::write(python.path().join("workspace/notes/a.md"), "# a").unwrap();
        let report = from_jarvis(python.path(), rust.path(), false).unwrap();
        assert!(report.contains("1 facts"), "{report}");
        assert!(rust.path().join("skills/s1/SKILL.md").is_file());
        assert!(rust.path().join("workspace/notes/a.md").is_file());
        assert!(report.contains("tasks: copied"), "{report}");
        let again = from_jarvis(python.path(), rust.path(), false).unwrap();
        assert!(again.contains("already"));
    }
}
