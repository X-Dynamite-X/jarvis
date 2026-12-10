//! Remaining ElevenLabs credits, for `jarvis doctor` and the dashboard.
//!
//! Needs the API key's "User: Read" permission (`GET /v1/user/subscription`).

use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

const SUBSCRIPTION_URL: &str = "https://api.elevenlabs.io/v1/user/subscription";
/// Below this many characters (or 10% of the plan) the credits count as low.
const LOW_CHARS: u64 = 1_000;
const LOW_FRACTION: f64 = 0.10;
/// Shorter than almost any spoken reply.
const EXHAUSTED: u64 = 50;

#[derive(Debug, Clone, PartialEq)]
pub struct Credits {
    pub tier: String,
    pub used: u64,
    pub limit: u64,
    pub reset_at: Option<chrono::DateTime<chrono::Local>>,
}

impl Credits {
    pub fn parse(data: &Value) -> Self {
        let number = |key: &str| data[key].as_u64().unwrap_or(0);
        Self {
            tier: data["tier"].as_str().filter(|t| !t.is_empty()).unwrap_or("unknown").into(),
            used: number("character_count"),
            limit: number("character_limit"),
            reset_at: data["next_character_count_reset_unix"]
                .as_i64()
                .and_then(|s| chrono::DateTime::from_timestamp(s, 0))
                .map(|t| t.with_timezone(&chrono::Local)),
        }
    }

    pub fn remaining(&self) -> u64 {
        self.limit.saturating_sub(self.used)
    }

    pub fn fraction_left(&self) -> f64 {
        if self.limit == 0 { 0.0 } else { self.remaining() as f64 / self.limit as f64 }
    }

    pub fn low(&self) -> bool {
        self.remaining() < LOW_CHARS.max((self.limit as f64 * LOW_FRACTION) as u64)
    }

    pub fn exhausted(&self) -> bool {
        self.remaining() < EXHAUSTED
    }

    pub fn summary(&self) -> String {
        let reset = self.reset_at.map(|t| format!(", resets {}", t.format("%Y-%m-%d"))).unwrap_or_default();
        format!(
            "{} of {} characters left ({:.0}%, {} plan{reset})",
            self.remaining(),
            self.limit,
            self.fraction_left() * 100.0,
            self.tier
        )
    }

    /// Python Jarvis's fields, and `character_count` / `character_limit` the dashboard reads.
    pub fn as_json(&self) -> Value {
        json!({
            "tier": self.tier, "used": self.used, "limit": self.limit, "remaining": self.remaining(),
            "fraction_left": (self.fraction_left() * 10_000.0).round() / 10_000.0,
            "low": self.low(), "exhausted": self.exhausted(),
            "reset_at": self.reset_at.map(|t| t.to_rfc3339()),
            "character_count": self.used, "character_limit": self.limit,
        })
    }
}

/// Whether ElevenLabs speaks or listens for Jarvis now.
pub fn in_use(settings: &crate::config::Settings) -> bool {
    let id = super::identity::resolve(settings, &crate::assistant::load_profile(settings));
    id.tts_engine == "elevenlabs" || super::pipeline::voice_str(settings, "stt_engine") == "elevenlabs"
}

/// The credits, or what stopped reading them (no key, missing permission, network…).
pub async fn fetch() -> Result<Credits, String> {
    let key = std::env::var("ELEVENLABS_API_KEY").ok().filter(|k| !k.trim().is_empty()).ok_or("ELEVENLABS_API_KEY is not set")?;
    let response = reqwest::Client::new()
        .get(SUBSCRIPTION_URL)
        .header("xi-api-key", key.trim())
        .timeout(Duration::from_secs(10))
        .send()
        .await
        .map_err(|e| format!("network error: {}", crate::redact::redact(&e.to_string())))?;
    let status = response.status().as_u16();
    let body: Value = response.json().await.unwrap_or_default();
    match status {
        200 => Ok(Credits::parse(&body)),
        401 if body["detail"]["status"] == "missing_permissions" => Err("the API key needs the 'User: Read' permission".into()),
        401 => Err("the API key was rejected".into()),
        _ => Err(format!("HTTP {status}")),
    }
}

/// The credits kept for a minute, so the dashboard does not ask ElevenLabs on every look.
#[derive(Default)]
pub struct CreditsCache {
    last: Mutex<Option<(Instant, Result<Credits, String>)>>,
}

impl CreditsCache {
    const TTL: Duration = Duration::from_secs(60);

    pub async fn get(&self, refresh: bool) -> Result<Credits, String> {
        if !refresh {
            if let Some((at, value)) = self.last.lock().unwrap().as_ref() {
                if at.elapsed() < Self::TTL {
                    return value.clone();
                }
            }
        }
        let value = fetch().await;
        *self.last.lock().unwrap() = Some((Instant::now(), value.clone()));
        value
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn credits_say_how_much_is_left() {
        let plan = Credits::parse(&json!({"tier": "starter", "character_count": 29_500, "character_limit": 30_000,
            "next_character_count_reset_unix": 1_800_000_000}));
        assert_eq!(plan.remaining(), 500);
        assert!(plan.low() && !plan.exhausted());
        assert!(plan.summary().starts_with("500 of 30000 characters left (2%, starter plan, resets "));
        let data = plan.as_json();
        assert_eq!((data["used"].clone(), data["character_limit"].clone()), (json!(29_500), json!(30_000)));

        let used_up = Credits::parse(&json!({"character_count": 10_000, "character_limit": 10_000}));
        assert!(used_up.exhausted() && used_up.tier == "unknown" && used_up.reset_at.is_none());
        let plenty = Credits::parse(&json!({"character_count": 0, "character_limit": 100_000}));
        assert!(!plenty.low());
    }
}
