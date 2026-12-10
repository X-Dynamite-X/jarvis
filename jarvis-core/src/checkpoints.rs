//! Save points before Jarvis changes files, and "undo the last change".
//!
//! Before a tool writes, deletes, moves or runs a changing command, the files it can touch
//! are copied into `<data>/checkpoints` (0700): content-addressed blobs plus a manifest per
//! save point. After the tool finishes, the new state is recorded too, so an undo knows
//! what *Jarvis* changed and what *you* changed later.
//!
//! Undo:
//! - shows the difference first (`preview`);
//! - puts every file back as it was, moves files the change created to the trash, and
//!   re-creates deleted ones;
//! - if you edited a file after Jarvis did, your version is kept first, in a new save
//!   point: nothing is lost, and the undo itself can be undone.
//!
//! Limits: files over 5 MB, `.git`, `node_modules`, caches and secret files are not
//! copied; a folder snapshot stops at 2 000 files / 50 MB; save points older than 30 days
//! or beyond the newest 60 are removed. Nothing is recorded in incognito mode. The folder
//! has the Python version's layout, so either version undoes the other's changes.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::permissions::Risk;
use crate::tools::files::{plan_batch, trash};
use crate::tools::paths::{is_sensitive_path, resolve_path};
use crate::tools::{arg_bool, arg_i64, arg_str, Assessment, Registry, Tool};

const DIR_NAME: &str = "checkpoints";
const MAX_FILE: u64 = 5 * 1024 * 1024;
const MAX_DIR_FILES: usize = 2000;
const MAX_DIR_BYTES: u64 = 50 * 1024 * 1024;
const KEEP: usize = 60;
const MAX_AGE_S: f64 = 30.0 * 86400.0;
const SKIP_DIRS: [&str; 12] = [
    ".git", "node_modules", "__pycache__", ".venv", "venv", ".cache", ".mypy_cache",
    ".pytest_cache", ".ruff_cache", "dist", "build", ".tox",
];
/// One save point per folder per minute (about one per conversation turn).
const DEDUPE: Duration = Duration::from_secs(60);

fn sha_of(path: &Path) -> std::io::Result<String> {
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    std::io::copy(&mut file, &mut hasher)?;
    Ok(hasher.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

fn private(path: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode));
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Checkpoint {
    pub id: String,
    pub created: f64,
    pub tool: String,
    pub reason: String,
    pub roots: Vec<String>,
    /// path → sha ("" = did not exist), before and after the change.
    pub before: BTreeMap<String, String>,
    pub after: BTreeMap<String, String>,
    pub skipped: Vec<String>,
    pub sealed: bool,
}

/// What an undo does to one file.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Change {
    pub path: String,
    /// "delete" | "restore" | "recreate"
    pub action: &'static str,
    pub edited_since: bool,
}

pub struct CheckpointStore {
    root: PathBuf,
    incognito: Arc<AtomicBool>,
    /// folder → when it was saved
    recent: Mutex<HashMap<String, Instant>>,
    /// Where files an undo removes go (the desktop trash).
    discard: fn(&Path) -> Result<PathBuf, String>,
}

impl CheckpointStore {
    pub fn new(data: &Path, incognito: Arc<AtomicBool>) -> Self {
        Self { root: data.join(DIR_NAME), incognito, recent: Mutex::default(), discard: trash }
    }

    // -- storage --------------------------------------------------------------------

    fn ensure(&self) -> std::io::Result<()> {
        for folder in [self.root.clone(), self.root.join("objects"), self.root.join("points")] {
            std::fs::create_dir_all(&folder)?;
            private(&folder, 0o700);
        }
        Ok(())
    }

    fn blob(&self, sha: &str) -> PathBuf {
        self.root.join("objects").join(&sha[..2.min(sha.len())]).join(sha)
    }

    fn store(&self, path: &Path) -> std::io::Result<String> {
        let sha = sha_of(path)?;
        let blob = self.blob(&sha);
        if !blob.exists() {
            std::fs::create_dir_all(blob.parent().unwrap_or(&self.root))?;
            let tmp = blob.with_extension("tmp");
            std::fs::copy(path, &tmp)?;
            private(&tmp, 0o600);
            std::fs::rename(&tmp, &blob)?;
        }
        Ok(sha)
    }

    fn save(&self, point: &Checkpoint) -> std::io::Result<()> {
        let path = self.root.join("points").join(format!("{}.json", point.id));
        std::fs::write(&path, serde_json::to_string(point).unwrap_or_default())?;
        private(&path, 0o600);
        Ok(())
    }

    pub fn get(&self, id: &str) -> Option<Checkpoint> {
        if id.contains('/') || id.contains("..") {
            return None;
        }
        let text = std::fs::read_to_string(self.root.join("points").join(format!("{id}.json"))).ok()?;
        serde_json::from_str(&text).ok()
    }

    /// The newest save points first.
    pub fn list(&self, limit: usize) -> Vec<Checkpoint> {
        let Ok(entries) = std::fs::read_dir(self.root.join("points")) else { return vec![] };
        let mut points: Vec<Checkpoint> = entries
            .flatten()
            .filter_map(|e| {
                let name = e.file_name().to_string_lossy().to_string();
                self.get(name.strip_suffix(".json")?)
            })
            .collect();
        points.sort_by(|a, b| b.created.total_cmp(&a.created));
        points.truncate(limit);
        points
    }

    // -- capture ----------------------------------------------------------------------

    /// Record every file under `target` (a file or a folder) into `files`.
    fn walk(&self, target: &Path, files: &mut BTreeMap<String, String>, skipped: &mut Vec<String>) {
        if !target.exists() {
            files.insert(target.display().to_string(), String::new());
            return;
        }
        if target.is_file() {
            self.take(target, files, skipped);
            return;
        }
        let (mut count, mut total) = (0usize, 0u64);
        let mut stack = vec![target.to_path_buf()];
        while let Some(folder) = stack.pop() {
            let Ok(entries) = std::fs::read_dir(&folder) else { continue };
            let mut entries: Vec<_> = entries.flatten().collect();
            entries.sort_by_key(|e| e.file_name());
            let mut subfolders = Vec::new();
            for entry in entries {
                let path = entry.path();
                let Ok(meta) = std::fs::symlink_metadata(&path) else { continue };
                if meta.is_dir() {
                    if !SKIP_DIRS.contains(&entry.file_name().to_string_lossy().as_ref()) {
                        subfolders.push(path);
                    }
                    continue;
                }
                if !meta.is_file() {
                    continue; // links and devices stay out
                }
                count += 1;
                total += meta.len();
                if count > MAX_DIR_FILES || total > MAX_DIR_BYTES {
                    skipped.push(format!("{}: too large, only part was saved", target.display()));
                    return;
                }
                self.take(&path, files, skipped);
            }
            stack.extend(subfolders.into_iter().rev());
        }
    }

    fn take(&self, path: &Path, files: &mut BTreeMap<String, String>, skipped: &mut Vec<String>) {
        let size = std::fs::metadata(path).map(|m| m.len());
        let stored = match size {
            Ok(size) if size <= MAX_FILE && !is_sensitive_path(path) => self.store(path).ok(),
            _ => None,
        };
        match stored {
            Some(sha) => {
                files.insert(path.display().to_string(), sha);
            }
            None => skipped.push(path.display().to_string()),
        }
    }

    /// Save what `targets` hold now. None when nothing should be recorded.
    pub fn before(&self, tool: &str, targets: &[PathBuf], reason: &str) -> Option<Checkpoint> {
        if self.incognito.load(Ordering::Relaxed) || targets.is_empty() {
            return None;
        }
        let folders: Vec<&PathBuf> = targets.iter().filter(|t| t.is_dir()).collect();
        {
            let recent = self.recent.lock().unwrap();
            let fresh = folders
                .iter()
                .filter(|f| recent.get(&f.display().to_string()).is_some_and(|at| at.elapsed() < DEDUPE))
                .count();
            if !folders.is_empty() && fresh == folders.len() && folders.len() == targets.len() {
                return None; // these folders were saved a moment ago (same turn)
            }
        }
        self.ensure().ok()?;
        let id = format!(
            "{}-{}",
            chrono::Local::now().format("%Y%m%d-%H%M%S"),
            &uuid::Uuid::new_v4().simple().to_string()[..6]
        );
        let mut point = Checkpoint {
            id,
            created: crate::events::now(),
            tool: tool.into(),
            reason: reason.chars().take(300).collect(),
            roots: targets.iter().map(|t| t.display().to_string()).collect(),
            ..Default::default()
        };
        let (mut before, mut skipped) = (BTreeMap::new(), Vec::new());
        for target in targets {
            self.walk(target, &mut before, &mut skipped);
        }
        (point.before, point.skipped) = (before, skipped);
        let mut recent = self.recent.lock().unwrap();
        for folder in folders {
            recent.insert(folder.display().to_string(), Instant::now());
        }
        drop(recent);
        self.save(&point).ok()?;
        self.prune();
        Some(point)
    }

    /// Record the state the tool left, so later manual edits can be told apart.
    pub fn after(&self, mut point: Checkpoint) {
        let mut files = BTreeMap::new();
        for root in &point.roots {
            self.walk(Path::new(root), &mut files, &mut vec![]);
        }
        for path in point.before.keys() {
            if !files.contains_key(path) && !Path::new(path).exists() {
                files.insert(path.clone(), String::new()); // deleted by the change
            }
        }
        point.after = files;
        point.sealed = true;
        let _ = self.save(&point);
    }

    // -- undo -------------------------------------------------------------------------

    fn now_sha(path: &str) -> String {
        let path = Path::new(path);
        if path.is_file() { sha_of(path).unwrap_or_default() } else { String::new() }
    }

    /// What an undo would do, file by file.
    pub fn changes(&self, point: &Checkpoint) -> Vec<Change> {
        let partial: Vec<&str> = point
            .skipped
            .iter()
            .filter(|s| s.contains("too large"))
            .map(|s| s.split(':').next().unwrap_or_default())
            .collect();
        let paths: BTreeSet<&String> = point.before.keys().chain(point.after.keys()).collect();
        let mut out = Vec::new();
        for path in paths {
            let was = match point.before.get(path) {
                Some(was) => was.clone(),
                // Not in the save point: made by the change, unless the folder was only
                // partly saved or the file was left out; then it is not ours to remove.
                None if point.skipped.contains(path) || partial.iter().any(|root| path.starts_with(root)) => continue,
                None => String::new(),
            };
            let now = Self::now_sha(path);
            if now == was {
                continue;
            }
            let left = point.after.get(path).cloned().unwrap_or_else(|| now.clone());
            let action = if was.is_empty() { "delete" } else if now.is_empty() { "recreate" } else { "restore" };
            out.push(Change { path: path.clone(), action, edited_since: point.sealed && now != left });
        }
        out
    }

    pub fn preview(&self, point: &Checkpoint, max_lines: usize) -> String {
        let mut lines = Vec::new();
        for change in self.changes(point) {
            let note = if change.edited_since { " (you edited it after Jarvis; your version is kept)" } else { "" };
            lines.push(format!("{}: {}{note}", change.action, change.path));
            let was = point.before.get(&change.path).cloned().unwrap_or_default();
            if change.action != "restore" || was.is_empty() {
                continue;
            }
            let (Ok(old), Ok(new)) = (std::fs::read_to_string(self.blob(&was)), std::fs::read_to_string(&change.path)) else {
                continue;
            };
            let diff = similar::TextDiff::from_lines(&new, &old);
            let text = diff.unified_diff().context_radius(1).to_string();
            lines.extend(text.lines().take(18).map(str::to_string));
        }
        if lines.is_empty() {
            return "nothing to undo: the files are already as they were".into();
        }
        lines.truncate(max_lines);
        lines.join("\n")
    }

    pub fn undo(&self, point: &Checkpoint) -> String {
        let changes = self.changes(point);
        if changes.is_empty() {
            return "nothing to undo".into();
        }
        // Keep the present state (with any edits of yours) first: the undo can be undone.
        let paths: Vec<PathBuf> = changes.iter().map(|c| PathBuf::from(&c.path)).collect();
        let keep = self.before("undo", &paths, &format!("before undo {}", point.id));
        let kept_id = keep.as_ref().map(|k| k.id.clone());
        if let Some(keep) = keep {
            self.after(keep);
        }
        let mut done = Vec::new();
        for change in &changes {
            let path = Path::new(&change.path);
            let was = point.before.get(&change.path).cloned().unwrap_or_default();
            if was.is_empty() {
                if path.exists() {
                    if let Err(e) = (self.discard)(path) {
                        done.push(format!("could not remove {}: {e}", path.display()));
                        continue;
                    }
                }
                done.push(format!("removed {}", path.display()));
                continue;
            }
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            let tmp = path.with_file_name(format!(".{name}.jarvis-undo"));
            let put_back = path
                .parent()
                .map_or(Ok(()), std::fs::create_dir_all)
                .and_then(|()| std::fs::copy(self.blob(&was), &tmp))
                .and_then(|_| std::fs::rename(&tmp, path));
            match put_back {
                Ok(()) => done.push(format!("{}d {}", change.action, path.display())),
                Err(e) => done.push(format!("could not put back {}: {e}", path.display())),
            }
        }
        let kept = kept_id.map_or(String::new(), |id| format!(" (the state before this undo is save point {id})"));
        format!("{}\nundone {}{kept}", done.join("\n"), point.id)
    }

    // -- housekeeping -------------------------------------------------------------------

    pub fn prune(&self) {
        let cutoff = crate::events::now() - MAX_AGE_S;
        for (index, point) in self.list(10_000).iter().enumerate() {
            if index >= KEEP || point.created < cutoff {
                let _ = std::fs::remove_file(self.root.join("points").join(format!("{}.json", point.id)));
            }
        }
        let used: BTreeSet<String> =
            self.list(10_000).into_iter().flat_map(|p| p.before.into_values().chain(p.after.into_values())).collect();
        let Ok(groups) = std::fs::read_dir(self.root.join("objects")) else { return };
        for group in groups.flatten() {
            for blob in std::fs::read_dir(group.path()).into_iter().flatten().flatten() {
                let name = blob.file_name().to_string_lossy().to_string();
                let old = blob.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok());
                if !used.contains(&name) && old.is_some_and(|age| age > Duration::from_secs(3600)) {
                    let _ = std::fs::remove_file(blob.path());
                }
            }
        }
    }
}

/// The files or folders a call may change (empty = nothing to save).
pub fn targets_for(name: &str, arguments: &Value, risk: Risk) -> Vec<PathBuf> {
    match name {
        "write_file" | "delete_file" => return resolve_path(&arg_str(arguments, "path"), false).into_iter().collect(),
        "files_batch" => {
            let Ok(plan) = plan_batch(&arguments["operations"]) else { return vec![] };
            let found: BTreeSet<PathBuf> =
                plan.into_iter().flat_map(|step| std::iter::once(step.path).chain(step.dest)).collect();
            return found.into_iter().collect();
        }
        _ => {}
    }
    if !matches!(risk, Risk::Write | Risk::Dangerous) {
        return vec![];
    }
    // Commands and coding agents: the folder they work in, when one is given.
    let home = dirs::home_dir().unwrap_or_default();
    for key in ["cwd", "workdir", "directory", "project"] {
        let value = arg_str(arguments, key);
        if value.trim().is_empty() || !arguments[key].is_string() {
            continue;
        }
        let folder = crate::tools::paths::expand(value.trim());
        if folder.is_dir() && folder != home && folder != Path::new("/") {
            return vec![folder.canonicalize().unwrap_or(folder)];
        }
    }
    vec![]
}

pub fn register(store: &Arc<CheckpointStore>, registry: &mut Registry) {
    let lister = store.clone();
    registry.add(
        Tool::new("list_checkpoints",
            "List the save points Jarvis made before changing files (newest first). نقاط الحفظ قبل تعديل الملفات.",
            json!({"type": "object", "properties": {"limit": {"type": "integer"}}}),
            Risk::Read,
            move |a| {
                let store = lister.clone();
                async move {
                    let points = store.list(arg_i64(&a, "limit", 10).clamp(1, 30) as usize);
                    if points.is_empty() {
                        return Ok("no save points yet".to_string());
                    }
                    Ok(points
                        .iter()
                        .map(|p| {
                            let roots: String = p.roots.join(", ").chars().take(120).collect();
                            let reason: String = p.reason.chars().take(80).collect();
                            format!("{}  {}  {roots}  — {reason}", p.id, p.tool)
                        })
                        .collect::<Vec<_>>()
                        .join("\n"))
                }
            })
            .tags(&["file"])
            .private(),
    );
    let undoer = store.clone();
    registry.add(
        Tool::new("undo_last_change",
            "Undo the last change Jarvis made to files (رجّع آخر تعديل). First call without apply to \
             show what would change; then apply=true. Files you edited afterwards are kept in a new \
             save point, so nothing is lost.",
            json!({"type": "object", "properties": {
                "checkpoint": {"type": "string", "description": "id; default: the last"},
                "apply": {"type": "boolean", "description": "true = really undo"},
            }}),
            Risk::Write,
            move |a| {
                let store = undoer.clone();
                async move {
                    tokio::task::spawn_blocking(move || {
                        let wanted = arg_str(&a, "checkpoint").trim().to_string();
                        let point = if wanted.is_empty() {
                            store.list(20).into_iter().find(|p| p.tool != "undo" && !store.changes(p).is_empty())
                        } else {
                            store.get(&wanted)
                        };
                        let Some(point) = point else { return "nothing to undo".to_string() };
                        if !arg_bool(&a, "apply", false) {
                            return format!(
                                "save point {} ({}):\n{}\n\nCall again with apply=true to undo it.",
                                point.id, point.tool, store.preview(&point, 80)
                            );
                        }
                        store.undo(&point)
                    })
                    .await
                    .map_err(|e| e.to_string())
                }
            })
            .with_assess(|a| Assessment::of(if arg_bool(a, "apply", false) { Risk::Write } else { Risk::Read }))
            .with_summary(|_| "التراجع عن آخر تعديل على الملفات".into())
            .tags(&["file"])
            .private(),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn undo_puts_back_and_keeps_later_edits() {
        let dir = tempfile::tempdir().unwrap();
        let work = dir.path().join("work");
        std::fs::create_dir_all(work.join("node_modules")).unwrap();
        std::fs::write(work.join("a.txt"), "one\ntwo\nthree\n").unwrap();
        std::fs::write(work.join("gone.txt"), "keep me").unwrap();
        std::fs::write(work.join("node_modules/x.js"), "skip").unwrap();
        let mut store = CheckpointStore::new(&dir.path().join("data"), Arc::default());
        // Not the real desktop trash.
        store.discard = |path| std::fs::remove_file(path).map(|()| path.to_path_buf()).map_err(|e| e.to_string());
        let point = store.before("run_shell", std::slice::from_ref(&work), "edit").unwrap();
        assert!(!point.before.keys().any(|p| p.contains("node_modules")));
        // The "tool" changes a file, deletes one and creates one.
        std::fs::write(work.join("a.txt"), "one\nTWO\nthree\n").unwrap();
        std::fs::remove_file(work.join("gone.txt")).unwrap();
        std::fs::write(work.join("new.txt"), "fresh").unwrap();
        store.after(point.clone());
        // A second call in the same minute on the same folder makes no new save point.
        assert!(store.before("run_shell", std::slice::from_ref(&work), "again").is_none());
        let point = store.get(&point.id).unwrap();
        let actions: Vec<(&str, bool)> = store.changes(&point).iter().map(|c| (c.action, c.edited_since)).collect();
        assert_eq!(actions, [("restore", false), ("recreate", false), ("delete", false)]);
        assert!(store.preview(&point, 80).contains("-TWO\n+two"));
        let out = store.undo(&point);
        assert!(out.contains("undone"), "{out}");
        assert_eq!(std::fs::read_to_string(work.join("a.txt")).unwrap(), "one\ntwo\nthree\n");
        assert_eq!(std::fs::read_to_string(work.join("gone.txt")).unwrap(), "keep me");
        assert!(!work.join("new.txt").exists());
        assert!(store.list(10).iter().any(|p| p.tool == "undo"));
    }

    #[test]
    fn nothing_in_incognito() {
        let dir = tempfile::tempdir().unwrap();
        let store = CheckpointStore::new(dir.path(), Arc::new(AtomicBool::new(true)));
        assert!(store.before("write_file", &[dir.path().join("x")], "").is_none());
    }
}
