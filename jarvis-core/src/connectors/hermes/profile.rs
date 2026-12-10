//! Hermes choices made in the dashboard, kept in `profile.json` under `hermes`. Off until
//! the user turns it on. Every value is checked when read, so a hand-edited file cannot
//! widen what Hermes may do.

use std::sync::LazyLock;

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// Provider id in Hermes → the one environment variable its container receives.
pub const PROVIDERS: &[(&str, &str)] = &[
    ("openrouter", "OPENROUTER_API_KEY"),
    ("anthropic", "ANTHROPIC_API_KEY"),
    ("gemini", "GEMINI_API_KEY"),
    ("openai-api", "OPENAI_API_KEY"),
    ("deepseek", "DEEPSEEK_API_KEY"),
    ("ollama-cloud", "OLLAMA_API_KEY"),
    // Any OpenAI-compatible endpoint, e.g. a local server.
    ("custom", "HERMES_MODEL_KEY"),
];
const MAX_MODELS: usize = 12;
const ACCESS: &[&str] = &["research", "browse", "work"];
const PLACES: &[&str] = &["local", "remote"];
/// user@host only: the value becomes an ssh argument, so no options and no spaces.
static SSH_TARGET: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[a-z_][a-z0-9_-]{0,31}@[A-Za-z0-9][A-Za-z0-9.-]{0,252}$").expect("valid pattern"));

/// The environment variable that holds `provider`'s key.
pub fn key_env(provider: &str) -> &'static str {
    PROVIDERS.iter().find(|(p, _)| *p == provider).map_or("", |(_, k)| k)
}

/// One entry of the ranked list: the first is used, the rest step in when it cannot.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HermesModel {
    pub provider: String,
    pub model: String,
    /// Only for provider "custom".
    pub base_url: String,
    pub enabled: bool,
}

impl HermesModel {
    fn from_value(raw: &Value) -> Option<Self> {
        let text = |key: &str| raw[key].as_str().unwrap_or("").trim().to_string();
        let provider = text("provider");
        let model: String = text("model").chars().take(120).collect();
        let mut url: String = text("base_url").trim_end_matches('/').chars().take(300).collect();
        if key_env(&provider).is_empty() || model.is_empty() {
            return None;
        }
        if provider != "custom" || !(url.starts_with("http://") || url.starts_with("https://")) {
            url.clear();
        }
        Some(Self { provider, model, base_url: url, enabled: raw["enabled"] != false })
    }

    fn key(&self) -> (&str, &str, &str) {
        (&self.provider, &self.model, &self.base_url)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct HermesProfile {
    pub enabled: bool,
    /// Best first.
    pub models: Vec<HermesModel>,
    /// research | browse | work
    pub access: String,
    /// local (Docker here) | remote (Podman on another machine, over SSH)
    pub place: String,
    /// user@host of that machine.
    pub remote: String,
    pub memory_gb: u32,
    pub cpus: u32,
    /// Stop the container after this long without work.
    pub idle_minutes: u32,
    pub max_turns: u32,
    pub daily_runs: u32,
    /// Numeric Telegram ids allowed to talk to Hermes's own bot (empty = no Telegram).
    pub telegram_users: Vec<String>,
}

fn bounded(value: &Value, default: u32, low: u32, high: u32) -> u32 {
    let number = match value {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse::<f64>().ok(),
        _ => None,
    };
    number.map_or(default, |n| (n.trunc() as i64).clamp(low.into(), high.into()) as u32)
}

fn telegram_ids(value: &Value) -> Vec<String> {
    let items: Vec<String> = match value {
        Value::String(s) => s.split(',').map(String::from).collect(),
        Value::Array(list) => list.iter().map(|v| v.as_str().map_or_else(|| v.to_string(), String::from)).collect(),
        _ => vec![],
    };
    let mut ids: Vec<String> = vec![];
    for id in items.iter().map(|i| i.trim()) {
        let digits = id.chars().all(|c| c.is_ascii_digit());
        if digits && (4..=15).contains(&id.len()) && !ids.iter().any(|known| known == id) {
            ids.push(id.into());
        }
    }
    ids.truncate(5);
    ids
}

impl HermesProfile {
    pub fn from_value(raw: &Value) -> Self {
        let text = |key: &str| raw[key].as_str().unwrap_or("").trim().to_string();
        let pick = |value: String, allowed: &[&str]| if allowed.contains(&value.as_str()) { value } else { allowed[0].to_string() };
        let remote = text("remote");
        Self {
            enabled: raw["enabled"] == true,
            models: models(raw),
            access: pick(text("access"), ACCESS),
            place: pick(text("place"), PLACES),
            remote: if SSH_TARGET.is_match(&remote) { remote } else { String::new() },
            memory_gb: bounded(&raw["memory_gb"], 2, 1, 16),
            cpus: bounded(&raw["cpus"], 2, 1, 16),
            idle_minutes: bounded(&raw["idle_minutes"], 10, 1, 240),
            max_turns: bounded(&raw["max_turns"], 40, 1, 200),
            daily_runs: bounded(&raw["daily_runs"], 10, 1, 500),
            telegram_users: telegram_ids(&raw["telegram_users"]),
        }
    }

    pub fn to_value(&self) -> Value {
        json!(self)
    }

    /// The enabled models that can be called, best first; one without its key is passed over.
    pub fn usable_models(&self) -> Vec<&HermesModel> {
        self.models.iter().filter(|m| m.enabled && model_problem(m).is_empty()).collect()
    }
}

/// A parsed list of models: duplicates (same provider, model and URL) kept once.
pub fn models(raw: &Value) -> Vec<HermesModel> {
    // Profiles saved before the list existed hold one provider/model pair.
    let items: Vec<Value> = match raw.get("models") {
        Some(Value::Array(list)) => list.iter().filter(|i| i.is_object()).cloned().collect(),
        Some(_) => vec![],
        None => {
            let mut single = raw.clone();
            if let Some(object) = single.as_object_mut() {
                object.insert("enabled".into(), json!(true));
            }
            vec![single]
        }
    };
    let mut out: Vec<HermesModel> = vec![];
    for entry in items.iter().filter_map(HermesModel::from_value) {
        if !out.iter().any(|m| m.key() == entry.key()) {
            out.push(entry);
        }
    }
    out.truncate(MAX_MODELS);
    out
}

/// Why this model cannot be called ("" when it can).
pub fn model_problem(entry: &HermesModel) -> String {
    if entry.provider == "custom" {
        return if entry.base_url.is_empty() { "المزود المخصص يحتاج رابطًا (Base URL).".into() } else { String::new() };
    }
    let key = key_env(&entry.provider);
    if std::env::var(key).is_ok_and(|v| !v.trim().is_empty()) {
        String::new()
    } else {
        format!("المفتاح {key} غير موجود في .env.")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hand_edited_values_are_kept_in_range() {
        let profile = HermesProfile::from_value(&json!({
            "enabled": "yes", "access": "root", "place": "remote", "remote": "bob@host -oProxyCommand=x",
            "memory_gb": 99, "cpus": "3", "idle_minutes": 0, "telegram_users": "12345, 12345, abc, 1",
            "models": [
                {"provider": "openrouter", "model": "a"}, {"provider": "openrouter", "model": "a"},
                {"provider": "custom", "model": "b", "base_url": "ftp://x"}, {"provider": "evil", "model": "c"},
                {"provider": "custom", "model": "d", "base_url": "http://host.docker.internal:8080/v1/", "enabled": false},
            ],
        }));
        assert!(!profile.enabled);
        assert_eq!((profile.access.as_str(), profile.place.as_str(), profile.remote.as_str()), ("research", "remote", ""));
        assert_eq!((profile.memory_gb, profile.cpus, profile.idle_minutes), (16, 3, 1));
        assert_eq!(profile.telegram_users, ["12345"]);
        assert_eq!(profile.models.len(), 3);
        assert_eq!(profile.models[1].base_url, "");
        assert_eq!(profile.models[2].base_url, "http://host.docker.internal:8080/v1");
        assert!(!profile.models[2].enabled);
    }

    #[test]
    fn an_old_single_model_profile_still_reads() {
        let profile = HermesProfile::from_value(&json!({"provider": "deepseek", "model": "deepseek-chat"}));
        assert_eq!(profile.models[0].model, "deepseek-chat");
        assert!(profile.models[0].enabled);
    }
}
