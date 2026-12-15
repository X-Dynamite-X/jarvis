//! What fills the disk, and making room: `disk_report` (reads only) and `disk_clean`.
//!
//! Only a fixed list of things is ever removed: the trash, and caches their programs build
//! again by themselves. Downloaded models, documents and unknown folders are only reported.

use std::collections::BinaryHeap;
use std::cmp::Reverse;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use super::paths::resolve_path;
use super::system::disk_space;
use super::{arg_i64, arg_str, schema, Registry, Tool};
use crate::permissions::Risk;

/// What `disk_clean` may empty: name, folders under home, what it is.
const CLEANABLE: &[(&str, &[&str], &str)] = &[
    ("trash", &[".local/share/Trash/files", ".local/share/Trash/info", ".local/share/Trash/expunged"], "the trash (gone for good)"),
    ("thumbnails", &[".cache/thumbnails"], "picture previews of the file manager"),
    ("pip", &[".cache/pip"], "Python packages already installed"),
    ("uv", &[".cache/uv"], "uv's package cache"),
    ("npm", &[".npm/_cacache"], "npm's package cache"),
    ("yarn", &[".cache/yarn"], "yarn's package cache"),
    ("go", &[".cache/go-build"], "Go's build cache"),
    ("cargo", &[".cargo/registry/cache", ".cargo/registry/src"], "Rust crates (downloaded again when needed)"),
    ("composer", &[".cache/composer"], "Composer's package cache"),
];
/// Folders whose size is worth knowing, but which are never removed from here.
const BUILD_FOLDERS: &[&str] = &["target", "node_modules", ".venv", "venv"];

pub fn human(bytes: u64) -> String {
    let units = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < units.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 { format!("{bytes} B") } else { format!("{value:.1} {}", units[unit]) }
}

/// The disk space of everything under `path` (links are not followed).
fn size(path: &Path) -> u64 {
    let Ok(meta) = path.symlink_metadata() else { return 0 };
    if !meta.is_dir() {
        return meta.blocks() * 512;
    }
    std::fs::read_dir(path).into_iter().flatten().flatten().map(|e| size(&e.path())).sum::<u64>() + meta.blocks() * 512
}

struct Survey {
    largest: BinaryHeap<Reverse<(u64, PathBuf)>>,
    builds: Vec<(u64, PathBuf)>,
    limit: usize,
    device: u64,
}

impl Survey {
    /// Adds what is under `folder`, staying on its disk.
    fn walk(&mut self, folder: &Path) {
        for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
            let path = entry.path();
            let Ok(meta) = path.symlink_metadata() else { continue };
            if meta.dev() != self.device {
                continue;
            }
            if meta.is_dir() {
                if BUILD_FOLDERS.contains(&entry.file_name().to_string_lossy().as_ref()) {
                    self.builds.push((size(&path), path));
                } else {
                    self.walk(&path);
                }
            } else if meta.is_file() {
                self.largest.push(Reverse((meta.blocks() * 512, path)));
                if self.largest.len() > self.limit {
                    self.largest.pop();
                }
            }
        }
    }
}

fn caches(home: &Path) -> Vec<(u64, &'static str, &'static str)> {
    let mut found: Vec<_> = CLEANABLE
        .iter()
        .map(|(name, folders, what)| (folders.iter().map(|f| size(&home.join(f))).sum(), *name, *what))
        .filter(|(bytes, ..)| *bytes > 1024 * 1024)
        .collect();
    found.sort_by_key(|(bytes, ..)| Reverse(*bytes));
    found
}

fn report(home: &Path, folder: &Path, limit: usize) -> Result<String, String> {
    let device = folder.metadata().map_err(|e| e.to_string())?.dev();
    let mut survey = Survey { largest: BinaryHeap::new(), builds: vec![], limit, device };
    survey.walk(folder);
    let mut lines = vec![];
    if let Some(disk) = disk_space(folder) {
        lines.push(format!("disk: {} free of {}", human(disk.available), human(disk.total)));
    }
    lines.push(format!("\nlargest files under {}:", folder.display()));
    let mut largest: Vec<(u64, PathBuf)> = survey.largest.into_iter().map(|Reverse(x)| x).collect();
    largest.sort_by_key(|(bytes, _)| Reverse(*bytes));
    lines.extend(largest.iter().map(|(bytes, path)| format!("- {}  {}", human(*bytes), path.display())));
    survey.builds.sort_by_key(|(bytes, _)| Reverse(*bytes));
    survey.builds.retain(|(bytes, _)| *bytes > 100 * 1024 * 1024);
    if !survey.builds.is_empty() {
        lines.push("\nbuild folders (their projects can make them again; not removed by disk_clean):".into());
        lines.extend(survey.builds.iter().take(limit).map(|(bytes, path)| format!("- {}  {}", human(*bytes), path.display())));
    }
    let caches = caches(home);
    if !caches.is_empty() {
        lines.push("\ndisk_clean can empty:".into());
        lines.extend(caches.iter().map(|(bytes, name, what)| format!("- {name}: {} — {what}", human(*bytes))));
    }
    Ok(lines.join("\n"))
}

fn wanted(args: &Value) -> Vec<String> {
    args["what"].as_array().into_iter().flatten().filter_map(|w| w.as_str()).map(str::to_lowercase).collect()
}

/// Empty a folder but keep it. A folder that is a link is left alone: it points elsewhere.
fn empty(folder: &Path) -> Vec<String> {
    if !folder.symlink_metadata().is_ok_and(|m| m.is_dir()) {
        return vec![];
    }
    let mut errors = vec![];
    for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let path = entry.path();
        let is_dir = path.symlink_metadata().is_ok_and(|m| m.is_dir());
        if let Err(e) = if is_dir { std::fs::remove_dir_all(&path) } else { std::fs::remove_file(&path) } {
            errors.push(format!("{}: {e}", path.display()));
        }
    }
    errors
}

fn clean(home: &Path, names: &[String]) -> Result<String, String> {
    if names.is_empty() {
        return Err("say what to empty (see disk_report)".into());
    }
    let mut lines = vec![];
    let chosen: Vec<_> = names
        .iter()
        .map(|n| CLEANABLE.iter().find(|(name, ..)| name == n).ok_or_else(|| format!("{n:?} is not something disk_clean empties")))
        .collect::<Result<_, _>>()?;
    for (name, folders, _) in chosen {
        let total = |_: ()| folders.iter().map(|f| size(&home.join(f))).sum::<u64>();
        let before = total(());
        let errors: Vec<String> = folders.iter().flat_map(|f| empty(&home.join(f))).collect();
        lines.push(format!("{name}: freed {}", human(before.saturating_sub(total(())))));
        if let Some(first) = errors.first() {
            lines.push(format!("  {} item(s) could not be removed, e.g. {first}", errors.len()));
        }
    }
    Ok(lines.join("\n"))
}

pub fn register(registry: &mut Registry) {
    registry.add(
        Tool::new("disk_report", "What fills the disk: free space, the largest files under a folder (default: home), big build \
            folders, and the caches and trash disk_clean can empty. Changes nothing.",
            schema(json!({"folder": {"type": "string"}, "limit": {"type": "integer", "default": 15}}), &[]),
            Risk::Read,
            |a| async move {
                let home = dirs::home_dir().ok_or("no home folder")?;
                let folder = match arg_str(&a, "folder").trim() { "" => home.clone(), f => resolve_path(f, true)? };
                let limit = arg_i64(&a, "limit", 15).clamp(1, 50) as usize;
                tokio::task::spawn_blocking(move || report(&home, &folder, limit)).await.map_err(|e| e.to_string())?
            })
            .tags(&["file"]),
    );
    let names: Vec<&str> = CLEANABLE.iter().map(|(name, ..)| *name).collect();
    registry.add(
        Tool::new("disk_clean", "Make room on the disk: empty the trash and/or caches that programs build again. Run disk_report \
            first and tell the user what will go. It cannot be undone.",
            schema(json!({"what": {"type": "array", "items": {"type": "string", "enum": names}}}), &["what"]),
            Risk::Dangerous,
            |a| async move {
                let home = dirs::home_dir().ok_or("no home folder")?;
                tokio::task::spawn_blocking(move || clean(&home, &wanted(&a))).await.map_err(|e| e.to_string())?
            })
            .with_summary(|a| format!("حذف نهائي لمحتوى: {}", wanted(a).join("، ")))
            .tags(&["file"]),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_and_empties_only_the_list() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        for folder in [".local/share/Trash/files/old", ".cache/pip", ".cache/huggingface", "outside"] {
            std::fs::create_dir_all(home.join(folder)).unwrap();
        }
        std::fs::write(home.join(".local/share/Trash/files/old/a"), vec![1u8; 2 << 20]).unwrap();
        std::fs::write(home.join(".cache/huggingface/model"), vec![1u8; 3 << 20]).unwrap();
        std::fs::write(home.join("outside/keep"), "x").unwrap();
        // A cache that is a link points at something else of the user's.
        std::os::unix::fs::symlink(home.join("outside"), home.join(".cache/thumbnails")).unwrap();

        let text = report(home, home, 2).unwrap();
        assert!(text.contains("huggingface/model") && text.contains("trash: 2.0 MB"), "{text}");
        assert!(clean(home, &["huggingface".into()]).is_err());
        assert!(clean(home, &[]).is_err());
        let done = clean(home, &["trash".into(), "thumbnails".into()]).unwrap();
        assert!(done.contains("trash: freed 2.0 MB"), "{done}");
        assert!(home.join(".local/share/Trash/files").is_dir());
        assert!(home.join("outside/keep").is_file() && home.join(".cache/huggingface/model").is_file());
    }
}
