//! The skills Hermes may use: copies you chose, read-only in its container.
//!
//! Your own skills are shared with other tools, and Hermes edits a skill in place when it
//! thinks it can improve it, so Hermes never sees them. Each skill you pick is copied once
//! into `<data>/hermes/skills`, and that folder is mounted read-only.
//!
//! `skills.lock` keeps, for every copy, where it came from, a SHA-256 of all its files and
//! the scripts it holds (a skill may run code: read those before adding it). Updating is
//! manual: `diff` shows what changed at the source, `sync` copies it again.

use std::collections::BTreeMap;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use regex::Regex;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

/// More of them fill the context and blur the choice.
const MAX_SKILLS: usize = 10;
const MAX_BYTES: u64 = 5_000_000;
pub const CONTAINER_DIR: &str = "/opt/skills";
static NAME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Za-z0-9][A-Za-z0-9_.-]{0,63}$").expect("valid pattern"));
const SCRIPT_SUFFIXES: &[&str] = &["py", "sh", "bash", "js", "mjs", "ts", "rb", "pl", "ps1"];

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Every file (and link) under `folder`, sorted by path.
fn tree_files(folder: &Path) -> Vec<PathBuf> {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        let Ok(read) = std::fs::read_dir(dir) else { return };
        for entry in read.flatten() {
            let path = entry.path();
            let Ok(kind) = entry.file_type() else { continue };
            if kind.is_dir() {
                walk(&path, out);
            } else {
                out.push(path);
            }
        }
    }
    let mut out = vec![];
    walk(folder, &mut out);
    out.sort();
    out
}

fn relative(folder: &Path, path: &Path) -> String {
    path.strip_prefix(folder).unwrap_or(path).to_string_lossy().into_owned()
}

fn file_hashes(folder: &Path) -> BTreeMap<String, String> {
    tree_files(folder)
        .iter()
        .map(|p| (relative(folder, p), hex(&Sha256::digest(std::fs::read(p).unwrap_or_default()))))
        .collect()
}

/// One hash of the whole tree: each file's path and content hash, in path order.
pub fn tree_hash(folder: &Path) -> String {
    let mut digest = Sha256::new();
    for path in tree_files(folder) {
        digest.update(relative(folder, &path).as_bytes());
        digest.update([0u8]);
        digest.update(Sha256::digest(std::fs::read(&path).unwrap_or_default()));
    }
    hex(&digest.finalize())
}

/// Files that can run: by suffix, by the executable bit, or by a `#!` line.
pub fn scripts_in(folder: &Path) -> Vec<String> {
    tree_files(folder)
        .iter()
        .filter(|path| {
            let suffix = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase();
            let executable = std::fs::metadata(path).is_ok_and(|m| m.permissions().mode() & 0o111 != 0);
            SCRIPT_SUFFIXES.contains(&suffix.as_str()) || executable || std::fs::read(path).is_ok_and(|b| b.starts_with(b"#!"))
        })
        .map(|p| relative(folder, p))
        .collect()
}

pub fn check_source(source: &Path) -> Result<PathBuf, String> {
    let source = crate::tools::paths::expand(&source.to_string_lossy());
    if !source.exists() {
        return Err(format!("{} does not exist", source.display()));
    }
    // The folder itself may be a link, as in ~/.hermes/skills.
    let source = source.canonicalize().map_err(|e| e.to_string())?;
    if !source.join("SKILL.md").is_file() {
        return Err(format!("{} has no SKILL.md", source.display()));
    }
    let mut total = 0;
    for path in tree_files(&source) {
        let meta = std::fs::symlink_metadata(&path).map_err(|e| e.to_string())?;
        if meta.file_type().is_symlink() {
            // A link could point anywhere on the disk and would be copied with it.
            return Err(format!("{} is a link; copy the skill without it", relative(&source, &path)));
        }
        total += meta.len();
    }
    if total > MAX_BYTES {
        return Err(format!("{} is larger than {} MB", source.display(), MAX_BYTES / 1_000_000));
    }
    Ok(source)
}

fn copy_tree(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)?.flatten() {
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_tree(&entry.path(), &target)?;
        } else {
            std::fs::copy(entry.path(), &target)?;
        }
    }
    Ok(())
}

/// What changed at a skill's source since it was copied.
#[derive(Debug, Default, PartialEq)]
pub struct Change {
    pub added: Vec<String>,
    pub removed: Vec<String>,
    pub changed: Vec<String>,
}

impl Change {
    pub fn is_empty(&self) -> bool {
        self.added.is_empty() && self.removed.is_empty() && self.changed.is_empty()
    }
}

pub struct SkillShelf {
    root: PathBuf,
    folder: PathBuf,
    lock_file: PathBuf,
}

impl SkillShelf {
    pub fn new(root: &Path) -> Self {
        Self { root: root.into(), folder: root.join("skills"), lock_file: root.join("skills.lock") }
    }

    pub fn lock(&self) -> Map<String, Value> {
        std::fs::read_to_string(&self.lock_file)
            .ok()
            .and_then(|t| serde_json::from_str::<Value>(&t).ok())
            .and_then(|v| v.as_object().cloned())
            .unwrap_or_default()
    }

    fn save(&self, lock: &Map<String, Value>) -> Result<(), String> {
        super::private_write(&self.lock_file, &serde_json::to_string_pretty(lock).unwrap_or_default()).map_err(|e| e.to_string())
    }

    pub fn names(&self) -> Vec<String> {
        self.lock().keys().cloned().collect()
    }

    /// The host folder to mount read-only, or None when nothing was chosen.
    pub fn mount(&self) -> Option<PathBuf> {
        (!self.names().is_empty() && self.folder.is_dir()).then(|| self.folder.clone())
    }

    fn copy(&self, source: &Path, name: &str) -> std::io::Result<PathBuf> {
        std::fs::create_dir_all(&self.folder)?;
        let target = self.folder.join(name);
        let tmp = self.folder.join(format!(".{name}.tmp"));
        let _ = std::fs::remove_dir_all(&tmp);
        copy_tree(source, &tmp)?;
        // The container reads it, never writes it.
        let mut paths = vec![tmp.clone()];
        paths.extend(tree_files(&tmp));
        for dir in walk_dirs(&tmp) {
            paths.push(dir);
        }
        for path in paths {
            let meta = std::fs::metadata(&path)?;
            let mode = if meta.is_dir() || meta.permissions().mode() & 0o111 != 0 { 0o755 } else { 0o644 };
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode))?;
        }
        let _ = std::fs::remove_dir_all(&target);
        std::fs::rename(&tmp, &target)?;
        Ok(target)
    }

    pub fn add(&self, source: &Path, name: &str) -> Result<Value, String> {
        let source = check_source(source)?;
        let name = if name.is_empty() { source.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default() } else { name.into() };
        if !NAME.is_match(&name) {
            return Err("name: letters, digits, . _ - (up to 64)".into());
        }
        let mut lock = self.lock();
        if !lock.contains_key(&name) && lock.len() >= MAX_SKILLS {
            return Err(format!("Hermes already has {MAX_SKILLS} skills; remove one first"));
        }
        let target = self.copy(&source, &name).map_err(|e| e.to_string())?;
        let entry = json!({
            "source": source.to_string_lossy(), "sha256": tree_hash(&target), "files": file_hashes(&target),
            "scripts": scripts_in(&target), "added": crate::events::now(),
        });
        lock.insert(name.clone(), entry.clone());
        self.save(&lock)?;
        let mut out = json!({"name": name});
        out.as_object_mut().expect("an object").extend(entry.as_object().cloned().unwrap_or_default());
        Ok(out)
    }

    pub fn remove(&self, name: &str) -> Result<bool, String> {
        let mut lock = self.lock();
        if lock.remove(name).is_none() {
            return Ok(false);
        }
        let _ = std::fs::remove_dir_all(self.folder.join(name));
        self.save(&lock)?;
        Ok(true)
    }

    fn entry(&self, name: &str) -> Result<Value, String> {
        self.lock().get(name).cloned().ok_or_else(|| format!("no skill {name:?} in the lock"))
    }

    pub fn diff(&self, name: &str) -> Result<Change, String> {
        let entry = self.entry(name)?;
        let source = PathBuf::from(entry["source"].as_str().unwrap_or(""));
        let now = if source.is_dir() { file_hashes(&source) } else { BTreeMap::new() };
        let then: BTreeMap<String, String> = serde_json::from_value(entry["files"].clone()).unwrap_or_default();
        Ok(Change {
            added: now.keys().filter(|k| !then.contains_key(*k)).cloned().collect(),
            removed: then.keys().filter(|k| !now.contains_key(*k)).cloned().collect(),
            changed: now.iter().filter(|(k, v)| then.get(*k).is_some_and(|old| old != *v)).map(|(k, _)| k.clone()).collect(),
        })
    }

    pub fn sync(&self, name: &str) -> Result<Value, String> {
        let entry = self.entry(name)?;
        self.add(Path::new(entry["source"].as_str().unwrap_or("")), name)
    }

    /// Copies that no longer match their lock entry (changed, or gone).
    pub fn verify(&self) -> Vec<String> {
        self.lock()
            .iter()
            .filter(|(name, entry)| {
                let copy = self.folder.join(name);
                !copy.is_dir() || entry["sha256"].as_str() != Some(tree_hash(&copy).as_str())
            })
            .map(|(name, _)| name.clone())
            .collect()
    }

    pub fn root(&self) -> &Path {
        &self.root
    }
}

fn walk_dirs(folder: &Path) -> Vec<PathBuf> {
    let mut out = vec![];
    if let Ok(read) = std::fs::read_dir(folder) {
        for entry in read.flatten() {
            if entry.file_type().is_ok_and(|t| t.is_dir()) {
                out.push(entry.path());
                out.extend(walk_dirs(&entry.path()));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_skill_is_copied_locked_and_checked() {
        let home = tempfile::tempdir().unwrap();
        let source = home.path().join("notes-skill");
        std::fs::create_dir_all(source.join("bin")).unwrap();
        std::fs::write(source.join("SKILL.md"), "# notes\n").unwrap();
        std::fs::write(source.join("bin/run"), "#!/bin/sh\necho hi\n").unwrap();
        let shelf = SkillShelf::new(&home.path().join("hermes"));
        assert!(shelf.mount().is_none());
        let added = shelf.add(&source, "").unwrap();
        assert_eq!(added["name"], "notes-skill");
        assert_eq!(added["scripts"], json!(["bin/run"]));
        assert!(shelf.mount().is_some() && shelf.verify().is_empty());
        let copy = shelf.mount().unwrap().join("notes-skill/SKILL.md");
        assert_eq!(std::fs::metadata(&copy).unwrap().permissions().mode() & 0o777, 0o644);

        std::fs::write(source.join("SKILL.md"), "# notes, changed\n").unwrap();
        std::fs::write(source.join("extra.md"), "x").unwrap();
        let change = shelf.diff("notes-skill").unwrap();
        assert_eq!((change.added, change.changed), (vec!["extra.md".to_string()], vec!["SKILL.md".to_string()]));
        shelf.sync("notes-skill").unwrap();
        assert!(shelf.diff("notes-skill").unwrap().is_empty());

        std::fs::write(copy.parent().unwrap().join("SKILL.md"), "tampered").ok();
        assert_eq!(shelf.verify(), ["notes-skill"]);
        assert!(shelf.remove("notes-skill").unwrap());
        assert!(shelf.mount().is_none());
        assert!(shelf.add(home.path(), "x").unwrap_err().contains("no SKILL.md"));
    }
}
