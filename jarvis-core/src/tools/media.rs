//! Media players through MPRIS on the session bus: play, pause, next, and open a song.
//!
//! Talks to the players directly with `gdbus` (part of GLib, always there on a desktop), so
//! nothing like `playerctl` has to be installed, and no shell command is needed: a model
//! that reaches for `dbus-send` in a terminal would need a question every time.

use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

use regex::Regex;
use serde_json::{json, Value};

use super::apps::{open_app, AppCatalog};
use super::exec::run;
use super::{arg_str, schema, Registry, Tool};
use crate::permissions::Risk;

const PREFIX: &str = "org.mpris.MediaPlayer2.";
const PATH: &str = "/org/mpris/MediaPlayer2";
const PLAYER: &str = "org.mpris.MediaPlayer2.Player";
const ACTIONS: &[(&str, &str)] = &[
    ("next", "Next"), ("pause", "Pause"), ("play", "Play"), ("play_pause", "PlayPause"), ("prev", "Previous"),
    ("previous", "Previous"), ("stop", "Stop"), ("toggle", "PlayPause"),
];
const START_WAIT: Duration = Duration::from_secs(15);
static URI: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^(spotify:[a-z]+:[\w:%.+-]+|https://open\.spotify\.com/[\w/?=&%.-]+)$").unwrap()
});
static QUOTED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"'([^']+)'").unwrap());
static STATUS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"'(\w+)'").unwrap());

async fn gdbus(args: &[&str]) -> Result<String, String> {
    let argv: Vec<String> = ["gdbus", "call", "--session"].iter().chain(args).map(|s| (*s).to_string()).collect();
    let out = run(&argv, Duration::from_secs(8), None, None, None).await;
    if out.code != 0 {
        let detail = [out.stderr.trim(), out.stdout.trim()].into_iter().find(|d| !d.is_empty()).map(str::to_string);
        return Err(detail.unwrap_or_else(|| format!("gdbus exit {}", out.code)));
    }
    Ok(out.stdout)
}

/// Bus names of the running players, without the MPRIS prefix ("spotify").
async fn players() -> Result<Vec<String>, String> {
    let out = gdbus(&[
        "--dest", "org.freedesktop.DBus", "--object-path", "/org/freedesktop/DBus",
        "--method", "org.freedesktop.DBus.ListNames",
    ])
    .await?;
    Ok(QUOTED.captures_iter(&out).filter_map(|c| c[1].strip_prefix(PREFIX).map(str::to_string)).collect())
}

async fn status(player: &str) -> String {
    let dest = format!("{PREFIX}{player}");
    let method = ["--method", "org.freedesktop.DBus.Properties.Get", PLAYER, "PlaybackStatus"];
    let out = gdbus(&[&["--dest", &dest, "--object-path", PATH][..], &method].concat()).await.unwrap_or_default();
    STATUS.captures(&out).map(|c| c[1].to_string()).unwrap_or_default()
}

async fn call(player: &str, method: &str, args: &[&str]) -> Result<(), String> {
    let (dest, method) = (format!("{PREFIX}{player}"), format!("{PLAYER}.{method}"));
    gdbus(&[&["--dest", &dest, "--object-path", PATH, "--method", &method][..], args].concat()).await.map(|_| ())
}

/// The player asked for, else the one playing, else the only/first one.
async fn choose(wanted: &str) -> Result<String, String> {
    let running = players().await?;
    if running.is_empty() {
        return Err("no media player is running".into());
    }
    let wanted = wanted.trim().to_lowercase();
    if !wanted.is_empty() {
        return running
            .iter()
            .find(|p| p.to_lowercase().contains(&wanted))
            .cloned()
            .ok_or_else(|| format!("{wanted} is not running; running players: {}", running.join(", ")));
    }
    for player in &running {
        if status(player).await == "Playing" {
            return Ok(player.clone());
        }
    }
    Ok(running[0].clone())
}

/// A Spotify link or id as given, or a search for the words.
pub fn spotify_uri(text: &str) -> String {
    let text = text.trim();
    if URI.is_match(text) {
        return text.to_string();
    }
    let words: String = text.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(200).collect();
    format!("spotify:search:{}", super::web::percent_encode(&words))
}

async fn control(arguments: Value) -> Result<String, String> {
    let given = arg_str(&arguments, "action");
    let action = if given.is_empty() { "play_pause".into() } else { given.to_lowercase().replace('-', "_") };
    let Some((_, method)) = ACTIONS.iter().find(|(name, _)| *name == action) else {
        let names: Vec<&str> = ACTIONS.iter().map(|(name, _)| *name).collect();
        return Err(format!("action must be one of {}", names.join(", ")));
    };
    let player = choose(&arg_str(&arguments, "player")).await?;
    call(&player, method, &[]).await?;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let now = status(&player).await;
    Ok(format!("{player}: {action} ({})", if now.is_empty() { "sent" } else { &now }))
}

async fn play(catalog: Arc<AppCatalog>, arguments: Value) -> Result<String, String> {
    let what = arg_str(&arguments, "what").trim().to_string();
    if what.is_empty() {
        return Err("say which song, album, artist or link".into());
    }
    let running = |list: Result<Vec<String>, String>| list.is_ok_and(|l| l.iter().any(|p| p == "spotify"));
    if !running(players().await) {
        let app = catalog.find("spotify").ok_or("Spotify is not installed")?;
        open_app(&catalog, &app, false).await?;
        let begun = Instant::now();
        while !running(players().await) {
            if begun.elapsed() > START_WAIT {
                return Err("Spotify started but did not answer yet; try again in a moment".into());
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    }
    let uri = spotify_uri(&what);
    call("spotify", "OpenUri", &[&uri]).await?;
    if uri.starts_with("spotify:search:") {
        return Ok(format!(
            "opened the Spotify search for {}; the results are on screen. Spotify does not start a \
             search result by itself: the user picks one, or give a link",
            crate::pyjson::repr(&what)
        ));
    }
    Ok(format!("Spotify is opening {uri}"))
}

pub fn register(registry: &mut Registry, catalog: &Arc<AppCatalog>) {
    let mut actions: Vec<&str> = ACTIONS.iter().map(|(name, _)| *name).collect();
    actions.sort();
    registry.add(
        Tool::new(
            "media_control",
            "Play, pause, next, previous or stop the music or video player (Spotify, VLC, a browser…). \
             Never use a terminal command for this.",
            schema(
                json!({"action": {"type": "string", "enum": actions},
                       "player": {"type": "string", "description": "e.g. spotify; empty = the active one"}}),
                &["action"],
            ),
            Risk::Safe,
            control,
        )
        .with_summary(|a| format!("التحكم بالتشغيل: {} {}", arg_str(a, "action"), arg_str(a, "player")).trim().to_string()),
    );
    let catalog = catalog.clone();
    registry.add(
        Tool::new(
            "spotify_play",
            "Open a song, album, artist or playlist in Spotify (it is started if needed): a Spotify link or \
             id plays it, words open Spotify's search for them. Never use a terminal command for Spotify.",
            schema(json!({"what": {"type": "string"}}), &["what"]),
            Risk::Safe,
            move |a| play(catalog.clone(), a),
        )
        .with_summary(|a| format!("Spotify: {}", arg_str(a, "what")))
        .timeout(Some(Duration::from_secs(40))),
    );
}

// -- the same thing typed as a command -----------------------------------------------
static PLAIN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"^[\w\s:=./'"%+,-]+$"#).unwrap());
static NAME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\w+$").unwrap());

/// The player a plain MPRIS command talks to ("" if it is anything else).
///
/// Models often write `dbus-send … org.mpris.MediaPlayer2.Player.Play` for the terminal.
/// When it is only that, with no pipes, redirections or second command, it is the same as
/// pressing play in the app, and the app's own permission can decide.
pub fn mpris_command(command: &str) -> String {
    if !PLAIN.is_match(command) || command.contains('\n') {
        return String::new();
    }
    let Some(words) = shlex::split(command) else { return String::new() };
    let Some((first, rest)) = words.split_first() else { return String::new() };
    if first == "playerctl" {
        let presses = ["play", "pause", "play-pause", "next", "previous", "stop"];
        return match rest {
            [flag, player, press] if (flag == "-p" || flag == "--player") && presses.contains(&press.as_str()) => player.clone(),
            _ => String::new(),
        };
    }
    if first != "dbus-send" {
        return String::new();
    }
    let (mut player, mut path, mut method) = (String::new(), String::new(), String::new());
    let dest = format!("--dest={PREFIX}");
    for word in rest {
        if let Some(name) = word.strip_prefix(&dest) {
            player = name.into();
        } else if ["--print-reply", "--session", "--type=method_call"].contains(&word.as_str()) {
            continue;
        } else if word.starts_with('/') {
            path = word.clone();
        } else if let Some(name) = word.strip_prefix(&format!("{PLAYER}.")).filter(|_| method.is_empty()) {
            method = name.into();
        } else if word.starts_with("string:") && method == "OpenUri" {
            continue;
        } else {
            return String::new();
        }
    }
    let known = ["Play", "Pause", "PlayPause", "Next", "Previous", "Stop", "OpenUri"];
    if path == PATH && known.contains(&method.as_str()) && NAME.is_match(&player) { player } else { String::new() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_and_uris() {
        assert_eq!(mpris_command("playerctl -p spotify next"), "spotify");
        assert_eq!(mpris_command("playerctl next"), "");
        let send = "dbus-send --print-reply --dest=org.mpris.MediaPlayer2.spotify /org/mpris/MediaPlayer2 org.mpris.MediaPlayer2.Player.PlayPause";
        assert_eq!(mpris_command(send), "spotify");
        assert_eq!(mpris_command(&format!("{send}; rm -rf ~")), "");
        assert_eq!(mpris_command(&send.replace("PlayPause", "Quit")), "");
        assert_eq!(spotify_uri(" fairuz  نسم علينا "), "spotify:search:fairuz%20%D9%86%D8%B3%D9%85%20%D8%B9%D9%84%D9%8A%D9%86%D8%A7");
        assert_eq!(spotify_uri("https://open.spotify.com/track/abc"), "https://open.spotify.com/track/abc");
    }
}
