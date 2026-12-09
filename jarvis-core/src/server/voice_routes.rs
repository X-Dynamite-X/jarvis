//! Voice and profile routes: start/stop the voice loop, push-to-talk, speak a text, the
//! browser microphone (`/api/voice/hear`), devices, and who-speaks-how settings.

use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::{Query, State};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};

use super::{error, AppState, Shared};
use crate::assistant::load_profile;
use crate::voice::identity::{self, dialects, find_dialect, find_voice, personas, RUST_ENGINES};
use crate::voice::pipeline::VoicePipeline;
use crate::voice::stt::wav_bytes_at;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/profile", get(profile).post(set_profile))
        .route("/api/voice/start", post(start))
        .route("/api/voice/stop", post(stop))
        .route("/api/voice/interrupt", post(interrupt))
        .route("/api/voice/speak", post(speak))
        .route("/api/voice/say", post(say))
        .route("/api/voice/hear", post(hear))
        .route("/api/voice/ptt", post(ptt))
        .route("/api/voice/devices", get(devices))
        .route("/api/voice/test", post(test))
        .route("/api/voice/credits", get(credits))
}

fn pipeline(s: &AppState) -> Arc<VoicePipeline> {
    s.runtime.voice()
}

pub fn profile_payload(s: &AppState) -> Value {
    let settings = &s.runtime.settings;
    let stored = load_profile(settings);
    let id = identity::resolve(settings, &stored);
    let eleven: Vec<String> = settings.raw.get("voice").and_then(|v| v.get("elevenlabs_voices")).and_then(|v| v.as_table())
        .map(|t| t.keys().cloned().collect()).unwrap_or_default();
    let has_gemini_key = std::env::var("GEMINI_API_KEY").ok().is_some_and(|k| !k.trim().is_empty());
    let has_eleven_key = std::env::var("ELEVENLABS_API_KEY").ok().is_some_and(|k| !k.trim().is_empty());
    let gemini_live_model = settings
        .raw
        .get("voice")
        .and_then(|v| v.get("gemini_live_model"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|m| !m.is_empty())
        .unwrap_or("gemini-2.5-flash-native-audio-latest")
        .to_string();
    let gemini_model = settings
        .raw
        .get("voice")
        .and_then(|v| v.get("gemini_tts_model"))
        .and_then(|v| v.as_str())
        .filter(|m| !m.trim().is_empty())
        .unwrap_or("gemini-3.8-flash-tts")
        .to_string();
    let piper_model_name = |key: &str| -> String {
        let raw = settings
            .raw
            .get("voice")
            .and_then(|v| v.get(key))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim();
        if raw.is_empty() {
            return String::new();
        }
        std::path::Path::new(raw)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(raw)
            .to_string()
    };
    let piper_ar = piper_model_name("piper_model_ar");
    let piper_en = piper_model_name("piper_model_en");
    json!({
        "profile": stored,
        "effective": {
            "user_name": id.user_name, "user_name_ar": id.user_name_ar, "user_name_en": id.user_name_en,
            "user_gender": id.user_gender, "assistant_name": id.assistant_name, "voice_mode": id.voice_mode,
            "voice_locked": id.voice_mode == "jarvis", "dialect_ar": id.ar.dialect.id, "voice_ar": id.ar.voice.id,
            "dialect_en": id.en.dialect.id, "voice_en": id.en.voice.id,
            "persona": if id.voice_mode == "jarvis" { "jarvis".to_string() } else { stored["assistant"]["persona"].as_str().unwrap_or("").to_string() },
            "persona_effective": id.ar.persona.id, "reply_language": id.reply_language,
            "speech_language": id.speech_language, "tts_engine": id.tts_engine, "voice_fx": "off",
        },
        "voice_modes": ["jarvis", "custom"],
        "tts_engines": RUST_ENGINES,
        "voice_fx_modes": ["off"],
        "gemini_live": {"configured": has_gemini_key, "model": gemini_live_model},
        "gemini_tts": {"configured": has_gemini_key, "model": gemini_model},
        "elevenlabs_configured": has_eleven_key,
        "kokoro": {"installed": false, "model": ""},
        "audar": {"installed": false, "gguf": "", "server_url": "", "ready_voices": [], "ready_count": 0},
        "dialects": dialects().values().map(|d| json!({
            "id": d.id, "language": d.language, "label": d.label, "label_native": d.label_native,
            "voices": d.voices.iter().map(|v| json!({
                "id": v.id,
                "label": v.label,
                "gender": v.gender,
                "source": v.source,
                "style_en": v.style_en,
                "style_ar": v.style_ar,
                "edge_voice": v.edge_voice,
                "gemini_voice": crate::voice::tts::gemini_voice_for(&v.id, &v.gender),
                "elevenlabs_custom": eleven.contains(&v.id),
                "elevenlabs": has_eleven_key || eleven.contains(&v.id),
                "piper_model": if d.language == "ar" { &piper_ar } else { &piper_en },
                "audar": false,
            })).collect::<Vec<_>>(),
        })).collect::<Vec<_>>(),
        "personas": personas().values().map(|p| json!({
            "id": p.id, "label": p.label, "label_native": p.label_native,
            "female_voice_only": p.female_voice_only,
        })).collect::<Vec<_>>(),
    })
}

async fn profile(State(s): Shared) -> Json<Value> {
    Json(profile_payload(&s))
}

#[derive(Deserialize, Default)]
struct ProfileRequest {
    user_name: Option<String>,
    user_name_ar: Option<String>,
    user_name_en: Option<String>,
    user_gender: Option<String>,
    assistant_name: Option<String>,
    dialect_ar: Option<String>,
    dialect_en: Option<String>,
    voice_ar: Option<String>,
    voice_en: Option<String>,
    persona: Option<String>,
    tts_engine: Option<String>,
    voice_fx: Option<String>,
    voice_mode: Option<String>,
    reply_language: Option<String>,
    speech_language: Option<String>,
}

fn clean(text: &str, max: usize) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(max).collect()
}

async fn set_profile(State(s): Shared, Json(req): Json<ProfileRequest>) -> Response {
    let mut changes: Vec<(String, Value)> = vec![];
    let current = identity::resolve(&s.runtime.settings, &load_profile(&s.runtime.settings));
    let mut mode = current.voice_mode.clone();
    if let Some(m) = req.voice_mode.as_deref().map(str::trim).filter(|m| !m.is_empty()) {
        if !["jarvis", "custom"].contains(&m) {
            return error(StatusCode::BAD_REQUEST, "invalid voice_mode: jarvis, custom");
        }
        mode = m.to_string();
        changes.push(("assistant.voice_mode".into(), json!(m)));
    }
    if req.user_name_ar.is_some() || req.user_name_en.is_some() {
        let ar = req.user_name_ar.as_deref().map(|n| clean(n, 60)).unwrap_or(current.user_name_ar.clone());
        let en = req.user_name_en.as_deref().map(|n| clean(n, 60)).unwrap_or(current.user_name_en.clone());
        changes.push(("user.display_name".into(), json!(if ar.is_empty() { &en } else { &ar })));
        changes.push(("user.name_ar".into(), json!(ar)));
        changes.push(("user.name_en".into(), json!(en)));
    } else if let Some(name) = &req.user_name {
        changes.push(("user.display_name".into(), json!(clean(name, 60))));
        changes.push(("user.name_ar".into(), json!("")));
        changes.push(("user.name_en".into(), json!("")));
    }
    if let Some(g) = &req.user_gender {
        if !["male", "female", "unset"].contains(&g.as_str()) {
            return error(StatusCode::BAD_REQUEST, "user_gender: male|female|unset");
        }
        changes.push(("user.gender".into(), json!(g)));
    }
    for (value, key, field) in [(&req.reply_language, "assistant.reply_language", "reply_language"),
                                (&req.speech_language, "user.speech_language", "speech_language")] {
        if let Some(v) = value {
            if !["auto", "ar", "en"].contains(&v.as_str()) {
                return error(StatusCode::BAD_REQUEST, format!("{field}: auto|ar|en"));
            }
            changes.push((key.into(), json!(v)));
        }
    }
    let voice_fields = [&req.assistant_name, &req.dialect_ar, &req.dialect_en, &req.voice_ar, &req.voice_en, &req.persona, &req.tts_engine, &req.voice_fx];
    if mode == "jarvis" {
        if voice_fields.iter().any(|f| f.is_some()) && req.voice_mode.is_none() {
            return error(StatusCode::CONFLICT, "وضع J.A.R.V.I.S. مقفل — بدّل إلى «وضع مخصّص» / J.A.R.V.I.S. mode is locked — switch to Custom");
        }
    } else {
        if let Some(name) = &req.assistant_name {
            changes.push(("assistant.name".into(), json!(clean(name, 40))));
        }
        for (lang, dialect, voice) in [("ar", &req.dialect_ar, &req.voice_ar), ("en", &req.dialect_en, &req.voice_en)] {
            if let Some(d) = dialect {
                let Some(found) = find_dialect(d).filter(|f| f.language == lang) else {
                    return error(StatusCode::BAD_REQUEST, format!("invalid dialect_{lang}"));
                };
                changes.push((format!("assistant.dialect_{lang}"), json!(found.id)));
                if voice.is_none() {
                    changes.push((format!("assistant.voice_{lang}"), json!(found.voices[0].id)));
                }
            }
            if let Some(v) = voice {
                let Some(option) = find_voice(v) else { return error(StatusCode::BAD_REQUEST, format!("invalid voice_{lang}")) };
                changes.push((format!("assistant.voice_{lang}"), json!(option.id)));
                changes.push((format!("assistant.dialect_{lang}"), json!(option.id.rsplit_once('.').map(|(d, _)| d).unwrap_or(""))));
            }
        }
        if let Some(p) = &req.persona {
            if !p.is_empty() && !personas().contains_key(p) {
                return error(StatusCode::BAD_REQUEST, "invalid persona");
            }
            changes.push(("assistant.persona".into(), json!(p)));
        }
        if let Some(engine) = req.tts_engine.as_deref().map(str::trim) {
            if !RUST_ENGINES.contains(&engine) {
                return error(StatusCode::BAD_REQUEST, format!("tts_engine: {}", RUST_ENGINES.join(", ")));
            }
            changes.push(("assistant.tts_engine".into(), json!(engine)));
        }
        if let Some(fx) = req.voice_fx.as_deref().map(str::trim) {
            if fx != "off" {
                return error(StatusCode::BAD_REQUEST, "voice_fx: off (the effects come in a later phase)");
            }
            changes.push(("assistant.voice_fx".into(), json!(fx)));
        }
    }
    let refs: Vec<(&str, Value)> = changes.iter().map(|(k, v)| (k.as_str(), v.clone())).collect();
    if let Err(e) = s.runtime.profile.update(&refs) {
        return error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string());
    }
    let mut payload = profile_payload(&s);
    payload["ok"] = json!(true);
    Json(payload).into_response()
}

async fn start(State(s): Shared, Query(q): Query<std::collections::HashMap<String, String>>) -> Response {
    let voice = pipeline(&s);
    if voice.active() {
        return Json(json!({"ok": true, "active": true})).into_response();
    }
    let no_wake = q.get("no_wake").is_some_and(|v| v == "1" || v == "true");
    let bus = s.runtime.bus.clone();
    tokio::spawn(async move {
        if let Err(e) = voice.start(no_wake).await {
            bus.publish("voice", json!({"active": false, "loading": false}));
            bus.publish("error", json!({"message": format!("voice: {e}")}));
        }
    });
    Json(json!({"ok": true, "loading": true})).into_response()
}

async fn stop(State(s): Shared) -> Json<Value> {
    pipeline(&s).stop().await;
    Json(json!({"ok": true, "active": false}))
}

async fn interrupt(State(s): Shared) -> Json<Value> {
    let voice = pipeline(&s);
    let stopped = voice.interrupt_speech() || {
        voice.player.stop();
        false
    };
    Json(json!({"ok": true, "interrupted": stopped}))
}

#[derive(Deserialize)]
struct SpeakRequest {
    text: String,
    #[serde(default)]
    language: String,
}

fn language(value: &str) -> Option<String> {
    match value {
        "" | "auto" => None,
        other => Some(other.to_string()),
    }
}

async fn speak(State(s): Shared, Json(req): Json<SpeakRequest>) -> Response {
    let text = req.text.trim().to_string();
    if text.is_empty() {
        return error(StatusCode::BAD_REQUEST, "empty speech text");
    }
    let voice = pipeline(&s);
    if voice.active() {
        // The voice loop already speaks its replies; do not overlap it.
        tracing::info!("speak skipped: the voice loop is running");
        return Json(json!({"ok": true, "chars": text.chars().count(), "skipped": "voice_pipeline_active"})).into_response();
    }
    let bus = s.runtime.bus.clone();
    let chars = text.chars().count();
    tokio::spawn(async move {
        bus.publish("tts", json!({"state": "generating"}));
        bus.set_state("speaking");
        voice.say(&text, language(&req.language).as_deref()).await;
        bus.set_state("idle");
        bus.publish("tts", json!({"state": "done"}));
    });
    Json(json!({"ok": true, "chars": chars})).into_response()
}

async fn say(State(s): Shared, Json(req): Json<SpeakRequest>) -> Response {
    let voice = pipeline(&s);
    let id = identity::resolve(&s.runtime.settings, &load_profile(&s.runtime.settings));
    match voice.tts.synthesize(&req.text, language(&req.language).as_deref(), &id, "").await {
        Ok(clip) => ([(header::CONTENT_TYPE, "audio/wav")], wav_bytes_at(&clip.samples, clip.rate)).into_response(),
        Err(e) => error(StatusCode::BAD_GATEWAY, e.to_string()),
    }
}

async fn hear(State(s): Shared, Query(q): Query<std::collections::HashMap<String, String>>, body: Bytes) -> Response {
    if body.len() < 3200 || body.len() > 16_000 * 2 * 30 || body.len() % 2 == 1 {
        return error(StatusCode::BAD_REQUEST, "send 0.1–30 s of 16 kHz 16-bit mono PCM");
    }
    let audio: Vec<i16> = body.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect();
    let voice = pipeline(&s);
    let lang = q.get("language").and_then(|l| language(l));
    match voice.stt.transcribe(audio, lang, String::new()).await {
        Ok((text, found)) => Json(json!({"text": text.trim(), "language": found.unwrap_or_default()})).into_response(),
        Err(e) => error(StatusCode::BAD_GATEWAY, e.to_string()),
    }
}

async fn ptt(State(s): Shared) -> Json<Value> {
    let voice = pipeline(&s);
    if voice.active() {
        return Json(json!({"ok": true, "active": true, "detail": "voice loop already listening"}));
    }
    let bus = s.runtime.bus.clone();
    tokio::spawn(async move {
        if let Err(e) = voice.start(true).await {
            bus.publish("error", json!({"message": format!("ptt failed: {e}")}));
            return;
        }
        // One turn, then stop: wait for the loop to come back to idle after a reply.
        let mut rx = bus.subscribe();
        let mut heard = false;
        while let Ok(Ok(event)) = tokio::time::timeout(std::time::Duration::from_secs(120), rx.recv()).await {
            if event["type"] == "state" {
                match event["state"].as_str() {
                    Some("thinking") | Some("speaking") => heard = true,
                    Some("idle") if heard => break,
                    _ => {}
                }
            }
        }
        voice.stop().await;
    });
    Json(json!({"ok": true}))
}

async fn devices() -> Json<Value> {
    Json(crate::voice::audio::list_devices().await)
}

#[derive(Deserialize)]
struct TestRequest {
    #[serde(default)]
    language: String,
    #[serde(default)]
    text: String,
    #[serde(default)]
    tts_engine: String,
    #[serde(default)]
    dialect: String,
    #[serde(default)]
    voice: String,
    #[serde(default)]
    persona: Option<String>,
}

fn dialect_test_phrase(dialect_id: &str, persona_id: &str, assistant_name: &str, dialect_native: &str) -> String {
    match (dialect_id, persona_id) {
        ("syrian", "jaree2a") => format!("أهلين يا عمري، أنا {assistant_name}... قرّب شوي، هيك صوتي بالشامي لمّا كون جريئة ودافية بنفس الوقت، شو جاي على بالك هلأ؟"),
        ("lebanese", "jaree2a") => format!("أهلين حبيبي، أنا {assistant_name}... هيك صوتي باللبناني، جريئة وناعمة وما بخاف قول شو ببالي."),
        ("jordanian", "jaree2a") => format!("أهلين يا روحي، أنا {assistant_name}... هيك صوتي بالأردني، دافية وجريئة بس لإلك، شو حابب نعمل هسّا؟"),
        ("egyptian", "jaree2a") => format!("أهلاً يا قمر، أنا {assistant_name}... ده صوتي بالمصري، جريئة وناعمة على الآخر عشانك."),
        ("saudi", "jaree2a") => format!("يا هلا يا قلبي، أنا {assistant_name}... كذا صوتي بالنجدي، دافية وجريئة لما أسولف معك الحين."),
        (_, "jaree2a") => format!("أهلاً بك، أنا {assistant_name}... هذا صوتي الدافئ والجريء باللهجة {dialect_native}."),

        ("syrian", "shaqiyya") => format!("أهلين! أنا {assistant_name}، وهيك صوتي بالشامي لمّا كون شقية ومشاكسة، لا تعمل حالك بريء هلأ!"),
        ("lebanese", "shaqiyya") => format!("ولووو، أنا {assistant_name}! هيك صوتي باللبناني، شقية ولساني طويل شوي، شو ناوي تعمل هلّق؟"),
        ("jordanian", "shaqiyya") => format!("أهلين! أنا {assistant_name}، وهيك صوتي بالأردني لمّا كون شقية، بتراهن نخلص شغلنا بسرعة هسّا؟"),
        ("egyptian", "shaqiyya") => format!("إيه يا سيدي، أنا {assistant_name}! ده صوتي بالمصري، شقية ولساني فالت شوية بس دمي خفيف!"),
        ("saudi", "shaqiyya") => format!("هلا والله! أنا {assistant_name}، كذا صوتي بالنجدي وأنا شقية، لا تتأخر عليّ الحين!"),
        (_, "shaqiyya") => format!("أهلاً! أنا {assistant_name}، وهذا صوتي باللهجة {dialect_native} بأسلوب شقي ومشاكس."),

        ("syrian", "dalou3a") => format!("أهلين يا قلبي، أنا {assistant_name}. هيك صوتي بالشامي الناعم، شو حابب نعمل هلأ؟"),
        ("lebanese", "dalou3a") => format!("أهلين حبيبي، أنا {assistant_name}. هيك صوتي باللبناني، كيف بقدر دلّلك وساعدك هلّق؟"),
        ("jordanian", "dalou3a") => format!("أهلين يا عمري، أنا {assistant_name}. هيك صوتي بالأردني، شو بدك نعمل هسّا؟"),
        ("egyptian", "dalou3a") => format!("أهلاً يا قمر، أنا {assistant_name}. ده صوتي بالمصري، تحب نبدأ بإيه دلوقتي؟"),
        ("saudi", "dalou3a") => format!("يا هلا يا قلبي، أنا {assistant_name}. هذا صوتي بالنجدي، وش ودك نسوّي الحين؟"),
        (_, "dalou3a") => format!("أهلاً عزيزي، أنا {assistant_name}. هذا صوتي اللطيف باللهجة {dialect_native}."),

        ("syrian", "cheerful") => format!("أهلين وسهلين! أنا {assistant_name}، ومتحمسة كتير نشتغل سوا اليوم بالشامي!"),
        ("lebanese", "cheerful") => format!("يا مية هلا! أنا {assistant_name}، كتير مبسوطة نبلّش سوا باللبناني!"),
        ("jordanian", "cheerful") => format!("هلا والله! أنا {assistant_name}، متحمسة ننجز أشياء رهيبة مع بعض هسّا!"),
        ("egyptian", "cheerful") => format!("أهلاً أهلاً! أنا {assistant_name}، يوم جميل وإن شاء الله نعمل شغل جامد دلوقتي!"),
        ("saudi", "cheerful") => format!("يا هلا والله! أنا {assistant_name}، متحمسة نبدأ الحين وننجز كل شي بأفضل شكل!"),
        (_, "cheerful") => format!("أهلاً بك! أنا {assistant_name}، سعيدة ومتحمسة جداً للعمل معك باللهجة {dialect_native}!"),

        (_, "calm") => format!("مرحباً، أنا {assistant_name}. هذا صوتي الهادئ والمهني باللهجة {dialect_native}، تحت أمرك في أي وقت."),
        (_, "jarvis") => format!("مرحباً سيدي، أنا {assistant_name}. الأنظمة جاهزة، وهذا صوتي الرسمي باللهجة {dialect_native}."),

        ("syrian", _) => format!("أهلين، أنا {assistant_name}. هيك صوتي بالشامي، شو حابب نعمل هلأ؟"),
        ("lebanese", _) => format!("أهلين، أنا {assistant_name}. هيك صوتي باللبناني، كيف بقدر ساعدك هلّق؟"),
        ("jordanian", _) => format!("أهلين، أنا {assistant_name}. هيك صوتي بالأردني، شو بدك نعمل هسّا؟"),
        ("egyptian", _) => format!("أهلاً بيك، أنا {assistant_name}. ده صوتي بالمصري، تحب نبدأ بإيه دلوقتي؟"),
        ("saudi", _) => format!("يا هلا، أنا {assistant_name}. هذا صوتي بالنجدي، وش ودك نسوّي الحين؟"),
        _ => format!("مرحباً، أنا {assistant_name}. هذا صوتي باللهجة {dialect_native}."),
    }
}

fn english_test_phrase(persona_id: &str, assistant_name: &str, dialect_label: &str) -> String {
    match persona_id {
        "jaree2a" => format!("Hey there, I'm {assistant_name}... come closer, this is my bold, warm, and alluring {dialect_label} voice. What are we getting into?"),
        "shaqiyya" => format!("Oh look who's testing my voice! I'm {assistant_name}, and yes, I sound this playful in {dialect_label}."),
        "dalou3a" => format!("Hey sweetie, I'm {assistant_name}. Here's my warm, charming {dialect_label} voice — what can I do for you?"),
        "cheerful" => format!("Hi there! I'm {assistant_name}, super excited to help you out with my {dialect_label} voice!"),
        "calm" => format!("Hello, I'm {assistant_name}. This is my calm, composed {dialect_label} voice, ready whenever you are."),
        "jarvis" => format!("Good day, sir. I am {assistant_name}. Systems are nominal, speaking in {dialect_label}."),
        _ => format!("Hello, I'm {assistant_name}. This is my {dialect_label} voice."),
    }
}

async fn test(State(s): Shared, Json(req): Json<TestRequest>) -> Response {
    let lang = if req.language.starts_with("en") { "en" } else { "ar" };
    let mut preview = load_profile(&s.runtime.settings);
    let base_id = identity::resolve(&s.runtime.settings, &preview);
    if base_id.voice_mode != "jarvis" {
        if !preview["assistant"].is_object() {
            preview["assistant"] = json!({});
        }
        let assistant = preview["assistant"].as_object_mut().unwrap();
        let engine = req.tts_engine.trim();
        if !engine.is_empty() && RUST_ENGINES.contains(&engine) {
            assistant.insert("tts_engine".into(), json!(engine));
        }
        let dialect = req.dialect.trim();
        if !dialect.is_empty() {
            if let Some(found) = find_dialect(dialect).filter(|f| f.language == lang) {
                assistant.insert(format!("dialect_{lang}"), json!(found.id));
                assistant.insert(format!("voice_{lang}"), json!(found.voices[0].id));
            }
        }
        let voice_override = req.voice.trim();
        if !voice_override.is_empty() {
            if let Some(option) = find_voice(voice_override) {
                if let Some((d_id, _)) = option.id.rsplit_once('.') {
                    if find_dialect(d_id).is_some_and(|d| d.language == lang) {
                        assistant.insert(format!("dialect_{lang}"), json!(d_id));
                        assistant.insert(format!("voice_{lang}"), json!(option.id));
                    }
                }
            }
        }
        if let Some(p) = req.persona.as_deref().map(str::trim) {
            if p.is_empty() || personas().contains_key(p) {
                assistant.insert("persona".into(), json!(p));
            }
        }
    }
    let id = identity::resolve(&s.runtime.settings, &preview);
    let speech = id.speech(lang);
    let text = if req.text.trim().is_empty() {
        if lang == "ar" {
            dialect_test_phrase(&speech.dialect.id, &speech.persona.id, &id.assistant_name, &speech.dialect.label_native)
        } else {
            english_test_phrase(&speech.persona.id, &id.assistant_name, &speech.dialect.label)
        }
    } else {
        req.text.trim().to_string()
    };
    let voice = pipeline(&s);
    let started = std::time::Instant::now();
    match voice.tts.synthesize(&text, Some(lang), &id, "").await {
        Ok(clip) => {
            let seconds = clip.samples.len() as f64 / clip.rate as f64;
            let _ = voice.player.play(&clip.samples, clip.rate).await;
            Json(json!({"ok": true, "text": text, "requested_engine": id.tts_engine, "engine": clip.engine,
                        "voice": speech.voice.id, "engine_voice": clip.voice, "rate": clip.rate,
                        "seconds": (seconds * 100.0).round() / 100.0,
                        "synth_seconds": (started.elapsed().as_secs_f64() * 100.0).round() / 100.0})).into_response()
        }
        Err(e) => error(StatusCode::BAD_GATEWAY, e.to_string()),
    }
}

async fn credits(State(s): Shared) -> Json<Value> {
    let id = identity::resolve(&s.runtime.settings, &load_profile(&s.runtime.settings));
    if id.tts_engine != "elevenlabs" {
        return Json(json!({"ok": false, "in_use": false, "error": "ElevenLabs is not the voice engine"}));
    }
    let Ok(key) = std::env::var("ELEVENLABS_API_KEY").map(|k| k.trim().to_string()) else {
        return Json(json!({"ok": false, "in_use": true, "error": "ELEVENLABS_API_KEY is not set"}));
    };
    if key.is_empty() {
        return Json(json!({"ok": false, "in_use": true, "error": "ELEVENLABS_API_KEY is not set"}));
    }
    let resp = match reqwest::Client::new()
        .get("https://api.elevenlabs.io/v1/user/subscription")
        .header("xi-api-key", key)
        .timeout(std::time::Duration::from_secs(10))
        .send()
        .await
    {
        Ok(r) => r,
        Err(e) => return Json(json!({"ok": false, "in_use": true, "error": format!("ElevenLabs: {e}")})),
    };
    let status = resp.status().as_u16();
    let body: Value = resp.json().await.unwrap_or_default();
    if status >= 400 {
        let detail = body["detail"]["message"].as_str().unwrap_or("request failed");
        return Json(json!({"ok": false, "in_use": true, "error": format!("HTTP {status}: {detail}")}));
    }
    let count = body["character_count"].as_u64();
    let limit = body["character_limit"].as_u64();
    let remaining = match (count, limit) {
        (Some(c), Some(l)) => Some(l.saturating_sub(c)),
        _ => None,
    };
    Json(json!({
        "ok": true,
        "in_use": true,
        "tier": body["tier"].as_str().unwrap_or(""),
        "character_count": count,
        "character_limit": limit,
        "remaining": remaining,
    }))
}
