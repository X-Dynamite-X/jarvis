//! `run_shell` — the escape hatch for everything without a dedicated tool.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde_json::{json, Value};

use super::exec::{run, sandbox_available, sandbox_wrap, Profile};
use super::paths::resolve_path;
use super::shell_policy::{classify, Level};
use super::{arg_bool, arg_str, Assessment, Registry, Tool};
use crate::permissions::Risk;

const MAX_OUTPUT: usize = 12_000;
/// From `[tools] sandbox`; on by default.
pub static SANDBOX: AtomicBool = AtomicBool::new(true);

fn profile(args: &Value, level: Level) -> Profile {
    if !SANDBOX.load(Ordering::Relaxed) || arg_str(args, "sandbox") == "host" {
        Profile::Host
    } else if level == Level::Read {
        Profile::Read
    } else {
        Profile::Project
    }
}

fn level_risk(level: Level) -> Risk {
    match level {
        Level::Read => Risk::Read,
        Level::Write => Risk::Write,
        Level::Danger | Level::Blocked => Risk::Dangerous,
    }
}

pub fn assess(args: &Value) -> Assessment {
    let command = arg_str(args, "command");
    let cwd = arg_str(args, "cwd");
    let blocked = |reason: &str| Assessment { risk: Risk::Write, reason: reason.into(), blocked: true };
    if !command.trim().is_empty() && arg_str(args, "purpose").trim().is_empty() {
        return blocked("run_shell needs 'purpose': one short sentence saying why");
    }
    if !cwd.trim().is_empty() {
        if let Err(e) = resolve_path(&cwd, true) {
            return blocked(&e);
        }
    }
    let cwd_path = (!cwd.trim().is_empty()).then(|| super::paths::expand(cwd.trim()));
    let verdict = classify(&command, cwd_path.as_deref());
    let mut risk = level_risk(verdict.level);
    let mut reasons = vec![];
    if !verdict.reason.is_empty() {
        reasons.push(verdict.reason.clone());
    }
    let network = arg_bool(args, "network", false);
    match profile(args, verdict.level) {
        Profile::Host if SANDBOX.load(Ordering::Relaxed) => {
            risk = Risk::Dangerous;
            reasons.push("بلا عزل: يملك صلاحيات حسابك كاملة".into());
        }
        Profile::Host => {}
        _ => {
            if !sandbox_available() {
                return blocked("bubblewrap is not installed: install it, or ask with sandbox='host'");
            }
            if network && risk == Risk::Read {
                risk = Risk::Write; // going online is a change you approve
            }
            reasons.push(if network { "مع إنترنت" } else { "بلا إنترنت" }.into());
        }
    }
    Assessment { risk, reason: reasons.join("، "), blocked: verdict.level == Level::Blocked }
}

pub async fn run_shell(args: Value) -> Result<String, String> {
    let command = arg_str(&args, "command").trim().to_string();
    if command.is_empty() {
        return Ok("command is required".into());
    }
    if command.len() > 4000 {
        return Ok("command is too long".into());
    }
    let timeout = args["timeout"].as_f64().unwrap_or(60.0).clamp(1.0, 300.0);
    let cwd = arg_str(&args, "cwd");
    let cwd = (!cwd.trim().is_empty()).then(|| super::paths::expand(cwd.trim()));
    let level = classify(&command, cwd.as_deref()).level;
    let argv = match sandbox_wrap(
        &["/bin/sh".into(), "-c".into(), command.clone()],
        profile(&args, level),
        cwd.as_deref(),
        arg_bool(&args, "network", false),
    ) {
        Ok(argv) => argv,
        Err(e) => return Ok(format!("not run: {e}")),
    };
    let out = run(&argv, Duration::from_secs_f64(timeout), cwd.as_deref(), None, None).await;
    let mut parts = vec![];
    if !out.stdout.is_empty() {
        parts.push(out.stdout.chars().take(MAX_OUTPUT).collect::<String>());
    }
    if !out.stderr.is_empty() {
        parts.push(format!("[stderr]\n{}", out.stderr.chars().take(4000).collect::<String>()));
    }
    let body = if parts.is_empty() { "(no output)".to_string() } else { parts.join("\n") };
    Ok(format!("$ {command}\n{body}\n[exit {}]", out.code))
}

fn summary(args: &Value) -> String {
    let mut command = arg_str(args, "command").split_whitespace().collect::<Vec<_>>().join(" ");
    if command.chars().count() > 120 {
        command = command.chars().take(117).collect::<String>() + "…";
    }
    let purpose: String = arg_str(args, "purpose").split_whitespace().collect::<Vec<_>>().join(" ");
    let purpose: String = purpose.chars().take(120).collect();
    let label = format!("تنفيذ أمر في الطرفية: {command}");
    if purpose.is_empty() {
        label
    } else {
        format!("{label} (الغرض: {purpose})")
    }
}

pub fn register(registry: &mut Registry) {
    registry.add(
        Tool::new(
            "run_shell",
            "Run a shell command with /bin/sh and return its output. The last \
             resort, only for what no other tool you have does (package managers, quick scripts): \
             never for the time, sums, files or settings when a tool for it is listed. Read-only \
             commands run at once; commands that change something ask the user. Runs isolated: \
             no internet (set network=true when needed), secrets hidden, writes only in cwd.",
            json!({"type": "object", "properties": {
                "command": {"type": "string"},
                "purpose": {"type": "string", "description": "One short sentence, in the user's language: why run this"},
                "cwd": {"type": "string"},
                "network": {"type": "boolean", "description": "true only if the command must reach the internet"},
                "sandbox": {"type": "string", "enum": ["auto", "host"],
                    "description": "host = run without isolation (asked as dangerous); only when the user wants it"},
                "timeout": {"type": "number", "minimum": 1, "maximum": 300, "default": 60}
            }, "required": ["command", "purpose"]}),
            Risk::Write,
            run_shell,
        )
        .with_assess(assess)
        .with_summary(summary)
        .untrusted()
        .timeout(Some(Duration::from_secs(320)))
        .tags(&["shell"]),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn assessment() {
        assert!(assess(&json!({"command": "ls"})).blocked); // no purpose
        let read = assess(&json!({"command": "ls /tmp", "purpose": "see"}));
        assert_eq!(read.risk, Risk::Read);
        let rm = assess(&json!({"command": "rm -rf /", "purpose": "x"}));
        assert!(rm.blocked);
        let host = assess(&json!({"command": "ls", "purpose": "x", "sandbox": "host"}));
        assert_eq!(host.risk, Risk::Dangerous);
    }

    #[tokio::test]
    async fn runs_read_commands_isolated() {
        let out = run_shell(json!({"command": "echo hello", "purpose": "t", "cwd": "/tmp"})).await.unwrap();
        assert!(out.contains("hello") && out.contains("[exit 0]"), "{out}");
    }
}
