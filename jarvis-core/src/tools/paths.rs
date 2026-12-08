//! Where file tools may go, and which files hold secrets.
//!
//! Allowed: the home folder, /tmp, the launch folder, the data folder and
//! `[tools] allowed_roots` (plus `JARVIS_RS_WRITE_ROOTS`). Secret-looking files (.env, private
//! keys, shell history, ~/.ssh …) need approval even to be read.

use std::path::{Component, Path, PathBuf};
use std::sync::RwLock;

static ROOTS: RwLock<Vec<PathBuf>> = RwLock::new(Vec::new());

const SENSITIVE_NAMES: &[&str] = &[
    ".env", ".env.*", ".envrc", "*.env", ".netrc", ".pgpass", ".git-credentials", ".npmrc",
    ".pypirc", "id_rsa*", "id_dsa*", "id_ecdsa*", "id_ed25519*", "*.pem", "*.key", "*.p12",
    "*.pfx", "*.kdbx", "*.keystore", ".bash_history", ".zsh_history", ".python_history",
];
const SENSITIVE_DIRS: &[&str] = &[".ssh", ".gnupg", ".aws", ".kube", ".docker"];
const SAFE_SUFFIXES: &[&str] = &[".example", ".sample", ".template", ".pub"];
pub const DOCUMENT_SUFFIXES: &[&str] =
    &["txt", "md", "csv", "tsv", "json", "docx", "xlsx", "pptx", "pdf", "rtf", "srt"];

pub fn expand(raw: &str) -> PathBuf {
    if raw == "~" {
        return dirs::home_dir().unwrap_or_default();
    }
    if let Some(rest) = raw.strip_prefix("~/") {
        if let Some(home) = dirs::home_dir() {
            return home.join(rest);
        }
    }
    PathBuf::from(raw)
}

/// Lexical normalisation (`a/./b/../c` → `a/c`), for paths that may not exist yet.
pub fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// Resolve symlinks of the longest existing prefix, then add the rest lexically.
pub fn resolve_loose(path: &Path) -> PathBuf {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir().unwrap_or_default().join(path)
    };
    let absolute = normalize(&absolute);
    let mut existing = absolute.clone();
    let mut tail = vec![];
    while !existing.exists() {
        match (existing.file_name().map(|n| n.to_os_string()), existing.parent()) {
            (Some(name), Some(parent)) => {
                tail.push(name);
                existing = parent.to_path_buf();
            }
            _ => break,
        }
    }
    let mut out = existing.canonicalize().unwrap_or(existing);
    for part in tail.iter().rev() {
        out.push(part);
    }
    out
}

pub fn configure_roots(extra: &[PathBuf]) {
    let mut roots = vec![];
    for root in extra {
        let resolved = resolve_loose(root);
        if !roots.contains(&resolved) {
            roots.push(resolved);
        }
    }
    *ROOTS.write().unwrap() = roots;
}

pub fn allowed_roots() -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = vec![];
    let mut add = |p: PathBuf| {
        let r = resolve_loose(&p);
        if !roots.contains(&r) {
            roots.push(r);
        }
    };
    if let Some(home) = dirs::home_dir() {
        add(home);
    }
    add(PathBuf::from("/tmp"));
    for root in ROOTS.read().unwrap().iter() {
        add(root.clone());
    }
    if let Ok(extra) = std::env::var("JARVIS_RS_WRITE_ROOTS") {
        for item in extra.split(':').filter(|s| !s.trim().is_empty()) {
            add(expand(item.trim()));
        }
    }
    roots
}

/// The real path, when it is inside an allowed root.
pub fn resolve_path(raw: &str, must_exist: bool) -> Result<PathBuf, String> {
    if raw.trim().is_empty() {
        return Err("path is required".into());
    }
    let candidate = expand(raw.trim());
    if must_exist && !candidate.exists() {
        return Err(format!("path does not exist: {}", candidate.display()));
    }
    let resolved = resolve_loose(&candidate);
    let roots = allowed_roots();
    if roots.iter().any(|root| resolved.starts_with(root)) {
        Ok(resolved)
    } else {
        let list: Vec<String> = roots.iter().map(|r| r.display().to_string()).collect();
        Err(format!(
            "path {} is outside the allowed roots ({})",
            resolved.display(),
            list.join(", ")
        ))
    }
}

/// Shell-style wildcard match (`*`, `?`), case already folded by the caller.
pub fn wildcard(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let (mut pi, mut ti, mut star, mut mark) = (0usize, 0usize, None::<usize>, 0usize);
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            mark = ti;
            pi += 1;
        } else if let Some(s) = star {
            pi = s + 1;
            mark += 1;
            ti = mark;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

pub fn is_sensitive_path(path: &Path) -> bool {
    let real = resolve_loose(path);
    for candidate in [path.to_path_buf(), real] {
        if candidate
            .components()
            .any(|c| SENSITIVE_DIRS.iter().any(|d| c.as_os_str() == *d))
        {
            return true;
        }
        let name = candidate
            .file_name()
            .map(|n| n.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        if SAFE_SUFFIXES.iter().any(|s| name.ends_with(s)) {
            continue;
        }
        if SENSITIVE_NAMES.iter().any(|p| wildcard(p, &name)) {
            return true;
        }
    }
    false
}

/// Writing `path` creates a plain new document and changes nothing else.
pub fn is_new_document(path: &Path) -> bool {
    let Ok(target) = resolve_path(&path.to_string_lossy(), false) else {
        return false;
    };
    let ext = target.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    if target.exists() || path.is_symlink() || !DOCUMENT_SUFFIXES.contains(&ext.as_str()) {
        return false;
    }
    if is_sensitive_path(&target) {
        return false;
    }
    // Hidden folders hold program settings (autostart entries, editor tasks…).
    let base = allowed_roots()
        .into_iter()
        .filter(|r| target.starts_with(r))
        .max_by_key(|r| r.components().count());
    match base.and_then(|b| target.strip_prefix(&b).ok().map(Path::to_path_buf)) {
        Some(rel) => !rel.components().any(|c| c.as_os_str().to_string_lossy().starts_with('.')),
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secrets_and_roots() {
        assert!(is_sensitive_path(Path::new("/home/x/.env")));
        assert!(is_sensitive_path(Path::new("/home/x/.ssh/config")));
        assert!(is_sensitive_path(Path::new("/srv/id_ed25519")));
        assert!(!is_sensitive_path(Path::new("/home/x/.env.example")));
        assert!(!is_sensitive_path(Path::new("/home/x/id_rsa.pub")));
        assert!(!is_sensitive_path(Path::new("/home/x/notes.md")));
        assert!(resolve_path("/etc/passwd", false).is_err());
        assert!(resolve_path("/tmp/jarvis-x", false).is_ok());
        assert!(wildcard("*.pem", "server.pem") && !wildcard("*.pem", "pem.txt"));
    }
}
