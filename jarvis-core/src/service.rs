//! A systemd `--user` unit so Jarvis starts on login: the dashboard, reminders, Telegram
//! and phone calls keep working without the window open.
//!
//! The unit is `jarvis-rs.service` (Jarvis's Python one was `jarvis.service`). It runs
//! `jarvis serve`; the desktop app then opens a window on that server instead of starting
//! a second Jarvis.

use std::path::{Path, PathBuf};
use std::process::Command;

pub const UNIT: &str = "jarvis-rs.service";
/// `jarvis serve` exits with this when another Jarvis already runs: systemd must not
/// start it again and again.
pub const ALREADY_RUNNING: i32 = 3;

/// Where the `.deb` package puts the unit (for every user; each enables it for themself).
pub const PACKAGED_UNIT: &str = "/usr/lib/systemd/user/jarvis-rs.service";

pub fn unit_path() -> PathBuf {
    dirs::config_dir().unwrap_or_else(|| PathBuf::from("~/.config")).join("systemd/user").join(UNIT)
}

/// The folder Jarvis runs in: the one holding `config/jarvis.toml` (so `.env` beside it is
/// found), else home.
pub fn work_folder(config: Option<&Path>) -> PathBuf {
    config
        .and_then(|path| std::fs::canonicalize(path).ok())
        .and_then(|path| path.parent()?.parent().map(Path::to_path_buf))
        .or_else(dirs::home_dir)
        .unwrap_or_else(|| PathBuf::from("/"))
}

/// The unit file. `display` is the X display the screen tools act on (systemd does not
/// pass it to user services).
pub fn unit_text(program: &Path, folder: &Path, config: Option<&Path>, display: Option<&str>) -> String {
    let home = dirs::home_dir().unwrap_or_default();
    let config = config.map(|c| format!(" --config {}", quoted(c))).unwrap_or_default();
    let display = display.map(|d| format!("Environment=DISPLAY={d}\n")).unwrap_or_default();
    format!(
        "[Unit]
Description=Jarvis (Rust) personal assistant: dashboard, API, reminders, Telegram, calls
After=network-online.target
Wants=network-online.target

[Service]
Type=simple
WorkingDirectory={folder}
ExecStart={program} serve{config}
Environment=PATH={home}/.local/bin:{home}/.cargo/bin:/usr/local/bin:/usr/bin:/bin
{display}Restart=on-failure
RestartSec=5
RestartPreventExitStatus={ALREADY_RUNNING}
SuccessExitStatus={ALREADY_RUNNING}

[Install]
WantedBy=default.target
",
        folder = quoted(folder),
        program = quoted(program),
        home = home.display(),
    )
}

/// A path for a unit file: systemd splits on spaces unless it is in quotes.
fn quoted(path: &Path) -> String {
    let text = path.display().to_string();
    if text.contains(char::is_whitespace) { format!("\"{text}\"") } else { text }
}

/// Write the unit (an existing one only with `force`); with `enable`, also reload systemd
/// and start it now and at every login. Returns what was done, line by line.
pub fn install(config: Option<&Path>, force: bool, enable: bool) -> Result<Vec<String>, String> {
    let path = unit_path();
    if path.exists() && !force {
        return Err(format!("{} already exists — use --force to overwrite", path.display()));
    }
    let config = config.and_then(|c| std::fs::canonicalize(c).ok());
    let config = config.as_deref();
    let program = std::env::current_exe().map_err(|e| format!("this program's path: {e}"))?;
    let program = std::fs::canonicalize(&program).unwrap_or(program);
    let display = std::env::var("DISPLAY").ok().filter(|d| !d.is_empty());
    let text = unit_text(&program, &work_folder(config), config, display.as_deref());
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder).map_err(|e| format!("{}: {e}", folder.display()))?;
    }
    std::fs::write(&path, text).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut done = vec![format!("wrote {}", path.display()), format!("runs {} serve", program.display())];
    if program.components().any(|part| part.as_os_str() == "debug") {
        done.push("note: this is a debug build; install from target/release/jarvis for everyday use".into());
    }
    if !enable {
        done.push(format!("next:\n  systemctl --user daemon-reload\n  systemctl --user enable --now {UNIT}"));
        return Ok(done);
    }
    for args in [vec!["--user", "daemon-reload"], vec!["--user", "enable", "--now", UNIT]] {
        let out = Command::new("systemctl").args(&args).output().map_err(|e| format!("systemctl: {e}"))?;
        if !out.status.success() {
            let why = if out.stderr.is_empty() { out.stdout } else { out.stderr };
            return Err(format!("systemctl {} failed: {}", args.join(" "), String::from_utf8_lossy(&why).trim()));
        }
    }
    done.push(format!("service enabled and started (status: systemctl --user status {UNIT})"));
    Ok(done)
}

/// "active", "inactive", "failed"…, or "not installed".
pub fn state() -> String {
    if !unit_path().exists() && !Path::new(PACKAGED_UNIT).exists() {
        return "not installed".into();
    }
    Command::new("systemctl")
        .args(["--user", "is-active", UNIT])
        .output()
        .map(|out| String::from_utf8_lossy(&out.stdout).trim().to_string())
        .unwrap_or_else(|e| format!("systemctl: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_unit_runs_serve_in_the_project_folder() {
        let folder = tempfile::tempdir().unwrap();
        let config = folder.path().join("config").join("jarvis.toml");
        std::fs::create_dir_all(config.parent().unwrap()).unwrap();
        std::fs::write(&config, "").unwrap();
        let root = std::fs::canonicalize(folder.path()).unwrap();
        assert_eq!(work_folder(Some(&config)), root);
        let text = unit_text(Path::new("/opt/my jarvis/jarvis"), &root, Some(&config), Some(":0"));
        assert!(text.contains("ExecStart=\"/opt/my jarvis/jarvis\" serve --config "));
        assert!(text.contains(&format!("WorkingDirectory={}", root.display())));
        assert!(text.contains("Environment=DISPLAY=:0\n"));
        assert!(text.contains(&format!("RestartPreventExitStatus={ALREADY_RUNNING}")));
        assert!(!unit_text(Path::new("/j"), &root, None, None).contains("DISPLAY"));
    }
}
