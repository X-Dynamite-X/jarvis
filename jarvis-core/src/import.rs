//! One-time import from the Python Jarvis (~/.local/share/jarvis): memory (a consistent
//! SQLite copy, safe while it runs), the saved profile, and your own skills. Nothing in
//! its folder is changed.

use std::path::Path;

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

pub fn from_jarvis(source: &Path, target: &Path, force: bool) -> Result<String> {
    if !source.is_dir() {
        anyhow::bail!("{} is not a folder", source.display());
    }
    std::fs::create_dir_all(target)?;
    use std::os::unix::fs::PermissionsExt;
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

    let profile_from = source.join("profile.json");
    let profile_to = target.join("profile.json");
    if profile_from.is_file() {
        if profile_to.exists() && !force {
            report.push("profile: already there (use --force to replace it)".into());
        } else {
            std::fs::copy(&profile_from, &profile_to)?;
            std::fs::set_permissions(&profile_to, std::fs::Permissions::from_mode(0o600))?;
            report.push("profile: copied".into());
        }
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
        let report = from_jarvis(python.path(), rust.path(), false).unwrap();
        assert!(report.contains("1 facts"), "{report}");
        assert!(rust.path().join("skills/s1/SKILL.md").is_file());
        let again = from_jarvis(python.path(), rust.path(), false).unwrap();
        assert!(again.contains("already"));
    }
}
