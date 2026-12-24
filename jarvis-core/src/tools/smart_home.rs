//! Lights, plugs and the rest of a smart home, through Home Assistant's own API.
//!
//! `.env` holds `HOME_ASSISTANT_URL` (http://homeassistant.local:8123) and
//! `HOME_ASSISTANT_TOKEN` (your profile there → Security → Long-lived access tokens).
//! Tuya, Hue, MQTT and others are reached by adding them to Home Assistant.
//!
//! Lights and the like are switched without asking; anything that opens the house or turns
//! off an alarm is dangerous and asked on the screen.

use std::time::Duration;

use serde_json::{json, Value};

use super::{arg_str, schema, Assessment, Registry, Tool};
use crate::permissions::Risk;

/// Kinds of device whose switching harms nothing.
const HARMLESS: &[&str] = &["light", "switch", "fan", "media_player", "scene", "input_boolean", "humidifier", "climate"];

struct Home {
    url: String,
    token: String,
}

impl Home {
    fn from_env() -> Result<Self, String> {
        let read = |name: &str| std::env::var(name).unwrap_or_default().trim().trim_matches(['"', '\'']).to_string();
        let (url, token) = (read("HOME_ASSISTANT_URL").trim_end_matches('/').to_string(), read("HOME_ASSISTANT_TOKEN"));
        if url.is_empty() || token.is_empty() {
            return Err("the smart home is not connected: put HOME_ASSISTANT_URL and HOME_ASSISTANT_TOKEN in .env and restart Jarvis".into());
        }
        Ok(Self { url, token })
    }

    async fn send(&self, request: reqwest::RequestBuilder) -> Result<Value, String> {
        let response = request.bearer_auth(&self.token).timeout(Duration::from_secs(15)).send().await.map_err(|e| format!("Home Assistant: {e}"))?;
        match response.status().as_u16() {
            200..=299 => response.json().await.map_err(|e| e.to_string()),
            401 => Err("Home Assistant refused the token".into()),
            code => Err(format!("Home Assistant: HTTP {code}")),
        }
    }

    async fn states(&self) -> Result<Vec<Value>, String> {
        let all = self.send(reqwest::Client::new().get(format!("{}/api/states", self.url))).await?;
        Ok(all.as_array().cloned().unwrap_or_default())
    }
}

pub fn configured() -> bool {
    Home::from_env().is_ok()
}

/// Whether Home Assistant answers, and with how many devices and sensors.
pub async fn reach() -> Result<String, String> {
    Ok(Home::from_env()?.states().await?.len().to_string())
}

fn id(state: &Value) -> &str {
    state["entity_id"].as_str().unwrap_or("")
}

fn friendly(state: &Value) -> &str {
    state["attributes"]["friendly_name"].as_str().unwrap_or_else(|| id(state))
}

fn kind(entity: &str) -> &str {
    entity.split('.').next().unwrap_or("")
}

fn is_entity(text: &str) -> bool {
    let part = |p: &str| !p.is_empty() && p.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
    text.split_once('.').is_some_and(|(a, b)| part(a) && part(b))
}

fn listing(states: &[Value], filter: &str) -> String {
    let filter = filter.trim().to_lowercase();
    let shown = |s: &&Value| {
        if filter.is_empty() {
            return HARMLESS.contains(&kind(id(s))) || ["cover", "lock", "alarm_control_panel", "sensor"].contains(&kind(id(s)));
        }
        id(s).contains(&filter) || friendly(s).to_lowercase().contains(&filter)
    };
    let found: Vec<&Value> = states.iter().filter(shown).collect();
    if found.is_empty() {
        return "no such devices in Home Assistant".into();
    }
    let mut lines: Vec<String> = found.iter().take(80).map(|s| {
        let unit = s["attributes"]["unit_of_measurement"].as_str().map(|u| format!(" {u}")).unwrap_or_default();
        format!("- {}  [{}]: {}{unit}", friendly(s), id(s), s["state"].as_str().unwrap_or("?"))
    }).collect();
    if found.len() > 80 {
        lines.push(format!("… and {} more: use filter", found.len() - 80));
    }
    lines.join("\n")
}

/// The service to call and its data, or what is wrong with the request.
fn plan(args: &Value) -> Result<(String, String, Value), String> {
    let entity = arg_str(args, "device").trim().to_string();
    if !is_entity(&entity) {
        return Err("device must be an id from home_devices, like light.living_room".into());
    }
    let domain = kind(&entity).to_string();
    let action = arg_str(args, "action");
    let service = match (domain.as_str(), action.as_str()) {
        ("cover", "open" | "on") => "open_cover",
        ("cover", "close" | "off") => "close_cover",
        ("lock", "open" | "unlock" | "off") => "unlock",
        ("lock", "close" | "lock" | "on") => "lock",
        ("alarm_control_panel" | "cover" | "lock", _) => return Err(format!("{action:?} is not possible for {domain}")),
        (_, "on") => "turn_on",
        (_, "off") => "turn_off",
        (_, "toggle") => "toggle",
        _ => return Err(format!("{action:?} is not possible for {domain}")),
    };
    let mut data = json!({"entity_id": entity});
    let (mut domain, mut service) = (domain, service.to_string());
    if service == "turn_on" && domain == "light" {
        if let Some(level) = args["brightness"].as_i64() {
            data["brightness_pct"] = json!(level.clamp(1, 100));
        }
        let color = arg_str(args, "color").trim().to_lowercase();
        if let Some(hex) = color.strip_prefix('#') {
            let value = u32::from_str_radix(hex, 16).ok().filter(|_| hex.len() == 6).ok_or("color must be a name or #rrggbb")?;
            data["rgb_color"] = json!([value >> 16, value >> 8 & 255, value & 255]);
        } else if !color.is_empty() {
            data["color_name"] = json!(color.replace(' ', ""));
        }
    }
    if let Some(degrees) = args["temperature"].as_f64().filter(|_| domain == "climate") {
        data["temperature"] = json!(degrees.clamp(5.0, 35.0));
        (domain, service) = ("climate".into(), "set_temperature".into());
    }
    Ok((domain, service, data))
}

fn risk(args: &Value) -> Assessment {
    match plan(args) {
        Ok((domain, ..)) if HARMLESS.contains(&domain.as_str()) => Assessment::of(Risk::Safe),
        Ok((domain, service, _)) if domain == "lock" && service == "lock" || service == "close_cover" => Assessment::of(Risk::Write),
        Ok(_) => Assessment { risk: Risk::Dangerous, reason: "يفتح بابًا أو يشغّل شيئًا غير الإضاءة والأجهزة العادية".into(), blocked: false },
        Err(_) => Assessment::of(Risk::Safe), // it will not run
    }
}

async fn control(args: Value) -> Result<String, String> {
    let (domain, service, data) = plan(&args)?;
    let home = Home::from_env()?;
    home.send(reqwest::Client::new().post(format!("{}/api/services/{domain}/{service}", home.url)).json(&data)).await?;
    Ok(format!("{}: {} done", arg_str(&args, "device"), service.replace('_', " ")))
}

pub fn register(registry: &mut Registry) {
    registry.add(
        Tool::new("home_devices", "The smart home's devices and sensors (Home Assistant) with their state now. filter: part of a name, a room or a kind.",
            schema(json!({"filter": {"type": "string"}}), &[]), Risk::Read,
            |a| async move { Ok(listing(&Home::from_env()?.states().await?, &arg_str(&a, "filter"))) })
            .untrusted()
            .tags(&["connector"]),
    );
    registry.add(
        Tool::new("home_control", "Switch a smart home device: light, plug, fan, heating, scene, curtain, lock. device is its id from home_devices.",
            schema(json!({
                "device": {"type": "string", "description": "e.g. light.living_room"},
                "action": {"type": "string", "enum": ["on", "off", "toggle", "open", "close", "lock", "unlock"]},
                "brightness": {"type": "integer", "minimum": 1, "maximum": 100},
                "color": {"type": "string", "description": "a name (red) or #rrggbb"},
                "temperature": {"type": "number", "description": "heating or cooling, in °C"}}), &["device", "action"]),
            Risk::Safe, control)
            .with_assess(risk)
            .with_summary(|a| format!("المنزل الذكي: {} ← {}", arg_str(a, "device"), arg_str(a, "action")))
            .tags(&["connector"]),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plans_and_risks() {
        let (domain, service, data) = plan(&json!({"device": "light.desk", "action": "on", "brightness": 150, "color": "#ff0080"})).unwrap();
        assert_eq!((domain.as_str(), service.as_str()), ("light", "turn_on"));
        assert_eq!(data, json!({"entity_id": "light.desk", "brightness_pct": 100, "rgb_color": [255, 0, 128]}));
        let (_, service, data) = plan(&json!({"device": "climate.room", "action": "on", "temperature": 21.5})).unwrap();
        assert_eq!((service.as_str(), &data["temperature"]), ("set_temperature", &json!(21.5)));
        assert!(plan(&json!({"device": "../api", "action": "on"})).is_err());
        assert!(plan(&json!({"device": "alarm_control_panel.home", "action": "off"})).is_err());
        let risk_of = |device: &str, action: &str| risk(&json!({"device": device, "action": action})).risk;
        assert_eq!(risk_of("light.desk", "on"), Risk::Safe);
        assert_eq!(risk_of("lock.door", "lock"), Risk::Write);
        for (device, action) in [("lock.door", "unlock"), ("lock.door", "off"), ("cover.garage", "open"), ("siren.x", "on"), ("script.leave", "on")] {
            assert_eq!(risk_of(device, action), Risk::Dangerous, "{device}");
        }
    }

    #[test]
    fn devices_are_listed_by_name() {
        let states = [json!({"entity_id": "light.desk", "state": "on", "attributes": {"friendly_name": "المكتب"}}),
            json!({"entity_id": "sun.sun", "state": "up", "attributes": {}}),
            json!({"entity_id": "sensor.t", "state": "22", "attributes": {"friendly_name": "T", "unit_of_measurement": "°C"}})];
        assert_eq!(listing(&states, ""), "- المكتب  [light.desk]: on\n- T  [sensor.t]: 22 °C");
        assert_eq!(listing(&states, "مكتب").lines().count(), 1);
    }
}
