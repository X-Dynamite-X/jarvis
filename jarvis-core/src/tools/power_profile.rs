//! The machine's power profile (performance, balanced, power-saver) through
//! power-profiles-daemon, and full performance by itself while a game is played.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use serde_json::{json, Value};

use super::exec::which;
use super::settings_undo::{remember, Setting};
use super::system::cmd;
use super::{arg_str, schema, Registry, Tool};
use crate::permissions::Risk;

const PROFILES: [&str; 3] = ["performance", "balanced", "power-saver"];
/// `[desktop] game_performance`.
pub static FOR_GAMES: AtomicBool = AtomicBool::new(true);
/// What was set before the game, to go back to.
static BEFORE_GAME: Mutex<Option<String>> = Mutex::new(None);

async fn current() -> Result<String, String> {
    if which("powerprofilesctl").is_none() {
        return Err("power profiles need power-profiles-daemon (sudo apt install power-profiles-daemon)".into());
    }
    let out = cmd(&["powerprofilesctl", "get"], 8, None).await;
    if out.code == 0 { Ok(out.stdout) } else { Err(out.stderr) }
}

pub async fn set(profile: &str) -> Result<(), String> {
    let out = cmd(&["powerprofilesctl", "set", profile], 8, None).await;
    if out.code == 0 { Ok(()) } else { Err(format!("{profile}: {}", if out.stderr.is_empty() { out.stdout } else { out.stderr })) }
}

async fn tool(args: Value) -> Result<String, String> {
    let before = current().await?;
    let wanted = arg_str(&args, "profile");
    if wanted.is_empty() {
        return Ok(format!("power profile: {before}"));
    }
    if !PROFILES.contains(&wanted.as_str()) {
        return Err(format!("profile must be one of {}", PROFILES.join(", ")));
    }
    set(&wanted).await?;
    remember(Setting::PowerProfile(before));
    Ok(format!("power profile: {wanted}"))
}

/// A game started (full performance, unless on battery) or ended (back as it was).
pub fn game(playing: bool) {
    if !FOR_GAMES.load(Ordering::Relaxed) || which("powerprofilesctl").is_none() {
        return;
    }
    let Ok(runtime) = tokio::runtime::Handle::try_current() else { return };
    runtime.spawn(async move {
        let before = BEFORE_GAME.lock().unwrap().take();
        if !playing {
            if let Some(before) = before {
                let _ = set(&before).await;
            }
            return;
        }
        // Told twice about the same game: keep what was there before it.
        if before.is_some() {
            *BEFORE_GAME.lock().unwrap() = before;
            return;
        }
        if crate::knowledge::on_battery() {
            return;
        }
        if let Ok(now) = current().await.and_then(|now| if now == PROFILES[0] { Err(String::new()) } else { Ok(now) }) {
            match set(PROFILES[0]).await {
                Ok(()) => *BEFORE_GAME.lock().unwrap() = Some(now),
                Err(e) => tracing::warn!("performance for the game: {e}"),
            }
        }
    });
}

pub fn register(registry: &mut Registry) {
    registry.add(Tool::new("power_profile", "Read or set the power profile: performance (fastest, hot), balanced, power-saver (longest battery).",
        schema(json!({"profile": {"type": "string", "enum": PROFILES, "description": "empty: say which is set"}}), &[]), Risk::Safe, tool));
}
