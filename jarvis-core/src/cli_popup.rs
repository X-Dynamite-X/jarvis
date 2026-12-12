//! `jarvis popup` and `jarvis word`: the small silent-ask window of a running Jarvis, the
//! word under the mouse explained in a card, and a keyboard shortcut for each (XFCE).

use std::collections::BTreeSet;
use std::process::{Command, Stdio};
use std::time::Duration;

use anyhow::{bail, Context, Result};
use serde_json::{json, Value};

use jarvis::config::Settings;
use jarvis::tools::exec::which;

/// A `jarvis` command a keyboard shortcut runs.
pub struct Shortcut {
    /// The subcommand, as typed after `jarvis`.
    command: &'static str,
    /// Tried in order; the first free one is bound.
    keys: &'static [&'static str],
    /// Bound by older versions, removed when found.
    old_keys: &'static [&'static str],
    /// What pressing it does, for the message.
    does: &'static str,
}

/// Super+Space first: Space is the same key in every keyboard layout. Alt+Shift+… never
/// works where Alt+Shift switches the layout, which is common on Arabic desktops.
pub const POPUP: Shortcut = Shortcut {
    command: "popup",
    keys: &["<Super>space", "<Primary><Alt>j", "<Super>j"],
    old_keys: &["<Alt><Shift>s"],
    does: "opens the silent ask window",
};

pub const WORD: Shortcut = Shortcut {
    command: "word",
    keys: &["<Primary><Alt>w", "<Super>w"],
    old_keys: &[],
    does: "explains the word under the mouse",
};

pub const GESTURES: Shortcut = Shortcut {
    command: "gestures",
    keys: &["<Super>g", "<Primary><Alt>g"],
    old_keys: &[],
    does: "turns hand gestures on and off",
};

/// Readable name: `<Primary><Alt>j` becomes `Ctrl+Alt+J`.
fn key_label(keys: &str) -> String {
    let keys = keys.replace("<Primary>", "<Ctrl>").replace('<', "");
    keys.split('>')
        .filter(|part| !part.is_empty())
        .map(|part| {
            let mut chars = part.chars();
            chars.next().map_or(String::new(), |first| first.to_uppercase().chain(chars).collect())
        })
        .collect::<Vec<_>>()
        .join("+")
}

/// Modifier sets an XKB layout toggle swallows (such as "alt+shift"), from `setxkbmap -query`.
fn blocked_by_layout(query: &str) -> BTreeSet<&'static str> {
    const PAIRS: [(&str, &str); 8] = [
        ("grp:alt_shift_toggle", "alt+shift"),
        ("grp:lalt_lshift_toggle", "alt+shift"),
        ("grp:ctrl_shift_toggle", "ctrl+shift"),
        ("grp:ctrl_alt_toggle", "alt+ctrl"),
        ("grp:win_space_toggle", "space+super"),
        ("grp:alt_space_toggle", "alt+space"),
        ("grp:ctrl_space_toggle", "ctrl+space"),
        ("grp:shift_caps_toggle", "shift"),
    ];
    PAIRS.iter().filter(|(option, _)| query.contains(option)).map(|(_, keys)| *keys).collect()
}

fn keys_blocked(keys: &str, blocked: &BTreeSet<&str>) -> bool {
    let label = key_label(keys).to_lowercase();
    let names: BTreeSet<&str> = label.split('+').collect();
    blocked.iter().any(|combo| combo.split('+').all(|key| names.contains(key)))
}

fn layout_switch_keys() -> BTreeSet<&'static str> {
    let query = Command::new("setxkbmap").arg("-query").output().map(|o| String::from_utf8_lossy(&o.stdout).into_owned());
    blocked_by_layout(&query.unwrap_or_default())
}

/// `xfconf-query` on one custom shortcut: its command, or with `extra` a change to it.
fn xfconf(shortcut: &str, extra: &[&str]) -> std::io::Result<std::process::Output> {
    Command::new("xfconf-query")
        .args(["-c", "xfce4-keyboard-shortcuts", "-p", &format!("/commands/custom/{shortcut}")])
        .args(extra)
        .output()
}

/// The command bound to `shortcut`, empty when none.
fn bound(shortcut: &str) -> std::io::Result<String> {
    Ok(String::from_utf8_lossy(&xfconf(shortcut, &[])?.stdout).trim().to_string())
}

/// A shortcut command that runs `jarvis <subcommand>` (this one's, or Python Jarvis's).
fn is_ours(command: &str, subcommand: &str) -> bool {
    command.contains("jarvis") && command.split_whitespace().any(|word| word == subcommand)
}

/// Said on the desktop too: started from a shortcut there is no terminal.
fn tell(message: &str) {
    if which("notify-send").is_some() {
        let _ = Command::new("notify-send").args(["Jarvis", message]).status();
    }
}

fn running(settings: &Settings) -> Result<jarvis::server::Running> {
    jarvis::server::running(&settings.app.data_path()).ok_or_else(|| {
        let message = "جارفيس لا يعمل الآن. شغّله أولًا: jarvis serve";
        tell(message);
        anyhow::anyhow!(message)
    })
}

pub fn popup(settings: &Settings, install_hotkey: bool, keys: &str, remove_hotkey: bool) -> Result<()> {
    if install_hotkey || remove_hotkey {
        return hotkey(&POPUP, keys, remove_hotkey);
    }
    let server = running(settings)?;
    let url = format!("{}/ask?token={}", server.url, server.token);
    for browser in ["brave-browser", "brave", "google-chrome", "chromium"] {
        if let Some(path) = which(browser) {
            Command::new(path)
                .args([format!("--app={url}"), "--window-size=520,420".into()])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()?;
            return Ok(());
        }
    }
    Command::new("xdg-open").arg(&url).spawn()?;
    Ok(())
}

/// The word under the mouse, explained in a card beside it. The running Jarvis shows the
/// card; the answer is printed too, for a terminal.
pub async fn word(settings: &Settings, install_hotkey: bool, keys: &str, remove_hotkey: bool) -> Result<()> {
    if install_hotkey || remove_hotkey {
        return hotkey(&WORD, keys, remove_hotkey);
    }
    let server = running(settings)?;
    let reply = reqwest::Client::new()
        .post(format!("{}/api/ask", server.url))
        .bearer_auth(&server.token)
        .json(&json!({"mode": "word"}))
        .timeout(Duration::from_secs(120))
        .send()
        .await
        .context("Jarvis did not answer")?;
    let ok = reply.status().is_success();
    let body: Value = reply.json().await.unwrap_or_default();
    let text = body.get(if ok { "answer" } else { "detail" }).and_then(Value::as_str).unwrap_or_default();
    if !ok {
        tell(text);
        bail!("{text}");
    }
    println!("{text}");
    Ok(())
}

/// Gesture mode of the running Jarvis: `on`, `off`, `status`, or flipped (from a shortcut).
pub async fn gestures(settings: &Settings, state: Option<&str>, install_hotkey: bool, keys: &str, remove_hotkey: bool) -> Result<()> {
    if install_hotkey || remove_hotkey {
        return hotkey(&GESTURES, keys, remove_hotkey);
    }
    let server = running(settings)?;
    let url = format!("{}/api/gestures", server.url);
    let client = reqwest::Client::new();
    let request = match state {
        Some("status") => client.get(&url),
        Some("on") => client.post(&url).json(&json!({"on": true})),
        Some("off") => client.post(&url).json(&json!({"on": false})),
        None => client.post(&url).json(&json!({})),
        Some(other) => bail!("unknown state {other:?}: on, off or status"),
    };
    let reply = request.bearer_auth(&server.token).timeout(Duration::from_secs(10)).send().await.context("Jarvis did not answer")?;
    let ok = reply.status().is_success();
    let body: Value = reply.json().await.unwrap_or_default();
    if !ok {
        let text = body.get("detail").and_then(Value::as_str).unwrap_or("gestures failed");
        tell(text);
        bail!("{text}");
    }
    let active = body["active"].as_bool().unwrap_or(false);
    let text = body["text"].as_str().map_or_else(|| format!("gesture mode {}", if active { "on" } else { "off" }), str::to_string);
    if state.is_none() {
        // From a shortcut there is no terminal to read.
        tell(if active { "التحكم بالإيماءات يعمل ✋" } else { "التحكم بالإيماءات متوقف" });
    }
    println!("{text}");
    Ok(())
}

fn hotkey(spec: &Shortcut, keys: &str, remove: bool) -> Result<()> {
    if which("xfconf-query").is_none() {
        bail!("xfconf-query not found: add the shortcut in your desktop settings");
    }
    let mut gone = vec![];
    let mut known: Vec<&str> = spec.keys.iter().chain(spec.old_keys).copied().collect();
    if !keys.is_empty() && !known.contains(&keys) {
        known.push(keys);
    }
    for shortcut in known {
        if is_ours(&bound(shortcut)?, spec.command) {
            xfconf(shortcut, &["-r"])?;
            gone.push(key_label(shortcut));
        }
    }
    if remove {
        println!("✓ removed {}", if gone.is_empty() { "nothing".into() } else { gone.join(", ") });
        return Ok(());
    }
    let program = std::env::current_exe()?;
    let command = format!("{} {}", program.display(), spec.command);
    let blocked = layout_switch_keys();
    let choices: Vec<&str> = if keys.is_empty() { spec.keys.to_vec() } else { vec![keys] };
    for shortcut in choices {
        if keys_blocked(shortcut, &blocked) {
            println!("{}: those keys switch your keyboard layout", key_label(shortcut));
            continue;
        }
        let used_by = bound(shortcut)?;
        if !used_by.is_empty() {
            println!("{} is already used by: {used_by}", key_label(shortcut));
            continue;
        }
        let done = xfconf(shortcut, &["-n", "-t", "string", "-s", &command])?;
        if !done.status.success() {
            bail!("{}", String::from_utf8_lossy(&done.stderr).trim());
        }
        println!("✓ {} {}", key_label(shortcut), spec.does);
        return Ok(());
    }
    bail!("no free shortcut: choose one with --keys '<Super>F9'")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcuts_read_like_keys() {
        assert_eq!(key_label("<Primary><Alt>j"), "Ctrl+Alt+J");
        assert_eq!(key_label("<Super>space"), "Super+Space");
    }

    #[test]
    fn layout_toggles_rule_out_their_keys() {
        let blocked = blocked_by_layout("rules: evdev\noptions: grp:alt_shift_toggle,grp:win_space_toggle\n");
        assert!(keys_blocked("<Alt><Shift>s", &blocked));
        assert!(keys_blocked("<Super>space", &blocked));
        assert!(!keys_blocked("<Primary><Alt>j", &blocked));
        assert!(blocked_by_layout("").is_empty());
    }

    #[test]
    fn only_our_own_shortcuts_are_removed() {
        assert!(is_ours("/usr/bin/jarvis popup", "popup"));
        assert!(is_ours("/usr/bin/python3 -m jarvis.cli.main popup --port 8765", "popup"));
        assert!(!is_ours("xfce4-popup-whiskermenu", "popup"));
        assert!(is_ours("/usr/bin/jarvis word", "word"));
        assert!(!is_ours("/usr/bin/jarvis popup", "word"));
        assert!(!is_ours("/usr/bin/jarvis-word-helper", "word"));
    }
}
