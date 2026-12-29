//! Who is speaking, in which dialect, to whom.
//!
//! Merges `[voice]` in jarvis.toml with the user's `profile.json` into one `Identity`
//! used by the prompt, the speech engines and the grammar checker, so every part agrees
//! on the same voice and genders. The dialect and persona tables are Jarvis's own,
//! exported to `data/*.json` and built into the program.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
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
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub style_en: String,
    #[serde(default)]
    pub style_ar: String,
}

#[derive(Debug, Clone, Copy)]
pub struct GeminiVoiceSpec {
    pub name: &'static str,
    pub gender: &'static str,
    pub style_en: &'static str,
    pub style_ar: &'static str,
}

pub const GEMINI_VOICES: &[GeminiVoiceSpec] = &[
    // Female (14) — ordered starting with warm, soft, smooth & expressive voices
    GeminiVoiceSpec { name: "Sulafat", gender: "female", style_en: "Warm", style_ar: "دافئ وحنون" },
    GeminiVoiceSpec { name: "Achernar", gender: "female", style_en: "Soft", style_ar: "ناعم ولطيف" },
    GeminiVoiceSpec { name: "Despina", gender: "female", style_en: "Smooth", style_ar: "سلس وجذاب" },
    GeminiVoiceSpec { name: "Vindemiatrix", gender: "female", style_en: "Gentle", style_ar: "رقيق وهادئ" },
    GeminiVoiceSpec { name: "Aoede", gender: "female", style_en: "Breezy", style_ar: "طبيعي وعفوي" },
    GeminiVoiceSpec { name: "Leda", gender: "female", style_en: "Youthful", style_ar: "شاب وحيوي" },
    GeminiVoiceSpec { name: "Callirrhoe", gender: "female", style_en: "Easy-going", style_ar: "مريح وعفوي" },
    GeminiVoiceSpec { name: "Laomedeia", gender: "female", style_en: "Upbeat", style_ar: "مرح ونشيط" },
    GeminiVoiceSpec { name: "Zephyr", gender: "female", style_en: "Bright", style_ar: "مشرق وواضح" },
    GeminiVoiceSpec { name: "Kore", gender: "female", style_en: "Firm", style_ar: "واثق وواضح" },
    GeminiVoiceSpec { name: "Autonoe", gender: "female", style_en: "Bright", style_ar: "متألق" },
    GeminiVoiceSpec { name: "Erinome", gender: "female", style_en: "Clear", style_ar: "صافٍ وواضح" },
    GeminiVoiceSpec { name: "Gacrux", gender: "female", style_en: "Mature", style_ar: "ناضج ورزين" },
    GeminiVoiceSpec { name: "Pulcherrima", gender: "female", style_en: "Forward", style_ar: "جريء وحيوي" },
    // Male (16)
    GeminiVoiceSpec { name: "Enceladus", gender: "male", style_en: "Breathy", style_ar: "هامس ودافئ" },
    GeminiVoiceSpec { name: "Algieba", gender: "male", style_en: "Smooth", style_ar: "سلس وهادئ" },
    GeminiVoiceSpec { name: "Puck", gender: "male", style_en: "Upbeat", style_ar: "مرح ونشيط" },
    GeminiVoiceSpec { name: "Charon", gender: "male", style_en: "Informative", style_ar: "متزن وواضح" },
    GeminiVoiceSpec { name: "Fenrir", gender: "male", style_en: "Excitable", style_ar: "متحمس وقوي" },
    GeminiVoiceSpec { name: "Orus", gender: "male", style_en: "Firm", style_ar: "ثابت وواثق" },
    GeminiVoiceSpec { name: "Iapetus", gender: "male", style_en: "Clear", style_ar: "صافٍ وواضح" },
    GeminiVoiceSpec { name: "Umbriel", gender: "male", style_en: "Easy-going", style_ar: "مريح وهادئ" },
    GeminiVoiceSpec { name: "Algenib", gender: "male", style_en: "Gravelly", style_ar: "عميق ورخيم" },
    GeminiVoiceSpec { name: "Rasalgethi", gender: "male", style_en: "Informative", style_ar: "رزين وهادئ" },
    GeminiVoiceSpec { name: "Alnilam", gender: "male", style_en: "Firm", style_ar: "قوي وحازم" },
    GeminiVoiceSpec { name: "Schedar", gender: "male", style_en: "Even", style_ar: "متوازن" },
    GeminiVoiceSpec { name: "Achird", gender: "male", style_en: "Friendly", style_ar: "ودود ودافئ" },
    GeminiVoiceSpec { name: "Zubenelgenubi", gender: "male", style_en: "Casual", style_ar: "عفوي وبسيط" },
    GeminiVoiceSpec { name: "Sadachbia", gender: "male", style_en: "Lively", style_ar: "حيوي ونشيط" },
    GeminiVoiceSpec { name: "Sadaltager", gender: "male", style_en: "Knowledgeable", style_ar: "مثقف وهادئ" },
];

#[derive(Debug, Clone, Copy)]
pub struct EdgeVoiceSpec {
    pub short_name: &'static str,
    pub gender: &'static str,
    pub region_en: &'static str,
    pub region_ar: &'static str,
}

pub const EDGE_AR_VOICES: &[EdgeVoiceSpec] = &[
    // Female (16)
    EdgeVoiceSpec { short_name: "ar-JO-SanaNeural", gender: "female", region_en: "Jordan", region_ar: "الأردن" },
    EdgeVoiceSpec { short_name: "ar-LB-LaylaNeural", gender: "female", region_en: "Lebanon", region_ar: "لبنان" },
    EdgeVoiceSpec { short_name: "ar-SY-AmanyNeural", gender: "female", region_en: "Syria", region_ar: "سوريا" },
    EdgeVoiceSpec { short_name: "ar-EG-SalmaNeural", gender: "female", region_en: "Egypt", region_ar: "مصر" },
    EdgeVoiceSpec { short_name: "ar-SA-ZariyahNeural", gender: "female", region_en: "Saudi", region_ar: "السعودية" },
    EdgeVoiceSpec { short_name: "ar-AE-FatimaNeural", gender: "female", region_en: "UAE", region_ar: "الإمارات" },
    EdgeVoiceSpec { short_name: "ar-QA-AmalNeural", gender: "female", region_en: "Qatar", region_ar: "قطر" },
    EdgeVoiceSpec { short_name: "ar-KW-NouraNeural", gender: "female", region_en: "Kuwait", region_ar: "الكويت" },
    EdgeVoiceSpec { short_name: "ar-BH-LailaNeural", gender: "female", region_en: "Bahrain", region_ar: "البحرين" },
    EdgeVoiceSpec { short_name: "ar-OM-AyshaNeural", gender: "female", region_en: "Oman", region_ar: "عُمان" },
    EdgeVoiceSpec { short_name: "ar-IQ-RanaNeural", gender: "female", region_en: "Iraq", region_ar: "العراق" },
    EdgeVoiceSpec { short_name: "ar-YE-MaryamNeural", gender: "female", region_en: "Yemen", region_ar: "اليمن" },
    EdgeVoiceSpec { short_name: "ar-TN-ReemNeural", gender: "female", region_en: "Tunisia", region_ar: "تونس" },
    EdgeVoiceSpec { short_name: "ar-DZ-AminaNeural", gender: "female", region_en: "Algeria", region_ar: "الجزائر" },
    EdgeVoiceSpec { short_name: "ar-MA-MounaNeural", gender: "female", region_en: "Morocco", region_ar: "المغرب" },
    EdgeVoiceSpec { short_name: "ar-LY-ImanNeural", gender: "female", region_en: "Libya", region_ar: "ليبيا" },
    // Male (16)
    EdgeVoiceSpec { short_name: "ar-JO-TaimNeural", gender: "male", region_en: "Jordan", region_ar: "الأردن" },
    EdgeVoiceSpec { short_name: "ar-LB-RamiNeural", gender: "male", region_en: "Lebanon", region_ar: "لبنان" },
    EdgeVoiceSpec { short_name: "ar-SY-LaithNeural", gender: "male", region_en: "Syria", region_ar: "سوريا" },
    EdgeVoiceSpec { short_name: "ar-EG-ShakirNeural", gender: "male", region_en: "Egypt", region_ar: "مصر" },
    EdgeVoiceSpec { short_name: "ar-SA-HamedNeural", gender: "male", region_en: "Saudi", region_ar: "السعودية" },
    EdgeVoiceSpec { short_name: "ar-AE-HamdanNeural", gender: "male", region_en: "UAE", region_ar: "الإمارات" },
    EdgeVoiceSpec { short_name: "ar-QA-MoazNeural", gender: "male", region_en: "Qatar", region_ar: "قطر" },
    EdgeVoiceSpec { short_name: "ar-KW-FahedNeural", gender: "male", region_en: "Kuwait", region_ar: "الكويت" },
    EdgeVoiceSpec { short_name: "ar-BH-AliNeural", gender: "male", region_en: "Bahrain", region_ar: "البحرين" },
    EdgeVoiceSpec { short_name: "ar-OM-AbdullahNeural", gender: "male", region_en: "Oman", region_ar: "عُمان" },
    EdgeVoiceSpec { short_name: "ar-IQ-BasselNeural", gender: "male", region_en: "Iraq", region_ar: "العراق" },
    EdgeVoiceSpec { short_name: "ar-YE-SalehNeural", gender: "male", region_en: "Yemen", region_ar: "اليمن" },
    EdgeVoiceSpec { short_name: "ar-TN-HediNeural", gender: "male", region_en: "Tunisia", region_ar: "تونس" },
    EdgeVoiceSpec { short_name: "ar-DZ-IsmaelNeural", gender: "male", region_en: "Algeria", region_ar: "الجزائر" },
    EdgeVoiceSpec { short_name: "ar-MA-JamalNeural", gender: "male", region_en: "Morocco", region_ar: "المغرب" },
    EdgeVoiceSpec { short_name: "ar-LY-OmarNeural", gender: "male", region_en: "Libya", region_ar: "ليبيا" },
];

pub const EDGE_EN_VOICES: &[EdgeVoiceSpec] = &[
    // Female (8)
    EdgeVoiceSpec { short_name: "en-US-AvaNeural", gender: "female", region_en: "US", region_ar: "أمريكي" },
    EdgeVoiceSpec { short_name: "en-US-JennyNeural", gender: "female", region_en: "US", region_ar: "أمريكي" },
    EdgeVoiceSpec { short_name: "en-US-AriaNeural", gender: "female", region_en: "US", region_ar: "أمريكي" },
    EdgeVoiceSpec { short_name: "en-US-EmmaNeural", gender: "female", region_en: "US", region_ar: "أمريكي" },
    EdgeVoiceSpec { short_name: "en-US-MichelleNeural", gender: "female", region_en: "US", region_ar: "أمريكي" },
    EdgeVoiceSpec { short_name: "en-GB-SoniaNeural", gender: "female", region_en: "UK", region_ar: "بريطاني" },
    EdgeVoiceSpec { short_name: "en-GB-LibbyNeural", gender: "female", region_en: "UK", region_ar: "بريطاني" },
    EdgeVoiceSpec { short_name: "en-GB-MaisieNeural", gender: "female", region_en: "UK", region_ar: "بريطاني" },
    // Male (8)
    EdgeVoiceSpec { short_name: "en-US-AndrewNeural", gender: "male", region_en: "US", region_ar: "أمريكي" },
    EdgeVoiceSpec { short_name: "en-US-GuyNeural", gender: "male", region_en: "US", region_ar: "أمريكي" },
    EdgeVoiceSpec { short_name: "en-US-ChristopherNeural", gender: "male", region_en: "US", region_ar: "أمريكي" },
    EdgeVoiceSpec { short_name: "en-US-BrianNeural", gender: "male", region_en: "US", region_ar: "أمريكي" },
    EdgeVoiceSpec { short_name: "en-US-EricNeural", gender: "male", region_en: "US", region_ar: "أمريكي" },
    EdgeVoiceSpec { short_name: "en-GB-RyanNeural", gender: "male", region_en: "UK", region_ar: "بريطاني" },
    EdgeVoiceSpec { short_name: "en-GB-ThomasNeural", gender: "male", region_en: "UK", region_ar: "بريطاني" },
    EdgeVoiceSpec { short_name: "en-AU-WilliamNeural", gender: "male", region_en: "AU", region_ar: "أسترالي" },
];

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
    /// Delivery tags that suit the dialect, added to a persona's own.
    #[serde(default)]
    pub audio_tags: Vec<String>,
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
    /// The English name shown to the user when it differs from `label`, which speech engines read.
    #[serde(default)]
    pub display_label: String,
    pub style_block: String,
    #[serde(default)]
    pub audio_tags: Vec<String>,
    #[serde(default)]
    pub voice_settings: BTreeMap<String, f64>,
    #[serde(default = "one")]
    pub max_tags: u32,
    /// Some character concepts are intentionally tied to an adult female voice.
    #[serde(default)]
    pub female_voice_only: bool,
    /// How the voice sounds, for engines told in words (Gemini); empty = the built-in cue.
    #[serde(default)]
    pub voice_cue: String,
    /// A short [cue] put before each sentence for Fish Audio, which acts it out.
    #[serde(default)]
    pub fish_cue: String,
    /// Fish Audio voices that carry this delivery, by dialect id or family.
    #[serde(default)]
    pub fish_voices: BTreeMap<String, String>,
}

impl Persona {
    /// The English name to show in menus.
    pub fn shown_label(&self) -> &str {
        if self.display_label.is_empty() { &self.label } else { &self.display_label }
    }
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

static DIALECTS: LazyLock<DialectFile> = LazyLock::new(|| {
    let mut file: DialectFile = serde_json::from_str(include_str!("../../data/dialects.json")).expect("dialects.json");
    for d in file.dialects.values_mut() {
        let default_f_edge = d
            .voices
            .iter()
            .find(|v| v.gender == "female")
            .or_else(|| d.voices.first())
            .map(|v| v.edge_voice.clone())
            .unwrap_or_default();
        let default_m_edge = d
            .voices
            .iter()
            .find(|v| v.gender == "male")
            .or_else(|| d.voices.first())
            .map(|v| v.edge_voice.clone())
            .unwrap_or_default();
        for gv in GEMINI_VOICES {
            d.voices.push(VoiceOption {
                id: format!("{}.{}", d.id, gv.name),
                gender: gv.gender.into(),
                label: format!("{} ({})", gv.name, gv.style_en),
                edge_voice: if gv.gender == "male" {
                    default_m_edge.clone()
                } else {
                    default_f_edge.clone()
                },
                persona_default: if gv.gender == "male" {
                    "natural".into()
                } else {
                    "dalou3a".into()
                },
                source: "gemini".into(),
                style_en: gv.style_en.into(),
                style_ar: gv.style_ar.into(),
            });
        }
        let edge_pool = if d.language == "ar" {
            EDGE_AR_VOICES
        } else {
            EDGE_EN_VOICES
        };
        for ev in edge_pool {
            d.voices.push(VoiceOption {
                id: format!("{}.edge_{}", d.id, ev.short_name),
                gender: ev.gender.into(),
                label: format!("{} ({})", ev.short_name, ev.region_en),
                edge_voice: ev.short_name.into(),
                persona_default: if ev.gender == "male" {
                    "natural".into()
                } else {
                    "dalou3a".into()
                },
                source: "edge".into(),
                style_en: ev.region_en.into(),
                style_ar: ev.region_ar.into(),
            });
        }
    }
    file
});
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

/// A persona by id or alias; None when unknown.
pub fn find_persona(id: &str) -> Option<&'static Persona> {
    let key = id.trim();
    PERSONAS.personas.get(key).or_else(|| PERSONAS.aliases.get(&key.to_lowercase()).and_then(|a| PERSONAS.personas.get(a)))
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
    // Never apply a female-only character to a non-female synthesized voice. This
    // guards old profiles and callers that bypass the settings UI.
    let persona = if persona.female_voice_only && voice.gender != "female" {
        get_persona("natural", "natural")
    } else {
        persona
    };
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
    /// "off" | "jarvis" (the studio polish on every buffered clip).
    pub voice_fx: String,
    /// Fish Audio's model: "free" or "paid" (see [`FISH_TIERS`]).
    pub fish_tier: String,
}

/// Fish Audio's free model (fair use) or the paid one.
pub const FISH_TIERS: &[&str] = &["free", "paid"];

/// The dashboard's choice, else `FISH_TIER` in `.env`, else free.
fn fish_tier(profile: &Value) -> String {
    let chosen = pick(profile, "assistant", "fish_tier");
    let tier = if chosen.is_empty() { std::env::var("FISH_TIER").unwrap_or_default().trim().to_lowercase() } else { chosen };
    if FISH_TIERS.contains(&tier.as_str()) { tier } else { "free".into() }
}

impl Identity {
    pub fn speech(&self, language: &str) -> &Speech {
        if language.starts_with("en") {
            &self.en
        } else {
            &self.ar
        }
    }

    /// The same, speaking with this voice (an id of [`find_voice`]) in its language.
    pub fn with_voice(mut self, id: &str) -> Result<Self, String> {
        let voice = find_voice(id).ok_or("no such voice")?;
        let dialect = id.rsplit_once('.').map_or("", |(dialect, _)| dialect);
        let language = get_dialect(dialect, "ar").language.as_str();
        let place = if language == "en" { &mut self.en } else { &mut self.ar };
        *place = speech(dialect, &voice.id, &place.persona.id, language);
        Ok(self)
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

/// The voice effects: none, or the J.A.R.V.I.S. studio polish.
pub const VOICE_FX_MODES: &[&str] = &["off", "jarvis"];

/// The engines Jarvis (Rust) can speak with; others in a saved profile fall back to edge.
pub const RUST_ENGINES: &[&str] = &["gemini_live", "gemini", "elevenlabs", "fish", "edge", "piper"];

/// A game is being played (seen on screen, or gaming mode turned on): the assistant takes
/// its gaming persona meanwhile.
static GAMING: AtomicBool = AtomicBool::new(false);

pub fn set_gaming(on: bool) {
    GAMING.store(on, Ordering::Relaxed);
}

/// The persona taken while a game is played: `[voice] gaming_persona`, "gamer" when not set,
/// none when set empty.
fn gaming_persona(settings: &Settings) -> &str {
    settings.raw.get("voice").and_then(|v| v.get("gaming_persona")).and_then(|v| v.as_str()).unwrap_or("gamer")
}

pub fn resolve(settings: &Settings, profile: &Value) -> Identity {
    resolve_with(settings, profile, GAMING.load(Ordering::Relaxed))
}

fn resolve_with(settings: &Settings, profile: &Value, gaming: bool) -> Identity {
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
        let persona = match gaming_persona(settings) {
            playing if gaming && !playing.is_empty() => playing.to_string(),
            _ => or(pick(profile, "assistant", "persona"), voice_cfg(settings, "persona")),
        };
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
    let fx = if mode == "jarvis" {
        locked("voice_fx").to_string()
    } else {
        or(pick(profile, "assistant", "voice_fx"), voice_cfg(settings, "voice_fx"))
    };
    let voice_fx = if VOICE_FX_MODES.contains(&fx.as_str()) { fx } else { "off".to_string() };
    Identity {
        ar, en, user_name: if primary.is_empty() { name_ar.clone() } else { primary }, user_gender: gender,
        assistant_name, user_name_ar: name_ar, user_name_en: name_en, reply_language: reply,
        voice_mode: if mode.is_empty() { "custom".into() } else { mode }, tts_engine: engine, speech_language, voice_fx,
        fish_tier: fish_tier(profile),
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
    // ElevenLabs and Fish Audio act out [delivery tags]; the others would read them aloud.
    if matches!(identity.tts_engine.as_str(), "elevenlabs" | "fish") && !persona.audio_tags.is_empty() {
        let count = if persona.max_tags <= 1 { "one delivery tag".to_string() } else { format!("{} delivery tags", persona.max_tags) };
        lines.push(format!(
            "- You may add at most {count} in square brackets before the words it colours, chosen from: {}. Never invent other tags.",
            delivery_tags(identity).join(" ")
        ));
    }
    lines.join("\n")
}

/// Words of a serious moment (illness, death, grief, danger, money trouble), Arabic letters
/// normalised (أ إ آ → ا, ة → ه, ى → ي).
const SERIOUS_WORDS: &[&str] = &[
    "مريض", "مريضه", "مرض", "مستشفي", "سرطان", "وفاه", "توفي", "توفيت", "مات", "ماتت", "موت",
    "عزاء", "حزين", "حزينه", "حزن", "اكتئاب", "انتحار", "طوارئ", "اسعاف", "حادث", "نزيف",
    "ديون", "افلاس", "طلاق", "جنازه", "دفن", "عمليه",
    "died", "death", "funeral", "cancer", "hospital", "sick", "emergency", "ambulance",
    "suicide", "depressed", "depression", "grief", "accident", "bleeding", "bankrupt", "debt",
    "divorce", "fired", "surgery",
];
const SERIOUS_PHRASES: &[&str] = &["الم شديد", "خسرت شغلي", "خسرت عملي", "طردوني", "laid off", "passed away"];

fn normalize_arabic(text: &str) -> String {
    text.to_lowercase()
        .chars()
        .map(|c| match c {
            'أ' | 'إ' | 'آ' => 'ا',
            'ة' => 'ه',
            'ى' => 'ي',
            other => other,
        })
        .collect()
}

/// Whether a question touches something serious: the reply is then spoken calmly, whatever
/// the persona.
pub fn is_serious(text: &str) -> bool {
    let text = normalize_arabic(text);
    if SERIOUS_PHRASES.iter().any(|p| text.contains(p)) {
        return true;
    }
    text.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).any(|word| {
        // و/ف/ب/ل in front, then ال: "والمستشفى" is "مستشفى".
        let mut forms = vec![word];
        let bare = word.strip_prefix(['و', 'ف', 'ب', 'ل']).unwrap_or(word);
        forms.push(bare);
        forms.extend([word, bare].iter().filter_map(|w| w.strip_prefix("ال")));
        forms.iter().any(|w| SERIOUS_WORDS.contains(w))
    })
}

/// The persona's delivery tags, then the Arabic dialect's (a persona without tags stays
/// without them).
pub fn delivery_tags(identity: &Identity) -> Vec<String> {
    let persona = &identity.ar.persona.audio_tags;
    if persona.is_empty() {
        return vec![];
    }
    let mut tags = persona.clone();
    for tag in &identity.ar.dialect.audio_tags {
        if !tags.contains(tag) {
            tags.push(tag.clone());
        }
    }
    tags
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn serious_moments_are_noticed() {
        for text in ["أبوي بالمستشفى من امبارح", "توفيت جدتي", "عندي ديون كثيرة", "My dad passed away", "I got fired today"] {
            assert!(is_serious(text), "{text}");
        }
        // Whole words only: "معلومات" holds "مات", "مدينة" is not "ديون".
        for text in ["شو المعلومات عن الطقس؟", "مدينة عمان حلوة", "a dead simple question", "افتح سبوتيفاي"] {
            assert!(!is_serious(text), "{text}");
        }
    }

    #[test]
    fn the_dialect_adds_its_delivery_tags() {
        let with = |persona: &str| resolve(&Settings::default(), &json!({"assistant": {"voice_mode": "custom",
            "dialect_ar": "egyptian", "voice_ar": "egyptian.m1", "persona": persona}}));
        let tags = delivery_tags(&with("natural"));
        assert_eq!(tags.first().map(String::as_str), Some("[chuckles]"));
        assert!(tags.contains(&"[sarcastic]".to_string()) && tags.contains(&"[mischievously]".to_string()));
        assert!(delivery_tags(&with("calm")).is_empty());
    }

    #[test]
    fn fish_is_free_unless_paid_is_chosen() {
        assert_eq!(fish_tier(&json!({"assistant": {"fish_tier": "paid"}})), "paid");
        assert_eq!(fish_tier(&json!({"assistant": {"fish_tier": "gold"}})), "free");
    }

    #[test]
    fn a_game_brings_the_gaming_buddy() {
        let profile = json!({"assistant": {"voice_mode": "custom", "dialect_ar": "lebanese", "voice_ar": "lebanese.m1", "persona": "calm"}});
        let settings = Settings::default();
        assert_eq!(resolve_with(&settings, &profile, false).ar.persona.id, "calm");
        let playing = resolve_with(&settings, &profile, true);
        assert_eq!(playing.ar.persona.id, "gamer");
        assert!(delivery_tags(&playing).contains(&"[sarcastic]".to_string()));
        // Turned off, or the locked J.A.R.V.I.S. voice: the usual persona stays.
        let off = Settings { raw: toml::from_str("[voice]\ngaming_persona = \"\"").unwrap(), ..Default::default() };
        assert_eq!(resolve_with(&off, &profile, true).ar.persona.id, "calm");
        let locked = resolve_with(&settings, &json!({"assistant": {"voice_mode": "jarvis"}}), true);
        assert_eq!(locked.ar.persona.id, "jarvis");
    }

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

    #[test]
    fn female_only_persona_is_not_applied_to_a_male_voice() {
        let profile = json!({
            "assistant": {
                "voice_mode": "custom",
                "dialect_ar": "jordanian",
                "voice_ar": "jordanian.m1",
                "persona": "jaree2a"
            }
        });
        let id = resolve(&Settings::default(), &profile);
        assert_eq!(id.ar.voice.gender, "male");
        assert_eq!(id.ar.persona.id, "natural");

        let female_profile = json!({
            "assistant": {
                "voice_mode": "custom",
                "dialect_ar": "jordanian",
                "voice_ar": "jordanian.f1",
                "persona": "jaree2a"
            }
        });
        assert_eq!(resolve(&Settings::default(), &female_profile).ar.persona.id, "jaree2a");
    }

    #[test]
    fn full_gemini_and_edge_voice_catalogs_present_across_dialects() {
        for d in dialects().values() {
            let gem: Vec<_> = d.voices.iter().filter(|v| v.source == "gemini").collect();
            assert_eq!(gem.len(), 30, "dialect {}", d.id);
            assert_eq!(gem.iter().filter(|v| v.gender == "female").count(), 14);
            assert_eq!(gem.iter().filter(|v| v.gender == "male").count(), 16);

            let edge: Vec<_> = d.voices.iter().filter(|v| v.source == "edge").collect();
            if d.language == "ar" {
                assert_eq!(edge.len(), 32, "ar dialect {}", d.id);
                assert_eq!(edge.iter().filter(|v| v.gender == "female").count(), 16);
                assert_eq!(edge.iter().filter(|v| v.gender == "male").count(), 16);
            } else {
                assert_eq!(edge.len(), 16, "en dialect {}", d.id);
                assert_eq!(edge.iter().filter(|v| v.gender == "female").count(), 8);
                assert_eq!(edge.iter().filter(|v| v.gender == "male").count(), 8);
            }
        }
        let s = find_voice("jordanian.Sulafat").unwrap();
        assert_eq!(s.gender, "female");
        assert_eq!(s.edge_voice, "ar-JO-SanaNeural");
        let e = find_voice("en-US.Enceladus").unwrap();
        assert_eq!(e.gender, "male");
        assert_eq!(e.edge_voice, "en-US-AndrewNeural");
        let edge_lb = find_voice("syrian.edge_ar-LB-LaylaNeural").unwrap();
        assert_eq!(edge_lb.edge_voice, "ar-LB-LaylaNeural");
        assert_eq!(edge_lb.gender, "female");
    }
}
