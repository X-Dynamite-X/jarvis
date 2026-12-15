//! Heat and the graphics card: `hardware_status`, and a warning when the processor stays hot.
//!
//! Everything is read from /sys (hwmon, drm); `nvidia-smi` only for an NVIDIA card. The
//! watch looks every 30 seconds and speaks up only when the heat lasts (`[hardware]`).

use std::path::Path;
use std::time::{Duration, Instant};

use serde_json::json;

use super::exec::which;
use super::system::{cmd, notify_send};
use super::{schema, Registry, Tool};
use crate::config::Settings;
use crate::events::EventBus;
use crate::permissions::Risk;

const LOOK_EVERY: Duration = Duration::from_secs(30);
/// Looks in a row above the limit before it counts (two minutes).
const LASTING: u32 = 4;
/// Between two warnings.
const REST: Duration = Duration::from_secs(30 * 60);

#[derive(Debug, Clone, PartialEq)]
pub struct Reading {
    pub chip: String,
    pub label: String,
    pub celsius: f64,
}

fn text(path: &Path) -> String {
    std::fs::read_to_string(path).map(|s| s.trim().to_string()).unwrap_or_default()
}

fn folders(root: &Path) -> Vec<std::path::PathBuf> {
    let mut found: Vec<_> = std::fs::read_dir(root).into_iter().flatten().flatten().map(|e| e.path()).collect();
    found.sort();
    found
}

/// Every `<kind>N_input` under `root` (hwmon), with its chip and label.
fn inputs(root: &Path, kind: &str) -> Vec<(String, String, f64)> {
    let mut found = vec![];
    for chip in folders(root) {
        let name = text(&chip.join("name"));
        for file in folders(&chip) {
            let file_name = file.file_name().unwrap_or_default().to_string_lossy().into_owned();
            let Some(sensor) = file_name.strip_suffix("_input").filter(|s| s.starts_with(kind)) else { continue };
            let Ok(value) = text(&file).parse::<f64>() else { continue };
            let label = match text(&chip.join(format!("{sensor}_label"))) { l if l.is_empty() => sensor.to_string(), l => l };
            found.push((name.clone(), label, value));
        }
    }
    found
}

pub fn temperatures(root: &Path) -> Vec<Reading> {
    inputs(root, "temp")
        .into_iter()
        .map(|(chip, label, value)| Reading { chip, label, celsius: value / 1000.0 })
        // A sensor that is not wired reads 0 or something absurd.
        .filter(|r| r.celsius > 1.0 && r.celsius < 150.0)
        .collect()
}

/// The processor's temperature: its package sensor, else its hottest core.
pub fn cpu_temperature(readings: &[Reading]) -> Option<f64> {
    let cpu = |r: &&Reading| ["coretemp", "k10temp", "zenpower", "cpu_thermal"].contains(&r.chip.as_str());
    let package = readings.iter().filter(cpu).find(|r| r.label.starts_with("Package") || r.label == "Tctl" || r.label == "Tdie");
    package.map(|r| r.celsius).or_else(|| readings.iter().filter(cpu).map(|r| r.celsius).reduce(f64::max))
}

/// What /sys tells about the graphics cards: use in percent (AMD) or the clock (Intel).
fn cards(root: &Path) -> Vec<String> {
    folders(root)
        .into_iter()
        .filter(|card| {
            let name = card.file_name().unwrap_or_default().to_string_lossy().into_owned();
            name.strip_prefix("card").is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
        })
        .filter_map(|card| {
            let name = card.file_name()?.to_string_lossy().into_owned();
            let busy = text(&card.join("device/gpu_busy_percent"));
            if !busy.is_empty() {
                return Some(format!("{name}: {busy}% busy"));
            }
            let (now, max) = (text(&card.join("gt_act_freq_mhz")), text(&card.join("gt_max_freq_mhz")));
            (!now.is_empty() && !max.is_empty()).then(|| format!("{name} (Intel): running at {now} of {max} MHz (no use percentage without root)"))
        })
        .collect()
}

async fn status() -> Result<String, String> {
    let hwmon = Path::new("/sys/class/hwmon");
    let readings = temperatures(hwmon);
    let mut lines = vec![];
    if let Some(cpu) = cpu_temperature(&readings) {
        lines.push(format!("processor: {cpu:.0}°C"));
    }
    lines.extend(readings.iter().filter(|r| r.chip != "coretemp").map(|r| format!("{} {}: {:.0}°C", r.chip, r.label, r.celsius)));
    lines.extend(inputs(hwmon, "fan").into_iter().map(|(chip, label, rpm)| format!("{chip} {label}: {rpm:.0} rpm")));
    lines.extend(cards(Path::new("/sys/class/drm")));
    if which("nvidia-smi").is_some() {
        let out = cmd(&["nvidia-smi", "--query-gpu=name,utilization.gpu,temperature.gpu,memory.used,memory.total", "--format=csv,noheader"], 10, None).await;
        if out.code == 0 {
            lines.extend(out.stdout.lines().map(|l| format!("NVIDIA: {l}")));
        }
    }
    Ok(if lines.is_empty() { "no sensors found".into() } else { lines.join("\n") })
}

/// Decides when heat is worth a warning: it must last, and one warning is enough for a while.
pub struct HeatAlarm {
    limit: f64,
    hot: u32,
    warned: Option<Instant>,
}

impl HeatAlarm {
    pub fn new(limit: f64) -> Self {
        Self { limit, hot: 0, warned: None }
    }

    pub fn look(&mut self, celsius: f64, now: Instant) -> bool {
        self.hot = if celsius >= self.limit { self.hot + 1 } else { 0 };
        if self.hot < LASTING || self.warned.is_some_and(|at| now.duration_since(at) < REST) {
            return false;
        }
        self.warned = Some(now);
        true
    }
}

async fn busiest() -> String {
    let out = cmd(&["ps", "-eo", "comm,%cpu", "--sort=-%cpu", "--no-headers"], 10, None).await;
    out.stdout.lines().next().and_then(|l| l.split_whitespace().next()).unwrap_or("").to_string()
}

/// Warn when the processor stays hot. `[hardware] alert_celsius = 0` turns it off.
pub fn start(settings: &Settings, bus: EventBus) {
    let limit = settings.raw.get("hardware").and_then(|h| h.get("alert_celsius"))
        .and_then(|v| v.as_float().or_else(|| v.as_integer().map(|i| i as f64))).unwrap_or(92.0);
    if limit <= 0.0 {
        return;
    }
    tokio::spawn(async move {
        let mut alarm = HeatAlarm::new(limit);
        loop {
            tokio::time::sleep(LOOK_EVERY).await;
            let Some(celsius) = cpu_temperature(&temperatures(Path::new("/sys/class/hwmon"))) else { return };
            if alarm.look(celsius, Instant::now()) {
                let program = busiest().await;
                let text = format!("المعالج ساخن منذ دقيقتين ({celsius:.0}°). أكثر برنامج يستهلكه: {program}");
                let _ = notify_send("Jarvis", &text).await;
                bus.publish("hardware_hot", json!({"celsius": celsius.round(), "program": program, "text": text}));
            }
        }
    });
}

pub fn register(registry: &mut Registry) {
    registry.add(Tool::new("hardware_status", "Temperatures (processor, disk), fans and the graphics card's use.",
        schema(json!({}), &[]), Risk::Read, |_| status()));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sensors_are_read_from_sys() {
        let dir = tempfile::tempdir().unwrap();
        let chip = dir.path().join("hwmon3");
        std::fs::create_dir_all(&chip).unwrap();
        for (file, value) in [("name", "coretemp"), ("temp1_input", "71000"), ("temp1_label", "Package id 0"),
                              ("temp2_input", "88000"), ("temp2_label", "Core 0"), ("temp3_input", "0"), ("fan1_input", "2400")] {
            std::fs::write(chip.join(file), value).unwrap();
        }
        let readings = temperatures(dir.path());
        assert_eq!(readings.len(), 2, "a dead sensor is left out");
        assert_eq!(cpu_temperature(&readings), Some(71.0));
        assert_eq!(inputs(dir.path(), "fan"), vec![("coretemp".to_string(), "fan1".to_string(), 2400.0)]);
        assert_eq!(cpu_temperature(&[]), None);
    }

    #[test]
    fn only_lasting_heat_warns_and_once() {
        let mut alarm = HeatAlarm::new(90.0);
        let now = Instant::now();
        let looks: Vec<bool> = [95.0, 95.0, 80.0, 95.0, 95.0, 95.0, 95.0, 95.0].iter().map(|c| alarm.look(*c, now)).collect();
        assert_eq!(looks, [false, false, false, false, false, false, true, false]);
        assert!(alarm.look(95.0, now + REST));
    }
}
