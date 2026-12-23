//! The desktop: time, machine facts, volume, brightness, windows, clipboard, keys,
//! notifications, processes, power, battery, network, timers and screenshots.
//! Linux tools are called by name (pactl, wmctrl, xdotool, brightnessctl, nmcli…).

use std::path::{Path, PathBuf};
use std::time::Duration;

use regex::Regex;
use serde_json::{json, Value};

use super::exec::{detach, run, which};
use super::settings_undo::{remember, Setting};
use super::{arg_bool, arg_i64, arg_str, schema, Assessment, Registry, Tool};
use crate::events::EventBus;
use crate::permissions::Risk;

pub(crate) async fn cmd(argv: &[&str], timeout: u64, stdin: Option<&str>) -> super::exec::Output {
    let argv: Vec<String> = argv.iter().map(|s| s.to_string()).collect();
    run(&argv, Duration::from_secs(timeout), None, stdin, None).await
}

fn failure(out: &super::exec::Output, what: &str) -> String {
    let detail = if out.stderr.is_empty() { &out.stdout } else { &out.stderr };
    format!("{what} failed (exit {}): {}", out.code, detail.chars().take(400).collect::<String>())
}

fn percent(text: &str) -> Option<u32> {
    Regex::new(r"(\d{1,3})%").ok()?.captures(text)?.get(1)?.as_str().parse().ok()
}

fn read_sys(path: &Path) -> String {
    std::fs::read_to_string(path).map(|s| s.trim().to_string()).unwrap_or_default()
}

fn uptime_text() -> String {
    let Some(seconds) = read_sys(Path::new("/proc/uptime"))
        .split_whitespace()
        .next()
        .and_then(|s| s.parse::<f64>().ok())
    else {
        return "unknown".into();
    };
    let seconds = seconds as u64;
    let (days, hours, minutes) = (seconds / 86_400, seconds % 86_400 / 3600, seconds % 3600 / 60);
    let mut parts = vec![];
    if days > 0 {
        parts.push(format!("{days}d"));
    }
    if hours > 0 || days > 0 {
        parts.push(format!("{hours}h"));
    }
    parts.push(format!("{minutes}m"));
    parts.join(" ")
}

pub fn meminfo() -> (u64, u64) {
    let text = read_sys(Path::new("/proc/meminfo"));
    let field = |name: &str| {
        text.lines()
            .find(|l| l.starts_with(name))
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(0)
            * 1024
    };
    (field("MemTotal:"), field("MemAvailable:"))
}

fn os_name() -> String {
    read_sys(Path::new("/etc/os-release"))
        .lines()
        .find_map(|l| l.strip_prefix("PRETTY_NAME=").map(|v| v.trim_matches('"').to_string()))
        .unwrap_or_else(|| "Linux".into())
}

async fn system_info() -> Result<String, String> {
    let host = read_sys(Path::new("/proc/sys/kernel/hostname"));
    let kernel = read_sys(Path::new("/proc/sys/kernel/osrelease"));
    let load = read_sys(Path::new("/proc/loadavg"));
    let load: Vec<&str> = load.split_whitespace().take(3).collect();
    let (total, available) = meminfo();
    let gib = |b: u64| b as f64 / 1024f64.powi(3);
    let cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(0);
    let df = cmd(&["df", "-h", "--output=avail,size,pcent", dirs::home_dir().unwrap_or_default().to_str().unwrap_or("/")], 5, None).await;
    let disk = df.stdout.lines().nth(1).map(|l| l.split_whitespace().collect::<Vec<_>>().join(" ")).unwrap_or_else(|| "unknown".into());
    Ok(format!(
        "host: {host}\nos: {}\nkernel: {kernel}\nuptime: {}\ncpu: {cores} cores · load {}\n\
         memory: {:.1} GiB used of {:.1} GiB\ndisk (home): {disk} (free, size, used)",
        os_name(), uptime_text(), load.join(" "), gib(total.saturating_sub(available)), gib(total)
    ))
}

async fn get_volume() -> Result<String, String> {
    let out = cmd(&["pactl", "get-sink-volume", "@DEFAULT_SINK@"], 8, None).await;
    if out.code != 0 {
        return Ok(failure(&out, "reading volume"));
    }
    let suffix = if muted().await == Some(true) { " (muted)" } else { "" };
    Ok(format!("{}%{suffix}", percent(&out.stdout).map_or("?".into(), |p| p.to_string())))
}

async fn muted() -> Option<bool> {
    let out = cmd(&["pactl", "get-sink-mute", "@DEFAULT_SINK@"], 8, None).await;
    (out.code == 0).then(|| out.stdout.to_lowercase().contains("yes"))
}

async fn set_volume(args: Value) -> Result<String, String> {
    let before = percent(&cmd(&["pactl", "get-sink-volume", "@DEFAULT_SINK@"], 8, None).await.stdout);
    let level = wanted_volume(&args, before.map(i64::from))?;
    let out = cmd(&["pactl", "set-sink-volume", "@DEFAULT_SINK@", &format!("{level}%")], 8, None).await;
    if let Some(before) = before.filter(|_| out.code == 0) {
        remember(Setting::Volume(before));
    }
    if out.code != 0 { Err(failure(&out, "setting volume")) } else { Ok(format!("volume set to {level}%")) }
}

/// `level`, or `delta` from what it is now. A step up stops at 100%: only a level goes beyond.
fn wanted_volume(args: &Value, before: Option<i64>) -> Result<i64, String> {
    if args["level"].is_null() && !args["delta"].is_null() {
        let before = before.ok_or("the current volume is unknown")?;
        return Ok((before + arg_i64(args, "delta", 0)).clamp(0, before.max(100)));
    }
    Ok(arg_i64(args, "level", 50).clamp(0, 150))
}

async fn mute(args: Value) -> Result<String, String> {
    let mode = if arg_bool(&args, "toggle", true) { "toggle".to_string() } else {
        match arg_str(&args, "mode").as_str() { "" => "toggle".into(), m => m.to_string() }
    };
    let before = muted().await;
    let out = cmd(&["pactl", "set-sink-mute", "@DEFAULT_SINK@", &mode], 8, None).await;
    if let Some(before) = before.filter(|_| out.code == 0) {
        remember(Setting::Muted(before));
    }
    if out.code != 0 { Err(failure(&out, "muting")) } else { Ok("audio mute toggled".into()) }
}

async fn open_url(args: Value) -> Result<String, String> {
    let url = arg_str(&args, "url").trim().to_string();
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return Ok("only http(s) URLs are allowed".into());
    }
    detach(&["xdg-open".into(), url.clone()]).map_err(|e| e.to_string())?;
    Ok(format!("opened {url}"))
}

async fn list_windows() -> Result<String, String> {
    let out = cmd(&["wmctrl", "-l"], 8, None).await;
    if out.code != 0 {
        return Ok(failure(&out, "listing windows"));
    }
    let titles: Vec<String> = out
        .stdout
        .lines()
        .filter_map(|l| {
            let parts: Vec<&str> = l.splitn(4, char::is_whitespace).filter(|p| !p.is_empty()).collect();
            let rest = l.split_whitespace().skip(3).collect::<Vec<_>>().join(" ");
            (parts.len() >= 3 && !rest.is_empty()).then_some(rest)
        })
        .take(40)
        .collect();
    Ok(if titles.is_empty() {
        "no open windows".into()
    } else {
        titles.iter().map(|t| format!("- {t}")).collect::<Vec<_>>().join("\n")
    })
}

async fn window(args: Value, flag: &'static str, verb: &'static str) -> Result<String, String> {
    let title = arg_str(&args, "title").trim().to_string();
    if title.is_empty() {
        return Err("title is required".into());
    }
    let out = cmd(&["wmctrl", flag, &title], 8, None).await;
    Ok(if out.code != 0 { failure(&out, &format!("{verb} {title:?}")) } else { format!("{verb} {title:?}") })
}

/// Windows closed within `CLOSING_SPELL` of each other count as one clear-out.
const CLOSING_SPELL: Duration = Duration::from_secs(60);
/// The window that makes this many in a spell is asked about first: closing many at once
/// is rarely meant, and an unsaved one is lost.
const CLOSINGS_ASKED: usize = 3;
static CLOSED: std::sync::Mutex<Vec<std::time::Instant>> = std::sync::Mutex::new(Vec::new());

/// How many windows were closed in the last spell, the old ones forgotten.
fn closed_lately(closed: &mut Vec<std::time::Instant>, now: std::time::Instant) -> usize {
    closed.retain(|at| now.duration_since(*at) < CLOSING_SPELL);
    closed.len()
}

fn assess_closing(_: &Value) -> Assessment {
    let before = closed_lately(&mut CLOSED.lock().unwrap(), std::time::Instant::now());
    if before + 1 >= CLOSINGS_ASKED {
        return Assessment { risk: Risk::Write, reason: format!("النافذة رقم {} خلال دقيقة", before + 1), blocked: false };
    }
    Assessment::of(Risk::Safe)
}

async fn close_window(args: Value) -> Result<String, String> {
    let closed = window(args, "-c", "closed").await?;
    if !closed.contains("failed") {
        CLOSED.lock().unwrap().push(std::time::Instant::now());
    }
    Ok(closed)
}

/// A new line typed is Enter pressed: in a chat it sends.
fn assess_typing(args: &Value) -> Assessment {
    if arg_str(args, "text").contains(['\n', '\r']) {
        return Assessment { risk: Risk::Dangerous, reason: "فيه ضغط Enter: قد يرسل أو يؤكد".into(), blocked: false };
    }
    Assessment::of(Risk::Write)
}

/// Enter may send or confirm, Shift+Delete deletes for good.
fn assess_keys(args: &Value) -> Assessment {
    let keys = arg_str(args, "keys").to_lowercase();
    let pressed: Vec<&str> = keys.split(|c: char| c == '+' || c.is_whitespace()).collect();
    let has = |names: &[&str]| pressed.iter().any(|key| names.contains(key));
    let reason = if has(&["return", "enter", "kp_enter", "linefeed"]) {
        "Enter قد يرسل أو يؤكد"
    } else if has(&["shift", "shift_l", "shift_r"]) && has(&["delete", "kp_delete"]) {
        "حذف نهائي"
    } else {
        return Assessment::of(Risk::Write);
    };
    Assessment { risk: Risk::Dangerous, reason: reason.into(), blocked: false }
}

async fn type_text(args: Value) -> Result<String, String> {
    let text = arg_str(&args, "text");
    if text.is_empty() {
        return Ok("nothing to type".into());
    }
    let out = cmd(&["xdotool", "type", "--clearmodifiers", "--delay", "12", &text], 60, None).await;
    Ok(if out.code != 0 { failure(&out, "typing text") } else { format!("typed {} characters", text.chars().count()) })
}

async fn press_keys(args: Value) -> Result<String, String> {
    let keys = arg_str(&args, "keys").trim().to_string();
    if keys.is_empty() {
        return Ok("no keys given".into());
    }
    let out = cmd(&["xdotool", "key", "--clearmodifiers", &keys], 10, None).await;
    Ok(if out.code != 0 { failure(&out, "pressing keys") } else { format!("pressed {keys}") })
}

pub async fn notify_send(title: &str, body: &str) -> Result<String, String> {
    let out = cmd(&["notify-send", "-a", "Jarvis", title, body], 8, None).await;
    Ok(if out.code != 0 { failure(&out, "sending notification") } else { "notification sent".into() })
}

async fn get_brightness() -> Result<String, String> {
    let now = cmd(&["brightnessctl", "get"], 5, None).await;
    if now.code != 0 {
        return Ok(failure(&now, "reading brightness"));
    }
    let max = cmd(&["brightnessctl", "max"], 5, None).await;
    match (now.stdout.trim().parse::<f64>(), max.stdout.trim().parse::<f64>()) {
        (Ok(n), Ok(m)) if m > 0.0 => Ok(format!("brightness {}%", (n / m * 100.0).round())),
        _ => Ok(format!("brightness {}", now.stdout)),
    }
}

async fn set_brightness(args: Value) -> Result<String, String> {
    let target = if args.get("level").is_some_and(|v| !v.is_null()) {
        format!("{}%", arg_i64(&args, "level", 50).clamp(1, 100))
    } else {
        format!("{:+}%", arg_i64(&args, "delta", 10))
    };
    let before = cmd(&["brightnessctl", "get"], 5, None).await.stdout.trim().parse().ok();
    let out = cmd(&["brightnessctl", "set", &target], 5, None).await;
    if let Some(before) = before.filter(|_| out.code == 0) {
        remember(Setting::Brightness(before));
    }
    if out.code != 0 { Err(failure(&out, "setting brightness")) } else { Ok(format!("brightness set to {target}")) }
}

/// Lock the screen. `loginctl` says yes even when no locker listens to it, so the
/// desktop's own command goes first.
pub async fn lock_screen() -> Result<String, String> {
    // Asked of the running session: a systemd service is not told XDG_CURRENT_DESKTOP.
    let xfce = cmd(&["pgrep", "-x", "xfce4-session"], 5, None).await.code == 0;
    let mut ways = vec![vec!["loginctl", "lock-session"], vec!["xflock4"], vec!["dm-tool", "lock"]];
    if xfce {
        ways.swap(0, 1);
    }
    for argv in ways {
        if which(argv[0]).is_some() && cmd(&argv, 8, None).await.code == 0 {
            return Ok("screen locked".into());
        }
    }
    Err("could not lock the screen".into())
}

async fn clipboard_read() -> Result<String, String> {
    for argv in [vec!["xclip", "-selection", "clipboard", "-o"], vec!["xsel", "--clipboard", "--output"]] {
        if which(argv[0]).is_some() {
            let out = cmd(&argv, 8, None).await;
            if out.code == 0 {
                return Ok(if out.stdout.is_empty() { "(clipboard is empty)".into() } else { out.stdout });
            }
        }
    }
    Ok("no clipboard tool found (install xclip)".into())
}

async fn clipboard_write(args: Value) -> Result<String, String> {
    let text = arg_str(&args, "text");
    for argv in [vec!["xclip", "-selection", "clipboard"], vec!["xsel", "--clipboard", "--input"]] {
        if which(argv[0]).is_some() {
            let out = cmd(&argv, 8, Some(&text)).await;
            return Ok(if out.code == 0 {
                format!("copied {} characters to the clipboard", text.chars().count())
            } else {
                failure(&out, "writing clipboard")
            });
        }
    }
    Ok("no clipboard tool found (install xclip)".into())
}

async fn list_processes(args: Value) -> Result<String, String> {
    let limit = arg_i64(&args, "limit", 12).clamp(1, 50) as usize;
    let out = cmd(&["ps", "-eo", "pid,comm,%cpu,%mem,etime", "--sort=-%cpu"], 10, None).await;
    if out.code != 0 {
        return Ok(failure(&out, "listing processes"));
    }
    Ok(out.stdout.lines().take(limit + 1).collect::<Vec<_>>().join("\n"))
}

async fn kill_process(args: Value) -> Result<String, String> {
    if let Some(pid) = args["pid"].as_i64() {
        let out = cmd(&["kill", "-TERM", &pid.to_string()], 5, None).await;
        return Ok(if out.code != 0 { failure(&out, &format!("killing pid {pid}")) } else { format!("sent SIGTERM to pid {pid}") });
    }
    let name = arg_str(&args, "name").trim().to_string();
    if name.is_empty() {
        return Ok("provide a pid or a process name".into());
    }
    let out = cmd(&["pkill", "-TERM", "-x", &name], 5, None).await;
    Ok(match out.code {
        0 => format!("sent SIGTERM to {name}"),
        1 => format!("no process named {name:?}"),
        _ => failure(&out, &format!("killing {name}")),
    })
}

async fn power(args: Value) -> Result<String, String> {
    let action = arg_str(&args, "action").trim().to_lowercase();
    let argv: Vec<String> = match action.as_str() {
        "shutdown" | "poweroff" => vec!["systemctl".into(), "poweroff".into()],
        "reboot" | "restart" => vec!["systemctl".into(), "reboot".into()],
        "suspend" | "sleep" => vec!["systemctl".into(), "suspend".into()],
        "logout" if which("xfce4-session-logout").is_some() => {
            vec!["xfce4-session-logout".into(), "--logout".into()]
        }
        "logout" => match std::env::var("XDG_SESSION_ID") {
            Ok(id) if !id.trim().is_empty() => vec!["loginctl".into(), "terminate-session".into(), id],
            _ => vec!["loginctl".into(), "terminate-user".into(), std::env::var("USER").unwrap_or_default()],
        },
        _ => return Ok(format!("unknown power action {action:?}")),
    };
    detach(&argv).map_err(|e| e.to_string())?;
    Ok(format!("{action} requested"))
}

pub fn battery_report(root: &Path) -> String {
    let mut batteries: Vec<PathBuf> = std::fs::read_dir(root)
        .map(|d| d.flatten().map(|e| e.path()).filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("BAT"))).collect())
        .unwrap_or_default();
    batteries.sort();
    if batteries.is_empty() {
        return "no battery found (desktop or VM)".into();
    }
    let mut lines = vec![];
    for bat in &batteries {
        let capacity = read_sys(&bat.join("capacity"));
        let status = match read_sys(&bat.join("status")) { s if s.is_empty() => "Unknown".into(), s => s };
        let mut line = format!("{}: {}% · {status}", bat.file_name().unwrap().to_string_lossy(),
            if capacity.is_empty() { "?" } else { &capacity });
        let first = |a: &str, b: &str| { let v = read_sys(&bat.join(a)); if v.is_empty() { read_sys(&bat.join(b)) } else { v } };
        let (e, f, w) = (first("energy_now", "charge_now"), first("energy_full", "charge_full"), first("power_now", "current_now"));
        if let (Ok(e), Ok(f), Ok(w)) = (e.parse::<f64>(), f.parse::<f64>(), w.parse::<f64>()) {
            if w > 0.0 && status == "Discharging" {
                line.push_str(&format!(" · ~{:.1}h remaining", e / w));
            } else if w > 0.0 && status == "Charging" && f > e {
                line.push_str(&format!(" · ~{:.1}h to full", (f - e) / w));
            }
        }
        lines.push(line);
    }
    if let Ok(entries) = std::fs::read_dir(root) {
        let mut chargers: Vec<PathBuf> = entries.flatten().map(|e| e.path())
            .filter(|p| p.file_name().is_some_and(|n| { let n = n.to_string_lossy(); n.starts_with("AC") || n.starts_with("AD") }))
            .collect();
        chargers.sort();
        if let Some(online) = chargers.iter().map(|c| read_sys(&c.join("online"))).find(|o| !o.is_empty()) {
            lines.push(format!("charger: {}", if online == "1" { "connected" } else { "unplugged" }));
        }
    }
    lines.join("\n")
}

/// One `nmcli -t` row split on unescaped colons.
pub fn split_terse(row: &str) -> Vec<String> {
    let mut fields = vec![];
    let mut current = String::new();
    let mut chars = row.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => current.extend(chars.next()),
            ':' => fields.push(std::mem::take(&mut current)),
            other => current.push(other),
        }
    }
    fields.push(current);
    fields
}

async fn network_info() -> Result<String, String> {
    let mut lines = vec![];
    if which("nmcli").is_some() {
        let out = cmd(&["nmcli", "-t", "networking", "connectivity"], 8, None).await;
        if out.code == 0 && !out.stdout.is_empty() {
            lines.push(format!("connectivity: {}", out.stdout));
        }
        let out = cmd(&["nmcli", "-t", "-f", "ACTIVE,SSID,SIGNAL,SECURITY", "dev", "wifi"], 10, None).await;
        if out.code == 0 {
            for row in out.stdout.lines() {
                let parts = split_terse(row);
                if parts.len() >= 3 && parts[0] == "yes" {
                    let ssid = if parts[1].is_empty() { "(hidden)" } else { &parts[1] };
                    lines.push(format!("wifi: {ssid} · signal {}%", parts[2]));
                }
            }
        }
        let out = cmd(&["nmcli", "-t", "-f", "DEVICE,TYPE,STATE,CONNECTION", "device"], 8, None).await;
        if out.code == 0 {
            for row in out.stdout.lines() {
                let mut parts = split_terse(row);
                parts.resize(4, String::new());
                let (dev, kind, state, conn) = (&parts[0], &parts[1], &parts[2], &parts[3]);
                if ["loopback", "wifi-p2p", "bridge", "veth", "tun", "dummy"].contains(&kind.as_str())
                    || (kind == "bt" && state != "connected")
                    || state.starts_with("unavailable") || state.starts_with("unmanaged") || state.contains("externally")
                {
                    continue;
                }
                lines.push(format!("{dev} ({kind}): {state} {conn}").trim_end().to_string());
            }
        }
    }
    let out = cmd(&["ip", "-brief", "-4", "addr"], 5, None).await;
    if out.code == 0 {
        for row in out.stdout.lines() {
            let fields: Vec<&str> = row.split_whitespace().collect();
            let virtual_if = ["br-", "docker", "veth", "lxcbr", "virbr"].iter().any(|p| fields.first().is_some_and(|f| f.starts_with(p)));
            if fields.len() >= 3 && fields[0] != "lo" && !virtual_if {
                lines.push(format!("ip {}: {}", fields[0], fields[2..].join(" ")));
            }
        }
    }
    Ok(if lines.is_empty() { "network information unavailable".into() } else { lines.join("\n") })
}

async fn radio_on(device: &str) -> Option<bool> {
    if device == "wifi" {
        let out = cmd(&["nmcli", "radio", "wifi"], 8, None).await;
        return (out.code == 0).then(|| out.stdout.trim() == "enabled");
    }
    let out = cmd(&["rfkill", "--noheadings", "--output", "SOFT", "list", device], 8, None).await;
    (out.code == 0 && !out.stdout.is_empty()).then(|| out.stdout.lines().any(|l| l.trim() == "unblocked"))
}

async fn set_radio(args: Value) -> Result<String, String> {
    let device = arg_str(&args, "device").to_lowercase();
    let state = arg_str(&args, "state").to_lowercase();
    if !["wifi", "bluetooth"].contains(&device.as_str()) || !["on", "off"].contains(&state.as_str()) {
        return Ok("device must be wifi|bluetooth and state on|off".into());
    }
    let argv: Vec<String> = if device == "wifi" && which("nmcli").is_some() {
        vec!["nmcli".into(), "radio".into(), "wifi".into(), state.clone()]
    } else if which("rfkill").is_some() {
        vec!["rfkill".into(), if state == "on" { "unblock" } else { "block" }.into(), device.clone()]
    } else if device == "bluetooth" && which("bluetoothctl").is_some() {
        vec!["bluetoothctl".into(), "power".into(), state.clone()]
    } else {
        return Ok("no tool available to control radios (install network-manager or rfkill)".into());
    };
    let before = radio_on(&device).await;
    let out = run(&argv, Duration::from_secs(15), None, None, None).await;
    if let Some(on) = before.filter(|_| out.code == 0) {
        remember(Setting::Radio { device: device.clone(), on });
    }
    Ok(if out.code != 0 { failure(&out, &format!("turning {device} {state}")) } else { format!("{device} turned {state}") })
}

async fn screenshot(args: Value) -> Result<String, String> {
    let home = dirs::home_dir().unwrap_or_default();
    let pictures = home.join("Pictures");
    let folder = if pictures.is_dir() { pictures } else { home }.join("Jarvis");
    std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
    let target = folder.join(format!("screenshot-{}.png", chrono::Local::now().format("%Y%m%d-%H%M%S")));
    let path = target.display().to_string();
    let mut candidates: Vec<Vec<String>> = vec![];
    let options: [(&str, Vec<&str>); 5] = [
        ("spectacle", vec!["spectacle", "-b", "-n", "-o"]),
        ("gnome-screenshot", vec!["gnome-screenshot", "-f"]),
        ("scrot", vec!["scrot", "-o"]),
        ("maim", vec!["maim"]),
        ("import", vec!["import", "-window", "root"]),
    ];
    for (name, argv) in options {
        if which(name).is_some() {
            let mut argv: Vec<String> = argv.iter().map(|s| s.to_string()).collect();
            argv.push(path.clone());
            candidates.push(argv);
        }
    }
    if candidates.is_empty() {
        return Ok("no screenshot tool found (install spectacle, gnome-screenshot, scrot or maim)".into());
    }
    let mut errors = vec![];
    for argv in candidates {
        let out = run(&argv, Duration::from_secs(20), None, None, None).await;
        if target.metadata().map(|m| m.len() > 0).unwrap_or(false) {
            if arg_bool(&args, "open_after", false) {
                let _ = detach(&["xdg-open".into(), path.clone()]);
            }
            return Ok(format!("screenshot saved to {path}"));
        }
        errors.push(format!("{}: {}", argv[0], if out.stderr.is_empty() { out.code.to_string() } else { out.stderr }));
    }
    Ok(format!("screenshot failed — {}", errors.join("; ")))
}

/// Seconds until the next HH:MM (24 h; Arabic digits and am/pm, ص/م accepted).
pub fn seconds_until(clock: &str, now: chrono::NaiveDateTime) -> Result<i64, String> {
    let text: String = clock.trim().chars().map(|c| match c {
        '٠'..='٩' => char::from_digit(c as u32 - '٠' as u32, 10).unwrap(),
        other => other,
    }).collect();
    let re = Regex::new(r"(?i)^(\d{1,2})[:.](\d{2})\s*(am|pm|ص|م)?$").unwrap();
    let caps = re.captures(&text).ok_or("time must look like HH:MM")?;
    let mut hour: u32 = caps[1].parse().unwrap_or(99);
    let minute: u32 = caps[2].parse().unwrap_or(99);
    match caps.get(3).map(|m| m.as_str().to_lowercase()).as_deref() {
        Some("pm") | Some("م") if hour < 12 => hour += 12,
        Some("am") | Some("ص") if hour == 12 => hour = 0,
        _ => {}
    }
    if hour > 23 || minute > 59 {
        return Err("invalid clock time".into());
    }
    let mut target = now.date().and_hms_opt(hour, minute, 0).ok_or("invalid clock time")?;
    if target <= now {
        target += chrono::Duration::days(1);
    }
    Ok((target - now).num_seconds())
}

/// A file system's size in bytes: in all, taken, and what an ordinary user may still fill.
#[derive(Debug, Clone, Copy, Default)]
pub struct DiskSpace {
    pub total: u64,
    pub used: u64,
    pub available: u64,
}

pub fn disk_space(path: &Path) -> Option<DiskSpace> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    // SAFETY: statvfs writes into the zeroed struct we pass; the path is a valid C string.
    unsafe {
        let mut s: libc::statvfs = std::mem::zeroed();
        if libc::statvfs(c.as_ptr(), &mut s) != 0 {
            return None;
        }
        let total = s.f_blocks * s.f_frsize;
        Some(DiskSpace { total, used: total.saturating_sub(s.f_bfree * s.f_frsize), available: s.f_bavail * s.f_frsize })
    }
}

pub fn register(registry: &mut Registry, bus: Option<EventBus>) {
    let empty = schema(json!({}), &[]);
    registry.add(Tool::new("get_time", "Current local date, time and time zone.", empty.clone(), Risk::Read,
        |_| async { let now = chrono::Local::now(); Ok(now.format("%A %Y-%m-%d %H:%M:%S %Z (UTC%:z)").to_string()) }));
    registry.add(Tool::new("system_info", "Host, OS, kernel, uptime, CPU load, memory and disk.", empty.clone(), Risk::Read, |_| system_info()));
    registry.add(Tool::new("get_volume", "Current output volume (and whether it is muted).", empty.clone(), Risk::Read, |_| get_volume()));
    registry.add(Tool::new("set_volume", "Set the output volume in percent (0-150), or change it by `delta`.",
        schema(json!({"level": {"type": "integer", "minimum": 0, "maximum": 150}, "delta": {"type": "integer", "minimum": -100, "maximum": 100}}), &[]), Risk::Safe, set_volume)
        .with_summary(|a| if a["level"].is_null() && !a["delta"].is_null() {
            format!("تغيير الصوت {:+}%", arg_i64(a, "delta", 0))
        } else {
            format!("ضبط الصوت على {}%", arg_i64(a, "level", 50))
        }));
    registry.add(Tool::new("mute_audio", "Mute, unmute or toggle the output.",
        schema(json!({"toggle": {"type": "boolean", "default": true}, "mode": {"type": "string", "enum": ["1", "0", "toggle"]}}), &[]), Risk::Safe, mute));
    registry.add(Tool::new("open_url", "Open an http(s) address in the default browser.",
        schema(json!({"url": {"type": "string"}}), &["url"]), Risk::Safe, open_url)
        .with_summary(|a| format!("فتح الرابط {}", arg_str(a, "url"))));
    registry.add(Tool::new("list_windows", "Titles of the open windows.", empty.clone(), Risk::Read, |_| list_windows()));
    registry.add(Tool::new("focus_window", "Bring a window to the front by (part of) its title.",
        schema(json!({"title": {"type": "string"}}), &["title"]), Risk::Safe, |a| window(a, "-a", "focused"))
        .with_summary(|a| format!("إظهار نافذة «{}»", arg_str(a, "title"))));
    registry.add(Tool::new("close_window", "Close a window by (part of) its title.",
        schema(json!({"title": {"type": "string"}}), &["title"]), Risk::Safe, close_window)
        .with_assess(assess_closing)
        .with_summary(|a| format!("إغلاق نافذة «{}»", arg_str(a, "title"))));
    registry.add(Tool::new("type_text", "Type text into the focused window.",
        schema(json!({"text": {"type": "string"}}), &["text"]), Risk::Write, type_text)
        .with_assess(assess_typing)
        .with_summary(|a| format!("كتابة نص في النافذة الحالية: {}", arg_str(a, "text").chars().take(80).collect::<String>())));
    registry.add(Tool::new("press_keys", "Press a key combination, e.g. ctrl+s or super.",
        schema(json!({"keys": {"type": "string"}}), &["keys"]), Risk::Write, press_keys)
        .with_assess(assess_keys)
        .with_summary(|a| format!("ضغط المفاتيح {}", arg_str(a, "keys"))));
    registry.add(Tool::new("screenshot", "Save a screenshot to ~/Pictures/Jarvis.",
        schema(json!({"open_after": {"type": "boolean", "default": false}}), &[]), Risk::Safe, screenshot));
    registry.add(Tool::new("notify", "Show a desktop notification.",
        schema(json!({"title": {"type": "string"}, "body": {"type": "string"}}), &["body"]), Risk::Safe,
        |a| async move { notify_send(&match arg_str(&a, "title") { t if t.is_empty() => "Jarvis".into(), t => t }, &arg_str(&a, "body")).await }));
    registry.add(Tool::new("get_brightness", "Screen brightness in percent.", empty.clone(), Risk::Read, |_| get_brightness()));
    registry.add(Tool::new("set_brightness", "Set the screen brightness (level 1-100) or change it by delta.",
        schema(json!({"level": {"type": "integer", "minimum": 1, "maximum": 100}, "delta": {"type": "integer"}}), &[]), Risk::Safe, set_brightness));
    registry.add(Tool::new("lock_screen", "Lock the screen.", empty.clone(), Risk::Safe, |_| lock_screen()));
    registry.add(Tool::new("clipboard_read", "Text currently in the clipboard.", empty.clone(), Risk::Read, |_| clipboard_read()).untrusted().private());
    registry.add(Tool::new("clipboard_write", "Put text in the clipboard.",
        schema(json!({"text": {"type": "string"}}), &["text"]), Risk::Safe, clipboard_write));
    registry.add(Tool::new("list_processes", "Programs using the most CPU.",
        schema(json!({"limit": {"type": "integer", "default": 12}}), &[]), Risk::Read, list_processes));
    registry.add(Tool::new("kill_process", "Stop a program by pid or exact name (SIGTERM).",
        schema(json!({"pid": {"type": "integer"}, "name": {"type": "string"}}), &[]), Risk::Dangerous, kill_process)
        .with_summary(|a| format!("إيقاف البرنامج {}", if a["pid"].is_null() { arg_str(a, "name") } else { a["pid"].to_string() })));
    registry.add(Tool::new("power", "Shut down, reboot, suspend or log out.",
        schema(json!({"action": {"type": "string", "enum": ["shutdown", "reboot", "suspend", "logout"]}}), &["action"]), Risk::Dangerous, power)
        .with_summary(|a| format!("تنفيذ إجراء الطاقة: {}", arg_str(a, "action"))));
    registry.add(Tool::new("battery_status", "Battery charge, state and time left.", empty.clone(), Risk::Read,
        |_| async { Ok(battery_report(Path::new("/sys/class/power_supply"))) }));
    registry.add(Tool::new("network_info", "Connectivity, Wi-Fi network, interfaces and IP addresses.", empty.clone(), Risk::Read, |_| network_info()));
    registry.add(Tool::new("set_radio", "Turn Wi-Fi or Bluetooth on or off.",
        schema(json!({"device": {"type": "string", "enum": ["wifi", "bluetooth"]}, "state": {"type": "string", "enum": ["on", "off"]}}), &["device", "state"]),
        Risk::Write, set_radio)
        .with_assess(|a| Assessment::of(if arg_str(a, "state").to_lowercase() == "on" { Risk::Safe } else { Risk::Write })));
    let timer_bus = bus.clone();
    registry.add(Tool::new("set_timer", "Set a timer: seconds from now, or at a clock time HH:MM. Says the label when it ends.",
        schema(json!({"seconds": {"type": "integer"}, "at": {"type": "string"}, "label": {"type": "string"}}), &[]), Risk::Safe,
        move |args| {
            let bus = timer_bus.clone();
            async move {
                let at = arg_str(&args, "at");
                let seconds = if at.trim().is_empty() {
                    arg_i64(&args, "seconds", 0)
                } else {
                    seconds_until(&at, chrono::Local::now().naive_local())?
                };
                if seconds <= 0 {
                    return Ok("provide seconds (positive) or at (HH:MM)".into());
                }
                let seconds = seconds.min(86_400);
                let label = match arg_str(&args, "label").trim() { "" => "المؤقت انتهى".to_string(), l => l.to_string() };
                let deadline = (chrono::Local::now() + chrono::Duration::seconds(seconds)).format("%H:%M:%S").to_string();
                let (fire_label, fire_deadline) = (label.clone(), deadline.clone());
                tokio::spawn(async move {
                    tokio::time::sleep(Duration::from_secs(seconds as u64)).await;
                    let text = format!("⏰ {fire_label} ({fire_deadline})");
                    let _ = notify_send("Jarvis", &text).await;
                    if let Some(bus) = bus {
                        bus.publish("timer", json!({"message": text, "label": fire_label, "seconds": seconds}));
                    }
                });
                let human = if seconds >= 60 { format!("{:.1} دقيقة", seconds as f64 / 60.0) } else { format!("{seconds} ثانية") };
                Ok(format!("timer set for {human} — {label}"))
            }
        }));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn many_closed_windows_are_asked_about() {
        let now = std::time::Instant::now();
        let mut closed = vec![now - Duration::from_secs(90), now - Duration::from_secs(20), now - Duration::from_secs(5)];
        assert_eq!(closed_lately(&mut closed, now), 2, "the old one is forgotten");
        assert_eq!(closed.len(), 2);
    }

    #[test]
    fn volume_steps() {
        let wanted = |args: Value, before| wanted_volume(&args, before);
        assert_eq!(wanted(json!({"level": 130}), None), Ok(130));
        assert_eq!(wanted(json!({"delta": 10}), Some(95)), Ok(100));
        assert_eq!(wanted(json!({"delta": 10}), Some(120)), Ok(120), "a step up never lowers it");
        assert_eq!(wanted(json!({"delta": -25}), Some(10)), Ok(0));
        assert!(wanted(json!({"delta": 5}), None).is_err());
    }

    #[test]
    fn enter_and_permanent_deletion_always_count_as_dangerous() {
        let keys = |k: &str| assess_keys(&json!({"keys": k})).risk;
        for risky in ["Return", "ctrl+Return", "KP_Enter", "shift+Delete", "ctrl+a Return"] {
            assert_eq!(keys(risky), Risk::Dangerous, "{risky}");
        }
        for usual in ["ctrl+s", "Delete", "shift+Tab", "super"] {
            assert_eq!(keys(usual), Risk::Write, "{usual}");
        }
        assert_eq!(assess_typing(&json!({"text": "hello\n"})).risk, Risk::Dangerous);
        assert_eq!(assess_typing(&json!({"text": "hello"})).risk, Risk::Write);
    }


    #[test]
    fn clock_and_terse() {
        let now = chrono::NaiveDate::from_ymd_opt(2026, 12, 1).unwrap().and_hms_opt(22, 0, 0).unwrap();
        assert_eq!(seconds_until("23:30", now).unwrap(), 5400);
        assert_eq!(seconds_until("٠٧:٠٠", now).unwrap(), 9 * 3600);
        assert_eq!(seconds_until("12:00 am", now).unwrap(), 2 * 3600);
        assert_eq!(seconds_until("1:00 م", now).unwrap(), 15 * 3600);
        assert!(seconds_until("25:99", now).is_err());
        assert_eq!(split_terse(r"yes:My\:Net:70"), vec!["yes", "My:Net", "70"]);
        assert!(battery_report(Path::new("/nonexistent")).contains("no battery"));
    }
}
