//! Who is speaking, in which dialect, to whom.
//!
//! Merges `[voice]` in jarvis.toml with the user's `profile.json` into one `Identity`
//! used by the prompt, the speech engines and the grammar checker, so every part agrees
//! on the same voice and genders. The dialect and persona tables are Jarvis's own,
//! exported to `data/*.json` and built into the program.

use std::collections::BTreeMap;
use std::sync::LazyLock;

use serde::Deserialize;
use serde_json::Value;

use super::grammar::{self, GrammarForms};
use crate::config::Settings;

#[derive(Debug, Clone, Deserialize)]
pub struct VoiceOption {
    pub id: String,
    pub gender: String,
    pub label: String,
    pub edge_voice: String,
    pub persona_default: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Dialect {
    pub id: String,
    pub language: String,
    pub family: String,
    pub label: String,
    pub label_native: String,
    pub prompt_block: String,
    pub voices: Vec<VoiceOption>,
    #[serde(default)]
    pub fillers: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    pub endearments: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    pub stt_hint: String,
    #[serde(default)]
    pub elevenlabs_language: String,
}

impl Dialect {
    /// The requested voice, or the first one when it is not in this dialect.
    pub fn voice(&self, id: &str) -> &VoiceOption {
        self.voices.iter().find(|v| v.id == id).unwrap_or(&self.voices[0])
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct Persona {
    pub id: String,
    pub label: String,
    pub label_native: String,
    pub style_block: String,
    #[serde(default)]
    pub audio_tags: Vec<String>,
    #[serde(default)]
    pub voice_settings: BTreeMap<String, f64>,
    #[serde(default = "one")]
    pub max_tags: u32,
}

fn one() -> u32 {
    1
}

#[derive(Deserialize)]
struct DialectFile {
    dialects: BTreeMap<String, Dialect>,
    default: BTreeMap<String, String>,
    aliases: BTreeMap<String, String>,
}

#[derive(Deserialize)]
struct PersonaFile {
    personas: BTreeMap<String, Persona>,
    aliases: BTreeMap<String, String>,
}

static DIALECTS: LazyLock<DialectFile> =
    LazyLock::new(|| serde_json::from_str(include_str!("../../data/dialects.json")).expect("dialects.json"));
static PERSONAS: LazyLock<PersonaFile> =
    LazyLock::new(|| serde_json::from_str(include_str!("../../data/personas.json")).expect("personas.json"));

pub fn dialects() -> &'static BTreeMap<String, Dialect> {
    &DIALECTS.dialects
}

pub fn personas() -> &'static BTreeMap<String, Persona> {
    &PERSONAS.personas
}

pub fn get_dialect(id: &str, language: &str) -> &'static Dialect {
    let key = id.trim();
    if let Some(d) = DIALECTS.dialects.get(key) {
        return d;
    }
    if let Some(d) = DIALECTS.aliases.get(&key.to_lowercase()).and_then(|a| DIALECTS.dialects.get(a)) {
        return d;
    }
    let lang = if language.starts_with("en") { "en" } else { "ar" };
    &DIALECTS.dialects[&DIALECTS.default[lang]]
}

/// A dialect by id or alias; None when unknown (no silent fallback).
pub fn find_dialect(id: &str) -> Option<&'static Dialect> {
    let key = id.trim();
    DIALECTS.dialects.get(key).or_else(|| DIALECTS.aliases.get(&key.to_lowercase()).and_then(|a| DIALECTS.dialects.get(a)))
}

pub fn find_voice(id: &str) -> Option<&'static VoiceOption> {
    let (dialect, _) = id.rsplit_once('.')?;
    DIALECTS.dialects.get(dialect)?.voices.iter().find(|v| v.id == id)
}

pub fn get_persona(id: &str, default: &str) -> &'static Persona {
    let key = id.trim();
    if let Some(p) = PERSONAS.personas.get(key) {
        return p;
    }
    if let Some(p) = PERSONAS.aliases.get(&key.to_lowercase()).and_then(|a| PERSONAS.personas.get(a)) {
        return p;
    }
    PERSONAS.personas.get(default).unwrap_or(&PERSONAS.personas["natural"])
}

#[derive(Debug, Clone)]
pub struct Speech {
    pub dialect: &'static Dialect,
    pub voice: &'static VoiceOption,
    pub persona: &'static Persona,
}

fn speech(dialect_id: &str, voice_id: &str, persona_id: &str, language: &str) -> Speech {
    let mut dialect = get_dialect(dialect_id, language);
    if dialect.language != language {
        dialect = get_dialect("", language);
    }
    let voice = dialect.voice(voice_id);
    let persona = get_persona(if persona_id.is_empty() { &voice.persona_default } else { persona_id }, &voice.persona_default);
    Speech { dialect, voice, persona }
}

#[derive(Debug, Clone)]
pub struct Identity {
    pub ar: Speech,
    pub en: Speech,
    pub user_name: String,
    pub user_gender: String,
    pub assistant_name: String,
    pub user_name_ar: String,
    pub user_name_en: String,
    /// auto (mirror the user) | ar | en
    pub reply_language: String,
    pub voice_mode: String,
    pub tts_engine: String,
    pub speech_language: String,
}

impl Identity {
    pub fn speech(&self, language: &str) -> &Speech {
        if language.starts_with("en") {
            &self.en
        } else {
            &self.ar
        }
    }

    pub fn grammar(&self, language: &str) -> GrammarForms {
        let s = self.speech(language);
        GrammarForms::new(s.dialect, &s.voice.gender, &self.user_gender)
    }
}

/// J.A.R.V.I.S. mode: these exact choices, whatever else is saved.
pub const LOCKED: &[(&str, &str)] = &[
    ("assistant_name", "J.A.R.V.I.S."), ("dialect_ar", "msa"), ("voice_ar", "msa.m1"),
    ("dialect_en", "en-GB"), ("voice_en", "en-GB.m1"), ("persona", "jarvis"),
    ("tts_engine", "edge"), ("voice_fx", "jarvis"),
];

fn locked(key: &str) -> &'static str {
    LOCKED.iter().find(|(k, _)| *k == key).map(|(_, v)| *v).unwrap_or("")
}

fn voice_cfg<'a>(settings: &'a Settings, key: &str) -> &'a str {
    settings.raw.get("voice").and_then(|v| v.get(key)).and_then(|v| v.as_str()).unwrap_or("")
}

fn pick(profile: &Value, section: &str, key: &str) -> String {
    profile[section][key].as_str().unwrap_or("").trim().to_string()
}

fn or(a: String, b: &str) -> String {
    if a.is_empty() { b.to_string() } else { a }
}

/// The engines Jarvis (Rust) can speak with; others in a saved profile fall back to edge.
pub const RUST_ENGINES: &[&str] = &["gemini", "elevenlabs", "edge", "piper"];

pub fn resolve(settings: &Settings, profile: &Value) -> Identity {
    let primary = or(pick(profile, "user", "display_name"), &pick(profile, "user", "name"));
    let name_ar = pick(profile, "user", "name_ar");
    let name_en = pick(profile, "user", "name_en");
    let reply = or(pick(profile, "assistant", "reply_language"), &settings.app.language);
    let speech_language = or(pick(profile, "user", "speech_language"), &settings.app.language);
    let mode = or(pick(profile, "assistant", "voice_mode"), voice_cfg(settings, "voice_mode"));
    let gender = match pick(profile, "user", "gender").as_str() {
        g @ ("male" | "female") => g.to_string(),
        _ => "unset".to_string(),
    };
    let (ar, en, assistant_name, engine) = if mode == "jarvis" {
        (
            speech(locked("dialect_ar"), locked("voice_ar"), locked("persona"), "ar"),
            speech(locked("dialect_en"), locked("voice_en"), locked("persona"), "en"),
            locked("assistant_name").to_string(),
            locked("tts_engine").to_string(),
        )
    } else {
        let persona = or(pick(profile, "assistant", "persona"), voice_cfg(settings, "persona"));
        (
            speech(&or(pick(profile, "assistant", "dialect_ar"), voice_cfg(settings, "dialect_ar")),
                   &or(pick(profile, "assistant", "voice_ar"), voice_cfg(settings, "voice_ar")), &persona, "ar"),
            speech(&or(pick(profile, "assistant", "dialect_en"), voice_cfg(settings, "dialect_en")),
                   &or(pick(profile, "assistant", "voice_en"), voice_cfg(settings, "voice_en")), &persona, "en"),
            or(pick(profile, "assistant", "name"), &settings.app.name),
            or(pick(profile, "assistant", "tts_engine"), voice_cfg(settings, "tts_engine")),
        )
    };
    let engine = if RUST_ENGINES.contains(&engine.as_str()) { engine } else { "edge".to_string() };
    Identity {
        ar, en, user_name: if primary.is_empty() { name_ar.clone() } else { primary }, user_gender: gender,
        assistant_name, user_name_ar: name_ar, user_name_en: name_en, reply_language: reply,
        voice_mode: if mode.is_empty() { "custom".into() } else { mode }, tts_engine: engine, speech_language,
    }
}

/// The instruction that pins the reply language, or "" when it follows the user.
pub fn fixed_reply_rule(choice: &str) -> &'static str {
    match choice {
        "ar" => "Reply ONLY in Arabic, always, even when the user speaks or writes English. Names of apps, songs and people may stay in Latin letters.",
        "en" => "Reply ONLY in English, always, even when the user speaks or writes Arabic. Do not use Arabic words or Arabic script.",
        _ => "",
    }
}

/// A language reminder for one message (small local models drift), or "".
pub fn turn_language_rule(identity: &Identity, text: &str, local: bool) -> String {
    let rule = fixed_reply_rule(&identity.reply_language);
    if identity.reply_language != "auto" || !local {
        return rule.to_string();
    }
    let arabic = text.chars().any(|c| ('\u{600}'..='\u{6ff}').contains(&c));
    let latin = text.chars().any(|c| c.is_ascii_alphabetic());
    if arabic == latin {
        return String::new();
    }
    let name = if arabic { "Arabic" } else { "English" };
    format!("The user used {name}: reply in {name} unless they ask for another language.")
}

/// Dialect, persona and gender rules for the system prompt.
pub fn prompt(identity: &Identity) -> String {
    let (ar, en) = (&identity.ar, &identity.en);
    let key = if ["male", "female"].contains(&identity.user_gender.as_str()) { identity.user_gender.as_str() } else { "unset" };
    let mut ar_terms = ar.dialect.endearments.get(key).map(|t| t.join("، ")).unwrap_or_default();
    let mut en_terms = en.dialect.endearments.get(key).map(|t| t.join(", ")).unwrap_or_default();
    let mut lines = vec!["## Voice, dialect and style".to_string()];
    let rule = fixed_reply_rule(&identity.reply_language);
    match identity.reply_language.as_str() {
        "ar" => {
            lines.push(format!("- {rule} Use {} as described below.", ar.dialect.label));
            en_terms.clear();
        }
        "en" => {
            lines.push(format!("- {rule} Use {}.", en.dialect.label));
            ar_terms.clear();
        }
        _ => lines.push(format!(
            "- When the user speaks Arabic, reply in {} Arabic as described below. When the user speaks English, reply in {}.",
            ar.dialect.label, en.dialect.label
        )),
    }
    if identity.reply_language != "en" {
        lines.extend([String::new(), ar.dialect.prompt_block.trim().to_string()]);
    }
    if identity.reply_language != "ar" {
        lines.extend([String::new(), en.dialect.prompt_block.trim().to_string()]);
    }
    let main = if identity.reply_language == "en" { en } else { ar };
    lines.extend([String::new(), main.persona.style_block.trim().to_string()]);
    if identity.reply_language == "auto" && en.persona.id != ar.persona.id {
        lines.extend([String::new(), format!("In English replies: {}", en.persona.style_block.trim())]);
    }
    let terms: Vec<&str> = [ar_terms.as_str(), en_terms.as_str()].into_iter().filter(|t| !t.is_empty()).collect();
    if !terms.is_empty() {
        lines.push(format!("- Terms of endearment you may use for this user (sparingly): {}", terms.join(" / ")));
    }
    lines.push(String::new());
    lines.push(grammar::grammar_block(
        &identity.grammar(if identity.reply_language == "en" { "en" } else { "ar" }),
        &identity.user_name, &identity.user_name_ar, &identity.user_name_en, &identity.assistant_name,
    ));
    lines.join("\n")
}

/// Extra rules for replies that will be read aloud.
pub fn spoken_reply_prompt(identity: &Identity) -> String {
    let numbers = if identity.reply_language == "en" {
        "them aloud (e.g. 'half past three'), never as digits or symbols."
    } else {
        "them aloud in the dialect (e.g. «الساعة تلاتة ونص»), never as digits or symbols."
    };
    let mut lines = vec![
        "## This reply will be spoken aloud".to_string(),
        "- One to three short, natural sentences unless the user asked for detail.".to_string(),
        format!("- Write numbers, times, dates and prices as words, exactly as you would say {numbers}"),
        "- No Markdown, lists, code, emoji or URLs.".to_string(),
    ];
    let persona = identity.ar.persona;
    if identity.tts_engine == "elevenlabs" && !persona.audio_tags.is_empty() {
        let count = if persona.max_tags <= 1 { "one delivery tag".to_string() } else { format!("{} delivery tags", persona.max_tags) };
        lines.push(format!(
            "- You may add at most {count} in square brackets before the words it colours, chosen from: {}. Never invent other tags.",
            persona.audio_tags.join(" ")
        ));
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn tables_and_resolution() {
        assert_eq!(dialects().len(), 8);
        assert_eq!(get_dialect("سوري", "ar").id, "syrian");
        assert_eq!(get_dialect("nope", "en").language, "en");
        assert_eq!(find_voice("jordanian.f1").unwrap().edge_voice, "ar-JO-SanaNeural");
        let profile = json!({"user": {"gender": "female", "name_ar": "سارة"},
            "assistant": {"voice_mode": "custom", "dialect_ar": "jordanian", "voice_ar": "jordanian.m1", "persona": "", "tts_engine": "kokoro"}});
        let id = resolve(&Settings::default(), &profile);
        assert_eq!(id.ar.dialect.id, "jordanian");
        assert_eq!(id.ar.voice.gender, "male");
        assert_eq!(id.tts_engine, "edge"); // kokoro is not in the Rust version
        let p = prompt(&id);
        assert!(p.contains("JORDANIAN") && p.contains("The user is a woman"), "{p}");
        let locked = resolve(&Settings::default(), &json!({"assistant": {"voice_mode": "jarvis"}}));
        assert_eq!(locked.ar.voice.id, "msa.m1");
    }
}
