//! Git for the assistant: what changed in a repository, and commits with a message it wrote.
//!
//! Reading never runs programs a repository names (external diffs, text converters, a file
//! system monitor). Nothing is pushed here: that stays with `run_shell` and its questions.

use std::path::PathBuf;
use std::time::Duration;

use serde_json::{json, Value};

use super::exec::run;
use super::paths::{is_sensitive_path, resolve_path};
use super::{arg_bool, arg_i64, arg_str, schema, Registry, Tool};
use crate::permissions::Risk;

const DIFF_CHARS: usize = 9_000;

async fn git(repo: &std::path::Path, args: &[&str]) -> Result<String, String> {
    let argv: Vec<String> = ["git", "-c", "core.fsmonitor=false", "-c", "color.ui=false", "--no-pager"]
        .iter().chain(args).map(|s| s.to_string()).collect();
    let out = run(&argv, Duration::from_secs(60), Some(repo), None, None).await;
    if out.code == 0 {
        return Ok(out.stdout);
    }
    let said = if out.stderr.is_empty() { out.stdout } else { out.stderr };
    Err(said.chars().take(600).collect())
}

async fn repository(args: &Value) -> Result<PathBuf, String> {
    let raw = match arg_str(args, "repo").trim() { "" => ".".to_string(), r => r.to_string() };
    let folder = resolve_path(&raw, true)?;
    let top = git(&folder, &["rev-parse", "--show-toplevel"]).await.map_err(|_| format!("{} is not inside a git repository", folder.display()))?;
    Ok(PathBuf::from(top))
}

fn cut(text: String) -> String {
    if text.chars().count() <= DIFF_CHARS {
        return text;
    }
    format!("{}\n… (cut: ask for one file with path)", text.chars().take(DIFF_CHARS).collect::<String>())
}

async fn look(args: Value) -> Result<String, String> {
    let repo = repository(&args).await?;
    let path = arg_str(&args, "path");
    let path = path.trim();
    match arg_str(&args, "show").as_str() {
        "diff" => {
            let mut base = vec!["diff", "--no-ext-diff", "--no-textconv"];
            if arg_bool(&args, "staged", false) {
                base.push("--cached");
            } else if git(&repo, &["rev-parse", "--verify", "-q", "HEAD"]).await.is_ok() {
                base.push("HEAD");
            }
            let limited = |extra: &'static str| {
                let mut argv = base.clone();
                argv.push(extra);
                if !path.is_empty() {
                    argv.extend(["--", path]);
                }
                argv
            };
            let stat = git(&repo, &limited("--stat")).await?;
            if stat.is_empty() {
                return Ok("no changes to tracked files".into());
            }
            Ok(cut(format!("{stat}\n\n{}", git(&repo, &limited("--unified=2")).await?)))
        }
        "log" => {
            let count = format!("-{}", arg_i64(&args, "limit", 15).clamp(1, 50));
            let mut argv = vec!["log", &count, "--date=short", "--format=%h %ad %an: %s"];
            if !path.is_empty() {
                argv.extend(["--", path]);
            }
            git(&repo, &argv).await
        }
        "branches" => git(&repo, &["branch", "--all", "--sort=-committerdate", "--format=%(HEAD) %(refname:short) %(upstream:track) %(committerdate:relative)"]).await,
        _ => {
            let status = git(&repo, &["status", "--short", "--branch", "--untracked-files=normal"]).await?;
            Ok(cut(format!("{}\n{status}", repo.display())))
        }
    }
}

fn paths(args: &Value) -> Vec<String> {
    args["paths"].as_array().into_iter().flatten().filter_map(|p| p.as_str()).map(|p| p.trim().to_string()).filter(|p| !p.is_empty()).collect()
}

async fn commit(args: Value) -> Result<String, String> {
    let repo = repository(&args).await?;
    let message = arg_str(&args, "message").trim().to_string();
    if message.is_empty() {
        return Err("a commit message is required: read the diff with git_look and write one".into());
    }
    let chosen = paths(&args);
    if !chosen.is_empty() {
        let mut argv = vec!["add", "--"];
        argv.extend(chosen.iter().map(String::as_str));
        git(&repo, &argv).await?;
    } else if arg_bool(&args, "all", false) {
        git(&repo, &["add", "--update"]).await?;
    }
    let staged = git(&repo, &["diff", "--cached", "--name-only"]).await?;
    if staged.is_empty() {
        return Err("nothing is staged: give paths, or all=true for every tracked file that changed".into());
    }
    // A key file must not slip into the history.
    if let Some(secret) = staged.lines().find(|f| is_sensitive_path(&repo.join(f))) {
        return Err(format!("{secret} looks like a secrets file: unstage it first (git restore --staged)"));
    }
    git(&repo, &["commit", "-m", &message]).await?;
    git(&repo, &["log", "-1", "--stat", "--format=%h %s"]).await
}

pub fn register(registry: &mut Registry) {
    let repo = json!({"type": "string", "description": "a folder inside the repository; default: where Jarvis runs"});
    registry.add(
        Tool::new("git_look", "Read a git repository: show=status (branch and changed files), diff (what changed since the last \
            commit, or staged=true), log, or branches. Read the diff before writing a commit message.",
            schema(json!({
                "repo": repo,
                "show": {"type": "string", "enum": ["status", "diff", "log", "branches"], "default": "status"},
                "path": {"type": "string", "description": "only this file or folder"},
                "staged": {"type": "boolean"},
                "limit": {"type": "integer", "description": "commits in log"}}), &[]),
            Risk::Read, look)
            .untrusted()
            .tags(&["file"]),
    );
    registry.add(
        Tool::new("git_commit", "Commit changes on this machine (never pushes). Look at the diff first and write a short message \
            that says what changed and why, in the style of the repository's log. paths: the files to commit; all=true: every \
            tracked file that changed; neither: what is already staged.",
            schema(json!({
                "repo": repo,
                "message": {"type": "string"},
                "paths": {"type": "array", "items": {"type": "string"}},
                "all": {"type": "boolean"}}), &["message"]),
            Risk::Write, commit)
            .with_summary(|a| format!("git commit: {}", arg_str(a, "message").chars().take(120).collect::<String>()))
            .tags(&["file"]),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn repo() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        for args in [vec!["init", "-q"], vec!["config", "user.email", "t@example.com"], vec!["config", "user.name", "T"], vec!["config", "commit.gpgsign", "false"]] {
            git(dir.path(), &args).await.unwrap();
        }
        dir
    }

    #[tokio::test]
    async fn look_and_commit() {
        let dir = repo().await;
        let at = dir.path().display().to_string();
        std::fs::write(dir.path().join("a.txt"), "one\n").unwrap();
        assert!(commit(json!({"repo": at, "message": "x"})).await.unwrap_err().contains("nothing is staged"));
        assert!(look(json!({"repo": at})).await.unwrap().contains("?? a.txt"));
        assert!(commit(json!({"repo": at, "message": "Add a", "paths": ["a.txt"]})).await.unwrap().contains("Add a"));
        std::fs::write(dir.path().join("a.txt"), "two\n").unwrap();
        let diff = look(json!({"repo": at, "show": "diff"})).await.unwrap();
        assert!(diff.contains("-one") && diff.contains("+two"));
        commit(json!({"repo": at, "message": "Change a", "all": true})).await.unwrap();
        assert_eq!(look(json!({"repo": at, "show": "log"})).await.unwrap().lines().count(), 2);
    }

    #[tokio::test]
    async fn secrets_are_not_committed() {
        let dir = repo().await;
        std::fs::write(dir.path().join(".env"), "KEY=1\n").unwrap();
        let refused = commit(json!({"repo": dir.path().display().to_string(), "message": "x", "paths": [".env"]})).await;
        assert!(refused.unwrap_err().contains(".env"));
    }
}
