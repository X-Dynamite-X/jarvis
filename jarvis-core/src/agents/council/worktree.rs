//! Project-mode isolation: each council worker edits its own git worktree of the project,
//! so they can change and test it in parallel; their diffs are kept as patches the user
//! may apply later.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::tools::exec;
use crate::tools::paths::{resolve_loose, resolve_path};

const MAX_DIFF_CHARS: usize = 12_000;

pub struct Slot {
    pub path: PathBuf,
    is_git_worktree: bool,
    /// The whole `git diff HEAD`, kept for the saved patch.
    pub raw_patch: String,
}

pub struct Worktrees {
    pub source_dir: PathBuf,
    pub git_root: Option<PathBuf>,
    root: PathBuf,
    pub slots: BTreeMap<String, Slot>,
}

async fn git(args: &[&str], cwd: &Path, seconds: u64) -> exec::Output {
    git_with_input(args, cwd, seconds, None).await
}

async fn git_with_input(args: &[&str], cwd: &Path, seconds: u64, stdin: Option<&str>) -> exec::Output {
    let argv: Vec<String> = std::iter::once("git").chain(args.iter().copied()).map(String::from).collect();
    exec::run(&argv, Duration::from_secs(seconds), Some(cwd), stdin, None).await
}

/// A member's name as a file name.
pub fn safe_name(member: &str) -> String {
    member.chars().map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect()
}

impl Worktrees {
    pub fn new(project: &str, data: &Path) -> Result<Self, String> {
        let source_dir = resolve_path(project, true)?;
        if !source_dir.is_dir() {
            return Err(format!("project path is not a directory: {}", source_dir.display()));
        }
        let run = format!("wt_{}", &uuid::Uuid::new_v4().simple().to_string()[..10]);
        Ok(Self { source_dir, git_root: None, root: data.join("worktrees").join(run), slots: BTreeMap::new() })
    }

    /// One folder per member: a detached worktree at HEAD when the project is a git
    /// repository, an empty folder otherwise.
    pub async fn prepare(&mut self, members: &[String]) -> Result<(), String> {
        let top = git(&["rev-parse", "--show-toplevel"], &self.source_dir, 10).await;
        if top.code == 0 && !top.stdout.trim().is_empty() {
            self.git_root = Some(resolve_loose(Path::new(top.stdout.trim())));
        }
        std::fs::create_dir_all(&self.root).map_err(|e| e.to_string())?;
        for member in members {
            let path = self.root.join(safe_name(member));
            let mut is_git_worktree = false;
            if let Some(repo) = &self.git_root {
                let added = git(&["worktree", "add", "--detach", &path.to_string_lossy(), "HEAD"], repo, 30).await;
                is_git_worktree = added.code == 0;
                if !is_git_worktree {
                    tracing::warn!("git worktree add failed for {member}: {}", added.stderr.trim());
                }
            }
            if !is_git_worktree {
                std::fs::create_dir_all(&path).map_err(|e| e.to_string())?;
            }
            self.slots.insert(member.clone(), Slot { path, is_git_worktree, raw_patch: String::new() });
        }
        Ok(())
    }

    /// What the member changed: `git status` and the diff, "" when nothing.
    pub async fn collect_diff(&mut self, member: &str) -> String {
        let Some(slot) = self.slots.get_mut(member).filter(|s| s.is_git_worktree) else {
            return String::new();
        };
        git(&["add", "-N", "."], &slot.path, 10).await;
        let status = git(&["status", "-sb"], &slot.path, 15).await.stdout.trim().to_string();
        slot.raw_patch = git(&["diff", "HEAD"], &slot.path, 20).await.stdout.trim().to_string();
        let diff: String = slot.raw_patch.chars().take(MAX_DIFF_CHARS).collect();
        let mut parts = vec![];
        if !status.is_empty() {
            parts.push(format!("# git status\n{status}"));
        }
        if !diff.is_empty() {
            parts.push(format!("# git diff\n{diff}"));
        }
        parts.join("\n\n")
    }

    /// The folders a model may name for the project: they are mapped into its worktree.
    pub fn source_roots(&self) -> Vec<PathBuf> {
        let mut roots = vec![resolve_loose(&self.source_dir)];
        if let Some(git_root) = &self.git_root {
            if !roots.contains(git_root) {
                roots.push(git_root.clone());
            }
        }
        roots
    }

    pub async fn cleanup(&mut self) {
        if let Some(repo) = &self.git_root {
            for slot in self.slots.values().filter(|s| s.is_git_worktree) {
                git(&["worktree", "remove", "--force", &slot.path.to_string_lossy()], repo, 20).await;
            }
            git(&["worktree", "prune"], repo, 10).await;
        }
        let _ = std::fs::remove_dir_all(&self.root);
        self.slots.clear();
    }
}

/// The unified diff inside a "# git status / # git diff" block, "" when there is none.
pub fn extract_git_patch(block: &str) -> String {
    let text = block.trim();
    let patch = if let Some((_, diff)) = text.split_once("# git diff\n") {
        diff.trim()
    } else if let Some(at) = text.find("diff --git ") {
        text[at..].trim()
    } else if text.starts_with("# git status") {
        ""
    } else {
        text
    };
    if patch.is_empty() { String::new() } else { format!("{patch}\n") }
}

/// Keep each worker's patch under `<data>/patches/<run>/<member>.patch`; the first one is
/// also `<data>/patches/<run>.patch`, the default to apply.
pub fn save_patches(data: &Path, run_id: &str, patches: &[(String, String)]) -> std::io::Result<()> {
    let run_dir = data.join("patches").join(run_id);
    for (member, source) in patches {
        let raw = extract_git_patch(source);
        if raw.is_empty() {
            continue;
        }
        std::fs::create_dir_all(&run_dir)?;
        std::fs::write(run_dir.join(format!("{}.patch", safe_name(member))), &raw)?;
        let default = data.join("patches").join(format!("{run_id}.patch"));
        if !default.exists() {
            std::fs::write(default, &raw)?;
        }
    }
    Ok(())
}

/// Check a patch against `repo`, then apply it unless `check_only`.
pub async fn apply_patch(patch: &str, repo: &str, check_only: bool) -> Result<String, String> {
    let raw = extract_git_patch(patch);
    if raw.is_empty() {
        return Err("patch is empty or contains no unified git diff".into());
    }
    let target = resolve_path(repo, true)?;
    if !target.is_dir() {
        return Err(format!("not a directory: {}", target.display()));
    }
    let detail = |out: &exec::Output, fallback: &str| {
        let text = if out.stderr.trim().is_empty() { out.stdout.trim() } else { out.stderr.trim() };
        if text.is_empty() { fallback.to_string() } else { text.to_string() }
    };
    let check = git_with_input(&["apply", "--check"], &target, 20, Some(&raw)).await;
    if check.code != 0 {
        return Err(format!("patch check failed: {}", detail(&check, "git apply --check failed")));
    }
    if check_only {
        return Ok(format!("patch verified cleanly on {}", target.display()));
    }
    let applied = git_with_input(&["apply", "--stat", "--apply"], &target, 25, Some(&raw)).await;
    if applied.code != 0 {
        return Err(format!("git apply failed: {}", detail(&applied, "git apply failed")));
    }
    let summary = if applied.stdout.trim().is_empty() { "patch applied" } else { applied.stdout.trim() };
    Ok(format!("applied patch to {}:\n{summary}", target.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patches_come_out_of_diff_blocks() {
        assert_eq!(extract_git_patch("# git status\n## HEAD\n M a\n\n# git diff\ndiff --git a/a b/a\n+x"),
            "diff --git a/a b/a\n+x\n");
        assert_eq!(extract_git_patch("notes\ndiff --git a/a b/a\n+x\n"), "diff --git a/a b/a\n+x\n");
        assert_eq!(extract_git_patch("# git status\n## HEAD"), "");
        assert_eq!(extract_git_patch("  "), "");
    }

    #[tokio::test]
    async fn a_worker_patch_is_saved_and_applied() {
        let repo = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        let dir = repo.path().to_string_lossy().to_string();
        for args in [vec!["init", "-q"], vec!["-c", "user.email=t@t", "-c", "user.name=t", "commit", "-q",
            "--allow-empty", "-m", "start"]] {
            assert_eq!(git(&args, repo.path(), 10).await.code, 0);
        }
        let mut trees = Worktrees::new(&dir, data.path()).unwrap();
        trees.prepare(&["worker-1".into()]).await.unwrap();
        let slot = trees.slots["worker-1"].path.clone();
        std::fs::write(slot.join("hello.txt"), "hi\n").unwrap();
        let diff = trees.collect_diff("worker-1").await;
        assert!(diff.contains("# git diff\n") && diff.contains("+hi"));
        save_patches(data.path(), "cnl_x", &[("worker-1".into(), trees.slots["worker-1"].raw_patch.clone())]).unwrap();
        trees.cleanup().await;
        assert!(!slot.exists());

        let patch = std::fs::read_to_string(data.path().join("patches/cnl_x.patch")).unwrap();
        assert!(apply_patch(&patch, &dir, true).await.unwrap().starts_with("patch verified"));
        assert!(!repo.path().join("hello.txt").exists());
        apply_patch(&patch, &dir, false).await.unwrap();
        assert_eq!(std::fs::read_to_string(repo.path().join("hello.txt")).unwrap(), "hi\n");
    }
}
