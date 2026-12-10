//! `jarvis popup`: the small silent-ask window of a running Jarvis, and a keyboard shortcut
//! for it (XFCE).

use std::collections::BTreeSet;
use std::process::{Command, Stdio};

use anyhow::{bail, Result};

use jarvis::config::Settings;
use jarvis::tools::exec::which;

/// Super+Space first: Space is the same key in every keyboard layout. Alt+Shift+… never
/// works where Alt+Shift switches the layout, which is common on Arabic desktops.
const POPUP_KEYS: [&str; 3] = ["<Super>space", "<Primary><Alt>j", "<Super>j"];
/// Bound by older versions.
const OLD_POPUP_KEYS: &str = "<Alt><Shift>s";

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

/// A shortcut command that opens a Jarvis popup (this one's, or Python Jarvis's).
fn is_ours(command: &str) -> bool {
    command.contains("jarvis") && command.contains("popup")
}

pub fn run(settings: &Settings, install_hotkey: bool, keys: &str, remove_hotkey: bool) -> Result<()> {
    if install_hotkey || remove_hotkey {
        return hotkey(keys, remove_hotkey);
    }
    let Some(server) = jarvis::server::running(&settings.app.data_path()) else {
        // Started from a shortcut there is no terminal, so say it on the desktop too.
        let message = "جارفيس لا يعمل الآن. شغّله أولًا: jarvis serve";
        if which("notify-send").is_some() {
            let _ = Command::new("notify-send").args(["Jarvis", message]).status();
        }
        bail!(message);
    };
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

fn hotkey(keys: &str, remove: bool) -> Result<()> {
    if which("xfconf-query").is_none() {
        bail!("xfconf-query not found: add the shortcut in your desktop settings");
    }
    let mut gone = vec![];
    let mut known: Vec<&str> = POPUP_KEYS.into_iter().chain([OLD_POPUP_KEYS]).collect();
    if !keys.is_empty() && !known.contains(&keys) {
        known.push(keys);
    }
    for shortcut in known {
        if is_ours(&bound(shortcut)?) {
            xfconf(shortcut, &["-r"])?;
            gone.push(key_label(shortcut));
        }
    }
    if remove {
        println!("✓ removed {}", if gone.is_empty() { "nothing".into() } else { gone.join(", ") });
        return Ok(());
    }
    let program = std::env::current_exe()?;
    let command = format!("{} popup", program.display());
    let blocked = layout_switch_keys();
    let choices: Vec<&str> = if keys.is_empty() { POPUP_KEYS.to_vec() } else { vec![keys] };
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
        println!("✓ {} opens the silent ask window", key_label(shortcut));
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
    fn only_jarvis_popups_are_removed() {
        assert!(is_ours("/usr/bin/jarvis popup"));
        assert!(is_ours("/usr/bin/python3 -m jarvis.cli.main popup --port 8765"));
        assert!(!is_ours("xfce4-popup-whiskermenu"));
    }
}
