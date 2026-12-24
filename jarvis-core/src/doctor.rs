//! `jarvis doctor`: is everything Jarvis needs in place? Config, data folder, memory, the
//! running server and service, Telegram, Twring, speech, system tools and the providers.
//!
//! Nothing here asks a model or runs an agent: providers only list their models, and the
//! agents (Claude Code, OpenCode, Antigravity) are only looked for on the PATH.

use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use crate::runtime::Runtime;
use crate::studio::models::Work;
use crate::studio::Studio;
use crate::tools::exec::which;

/// The programs the system tools use, and what for.
pub const SYSTEM_TOOLS: &[(&str, &str)] = &[
    ("xdotool", "keyboard automation"),
    ("pactl", "volume control"),
    ("notify-send", "desktop notifications"),
    ("playerctl", "media control"),
    ("brightnessctl", "screen brightness"),
    ("wmctrl", "window management"),
    ("xclip", "clipboard"),
    ("ffmpeg", "audio format conversion"),
    ("xdg-open", "opening addresses and files"),
];

pub struct Check {
    pub label: String,
    pub ok: bool,
    pub detail: String,
}

fn check(label: &str, ok: bool, detail: impl Into<String>) -> Check {
    Check { label: label.into(), ok, detail: detail.into() }
}

fn set(name: &str) -> bool {
    std::env::var(name).is_ok_and(|v| !v.trim().is_empty())
}

/// Can Jarvis write in its data folder, and is it closed to other users?
pub fn data_folder(data: &Path) -> Vec<Check> {
    let shown = data.display().to_string();
    let probe = data.join(".write-test");
    if let Err(e) = std::fs::create_dir_all(data).and_then(|_| std::fs::write(&probe, "ok")) {
        return vec![check("Data folder", false, format!("{shown}: {e}"))];
    }
    let _ = std::fs::remove_file(&probe);
    let mode = std::fs::metadata(data).map(|m| m.permissions().mode() & 0o777).unwrap_or(0);
    vec![
        check("Data folder", true, shown),
        check("Data privacy", mode & 0o077 == 0, if mode & 0o077 == 0 { "0700".into() } else { format!("open to other users: {mode:o}") }),
    ]
}

/// The programs missing from the PATH.
pub fn missing_tools() -> Vec<&'static str> {
    SYSTEM_TOOLS.iter().filter(|(name, _)| which(name).is_none()).map(|(name, _)| *name).collect()
}

fn here(runtime: &Runtime) -> Vec<Check> {
    let settings = &runtime.settings;
    let data = settings.app.data_path();
    let mut checks = Vec::new();
    let config = settings.config_path.as_ref();
    checks.push(check(
        "Config file",
        config.is_some_and(|c| c.is_file()),
        config.map_or("none found (defaults)".into(), |c| c.display().to_string()),
    ));
    checks.push(check("System prompt", !settings.system_prompt.trim().is_empty(), format!("{} characters", settings.system_prompt.chars().count())));
    checks.extend(data_folder(&data));
    checks.push(match &runtime.memory {
        None => check("Memory", true, "off in config"),
        Some(memory) => match memory.stats() {
            Ok(stats) => check("Memory", true, format!("{} facts · {} saved turns", stats["facts"], stats["turns"])),
            Err(e) => check("Memory", false, e.to_string()),
        },
    });
    let log = crate::logs::log_file(&data);
    checks.push(check("Log file", true, if log.is_file() { log.display().to_string() } else { format!("{} (made on the next run)", log.display()) }));
    checks.push(match crate::server::running(&data) {
        Some(server) => check("Jarvis server", true, format!("running (pid {}) at {}", server.pid, server.url)),
        None => check("Jarvis server", true, "not running"),
    });
    let service = crate::service::state();
    checks.push(check("Start at login", service != "failed", format!("{} ({})", service, crate::service::UNIT)));
    checks.push(studio(&runtime.studio));
    checks.push(studio_sounds(&runtime.studio));
    checks.push(check("Games", true, runtime.games.engine.missing().unwrap_or_else(|| format!("Godot at {}", runtime.games.engine.program().display()))));
    checks
}

/// The picture studio: optional, so a missing engine is told but is no fault.
fn studio(studio: &Studio) -> Check {
    if !studio.engine.installed() {
        return check("Studio", true, "no engine ([studio] engine)");
    }
    match (studio.models.for_work(Work::Create), studio.models.for_work(Work::Edit)) {
        (Ok(create), Ok(edit)) => check("Studio", true, format!("creates with {} · changes with {}", create.name, edit.name)),
        (Err(problem), _) | (_, Err(problem)) => check("Studio", false, problem),
    }
}

/// Its sounds: optional too.
fn studio_sounds(studio: &Studio) -> Check {
    let ready = |work, does: &str| match studio.sound_models.for_work(work) {
        Ok(card) => match (studio.programs.missing(card.engine), studio.sound_models.missing(&card).is_empty()) {
            (Some(program), _) => format!("no {does} ({} is not there)", program.display()),
            (None, false) => format!("no {does} (files of {} are missing)", card.name),
            (None, true) => format!("{does} with {}", card.name),
        },
        Err(_) => format!("no {does} model"),
    };
    check("Studio sounds", true, format!("{} · {}", ready(Work::Music, "music"), ready(Work::Effect, "effects")))
}

fn connectors(runtime: &Runtime) -> Vec<Check> {
    let settings = &runtime.settings;
    let mut checks = Vec::new();
    let telegram = if !settings.telegram.enabled {
        check("Telegram", true, "off in config")
    } else {
        let missing: Vec<&str> = ["TELEGRAM_BOT_TOKEN", "TELEGRAM_ALLOWED_USERS"].into_iter().filter(|n| !set(n)).collect();
        if missing.is_empty() { check("Telegram", true, "token and owner set") } else { check("Telegram", false, format!("missing in .env: {}", missing.join(", "))) }
    };
    checks.push(telegram);
    checks.push(match (&runtime.twring, settings.twring.enabled) {
        (_, false) => check("Twring (calls)", true, "off in config"),
        (Some(link), true) if link.ready() => check("Twring (calls)", true, format!("paired · agent {}", link.agent())),
        (Some(_), true) => check("Twring (calls)", false, "not paired: run scripts/twring_setup.sh"),
        (None, true) => check("Twring (calls)", false, "node or the connector is missing"),
    });
    for agent in crate::connectors::agents::AGENTS {
        let found = agent.binary();
        let detail = found.map_or("not on PATH".into(), |p| p.display().to_string());
        checks.push(check(&format!("{} connector", agent.label), true, detail));
    }
    checks
}

fn speech(runtime: &Runtime) -> Vec<Check> {
    let settings = &runtime.settings;
    let engine = crate::voice::pipeline::voice_str(settings, "stt_engine");
    let stt = crate::voice::stt::Transcriber::new(&engine, &settings.app.data_path(), 1);
    let problem = stt.problem();
    let mut checks = vec![check("Speech to text", problem.is_empty(), if problem.is_empty() { stt.engine.clone() } else { problem })];
    let missing = missing_tools();
    checks.push(check("System tools", missing.is_empty(), if missing.is_empty() { "all present".into() } else { format!("missing: {}", missing.join(", ")) }));
    checks
}

/// The ElevenLabs key and what is left of its credits, when ElevenLabs is in use.
async fn elevenlabs_credits(runtime: &Runtime) -> Option<Check> {
    if !crate::voice::credits::in_use(&runtime.settings) {
        return None;
    }
    if !set("ELEVENLABS_API_KEY") {
        return Some(check("ElevenLabs key", false, "ELEVENLABS_API_KEY missing — edge will speak"));
    }
    Some(match runtime.voice_credits.get(true).await {
        Ok(credits) => {
            let warning = if credits.exhausted() {
                " — used up, edge fallback will speak"
            } else if credits.low() {
                " — running low"
            } else {
                ""
            };
            check("ElevenLabs credits", !credits.low(), format!("{}{warning}", credits.summary()))
        }
        Err(e) => check("ElevenLabs credits", false, format!("unknown — {e}")),
    })
}

/// Every check, the slow ones (devices, Hermes, providers) last.
pub async fn run(runtime: &Runtime) -> Vec<Check> {
    let mut checks = here(runtime);
    checks.extend(connectors(runtime));
    checks.extend(speech(runtime));
    if let Some(credits) = elevenlabs_credits(runtime).await {
        checks.push(credits);
    }
    let devices = crate::voice::audio::list_devices().await;
    let count = devices.as_array().map_or(0, Vec::len);
    checks.push(check("Audio devices", count > 0, format!("{count} devices")));
    let hermes = runtime.hermes.service.status().await;
    let state = hermes["state"].as_str().unwrap_or("");
    let problem = hermes["problem"].as_str().filter(|p| !p.is_empty()).or(hermes["error"].as_str()).unwrap_or("");
    checks.push(match state {
        "off" => check("Hermes", true, "off (settings → Hermes)"),
        _ => check("Hermes", problem.is_empty(), format!("{state} · {}", if problem.is_empty() { hermes["work_folder"].as_str().unwrap_or("") } else { problem })),
    });
    for provider in runtime.catalog.list_models().await {
        let label = format!("Provider {}", provider.name);
        checks.push(match provider.error {
            Some(e) => check(&label, false, e),
            None => check(&label, true, format!("{} models", provider.models.len())),
        });
    }
    checks
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_open_to_others_is_flagged() {
        let folder = tempfile::tempdir().unwrap();
        std::fs::set_permissions(folder.path(), std::fs::Permissions::from_mode(0o755)).unwrap();
        let checks = data_folder(folder.path());
        assert!(checks[0].ok && !checks[1].ok && checks[1].detail.contains("755"));
        std::fs::set_permissions(folder.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(data_folder(folder.path())[1].ok);
        assert!(!folder.path().join(".write-test").exists());
    }
}
