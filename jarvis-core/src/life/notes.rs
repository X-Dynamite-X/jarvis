//! Notes: one Markdown file per note in `<data>/workspace/notes`, or in the Obsidian
//! vault's Notes folder when `[obsidian] notes` is on. Deleting moves a
//! note to `.trash` there; nothing is erased.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::UNIX_EPOCH;

use regex::Regex;
use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub struct NoteSummary {
    pub title: String,
    pub preview: String,
    pub mtime: f64,
}

#[derive(Clone)]
pub struct Notes {
    folder: PathBuf,
}

impl Notes {
    pub fn new(folder: impl Into<PathBuf>) -> Self {
        Self { folder: folder.into() }
    }

    /// Only a file name: no folders, no hidden files, no way out of the notes folder.
    pub fn path_for(&self, title: &str) -> Result<PathBuf, String> {
        static UNSAFE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[^\w\x{0600}-\x{06FF} -]").unwrap());
        let cleaned = UNSAFE.replace_all(title, " ");
        let spaced = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
        let name: String = spaced.trim_matches(|c| " -_".contains(c)).chars().take(80).collect();
        if name.is_empty() {
            return Err("a note needs a title".into());
        }
        Ok(self.folder.join(format!("{name}.md")))
    }

    /// Add to the note (made with a heading when new); true when it was new.
    pub fn save(&self, title: &str, text: &str) -> Result<(String, bool), String> {
        let path = self.path_for(title)?;
        std::fs::create_dir_all(&self.folder).map_err(|e| e.to_string())?;
        let existed = path.exists();
        let stem = stem(&path);
        let head = if existed { "\n".to_string() } else { format!("# {stem}\n\n") };
        let mut file = std::fs::OpenOptions::new().create(true).append(true).open(&path).map_err(|e| e.to_string())?;
        writeln!(file, "{head}{}", text.trim()).map_err(|e| e.to_string())?;
        Ok((stem, !existed))
    }

    pub fn read(&self, title: &str) -> Result<String, String> {
        let path = self.path_for(title)?;
        std::fs::read_to_string(&path).map_err(|_| format!("no note called {:?}", stem(&path)))
    }

    /// Newest first; with a query, only notes whose title or text holds it.
    pub fn list(&self, query: &str) -> Vec<NoteSummary> {
        let needle = query.trim().to_lowercase();
        let Ok(entries) = std::fs::read_dir(&self.folder) else { return vec![] };
        let mut found: Vec<NoteSummary> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_file() && p.extension().is_some_and(|x| x == "md"))
            .filter_map(|path| {
                let text = std::fs::read_to_string(&path).ok()?;
                let title = stem(&path);
                if !needle.is_empty() && !title.to_lowercase().contains(&needle) && !text.to_lowercase().contains(&needle) {
                    return None;
                }
                let body: Vec<&str> = text.lines().skip(1).filter(|l| !l.trim().is_empty()).collect();
                Some(NoteSummary { title, preview: body.join(" ").chars().take(160).collect(), mtime: mtime(&path) })
            })
            .collect();
        found.sort_by(|a, b| b.mtime.total_cmp(&a.mtime));
        found
    }

    pub fn delete(&self, title: &str) -> Result<PathBuf, String> {
        let path = self.path_for(title)?;
        if !path.is_file() {
            return Err(format!("no note called {:?}", stem(&path)));
        }
        let trash = self.folder.join(".trash");
        std::fs::create_dir_all(&trash).map_err(|e| e.to_string())?;
        let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
        let target = trash.join(format!("{}-{stamp}.md", stem(&path)));
        std::fs::rename(&path, &target).map_err(|e| e.to_string())?;
        Ok(target)
    }
}

fn stem(path: &Path) -> String {
    path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

fn mtime(path: &Path) -> f64 {
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0.0, |d| d.as_secs_f64())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn save_read_list_trash() {
        let dir = tempfile::tempdir().unwrap();
        let notes = Notes::new(dir.path());
        assert_eq!(notes.save("../../etc/passwd", "x").unwrap(), ("etc passwd".into(), true));
        assert!(notes.path_for("...").is_err());
        assert_eq!(notes.save("تسوق", "خبز").unwrap(), ("تسوق".into(), true));
        assert_eq!(notes.save("تسوق", "حليب").unwrap(), ("تسوق".into(), false));
        assert_eq!(notes.read("تسوق").unwrap(), "# تسوق\n\nخبز\n\nحليب\n");
        assert_eq!(notes.list("حليب").len(), 1);
        assert_eq!(notes.list("").len(), 2);
        notes.delete("تسوق").unwrap();
        assert!(notes.read("تسوق").is_err());
        assert_eq!(notes.list("").len(), 1);
    }
}
