//! File tools inside the allowed folders: read, write, list, find, search, delete (to the
//! trash) and `files_batch` (several creates/copies/moves that never overwrite).

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{json, Value};

use super::exec::{run, which};
use super::paths::{is_new_document, is_sensitive_path, resolve_path};
use super::{arg_bool, arg_i64, arg_str, Assessment, Registry, Tool};
use crate::permissions::Risk;

pub const MAX_READ: usize = 40_000;
const MAX_WRITE: usize = 400_000;
const MAX_BATCH: usize = 100;

fn shorten(text: &str, limit: usize) -> String {
    let count = text.chars().count();
    if count <= limit {
        return text.to_string();
    }
    let mut out: String = text.chars().take(limit).collect();
    out.push_str(&format!("\n… truncated ({} more characters)", count - limit));
    out
}

pub fn read_risk(args: &Value) -> Assessment {
    let raw = arg_str(args, "path");
    if !raw.trim().is_empty() && is_sensitive_path(&super::paths::expand(raw.trim())) {
        Assessment { risk: Risk::Dangerous, reason: "ملف قد يحتوي أسرارًا".into(), blocked: false }
    } else {
        Assessment::of(Risk::Read)
    }
}

pub fn write_risk(args: &Value) -> Assessment {
    let raw = arg_str(args, "path");
    let path = super::paths::expand(raw.trim());
    if !raw.trim().is_empty() && is_new_document(&path) {
        return Assessment::of(Risk::WriteNew);
    }
    if !raw.trim().is_empty() && is_sensitive_path(&path) {
        return Assessment::of(Risk::Dangerous);
    }
    Assessment::of(Risk::Write)
}

async fn read_file(args: Value) -> Result<String, String> {
    let path = resolve_path(&arg_str(&args, "path"), true)?;
    if !path.is_file() {
        return Ok(format!("{} is not a file", path.display()));
    }
    let bytes = tokio::fs::read(&path).await.map_err(|e| e.to_string())?;
    Ok(shorten(&String::from_utf8_lossy(&bytes), MAX_READ))
}

async fn write_file(args: Value) -> Result<String, String> {
    let path = resolve_path(&arg_str(&args, "path"), false)?;
    let content = arg_str(&args, "content");
    if content.chars().count() > MAX_WRITE {
        return Ok(format!("content too large (max {MAX_WRITE} characters)"));
    }
    let append = arg_str(&args, "mode").to_lowercase() == "append";
    if let Some(parent) = path.parent() {
        tokio::fs::create_dir_all(parent).await.map_err(|e| e.to_string())?;
    }
    if append {
        use tokio::io::AsyncWriteExt;
        let mut file = tokio::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .await
            .map_err(|e| e.to_string())?;
        file.write_all(content.as_bytes()).await.map_err(|e| e.to_string())?;
    } else {
        tokio::fs::write(&path, &content).await.map_err(|e| e.to_string())?;
    }
    let action = if append { "appended to" } else { "wrote" };
    Ok(format!("{action} {} ({} characters)", path.display(), content.chars().count()))
}

async fn list_dir(args: Value) -> Result<String, String> {
    let raw = arg_str(&args, "path");
    let path = resolve_path(if raw.trim().is_empty() { "~" } else { &raw }, true)?;
    if !path.is_dir() {
        return Ok(format!("{} is not a directory", path.display()));
    }
    let limit = arg_i64(&args, "limit", 80).clamp(1, 300) as usize;
    let hidden = arg_bool(&args, "hidden", false);
    let mut entries: Vec<(bool, String, Option<u64>)> = std::fs::read_dir(&path)
        .map_err(|e| e.to_string())?
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().to_string();
            if name.starts_with('.') && !hidden {
                return None;
            }
            let meta = e.metadata().ok();
            let is_file = meta.as_ref().is_some_and(|m| m.is_file());
            Some((is_file, name, meta.filter(|m| m.is_file()).map(|m| m.len())))
        })
        .collect();
    entries.sort_by_key(|(is_file, name, _)| (*is_file, name.to_lowercase()));
    let mut lines = vec![];
    for (is_file, name, size) in entries {
        lines.push(match (is_file, size) {
            (false, _) => format!("{name}/"),
            (true, Some(size)) => format!("{name} ({size} B)"),
            (true, None) => name,
        });
        if lines.len() >= limit {
            lines.push("…".into());
            break;
        }
    }
    Ok(if lines.is_empty() { "(empty directory)".into() } else { lines.join("\n") })
}

/// Files and folders under `root`, hidden ones skipped, breadth-first, at most `cap`.
fn walk(root: &Path, cap: usize) -> Vec<PathBuf> {
    let mut out = vec![];
    let mut queue = std::collections::VecDeque::from([root.to_path_buf()]);
    while let Some(dir) = queue.pop_front() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        let mut entries: Vec<_> = entries.flatten().collect();
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            if entry.file_name().to_string_lossy().starts_with('.') {
                continue;
            }
            let path = entry.path();
            let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
            out.push(path.clone());
            if out.len() >= cap {
                return out;
            }
            if is_dir {
                queue.push_back(path);
            }
        }
    }
    out
}

async fn find_files(args: Value) -> Result<String, String> {
    let raw = arg_str(&args, "path");
    let root = resolve_path(if raw.trim().is_empty() { "~" } else { &raw }, true)?;
    let pattern = match arg_str(&args, "pattern").trim() {
        "" => "*".to_string(),
        p => p.to_lowercase(),
    };
    let limit = arg_i64(&args, "limit", 40).clamp(1, 200) as usize;
    let found = tokio::task::spawn_blocking(move || {
        walk(&root, 200_000)
            .into_iter()
            .filter(|p| {
                let name = p.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
                super::paths::wildcard(&pattern, &name)
            })
            .take(limit)
            .map(|p| p.display().to_string())
            .collect::<Vec<_>>()
    })
    .await
    .map_err(|e| e.to_string())?;
    if found.is_empty() {
        Ok(format!("no files matching {:?}", arg_str(&args, "pattern")))
    } else {
        Ok(found.join("\n"))
    }
}

const SENSITIVE_GLOBS: &[&str] = &[
    ".env", ".env.*", "*.env", ".netrc", ".pgpass", ".git-credentials", ".npmrc", ".pypirc",
    "id_rsa*", "id_dsa*", "id_ecdsa*", "id_ed25519*", "*.pem", "*.key", "*.p12", "*.pfx", "*.kdbx",
    "*.keystore", ".bash_history", ".zsh_history", ".python_history",
];

async fn search_text(args: Value) -> Result<String, String> {
    let pattern = arg_str(&args, "pattern").trim().to_string();
    if pattern.is_empty() {
        return Ok("pattern is required".into());
    }
    let raw = arg_str(&args, "path");
    let root = resolve_path(if raw.trim().is_empty() { "~" } else { &raw }, true)?;
    let limit = arg_i64(&args, "limit", 40).clamp(1, 200) as usize;
    if which("rg").is_some() {
        let mut argv: Vec<String> = ["rg", "--line-number", "--no-heading", "--color", "never",
            "--max-count", "5", "-g", "!.*"].iter().map(|s| s.to_string()).collect();
        for glob in SENSITIVE_GLOBS {
            argv.extend(["-g".into(), format!("!{glob}")]);
        }
        // "-e" / "--": a pattern such as "--pre=cmd" never becomes an option.
        argv.extend(["-e".into(), pattern.clone(), "--".into(), root.display().to_string()]);
        let out = run(&argv, Duration::from_secs(30), None, None, None).await;
        if out.code != 0 && out.code != 1 {
            return Err(format!("searching failed ({}): {}", out.code, out.stderr));
        }
        let lines: Vec<&str> = out.stdout.lines().take(limit).collect();
        return Ok(if lines.is_empty() {
            format!("no matches for {pattern:?}")
        } else {
            shorten(&lines.join("\n"), 20_000)
        });
    }
    let hits = tokio::task::spawn_blocking(move || {
        let mut hits = vec![];
        for path in walk(&root, 3000) {
            if !path.is_file() || is_sensitive_path(&path) {
                continue;
            }
            if path.metadata().map(|m| m.len() > 2_000_000).unwrap_or(true) {
                continue;
            }
            let Ok(bytes) = std::fs::read(&path) else { continue };
            for (number, line) in String::from_utf8_lossy(&bytes).lines().enumerate() {
                if line.contains(&pattern) {
                    hits.push(format!("{}:{}: {}", path.display(), number + 1,
                        line.trim().chars().take(200).collect::<String>()));
                    if hits.len() >= limit {
                        return hits;
                    }
                }
            }
        }
        hits
    })
    .await
    .map_err(|e| e.to_string())?;
    Ok(if hits.is_empty() { "no matches".into() } else { hits.join("\n") })
}

/// Move to the freedesktop trash (~/.local/share/Trash), never delete for good.
pub fn trash(path: &Path) -> Result<PathBuf, String> {
    let base = dirs::data_dir().ok_or("no data folder")?.join("Trash");
    let (files, info) = (base.join("files"), base.join("info"));
    std::fs::create_dir_all(&files).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(&info).map_err(|e| e.to_string())?;
    let name = path.file_name().map(|n| n.to_string_lossy().to_string()).ok_or("no file name")?;
    let mut target = files.join(&name);
    let mut n = 1;
    while target.exists() {
        target = files.join(format!("{name}.{n}"));
        n += 1;
    }
    let stamp = chrono::Local::now().format("%Y-%m-%dT%H:%M:%S");
    let trashinfo = format!("[Trash Info]\nPath={}\nDeletionDate={stamp}\n", path.display());
    let info_name = format!("{}.trashinfo", target.file_name().unwrap().to_string_lossy());
    std::fs::write(info.join(info_name), trashinfo).map_err(|e| e.to_string())?;
    if std::fs::rename(path, &target).is_err() {
        // Another disk: copy, then remove.
        let out = std::process::Command::new("cp").arg("-a").arg(path).arg(&target).status();
        if !out.map(|s| s.success()).unwrap_or(false) {
            return Err(format!("could not move {} to the trash", path.display()));
        }
        if path.is_dir() {
            std::fs::remove_dir_all(path).map_err(|e| e.to_string())?;
        } else {
            std::fs::remove_file(path).map_err(|e| e.to_string())?;
        }
    }
    Ok(target)
}

async fn delete_file(args: Value) -> Result<String, String> {
    let path = resolve_path(&arg_str(&args, "path"), false)?;
    if !path.exists() {
        return Ok(format!("{} does not exist", path.display()));
    }
    if path.is_dir() && !arg_bool(&args, "recursive", false) {
        return Ok("refusing to delete a directory without recursive=true".into());
    }
    let kind = if path.is_dir() { "directory " } else { "" };
    trash(&path)?;
    Ok(format!("moved {kind}{} to the trash", path.display()))
}

#[derive(Debug, Clone)]
pub struct BatchStep {
    pub kind: String,
    pub path: PathBuf,
    pub dest: Option<PathBuf>,
    pub content: String,
}

/// Check every operation before any runs; nothing may be overwritten.
pub fn plan_batch(operations: &Value) -> Result<Vec<BatchStep>, String> {
    let list = operations.as_array().filter(|l| !l.is_empty()).ok_or("operations must be a non-empty list")?;
    if list.len() > MAX_BATCH {
        return Err(format!("too many operations (max {MAX_BATCH})"));
    }
    let (mut created, mut moved, mut folders) = (HashSet::new(), HashSet::new(), HashSet::new());
    let free = |path: PathBuf, created: &mut HashSet<PathBuf>, moved: &HashSet<PathBuf>| {
        if created.contains(&path) || (path.exists() && !moved.contains(&path)) {
            return Err(format!("{} already exists; files_batch never overwrites", path.display()));
        }
        created.insert(path.clone());
        Ok(path)
    };
    let mut plan = vec![];
    for (number, item) in list.iter().enumerate() {
        let number = number + 1;
        if !item.is_object() {
            return Err(format!("operation {number} is not an object"));
        }
        let kind = arg_str(item, "op").trim().to_string();
        let path = resolve_path(&arg_str(item, "path"), false)?;
        match kind.as_str() {
            "mkdir" => {
                if !path.is_dir() {
                    free(path.clone(), &mut created, &moved)?;
                }
                folders.insert(path.clone());
                plan.push(BatchStep { kind, path, dest: None, content: String::new() });
            }
            "create" => {
                let content = arg_str(item, "content");
                if content.chars().count() > MAX_WRITE {
                    return Err(format!("operation {number}: content too large"));
                }
                let path = free(path, &mut created, &moved)?;
                plan.push(BatchStep { kind, path, dest: None, content });
            }
            "copy" | "move" => {
                if !path.exists() || moved.contains(&path) {
                    return Err(format!("{} does not exist", path.display()));
                }
                let mut dest = resolve_path(&arg_str(item, "dest"), false)?;
                if dest.is_dir() || folders.contains(&dest) {
                    dest = dest.join(path.file_name().unwrap_or_default());
                }
                if dest == path || dest.starts_with(&path) {
                    return Err(format!("cannot {kind} {} into itself", path.display()));
                }
                let dest = free(dest, &mut created, &moved)?;
                if kind == "move" {
                    moved.insert(path.clone());
                }
                plan.push(BatchStep { kind, path, dest: Some(dest), content: String::new() });
            }
            _ => return Err(format!("operation {number}: op must be create, copy, move or mkdir")),
        }
    }
    Ok(plan)
}

fn assess_batch(args: &Value) -> Assessment {
    let plan = match plan_batch(&args["operations"]) {
        Ok(p) => p,
        Err(e) => return Assessment { risk: Risk::Write, reason: e, blocked: true },
    };
    let touched = plan.iter().flat_map(|s| std::iter::once(&s.path).chain(s.dest.iter()));
    if touched.into_iter().any(|p| is_sensitive_path(p)) {
        return Assessment { risk: Risk::Dangerous, reason: "يشمل ملفات حساسة".into(), blocked: false };
    }
    if plan.iter().all(|s| s.kind == "mkdir" || (s.kind == "create" && is_new_document(&s.path))) {
        return Assessment::of(Risk::WriteNew);
    }
    Assessment::of(Risk::Write)
}

fn copy_tree(from: &Path, to: &Path) -> std::io::Result<()> {
    if from.is_dir() {
        std::fs::create_dir_all(to)?;
        for entry in std::fs::read_dir(from)? {
            let entry = entry?;
            copy_tree(&entry.path(), &to.join(entry.file_name()))?;
        }
        Ok(())
    } else {
        std::fs::copy(from, to).map(|_| ())
    }
}

async fn files_batch(args: Value) -> Result<String, String> {
    let plan = plan_batch(&args["operations"])?;
    let mut done: Vec<String> = vec![];
    for step in plan {
        let result: std::io::Result<()> = (|| {
            match step.kind.as_str() {
                "mkdir" => std::fs::create_dir_all(&step.path)?,
                "create" => {
                    if let Some(parent) = step.path.parent() {
                        std::fs::create_dir_all(parent)?;
                    }
                    use std::io::Write;
                    let mut file = std::fs::OpenOptions::new().write(true).create_new(true).open(&step.path)?;
                    file.write_all(step.content.as_bytes())?;
                }
                kind => {
                    let dest = step.dest.as_ref().expect("copy/move has a destination");
                    if dest.exists() {
                        return Err(std::io::Error::other(format!("{} already exists", dest.display())));
                    }
                    if let Some(parent) = dest.parent() {
                        std::fs::create_dir_all(parent)?;
                    }
                    if kind == "move" {
                        if std::fs::rename(&step.path, dest).is_err() {
                            copy_tree(&step.path, dest)?;
                            if step.path.is_dir() {
                                std::fs::remove_dir_all(&step.path)?;
                            } else {
                                std::fs::remove_file(&step.path)?;
                            }
                        }
                    } else {
                        copy_tree(&step.path, dest)?;
                    }
                }
            }
            Ok(())
        })();
        if let Err(e) = result {
            let finished = if done.is_empty() { "(nothing)".into() } else { done.join("\n") };
            return Ok(format!("stopped at {} {}: {e}\nalready done:\n{finished}", step.kind, step.path.display()));
        }
        done.push(match &step.dest {
            Some(dest) => format!("{} {} -> {}", step.kind, step.path.display(), dest.display()),
            None => format!("{} {}", step.kind, step.path.display()),
        });
    }
    Ok(format!("{} operations done:\n{}", done.len(), done.join("\n")))
}

fn preview_batch(args: &Value) -> String {
    match plan_batch(&args["operations"]) {
        Ok(plan) => plan
            .iter()
            .map(|s| {
                let label = match s.kind.as_str() {
                    "create" => "إنشاء",
                    "copy" => "نسخ",
                    "move" => "نقل",
                    _ => "مجلد جديد",
                };
                match &s.dest {
                    Some(d) => format!("{label}: {} ← إلى → {}", s.path.display(), d.display()),
                    None => format!("{label}: {}", s.path.display()),
                }
            })
            .collect::<Vec<_>>()
            .join("\n"),
        Err(e) => e,
    }
}

pub fn register(registry: &mut Registry) {
    let path_only = json!({"type": "object", "properties": {"path": {"type": "string"}}, "required": ["path"]});
    registry.add(
        Tool::new("read_file", "Read a text file (UTF-8). Paths must be inside the home directory, /tmp, \
            the launch directory, or a configured allowed root.", path_only.clone(), Risk::Read, read_file)
            .with_assess(read_risk)
            .with_summary(|a| format!("قراءة الملف {}", arg_str(a, "path")))
            .untrusted()
            .tags(&["file"]),
    );
    registry.add(
        Tool::new("write_file", "Create or overwrite a text file (mode=append to append). Paths must be inside \
            the home directory, /tmp, the launch directory, or a configured allowed root.",
            json!({"type": "object", "properties": {
                "path": {"type": "string"}, "content": {"type": "string"},
                "mode": {"type": "string", "enum": ["overwrite", "append"], "default": "overwrite"}},
                "required": ["path", "content"]}),
            Risk::Write, write_file)
            .with_assess(write_risk)
            .with_summary(|a| {
                let verb = if arg_str(a, "mode").to_lowercase() == "append" { "إضافة إلى" } else { "كتابة" };
                format!("{verb} الملف {}", arg_str(a, "path"))
            })
            .tags(&["file"]),
    );
    registry.add(
        Tool::new("list_dir", "List a directory (folders first). hidden=true shows dotfiles.",
            json!({"type": "object", "properties": {"path": {"type": "string", "default": "~"},
                "hidden": {"type": "boolean"}, "limit": {"type": "integer", "default": 80}}}),
            Risk::Read, list_dir)
            .with_summary(|a| format!("عرض محتوى المجلد {}", arg_str(a, "path")))
            .tags(&["file"]),
    );
    registry.add(
        Tool::new("find_files", "Find files by name pattern (e.g. *.pdf) under a folder.",
            json!({"type": "object", "properties": {"path": {"type": "string", "default": "~"},
                "pattern": {"type": "string"}, "limit": {"type": "integer", "default": 40}}, "required": ["pattern"]}),
            Risk::Read, find_files)
            .with_summary(|a| format!("البحث عن ملفات {} في {}", arg_str(a, "pattern"), arg_str(a, "path")))
            .tags(&["file"]),
    );
    registry.add(
        Tool::new("search_text", "Search inside text files for a string (ripgrep when available).",
            json!({"type": "object", "properties": {"pattern": {"type": "string"},
                "path": {"type": "string", "default": "~"}, "limit": {"type": "integer", "default": 40}},
                "required": ["pattern"]}),
            Risk::Read, search_text)
            .with_summary(|a| format!("البحث عن «{}» في {}", arg_str(a, "pattern"), arg_str(a, "path")))
            .untrusted()
            .tags(&["file"]),
    );
    registry.add(
        Tool::new("delete_file", "Move a file (or, with recursive=true, a folder) to the trash.",
            json!({"type": "object", "properties": {"path": {"type": "string"},
                "recursive": {"type": "boolean"}}, "required": ["path"]}),
            Risk::Dangerous, delete_file)
            .with_summary(|a| format!("حذف {} (إلى سلة المهملات)", arg_str(a, "path")))
            .tags(&["file"]),
    );
    registry.add(
        Tool::new("files_batch", "Several file operations in one approval: create, copy, move, mkdir. \
            Never overwrites an existing file; everything is checked before anything runs.",
            json!({"type": "object", "properties": {"operations": {"type": "array", "items": {
                "type": "object", "properties": {
                    "op": {"type": "string", "enum": ["create", "copy", "move", "mkdir"]},
                    "path": {"type": "string"}, "dest": {"type": "string"}, "content": {"type": "string"}},
                "required": ["op", "path"]}}}, "required": ["operations"]}),
            Risk::Write, files_batch)
            .with_assess(assess_batch)
            .with_summary(|a| format!("عمليات ملفات:\n{}", preview_batch(a)))
            .tags(&["file"]),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn write_read_list_batch() {
        let dir = tempfile::Builder::new().prefix("jarvis-files").tempdir_in("/tmp").unwrap();
        let file = dir.path().join("a.md");
        let p = file.display().to_string();
        assert_eq!(write_risk(&json!({"path": p})).risk, Risk::WriteNew);
        write_file(json!({"path": p, "content": "مرحبا"})).await.unwrap();
        assert_eq!(write_risk(&json!({"path": p})).risk, Risk::Write);
        assert_eq!(read_file(json!({"path": p})).await.unwrap(), "مرحبا");
        assert!(list_dir(json!({"path": dir.path()})).await.unwrap().contains("a.md"));
        assert!(find_files(json!({"path": dir.path(), "pattern": "*.md"})).await.unwrap().contains("a.md"));
        let ops = json!([{"op": "create", "path": p}]);
        assert!(plan_batch(&ops).is_err()); // exists
        let ops = json!([{"op": "mkdir", "path": dir.path().join("sub")},
                         {"op": "copy", "path": p, "dest": dir.path().join("sub")}]);
        let out = files_batch(json!({"operations": ops})).await.unwrap();
        assert!(out.starts_with("2 operations done"), "{out}");
        assert!(dir.path().join("sub/a.md").exists());
        assert_eq!(read_risk(&json!({"path": "/home/x/.env"})).risk, Risk::Dangerous);
    }
}
