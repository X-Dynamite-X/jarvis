//! Taking back a change of the computer's settings: sound, brightness, radios, power.
//!
//! The tools that change a setting remember what it was before; `undo_setting` puts the
//! last one back. Files have their own undo (`crate::checkpoints`).

use std::sync::Mutex;

use serde_json::json;

use super::system::cmd;
use super::{schema, Registry, Tool};
use crate::permissions::Risk;

const KEEP: usize = 20;

/// A setting as it was before a change.
#[derive(Debug, Clone, PartialEq)]
pub enum Setting {
    Volume(u32),
    Muted(bool),
    /// brightnessctl's own number.
    Brightness(u64),
    Radio { device: String, on: bool },
    PowerProfile(String),
}

static CHANGES: Mutex<Vec<Setting>> = Mutex::new(vec![]);

pub fn remember(before: Setting) {
    let mut changes = CHANGES.lock().unwrap();
    changes.push(before);
    let extra = changes.len().saturating_sub(KEEP);
    changes.drain(..extra);
}

impl Setting {
    async fn restore(&self) -> Result<String, String> {
        let on_off = |on: &bool| if *on { "on" } else { "off" };
        let (argv, said): (Vec<String>, String) = match self {
            Self::Volume(percent) => (["pactl", "set-sink-volume", "@DEFAULT_SINK@", &format!("{percent}%")].map(String::from).to_vec(), format!("volume back to {percent}%")),
            Self::Muted(muted) => (["pactl", "set-sink-mute", "@DEFAULT_SINK@", if *muted { "1" } else { "0" }].map(String::from).to_vec(),
                if *muted { "muted again".into() } else { "sound back on".into() }),
            Self::Brightness(value) => (["brightnessctl", "set", &value.to_string()].map(String::from).to_vec(), "brightness back as it was".into()),
            Self::Radio { device, on } if device == "wifi" => (["nmcli", "radio", "wifi", on_off(on)].map(String::from).to_vec(), format!("wifi {} again", on_off(on))),
            Self::Radio { device, on } => (["rfkill", if *on { "unblock" } else { "block" }, device].map(String::from).to_vec(), format!("{device} {} again", on_off(on))),
            Self::PowerProfile(profile) => (["powerprofilesctl", "set", profile].map(String::from).to_vec(), format!("power profile back to {profile}")),
        };
        let argv: Vec<&str> = argv.iter().map(String::as_str).collect();
        let out = cmd(&argv, 10, None).await;
        if out.code == 0 { Ok(said) } else { Err(if out.stderr.is_empty() { out.stdout } else { out.stderr }) }
    }
}

async fn undo() -> Result<String, String> {
    let last = CHANGES.lock().unwrap().pop();
    match last {
        Some(setting) => setting.restore().await,
        None => Ok("no setting was changed since Jarvis started (for files: undo_last_change)".into()),
    }
}

pub fn register(registry: &mut Registry) {
    registry.add(Tool::new("undo_setting", "Put back the last computer setting Jarvis changed (volume, mute, brightness, Wi-Fi/Bluetooth, power \
        profile) as it was. Call again to go further back. For files use undo_last_change.",
        schema(json!({}), &[]), Risk::Safe, |_| undo()));
}
