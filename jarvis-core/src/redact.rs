//! Mask API keys, tokens and private keys in text before it leaves a trusted place.
//!
//! Real values from the environment are matched first (exact, so no guessing); then the
//! shapes of common keys, for secrets that were never in the environment. Plain hashes
//! (SHA-256 hex, git ids) are left alone: no shape below matches bare hex.

use std::sync::LazyLock;

use regex::Regex;

pub const MASK: &str = "«hidden»";

static SECRET_NAME: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)KEY|TOKEN|SECRET|PASSW|PASSPHRASE|CREDENTIAL|COOKIE|PRIVATE").expect("valid"));

/// (label, shape). The label tells the model *what* was hidden, never the value.
static SHAPES: LazyLock<Vec<(&str, Regex)>> = LazyLock::new(|| {
    [
        ("private_key", r"-----BEGIN [A-Z ]*PRIVATE KEY-----[\s\S]*?(?:-----END [A-Z ]*PRIVATE KEY-----|\z)"),
        ("anthropic_key", r"\bsk-ant-[A-Za-z0-9_\-]{16,}"),
        ("openrouter_key", r"\bsk-or-v1-[A-Za-z0-9_\-]{16,}"),
        ("openai_key", r"\b(?:sk|rk)-(?:proj-)?[A-Za-z0-9_\-]{16,}"),
        ("github_token", r"\b(?:gh[pousr]_[A-Za-z0-9]{20,}|github_pat_[A-Za-z0-9_]{22,})"),
        ("google_key", r"\bAIza[0-9A-Za-z_\-]{30,}"),
        ("slack_token", r"\bxox[abpr]-[A-Za-z0-9\-]{10,}"),
        ("groq_key", r"\bgsk_[A-Za-z0-9]{20,}"),
        ("aws_access_key", r"\b(?:AKIA|ASIA)[0-9A-Z]{16}\b"),
        ("jwt", r"\beyJ[A-Za-z0-9_\-]{8,}\.eyJ[A-Za-z0-9_\-]{8,}\.[A-Za-z0-9_\-]{8,}"),
    ]
    .into_iter()
    .map(|(label, shape)| (label, Regex::new(shape).expect("valid shape")))
    .collect()
});

/// Shapes whose first group stays readable: "Bearer «hidden»", "?token=«hidden»".
static LABELLED: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    [
        r"(?i)(\bbearer\s+)[A-Za-z0-9._\-~+/]{12,}=*",
        r#"(?i)([?&](?:tkn|token|key|api_key|access_token)=)[^&\s"']{6,}"#,
        r#"(?i)(\b[A-Z0-9_]*(?:KEY|TOKEN|SECRET|PASSWORD)["']?\s*[=:]\s*["']?)[^\s"',]{8,}"#,
    ]
    .into_iter()
    .map(|shape| Regex::new(shape).expect("valid shape"))
    .collect()
});

/// (lower-case env name, value) of every secret-looking variable, longest value first.
pub fn secret_values() -> Vec<(String, String)> {
    let mut found: Vec<(String, String)> = std::env::vars()
        .filter(|(name, value)| SECRET_NAME.is_match(name) && value.trim().chars().count() >= 8)
        .map(|(name, value)| (name.to_lowercase(), value))
        .collect();
    found.sort_by_key(|(_, value)| std::cmp::Reverse(value.len()));
    found.dedup_by(|a, b| a.1 == b.1);
    found
}

/// `text` with every key of this environment and every key-shaped string masked.
pub fn redact(text: &str) -> String {
    redact_with(text, &secret_values())
}

/// [`redact`] with the given secret values (name, value) in place of the environment's.
pub fn redact_with(text: &str, secrets: &[(String, String)]) -> String {
    if text.is_empty() {
        return String::new();
    }
    let mut text = text.to_string();
    for (_, value) in secrets {
        if text.contains(value.as_str()) {
            text = text.replace(value.as_str(), MASK);
        }
    }
    for (_, shape) in SHAPES.iter() {
        text = shape.replace_all(&text, MASK).into_owned();
    }
    for shape in LABELLED.iter() {
        text = shape.replace_all(&text, |c: &regex::Captures| format!("{}{MASK}", &c[1])).into_owned();
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    #[test]
    fn masks_like_jarvis() {
        let fixture: Value = serde_json::from_str(include_str!("../tests/data/skills_cases.json")).unwrap();
        // The fixture was made with MY_SECRET_KEY set in the environment.
        let secrets = vec![("my_secret_key".to_string(), "verysecretvalue99".to_string())];
        for case in fixture["redact"].as_array().unwrap() {
            assert_eq!(redact_with(case[0].as_str().unwrap(), &secrets), case[1].as_str().unwrap(), "{}", case[0]);
        }
    }
}
