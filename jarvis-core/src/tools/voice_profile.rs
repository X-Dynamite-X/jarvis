//! Voice and profile tools: dialect, voice, persona, and how Jarvis addresses you.
//!
//! Every change is written to `profile.json` (shared with the CLI and the dashboard). The
//! system prompt is built from it on every turn, so the next reply already uses the new
//! dialect, voice gender and pronouns.

use std::path::Path;

use serde_json::{json, Value};

use super::{arg_str, schema, Registry, Tool};
use crate::config::Settings;
use crate::events::EventBus;
use crate::permissions::Risk;
use crate::pyjson::repr;
use crate::runtime::ProfileStore;
use crate::voice::identity::{self, dialects, find_dialect, find_persona, fixed_reply_rule, get_persona, personas, VoiceOption};

const LANGUAGE_CHOICES: [&str; 3] = ["auto", "ar", "en"];

pub fn normalize_gender(value: &str) -> Option<&'static str> {
    match value.trim().to_lowercase().as_str() {
        "female" | "woman" | "girl" | "f" | "أنثى" | "انثى" | "بنت" | "امرأة" | "مرة" | "نسائي" => Some("female"),
        "male" | "man" | "boy" | "m" | "ذكر" | "رجل" | "رجال" | "شب" | "ولد" | "رجالي" => Some("male"),
        _ => None,
    }
}

/// Spaces folded, at most `limit` characters.
fn clean(text: &str, limit: usize) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(limit).collect()
}

#[derive(Clone)]
struct Profile {
    store: std::sync::Arc<ProfileStore>,
    settings: Settings,
    bus: Option<EventBus>,
}

impl Profile {
    fn load(&self) -> Value {
        self.store.load()
    }

    fn identity(&self) -> identity::Identity {
        identity::resolve(&self.settings, &self.load())
    }

    fn save(&self, changes: &[(&str, Value)]) -> Result<Value, String> {
        let saved = self.store.update(changes).map_err(|e| e.to_string())?;
        if let Some(bus) = &self.bus {
            bus.publish("profile", saved.clone());
        }
        Ok(saved)
    }

    /// Dexter-like listening settings: the open microphone after a reply, and how loud
    /// Jarvis itself speaks (never the computer's volume).
    fn listening(&self, a: &Value) -> Result<String, String> {
        let voice = &self.load()["voice"];
        let follow_up = voice["follow_up"].as_bool().unwrap_or(true);
        let volume = crate::voice::audio::speaking_volume();
        match arg_str(a, "action").as_str() {
            "set_follow_up" => {
                let on = a["enabled"].as_bool().ok_or("set_follow_up needs enabled")?;
                self.save(&[("voice.follow_up", json!(on))])?;
                Ok(if on { "after a reply the microphone stays open a few seconds for the next question" } else { "after a reply Jarvis waits for the wake word again" }.into())
            }
            "set_speaking_volume" => {
                let percent = a["percent"].as_u64().ok_or("set_speaking_volume needs percent")?.min(100) as u32;
                self.save(&[("voice.speaking_volume", json!(percent))])?;
                crate::voice::audio::set_speaking_volume(percent);
                Ok(format!("Jarvis now speaks at {percent}% of its voice (the computer's volume is unchanged)"))
            }
            "read" | "" => Ok(format!("listening after a reply: {}; Jarvis's speaking volume: {volume}%", if follow_up { "on" } else { "off" })),
            other => Err(format!("unknown action {other:?}")),
        }
    }

    fn locked(&self) -> Result<(), String> {
        if self.identity().voice_mode == "jarvis" {
            return Err("voice settings are locked in J.A.R.V.I.S. mode. Switch to Custom mode in Settings \
                        to edit dialect, voice, persona, or name."
                .into());
        }
        Ok(())
    }

    fn status_line(&self) -> String {
        let identity = self.identity();
        let (ar, en) = (&identity.ar, &identity.en);
        let user = if !identity.user_name_ar.is_empty() && !identity.user_name_en.is_empty() && identity.user_name_ar != identity.user_name_en {
            format!("ar={} / en={}", repr(&identity.user_name_ar), repr(&identity.user_name_en))
        } else if identity.user_name.is_empty() {
            "(no name)".into()
        } else {
            identity.user_name.clone()
        };
        format!(
            "Mode: {}. Arabic: {} · voice {} ({}) · persona {}. English: {} · voice {}. User: {user}, gender {}. \
             Assistant name: {}.",
            identity.voice_mode, ar.dialect.label, ar.voice.id, ar.voice.gender, ar.persona.id, en.dialect.label,
            en.voice.id, identity.user_gender, identity.assistant_name
        )
    }

    fn set_dialect(&self, a: &Value) -> Result<String, String> {
        self.locked()?;
        let raw = arg_str(a, "dialect").trim().to_string();
        let dialect = find_dialect(&raw).ok_or_else(|| {
            format!("unknown dialect {}. Options: {}", repr(&raw), dialects().keys().cloned().collect::<Vec<_>>().join(", "))
        })?;
        let current = self.identity().speech(&dialect.language).voice.clone();
        // Keep the same gender and slot when moving to another dialect (f2 → f2 if it exists).
        let slot = current.id.rsplit('.').next().unwrap_or_default();
        let mut voice = dialect.voice(&format!("{}.{slot}", dialect.id));
        if voice.gender != current.gender {
            voice = dialect.voices.iter().find(|v| v.gender == current.gender).unwrap_or(&dialect.voices[0]);
        }
        let lang = if dialect.language == "ar" { "ar" } else { "en" };
        let (dialect_key, voice_key) = (format!("assistant.dialect_{lang}"), format!("assistant.voice_{lang}"));
        self.save(&[(&dialect_key, json!(dialect.id)), (&voice_key, json!(voice.id))])?;
        Ok(format!("dialect set to {} ({}), voice {}. {}", dialect.label, dialect.label_native, voice.id, self.status_line()))
    }

    fn set_voice(&self, a: &Value) -> Result<String, String> {
        self.locked()?;
        let language = if arg_str(a, "language").starts_with("en") { "en" } else { "ar" };
        let identity = self.identity();
        let speech = identity.speech(language);
        let dialect = speech.dialect;
        let mut voice_id = arg_str(a, "voice").trim().to_string();
        let gender = normalize_gender(&arg_str(a, "gender"));
        let option: &VoiceOption = if !voice_id.is_empty() && voice_id != "next" {
            if !voice_id.contains('.') {
                voice_id = format!("{}.{voice_id}", dialect.id);
            }
            dialect.voices.iter().find(|v| v.id == voice_id).ok_or_else(|| {
                let choices: Vec<&str> = dialect.voices.iter().map(|v| v.id.as_str()).collect();
                format!("{} is not a {} voice. Options: {}", repr(&voice_id), dialect.label, choices.join(", "))
            })?
        } else {
            let pool: Vec<&VoiceOption> = dialect.voices.iter().filter(|v| gender.is_none_or(|g| v.gender == g)).collect();
            if pool.is_empty() {
                return Err(format!("no {} voice in {}", gender.unwrap_or(""), dialect.label));
            }
            let position = pool.iter().position(|v| v.id == speech.voice.id);
            match a["index"].as_u64().map(|i| i as usize).filter(|i| (1..=pool.len()).contains(i)) {
                Some(index) => pool[index - 1],
                // Rotate to the next voice (within the requested gender, if any).
                None if voice_id == "next" || gender.is_none() || position.is_some() => {
                    pool[position.map_or(0, |p| (p + 1) % pool.len())]
                }
                None => pool[0],
            }
        };
        let voice_key = format!("assistant.voice_{language}");
        let mut changes = vec![(voice_key.as_str(), json!(option.id))];
        let persona = self.load()["assistant"]["persona"].as_str().unwrap_or("").to_string();
        if !persona.is_empty() && ["dalou3a", "natural"].contains(&get_persona(&persona, "natural").id.as_str()) {
            // Gender-linked personas follow the voice unless the user pinned another one.
            changes.push(("assistant.persona", json!("")));
        }
        self.save(&changes)?;
        Ok(format!("voice set to {} ({}). {}", option.id, option.gender, self.status_line()))
    }

    fn set_persona(&self, a: &Value) -> Result<String, String> {
        self.locked()?;
        let raw = arg_str(a, "persona").trim().to_string();
        let key = if matches!(raw.as_str(), "" | "default" | "auto") {
            String::new()
        } else {
            find_persona(&raw).map(|p| p.id.clone()).ok_or_else(|| {
                format!("unknown persona {}. Options: {}", repr(&raw), personas().keys().cloned().collect::<Vec<_>>().join(", "))
            })?
        };
        self.save(&[("assistant.persona", json!(key))])?;
        Ok(format!("persona updated. {}", self.status_line()))
    }

    fn set_user_name(&self, a: &Value) -> Result<String, String> {
        let name = clean(&arg_str(a, "name"), 60);
        let (name_ar, name_en) = (clean(&arg_str(a, "name_ar"), 60), clean(&arg_str(a, "name_en"), 60));
        let lang = arg_str(a, "language").trim().to_lowercase();
        if name.is_empty() && name_ar.is_empty() && name_en.is_empty() {
            return Err("name is required".into());
        }
        let mut changes: Vec<(&str, String)> = Vec::new();
        if !name_ar.is_empty() || !name_en.is_empty() {
            if !name_ar.is_empty() {
                changes.push(("user.name_ar", name_ar));
            }
            if !name_en.is_empty() {
                changes.push(("user.name_en", name_en));
            }
        } else {
            match lang.as_str() {
                "ar" => changes.push(("user.name_ar", name.clone())),
                "en" => changes.push(("user.name_en", name.clone())),
                "both" => changes.extend([("user.name_ar", String::new()), ("user.name_en", String::new()), ("user.display_name", name.clone())]),
                _ => {
                    let arabic = name.chars().any(|c| ('\u{600}'..='\u{6ff}').contains(&c));
                    changes.push((if arabic { "user.name_ar" } else { "user.name_en" }, name.clone()));
                }
            }
        }
        let profile = self.load();
        let current = |key: &str, field: &str| {
            changes.iter().find(|(k, _)| *k == key).map(|(_, v)| v.clone()).unwrap_or_else(|| profile["user"][field].as_str().unwrap_or("").to_string())
        };
        let (eff_ar, eff_en) = (current("user.name_ar", "name_ar"), current("user.name_en", "name_en"));
        if !changes.iter().any(|(k, _)| *k == "user.display_name") {
            let display = [eff_ar, eff_en, name].into_iter().find(|n| !n.is_empty()).unwrap_or_default();
            changes.push(("user.display_name", display));
        }
        let values: Vec<(&str, Value)> = changes.iter().map(|(k, v)| (*k, json!(v))).collect();
        let saved = self.save(&values)?;
        let field = |key: &str| saved["user"][key].as_str().unwrap_or("").to_string();
        let (ar, en, display) = (field("name_ar"), field("name_en"), field("display_name"));
        let first = |names: [&String; 3]| names.into_iter().find(|n| !n.is_empty()).cloned().unwrap_or_default();
        let (for_ar, for_en) = (first([&ar, &en, &display]), first([&en, &ar, &display]));
        if for_ar == for_en {
            return Ok(format!("I'll call the user {} from now on (in both Arabic and English).", repr(&for_ar)));
        }
        Ok(format!("I'll call the user {} in Arabic and {} in English from now on.", repr(&for_ar), repr(&for_en)))
    }

    fn set_user_gender(&self, a: &Value) -> Result<String, String> {
        let gender = normalize_gender(&arg_str(a, "gender")).ok_or("gender must be male or female")?;
        self.save(&[("user.gender", json!(gender))])?;
        Ok(format!("user gender set to {gender}; Arabic replies now address the user accordingly."))
    }

    fn set_language(&self, a: &Value) -> Result<String, String> {
        let mut changes = Vec::new();
        for (arg, key) in [("reply", "assistant.reply_language"), ("speech", "user.speech_language")] {
            let value = arg_str(a, arg).trim().to_lowercase();
            if value.is_empty() {
                continue;
            }
            if !LANGUAGE_CHOICES.contains(&value.as_str()) {
                return Err(format!("{arg} must be one of {}", LANGUAGE_CHOICES.join(", ")));
            }
            changes.push((key, json!(value)));
        }
        if changes.is_empty() {
            return Err("give reply and/or speech".into());
        }
        self.save(&changes)?;
        let identity = self.identity();
        let rule = match fixed_reply_rule(&identity.reply_language) {
            "" => "Reply in the language the user uses.",
            rule => rule,
        };
        Ok(format!("reply language: {}, listening for: {}. {rule}", identity.reply_language, identity.speech_language))
    }

    fn set_assistant_name(&self, a: &Value) -> Result<String, String> {
        self.locked()?;
        let name = clean(&arg_str(a, "name"), 40);
        if name.is_empty() {
            return Err("name is required".into());
        }
        self.save(&[("assistant.name", json!(name))])?;
        Ok(format!("assistant name set to {} (the wake word stays the same).", repr(&name)))
    }
}

type Action = fn(&Profile, &Value) -> Result<String, String>;

fn tool(profile: &Profile, name: &str, description: &str, parameters: Value, risk: Risk, action: Action) -> Tool {
    let profile = profile.clone();
    Tool::new(name, description, parameters, risk, move |a| {
        let profile = profile.clone();
        async move { action(&profile, &a) }
    })
    .tags(&["voice"])
}

pub fn register(registry: &mut Registry, settings: &Settings, data: &Path) {
    let profile = Profile {
        store: std::sync::Arc::new(ProfileStore::new(data)),
        settings: settings.clone(),
        bus: registry.bus.clone(),
    };
    let dialect_ids: Vec<&String> = dialects().keys().collect();
    let mut persona_ids: Vec<String> = personas().keys().cloned().collect();
    persona_ids.push("default".into());
    registry.add(
        tool(&profile, "set_dialect",
            "Change the dialect Jarvis speaks. Arabic: syrian, lebanese, jordanian, egyptian, saudi, msa. \
             English: en-US (American), en-GB (British). Use when the user says e.g. 'احكي سوري' or 'speak British'.",
            schema(json!({"dialect": {"type": "string", "enum": dialect_ids}}), &["dialect"]),
            Risk::Safe, Profile::set_dialect)
        .with_summary(|a| format!("تغيير اللهجة إلى {}", arg_str(a, "dialect"))),
    );
    registry.add(
        tool(&profile, "set_voice",
            "Change Jarvis's speaking voice within the current dialect. Each dialect has several female voices \
             (f1, f2, f3) and one male voice (m1). Use gender='male' for 'بدي صوت رجال', gender='female' for a \
             woman's voice, voice='next' to rotate ('غيّري الصوت'), or index to pick a numbered voice.",
            json!({"type": "object", "properties": {
                "gender": {"type": "string", "enum": ["female", "male"]},
                "voice": {"type": "string", "description": "f1 | f2 | f3 | m1 | next"},
                "index": {"type": "integer", "minimum": 1},
                "language": {"type": "string", "enum": ["ar", "en"], "default": "ar"},
            }}),
            Risk::Safe, Profile::set_voice)
        .with_summary(|_| "تغيير الصوت".into()),
    );
    registry.add(
        tool(&profile, "set_persona",
            "Change Jarvis's personality: dalou3a (playful & charming), shaqiyya (spoiled, roasting, dares, casual \
             swearing), jaree2a (bold, filthy-mouthed, obedient masochist, English-only swearing), sadiya \
             (cruel sadistic dominatrix, filthy English-only swearing), ghunj (soft, breathy, coquettish & \
             alluring voice), natural (relaxed & friendly), relaxed (sleepy, slow & laid-back), gamer (gaming \
             buddy: hype, roasts & trash talk), jarvis (composed British-style butler), calm (professional), \
             cheerful (energetic), or default (follow the voice).",
            schema(json!({"persona": {"type": "string", "enum": persona_ids}}), &["persona"]),
            Risk::Safe, Profile::set_persona)
        .with_summary(|a| format!("تغيير الشخصية إلى {}", arg_str(a, "persona"))),
    );
    registry.add(
        tool(&profile, "set_user_name",
            "Set the name Jarvis calls the user ('ناديني سارة', 'call me Sam'). Supports separate Arabic and \
             English names via language='ar'|'en' or name_ar/name_en; if only one is set, Jarvis uses it in both \
             languages.",
            json!({"type": "object", "properties": {
                "name": {"type": "string"},
                "language": {"type": "string", "enum": ["ar", "en", "both"]},
                "name_ar": {"type": "string", "description": "Arabic name"},
                "name_en": {"type": "string", "description": "English name"},
            }}),
            Risk::Safe, Profile::set_user_name)
        .with_summary(|a| {
            let name = ["name", "name_ar", "name_en"].iter().map(|k| arg_str(a, k)).find(|n| !n.is_empty()).unwrap_or_default();
            format!("مناداتك باسم {name}")
        }),
    );
    registry.add(
        tool(&profile, "set_user_gender",
            "Set the user's gender so Arabic replies use the right pronouns and verb forms ('أنا بنت' → female, \
             'أنا شب' → male). Only when the user states it.",
            schema(json!({"gender": {"type": "string", "enum": ["female", "male"]}}), &["gender"]),
            Risk::Safe, Profile::set_user_gender)
        .with_summary(|_| "تحديد جنس المستخدم".into()),
    );
    registry.add(
        tool(&profile, "set_language",
            "Choose the language Jarvis answers in (reply: auto = same as the user, ar, en) and the language the \
             user speaks into the microphone (speech). Use for 'رد علي بالإنجليزي فقط', 'always answer in Arabic', \
             'reply in my language'.",
            json!({"type": "object", "properties": {
                "reply": {"type": "string", "enum": ["auto", "ar", "en"]},
                "speech": {"type": "string", "enum": ["auto", "ar", "en"]},
            }}),
            Risk::Safe, Profile::set_language)
        .with_summary(|a| format!("لغة الرد: {}", match arg_str(a, "reply") { r if r.is_empty() => "—".to_string(), r => r })),
    );
    registry.add(
        tool(&profile, "set_assistant_name", "Rename the assistant (how it introduces itself; the wake word stays).",
            schema(json!({"name": {"type": "string"}}), &["name"]),
            Risk::Safe, Profile::set_assistant_name)
        .with_summary(|a| format!("تغيير اسم المساعد إلى {}", arg_str(a, "name"))),
    );
    registry.add(
        tool(&profile, "listening_settings",
            "How Jarvis listens and how loud it speaks. set_follow_up (enabled): after answering a wake word, keep the \
             microphone open a few seconds for a follow-up question without the wake word ('لا تخليني قول جارفيس كل مرة'). \
             set_speaking_volume (percent 0-100): Jarvis's OWN voice only ('وطي صوتك', 'speak louder'); the computer's \
             volume is set_volume. read: what they are now.",
            json!({"type": "object", "properties": {
                "action": {"type": "string", "enum": ["set_follow_up", "set_speaking_volume", "read"]},
                "enabled": {"type": "boolean"},
                "percent": {"type": "integer", "minimum": 0, "maximum": 100},
            }, "required": ["action"]}),
            Risk::Safe, Profile::listening)
        .with_summary(|a| match arg_str(a, "action").as_str() {
            "set_speaking_volume" => format!("صوت جارفيس على {}%", a["percent"]),
            "set_follow_up" => "الاستماع بعد الرد".into(),
            _ => "إعدادات الاستماع".into(),
        }),
    );
    registry.add(tool(&profile, "voice_status", "Report the current dialect, voice, persona and user profile.",
        json!({"type": "object", "properties": {}}), Risk::Read, |p, _| Ok(p.status_line())));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile(dir: &Path) -> Profile {
        Profile { store: std::sync::Arc::new(ProfileStore::new(dir)), settings: Settings::default(), bus: None }
    }

    #[test]
    fn names_voices_and_the_lock() {
        let dir = tempfile::tempdir().unwrap();
        let p = profile(dir.path());
        p.save(&[("assistant.voice_mode", json!("custom"))]).unwrap();
        assert_eq!(p.set_user_name(&json!({"name": "سارة"})).unwrap(), "I'll call the user 'سارة' from now on (in both Arabic and English).");
        assert_eq!(p.set_user_name(&json!({"name_en": "Sara"})).unwrap(), "I'll call the user 'سارة' in Arabic and 'Sara' in English from now on.");
        assert!(p.set_dialect(&json!({"dialect": "syrian"})).unwrap().starts_with("dialect set to"));
        let male = p.set_voice(&json!({"gender": "رجال"})).unwrap();
        assert!(male.contains("(male)"), "{male}");
        assert!(p.set_voice(&json!({"voice": "zz"})).is_err());
        assert!(p.set_language(&json!({"reply": "en"})).unwrap().contains("Reply ONLY in English"));
        p.save(&[("assistant.voice_mode", json!("jarvis"))]).unwrap();
        assert!(p.set_persona(&json!({"persona": "calm"})).unwrap_err().contains("locked"));
        assert_eq!(normalize_gender("بنت"), Some("female"));
    }

    #[test]
    fn listening_settings_are_kept() {
        let dir = tempfile::tempdir().unwrap();
        let p = profile(dir.path());
        assert!(p.listening(&json!({"action": "read"})).unwrap().contains("listening after a reply: on"));
        p.listening(&json!({"action": "set_follow_up", "enabled": false})).unwrap();
        assert_eq!(p.load()["voice"]["follow_up"], false);
        assert!(p.listening(&json!({"action": "set_speaking_volume"})).is_err());
        p.listening(&json!({"action": "set_speaking_volume", "percent": 140})).unwrap();
        assert_eq!(p.load()["voice"]["speaking_volume"], 100);
    }
}
