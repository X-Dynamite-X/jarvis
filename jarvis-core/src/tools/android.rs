//! An Android phone on USB (or wireless debugging) through `adb`, and its screen through
//! `scrcpy`. The phone itself asks once whether to trust this computer.
//!
//! Flashing, the bootloader and free shell commands are left out on purpose.

use std::path::Path;
use std::time::Duration;

use serde_json::{json, Value};

use super::exec::{detach, run, which};
use super::paths::resolve_path;
use super::{arg_str, schema, Assessment, Registry, Tool};
use crate::permissions::Risk;

const DOWNLOADS: &str = "/sdcard/Download/";

async fn adb(args: &[&str], seconds: u64) -> Result<String, String> {
    if which("adb").is_none() {
        return Err("adb is not installed (sudo apt install adb)".into());
    }
    let argv: Vec<String> = std::iter::once("adb").chain(args.iter().copied()).map(String::from).collect();
    let out = run(&argv, Duration::from_secs(seconds), None, None, None).await;
    if out.code == 0 { Ok(out.stdout) } else { Err(if out.stderr.is_empty() { out.stdout } else { out.stderr }) }
}

/// (serial, state) of every phone `adb devices` lists.
fn parse_devices(text: &str) -> Vec<(String, String)> {
    text.lines().skip_while(|l| !l.starts_with("List of devices")).skip(1)
        .filter_map(|l| l.split_once(char::is_whitespace))
        .map(|(serial, state)| (serial.to_string(), state.split_whitespace().next().unwrap_or("").to_string()))
        .collect()
}

/// The one phone to talk to, or what stands in the way.
async fn phone(wanted: &str) -> Result<String, String> {
    let devices = parse_devices(&adb(&["devices"], 20).await?);
    let wanted = wanted.trim();
    let chosen: Vec<_> = devices.iter().filter(|(serial, _)| wanted.is_empty() || serial == wanted).collect();
    match chosen.as_slice() {
        [] => Err("no phone found: connect it with USB and turn on USB debugging (Settings → Developer options)".into()),
        [(serial, state)] if state == "device" => Ok(serial.clone()),
        [(_, state)] if state == "unauthorized" => Err("the phone is waiting: accept \"Allow USB debugging\" on its screen".into()),
        [(serial, state)] => Err(format!("{serial} is {state}")),
        many => Err(format!("several phones: say which with serial ({})", many.iter().map(|(s, _)| s.as_str()).collect::<Vec<_>>().join(", "))),
    }
}

fn battery_line(dump: &str) -> String {
    let field = |name: &str| dump.lines().find_map(|l| l.trim().strip_prefix(name).map(|v| v.trim().to_string())).unwrap_or_default();
    let state = match field("status:").as_str() { "2" => "charging", "5" => "full", _ => "on battery" };
    let heat = field("temperature:").parse::<f64>().map(|t| format!(" · {:.0}°C", t / 10.0)).unwrap_or_default();
    format!("battery: {}% · {state}{heat}", field("level:"))
}

async fn status(args: Value) -> Result<String, String> {
    let serial = phone(&arg_str(&args, "serial")).await?;
    let on = |command: &'static str| { let serial = serial.clone(); async move { adb(&["-s", &serial, "shell", command], 20).await.unwrap_or_default() } };
    let (maker, model, version) = (on("getprop ro.product.manufacturer").await, on("getprop ro.product.model").await, on("getprop ro.build.version.release").await);
    let storage = on("df -h /sdcard").await;
    let storage = storage.lines().last().map(|l| l.split_whitespace().collect::<Vec<_>>()).filter(|f| f.len() >= 5)
        .map(|f| format!("storage: {} free of {} ({} used)", f[3], f[1], f[4])).unwrap_or_default();
    Ok(format!("{maker} {model} · Android {version} ({serial})\n{}\n{storage}", battery_line(&on("dumpsys battery").await)).trim().to_string())
}

/// The connected phone, its battery and storage; or why there is none.
pub async fn summary() -> Result<String, String> {
    status(json!({})).await
}

/// A path on the phone: its shared storage only, and nothing its shell would read as more.
fn phone_path(raw: &str) -> Result<String, String> {
    let raw = raw.trim();
    let path = if raw.starts_with('/') { raw.to_string() } else { format!("/sdcard/{raw}") };
    let ok = ["/sdcard/", "/storage/"].iter().any(|root| path.starts_with(root)) && !path.split('/').any(|part| part == "..");
    if !ok {
        return Err("only the phone's shared storage (/sdcard/…)".into());
    }
    Ok(path)
}

fn quoted(path: &str) -> String {
    format!("'{}'", path.replace('\'', r"'\''"))
}

async fn files(args: Value) -> Result<String, String> {
    let serial = phone(&arg_str(&args, "serial")).await?;
    match arg_str(&args, "action").as_str() {
        "list" => {
            let folder = phone_path(&match arg_str(&args, "phone_path").trim() { "" => DOWNLOADS.to_string(), p => p.to_string() })?;
            adb(&["-s", &serial, "shell", &format!("ls -lh -- {}", quoted(&folder))], 30).await
        }
        "send" => {
            let file = resolve_path(arg_str(&args, "file").trim(), true)?;
            let target = phone_path(&match arg_str(&args, "phone_path").trim() { "" => DOWNLOADS.to_string(), p => p.to_string() })?;
            adb(&["-s", &serial, "push", &file.display().to_string(), &target], 1200).await.map(|_| format!("sent {} to {target}", file.display()))
        }
        "get" => {
            let source = phone_path(&arg_str(&args, "phone_path"))?;
            let folder = match arg_str(&args, "file").trim() {
                "" => dirs::download_dir().or_else(dirs::home_dir).ok_or("no downloads folder")?,
                f => resolve_path(f, true)?,
            };
            let target = folder.join(Path::new(&source).file_name().ok_or("phone_path must name a file")?);
            if target.exists() {
                return Err(format!("{} already exists", target.display()));
            }
            adb(&["-s", &serial, "pull", &source, &target.display().to_string()], 1200).await.map(|_| format!("saved {}", target.display()))
        }
        _ => Err("action must be list, send or get".into()),
    }
}

async fn screen(args: Value) -> Result<String, String> {
    let serial = phone(&arg_str(&args, "serial")).await?;
    if arg_str(&args, "action") == "screenshot" {
        let remote = format!("/sdcard/jarvis-{}.png", uuid::Uuid::new_v4().simple());
        let folder = dirs::picture_dir().or_else(dirs::home_dir).ok_or("no pictures folder")?.join("Jarvis");
        std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
        let target = folder.join(format!("phone-{}.png", chrono::Local::now().format("%Y%m%d-%H%M%S")));
        adb(&["-s", &serial, "shell", "screencap", "-p", &remote], 30).await?;
        let pulled = adb(&["-s", &serial, "pull", &remote, &target.display().to_string()], 60).await;
        let _ = adb(&["-s", &serial, "shell", "rm", &remote], 20).await;
        return pulled.map(|_| format!("phone screenshot saved to {} (look at it with image_look)", target.display()));
    }
    if which("scrcpy").is_none() {
        return Err("scrcpy is not installed (sudo apt install scrcpy)".into());
    }
    detach(&["scrcpy".into(), "--serial".into(), serial]).map_err(|e| e.to_string())?;
    Ok("the phone's screen is opening in a window".into())
}

async fn install(args: Value) -> Result<String, String> {
    let file = resolve_path(arg_str(&args, "file").trim(), true)?;
    if !file.extension().is_some_and(|e| e.eq_ignore_ascii_case("apk")) {
        return Err("file must be an .apk".into());
    }
    let serial = phone(&arg_str(&args, "serial")).await?;
    adb(&["-s", &serial, "install", "-r", &file.display().to_string()], 600).await.map(|_| format!("installed {}", file.display()))
}

pub fn register(registry: &mut Registry) {
    let serial = json!({"type": "string", "description": "only when several phones are connected"});
    registry.add(Tool::new("android_status", "The connected Android phone (USB debugging): model, battery, storage.",
        schema(json!({"serial": serial}), &[]), Risk::Read, status).tags(&["connector"]));
    registry.add(
        Tool::new("android_files", "Files on the connected Android phone: list a folder, send a file from this computer (default: to \
            the phone's Download), or get a file from the phone (into Downloads here).",
            schema(json!({
                "action": {"type": "string", "enum": ["list", "send", "get"]},
                "file": {"type": "string", "description": "send: the file here; get: the folder here to save into"},
                "phone_path": {"type": "string", "description": "under /sdcard, e.g. DCIM/Camera/x.jpg"},
                "serial": serial}), &["action"]),
            Risk::Write, files)
            .with_assess(|a| Assessment::of(if arg_str(a, "action") == "list" { Risk::Read } else { Risk::Write }))
            .with_summary(|a| match arg_str(a, "action").as_str() {
                "send" => format!("إرسال {} إلى الهاتف", arg_str(a, "file")),
                "get" => format!("نسخ {} من الهاتف", arg_str(a, "phone_path")),
                _ => "عرض ملفات الهاتف".into(),
            })
            .timeout(Some(Duration::from_secs(1300)))
            .untrusted()
            .tags(&["connector"]),
    );
    registry.add(
        Tool::new("android_screen", "The connected Android phone's screen: mirror it in a window (it can be controlled there), or take a screenshot.",
            schema(json!({"action": {"type": "string", "enum": ["mirror", "screenshot"], "default": "mirror"}, "serial": serial}), &[]),
            Risk::Safe, screen)
            .private()
            .tags(&["connector"]),
    );
    registry.add(
        Tool::new("android_install", "Install an .apk file from this computer on the connected Android phone.",
            schema(json!({"file": {"type": "string"}, "serial": serial}), &["file"]), Risk::Dangerous, install)
            .with_summary(|a| format!("تثبيت {} على الهاتف", arg_str(a, "file")))
            .timeout(Some(Duration::from_secs(620)))
            .tags(&["connector"]),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_adb_says() {
        let text = "* daemon started successfully\nList of devices attached\nR58M123\tdevice usb:1-2\nemulator-5554\tunauthorized\n\n";
        assert_eq!(parse_devices(text), vec![("R58M123".into(), "device".into()), ("emulator-5554".into(), "unauthorized".into())]);
        assert_eq!(battery_line("  level: 81\n  status: 2\n  temperature: 305\n"), "battery: 81% · charging · 30°C");
    }

    #[test]
    fn only_shared_storage() {
        assert_eq!(phone_path("DCIM/a b.jpg").unwrap(), "/sdcard/DCIM/a b.jpg");
        assert!(phone_path("/data/data/x").is_err());
        assert!(phone_path("/sdcard/../data").is_err());
        assert_eq!(quoted("/sdcard/a'; rm x"), r"'/sdcard/a'\''; rm x'");
    }
}
