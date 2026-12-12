//! Text to speech: Gemini Neural TTS (human Arabic dialects & English), ElevenLabs,
//! Microsoft Edge voices (free fallback), and Piper (offline).
//!
//! Before speaking, Arabic text is fixed for gender agreement, digits become dialect
//! words, and — for voices that cannot read Latin letters (`edge`, `piper`) — Latin
//! words are written in Arabic letters. A failing engine is passed over for the next in
//! `[voice] tts_fallback`, with one warning per session.

use std::collections::{HashMap, HashSet};
use std::io::Cursor;
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

use base64::Engine as _;
use futures::{SinkExt, StreamExt};
use regex::Regex;
use serde_json::json;
use tokio_tungstenite::tungstenite::{client::IntoClientRequest, Message as WsMsg};

use super::audio::{Player, PlayerStream};
use super::edge_token;
use super::grammar;
use super::identity::{Identity, Speech};
use super::speech_text::{arabize_latin, normalize_for_speech};
use crate::config::Settings;
use crate::events::EventBus;

#[derive(Debug, Clone)]
pub struct AudioClip {
    pub samples: Vec<i16>,
    pub rate: u32,
    pub engine: String,
    pub voice: String,
}

/// Metadata for a synthesized clip that was streamed or played directly to `Player`.
#[derive(Debug, Clone)]
pub struct PlayedClip {
    pub engine: String,
    pub voice: String,
    pub rate: u32,
    pub samples: usize,
}

#[derive(Debug, thiserror::Error)]
pub enum TtsError {
    /// Not configured or switched off for this session: try the next engine quietly.
    #[error("{0}")]
    Unavailable(String),
    #[error("{0}")]
    Failed(String),
    /// Synthesis succeeded, but playing the audio locally failed (do not switch TTS engines).
    #[error("audio playback: {0}")]
    Playback(String),
}

fn re(p: &str) -> Regex {
    Regex::new(p).unwrap()
}

static CODE_BLOCK: LazyLock<Regex> = LazyLock::new(|| re(r"(?s)```.*?```"));
static MD_LINK: LazyLock<Regex> = LazyLock::new(|| re(r"\[([^\]]+)\]\([^)]+\)"));
static URL: LazyLock<Regex> = LazyLock::new(|| re(r"https?://\S+"));
static INLINE_CODE: LazyLock<Regex> = LazyLock::new(|| re(r"`([^`]*)`"));
static MD_TOKENS: LazyLock<Regex> = LazyLock::new(|| re(r"[*_#>~|]+"));
static EMOJI: LazyLock<Regex> = LazyLock::new(|| re("[\u{1f300}-\u{1faff}\u{2600}-\u{27bf}\u{1f1e6}-\u{1f1ff}]+"));
static SPACE: LazyLock<Regex> = LazyLock::new(|| re(r"\s+"));
static ELLIPSIS_MID: LazyLock<fancy_regex::Regex> = LazyLock::new(|| fancy_regex::Regex::new(r"\s*(?:\.{2,}|…)+\s*(?=\S)").unwrap());
static ELLIPSIS_END: LazyLock<Regex> = LazyLock::new(|| re(r"\s*(?:\.{2,}|…)+\s*$"));
static TAG: LazyLock<Regex> = LazyLock::new(|| re(r"\[[a-zA-Z][a-zA-Z ]{0,30}\]"));

fn has_arabic(text: &str) -> bool {
    text.chars().any(|c| ('\u{600}'..='\u{6ff}').contains(&c))
}

/// Markdown, code, links and emoji out, so the voice reads prose.
pub fn clean_for_speech(text: &str) -> String {
    let arabic = has_arabic(text);
    let text = CODE_BLOCK.replace_all(text, if arabic { " الكود موجود على الشاشة. " } else { " code omitted. " });
    let text = MD_LINK.replace_all(&text, "$1");
    let text = URL.replace_all(&text, "");
    let text = INLINE_CODE.replace_all(&text, "$1");
    let text = MD_TOKENS.replace_all(&text, " ");
    let text = EMOJI.replace_all(&text, "");
    let text = text.replace('•', " ").replace('→', if arabic { " إلى " } else { " to " });
    let text = ELLIPSIS_MID.replace_all(&text, if has_arabic(&text) { "، " } else { ", " }).to_string();
    let text = ELLIPSIS_END.replace_all(&text, ".");
    SPACE.replace_all(&text, " ").trim().to_string()
}

pub fn strip_audio_tags(text: &str) -> String {
    SPACE.replace_all(&TAG.replace_all(text, " "), " ").trim().to_string()
}

pub fn guess_language(text: &str, hint: Option<&str>) -> String {
    if let Some(h) = hint.filter(|h| !h.is_empty()) {
        return if h.to_lowercase().starts_with("ar") { "ar".into() } else { "en".into() };
    }
    let arabic = text.chars().filter(|c| ('\u{600}'..='\u{6ff}').contains(c)).count();
    if arabic as f64 > (text.chars().count() as f64 * 0.2).max(2.0) { "ar".into() } else { "en".into() }
}

/// Complete sentences out of a growing buffer (the rest stays for later).
pub fn extract_sentences(buffer: &str, min_chars: usize) -> (Vec<String>, String) {
    let mut parts: Vec<String> = vec![];
    let mut current = String::new();
    let chars: Vec<char> = buffer.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        current.push(c);
        let ends = ".!?؟…:;".contains(c) && chars.get(i + 1).is_some_and(|n| n.is_whitespace());
        if c == '\n' || ends {
            parts.push(std::mem::take(&mut current));
            while chars.get(i + 1).is_some_and(|n| n.is_whitespace()) {
                i += 1;
            }
        }
        i += 1;
    }
    let mut merged: Vec<String> = vec![];
    for part in parts {
        let part = part.trim().to_string();
        if part.is_empty() {
            continue;
        }
        match merged.last_mut() {
            Some(last) if last.chars().count() < min_chars => *last = format!("{last} {part}"),
            _ => merged.push(part),
        }
    }
    (merged, current)
}

fn decode_mp3(data: Vec<u8>) -> Result<AudioClip, TtsError> {
    use symphonia::core::{audio::SampleBuffer, codecs::DecoderOptions, formats::FormatOptions, io::MediaSourceStream,
        meta::MetadataOptions, probe::Hint};
    let source = MediaSourceStream::new(Box::new(Cursor::new(data)), Default::default());
    let mut hint = Hint::new();
    hint.with_extension("mp3");
    let probed = symphonia::default::get_probe()
        .format(&hint, source, &FormatOptions::default(), &MetadataOptions::default())
        .map_err(|e| TtsError::Failed(format!("mp3: {e}")))?;
    let mut format = probed.format;
    let track = format.default_track().ok_or_else(|| TtsError::Failed("mp3: no track".into()))?;
    let track_id = track.id;
    let mut decoder = symphonia::default::get_codecs()
        .make(&track.codec_params, &DecoderOptions::default())
        .map_err(|e| TtsError::Failed(format!("mp3: {e}")))?;
    let mut rate = track.codec_params.sample_rate.unwrap_or(24_000);
    let mut samples: Vec<i16> = vec![];
    while let Ok(packet) = format.next_packet() {
        if packet.track_id() != track_id {
            continue;
        }
        let Ok(decoded) = decoder.decode(&packet) else { continue };
        let spec = *decoded.spec();
        rate = spec.rate;
        let channels = spec.channels.count().max(1);
        let mut buf = SampleBuffer::<i16>::new(decoded.capacity() as u64, spec);
        buf.copy_interleaved_ref(decoded);
        samples.extend(buf.samples().chunks(channels).map(|frame| (frame.iter().map(|s| *s as i32).sum::<i32>() / channels as i32) as i16));
    }
    if samples.is_empty() {
        return Err(TtsError::Failed("mp3: no audio".into()));
    }
    Ok(AudioClip {
        samples,
        rate,
        engine: "edge".into(),
        voice: String::new(),
    })
}

fn voice_cfg_str(settings: &Settings, key: &str) -> String {
    settings.raw.get("voice").and_then(|v| v.get(key)).and_then(|v| v.as_str()).unwrap_or("").to_string()
}

fn voice_cfg_opt_f64(settings: &Settings, key: &str) -> Option<f64> {
    settings
        .raw
        .get("voice")
        .and_then(|v| v.get(key))
        .and_then(|v| v.as_float().or_else(|| v.as_integer().map(|i| i as f64)))
}

fn voice_cfg_f64(settings: &Settings, key: &str, default: f64) -> f64 {
    voice_cfg_opt_f64(settings, key).unwrap_or(default)
}

// ------------------------------------------------------------------ edge

pub fn voice_locale(voice: &str) -> String {
    let mut parts = voice.split('-');
    match (parts.next(), parts.next()) {
        (Some(lang), Some(region)) if !lang.is_empty() && !region.is_empty() => format!("{lang}-{region}"),
        _ => "en-US".into(),
    }
}

pub fn build_edge_ssml(text: &str, voice: &str, rate: &str, pitch: &str) -> String {
    let locale = voice_locale(voice);
    format!(
        "<speak version='1.0' xmlns='http://www.w3.org/2001/10/synthesis' xml:lang='{locale}'><voice name='{voice}'>\
         <prosody pitch='{pitch}' rate='{rate}' volume='+0%'>{}</prosody></voice></speak>",
        xml_escape(text)
    )
}

fn xml_escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

fn js_date() -> String {
    chrono::Utc::now().format("%a %b %d %Y %H:%M:%S GMT+0000 (Coordinated Universal Time)").to_string()
}

fn edge_prosody(speech: &Speech, settings: &Settings, language: &str) -> (String, String) {
    let configured_rate = voice_cfg_str(settings, "tts_rate");
    let custom_rate = !configured_rate.is_empty() && configured_rate != "+0%" && configured_rate != "0%";
    let (default_rate, pitch) = match speech.persona.id.as_str() {
        "jaree2a" => ("-6%", "-2Hz"),
        "shaqiyya" => ("+4%", "+3Hz"),
        "dalou3a" => ("+0%", "+3Hz"),
        "ghunj" => ("-8%", "+2Hz"),
        "sadiya" => ("-8%", "-4Hz"),
        "cheerful" => ("+5%", "+3Hz"),
        "calm" => ("-4%", "-2Hz"),
        "jarvis" => (
            if language == "ar" { "-5%" } else { "-4%" },
            if language == "ar" { "-5Hz" } else { "-4Hz" },
        ),
        _ => ("+0%", "+0Hz"),
    };
    let rate = if custom_rate { configured_rate } else { default_rate.to_string() };
    (rate, pitch.to_string())
}

pub async fn edge(text: &str, voice: &str, rate: &str, pitch: &str) -> Result<AudioClip, TtsError> {
    let text = strip_audio_tags(text);
    if text.is_empty() {
        return Err(TtsError::Failed("nothing to say".into()));
    }
    let locale = voice_locale(voice);
    let ssml = build_edge_ssml(&text, voice, rate, pitch);
    let formats = ["audio-24khz-96kbitrate-mono-mp3", "audio-24khz-48kbitrate-mono-mp3"];
    let mut format_idx = 0usize;
    let mut clock_adjusted = false;
    for _attempt in 0..3 {
        let connection = uuid::Uuid::new_v4().simple().to_string();
        let url = format!(
            "wss://speech.platform.bing.com/consumer/speech/synthesize/readaloud/edge/v1?TrustedClientToken={}&ConnectionId={connection}&Sec-MS-GEC={}&Sec-MS-GEC-Version=2-143.0.3650.75",
            edge_token::TRUSTED_CLIENT_TOKEN, edge_token::token_now()
        );
        let mut request = url.into_client_request().map_err(|e| TtsError::Failed(e.to_string()))?;
        let headers = request.headers_mut();
        for (k, v) in [
            ("Pragma", "no-cache".to_string()), ("Cache-Control", "no-cache".to_string()),
            ("Origin", "chrome-extension://jdiccldimpdaibmpdkjnbmckianbfold".to_string()),
            ("User-Agent", "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/143.0.0.0 Safari/537.36 Edg/143.0.0.0".to_string()),
            ("Accept-Language", format!("{locale},en;q=0.8")),
            ("Cookie", format!("muid={};", uuid::Uuid::new_v4().simple().to_string().to_uppercase())),
        ] {
            headers.insert(k, v.parse().map_err(|_| TtsError::Failed("header".into()))?);
        }
        let socket = match tokio::time::timeout(Duration::from_secs(15), tokio_tungstenite::connect_async(request)).await {
            Ok(Ok((socket, _))) => socket,
            Ok(Err(tokio_tungstenite::tungstenite::Error::Http(resp))) if resp.status() == 403 && !clock_adjusted => {
                // Our clock is off: take the service's and try once more.
                if let Some(date) = resp.headers().get("date").and_then(|d| d.to_str().ok()) {
                    if let Ok(server) = chrono::DateTime::parse_from_rfc2822(date) {
                        edge_token::adjust_skew(server.timestamp() as f64);
                        clock_adjusted = true;
                        continue;
                    }
                }
                return Err(TtsError::Failed("edge-tts refused the token (403)".into()));
            }
            Ok(Err(e)) => {
                if format_idx == 0 {
                    format_idx = 1;
                    continue;
                }
                return Err(TtsError::Failed(format!("edge-tts: {e}")));
            }
            Err(_) => return Err(TtsError::Failed("edge-tts: no connection (timeout)".into())),
        };
        let (mut write, mut read) = socket.split();
        let output_format = formats[format_idx];
        let config = format!(
            "X-Timestamp:{}\r\nContent-Type:application/json; charset=utf-8\r\nPath:speech.config\r\n\r\n\
             {{\"context\":{{\"synthesis\":{{\"audio\":{{\"metadataoptions\":{{\"sentenceBoundaryEnabled\":\"true\",\
             \"wordBoundaryEnabled\":\"false\"}},\"outputFormat\":\"{output_format}\"}}}}}}}}\r\n",
            js_date()
        );
        let message = format!(
            "X-RequestId:{}\r\nContent-Type:application/ssml+xml\r\nX-Timestamp:{}Z\r\nPath:ssml\r\n\r\n{ssml}",
            uuid::Uuid::new_v4().simple(), js_date()
        );
        if write.send(WsMsg::Text(config.into())).await.is_err() || write.send(WsMsg::Text(message.into())).await.is_err() {
            if format_idx == 0 {
                format_idx = 1;
                continue;
            }
            return Err(TtsError::Failed("edge-tts: failed sending request".into()));
        }
        let mut mp3: Vec<u8> = vec![];
        loop {
            let next = tokio::time::timeout(Duration::from_secs(20), read.next()).await;
            match next {
                Ok(Some(Ok(WsMsg::Binary(data)))) if data.len() >= 2 => {
                    let header_len = u16::from_be_bytes([data[0], data[1]]) as usize;
                    if data.len() >= header_len + 2 {
                        let header = String::from_utf8_lossy(&data[2..2 + header_len]);
                        if header.contains("Path:audio") {
                            mp3.extend_from_slice(&data[2 + header_len..]);
                        }
                    }
                }
                Ok(Some(Ok(WsMsg::Text(t)))) if t.contains("Path:turn.end") => break,
                Ok(Some(Ok(WsMsg::Close(_)))) | Ok(None) => break,
                Ok(Some(Err(e))) => return Err(TtsError::Failed(format!("edge-tts: {e}"))),
                Err(_) => return Err(TtsError::Failed("edge-tts: no answer (timeout)".into())),
                _ => {}
            }
        }
        if mp3.is_empty() {
            if format_idx == 0 {
                format_idx = 1;
                continue;
            }
            return Err(TtsError::Failed("edge-tts returned no audio (network error?)".into()));
        }
        let voice_name = voice.to_string();
        let mut clip = tokio::task::spawn_blocking(move || decode_mp3(mp3))
            .await
            .map_err(|e| TtsError::Failed(e.to_string()))??;
        clip.engine = "edge".into();
        clip.voice = voice_name;
        return Ok(clip);
    }
    Err(TtsError::Failed("edge-tts refused the token (403)".into()))
}

// ------------------------------------------------------------------ Gemini 2.5 Flash TTS

pub fn gemini_voice_for(voice_id: &str, gender: &str) -> &'static str {
    let suffix = voice_id.rsplit_once('.').map(|(_, s)| s).unwrap_or(voice_id).trim();
    if let Some(spec) = super::identity::GEMINI_VOICES
        .iter()
        .find(|gv| gv.name.eq_ignore_ascii_case(suffix))
    {
        return spec.name;
    }
    match voice_id {
        "syrian.f1" => "Aoede",
        "syrian.f2" => "Leda",
        "syrian.f3" => "Despina",
        "syrian.m1" => "Charon",
        "lebanese.f1" => "Zephyr",
        "lebanese.f2" => "Callirrhoe",
        "lebanese.f3" => "Autonoe",
        "lebanese.m1" => "Puck",
        "jordanian.f1" => "Kore",
        "jordanian.f2" => "Vindemiatrix",
        "jordanian.m1" => "Orus",
        "egyptian.f1" => "Leda",
        "egyptian.f2" => "Aoede",
        "egyptian.f3" => "Zephyr",
        "egyptian.m1" => "Fenrir",
        "saudi.f1" => "Despina",
        "saudi.f2" => "Kore",
        "saudi.m1" => "Algenib",
        "msa.f1" => "Autonoe",
        "msa.f2" => "Callirrhoe",
        "msa.m1" => "Achird",
        "en-US.f1" => "Aoede",
        "en-US.f2" => "Kore",
        "en-US.f3" => "Leda",
        "en-US.m1" => "Puck",
        "en-GB.f1" => "Zephyr",
        "en-GB.f2" => "Despina",
        "en-GB.f3" => "Vindemiatrix",
        "en-GB.m1" => "Charon",
        _ if gender == "male" => "Orus",
        _ => "Kore",
    }
}

pub fn parse_pcm_rate(mime: &str) -> u32 {
    for part in mime.split(';') {
        let trimmed = part.trim();
        if let Some(val) = trimmed.strip_prefix("rate=").or_else(|| trimmed.strip_prefix("RATE=")) {
            if let Ok(rate) = val.trim().parse::<u32>() {
                if (8_000..=96_000).contains(&rate) {
                    return rate;
                }
            }
        }
    }
    24_000
}

/// How the persona's voice sounds, told in words: its own cue, else a built-in one.
pub fn persona_delivery_cue(persona: &super::identity::Persona) -> &str {
    if !persona.voice_cue.trim().is_empty() {
        return persona.voice_cue.trim();
    }
    match persona.id.as_str() {
        "jaree2a" => "bold, confident, sultry, soft-spoken yet playfully teasing, low velvety breathy voice, warm intimate cadence, subtle affectionate pauses and alluring charm",
        "shaqiyya" => "playful, sassy, teasing, energetic and cheeky voice with spirited intonation, light playful exaggeration and quick rhythm",
        "dalou3a" => "sweet, soft, warm, charming and gently playful voice with affectionate melody and light smile",
        "cheerful" => "bright, smiling, upbeat, enthusiastic and energetic voice with warm lively pacing",
        "calm" => "calm, poised, gentle, steady and reassuring voice with measured unhurried pacing",
        "jarvis" => "refined, composed, articulate, dignified and crisp voice with calm executive poise",
        _ => "natural, relaxed, genuine, warm and conversational everyday human voice",
    }
}

/// Each sentence is read on its own request: without this the model picks a slightly
/// different voice and accent every time, and a reply sounds like several people.
const SAME_VOICE: &str = "This is one sentence of a longer reply read sentence by sentence: keep exactly the same voice, pitch, accent and dialect every time, with no change of character.";

pub fn gemini_tts_prompt(speech: &Speech, language: &str, text: &str) -> String {
    let clean = strip_audio_tags(text);
    let delivery = persona_delivery_cue(speech.persona);
    let voice_trait = speech.voice.style_en.trim();
    let trait_clause = if voice_trait.is_empty() {
        String::new()
    } else {
        format!(" with a {voice_trait} vocal timbre")
    };
    if language == "ar" {
        format!(
            "Speak like a real human (never robotic or news-anchor) in authentic {} Arabic{trait_clause}, using a {delivery} ({}). {SAME_VOICE} Read ONLY the exact text below aloud, word for word, without adding, translating, or explaining anything:\n\n{clean}",
            speech.dialect.label, speech.persona.label
        )
    } else {
        format!(
            "Speak like a real human in {}{trait_clause}, using a {delivery} ({}). {SAME_VOICE} Read ONLY the exact text below aloud, word for word, without adding, translating, or explaining anything:\n\n{clean}",
            speech.dialect.label, speech.persona.label
        )
    }
}

const GEMINI_LIVE_DEFAULT_MODEL: &str = "models/gemini-2.5-flash-native-audio-latest";
const GEMINI_LIVE_FALLBACK_MODELS: &[&str] = &[
    "models/gemini-2.5-flash-native-audio-latest",
    "models/gemini-2.5-flash-native-audio-preview-12-2025",
];

/// Ensure a Gemini Live model name carries the required `models/` resource prefix.
pub fn normalize_gemini_live_model(model: &str) -> String {
    let trimmed = model.trim();
    if trimmed.is_empty() {
        GEMINI_LIVE_DEFAULT_MODEL.to_string()
    } else if trimmed.starts_with("models/") {
        trimmed.to_string()
    } else {
        format!("models/{trimmed}")
    }
}

/// Build the initial BidiGenerateContent `setup` frame for Gemini Live audio output.
pub fn build_gemini_live_setup(model: &str, speech: &Speech, language: &str) -> serde_json::Value {
    let voice_name = gemini_voice_for(&speech.voice.id, &speech.voice.gender);
    let delivery = persona_delivery_cue(speech.persona);
    let voice_trait = speech.voice.style_en.trim();
    let trait_clause = if voice_trait.is_empty() {
        String::new()
    } else {
        format!(" with a {voice_trait} vocal timbre")
    };
    let lang_desc = if language == "ar" {
        format!("authentic {} Arabic", speech.dialect.label)
    } else {
        speech.dialect.label.clone()
    };
    let instruction = format!(
        "You are a pure text-to-speech voice reader. Speak like a real human (never robotic or news-anchor) in {lang_desc}{trait_clause}, using a {delivery} ({}). {SAME_VOICE} Speak ONLY the exact text sent by the user aloud word for word without adding, replying, or translating anything.",
        speech.persona.label
    );
    json!({
        "setup": {
            "model": normalize_gemini_live_model(model),
            "generationConfig": {
                "responseModalities": ["AUDIO"],
                // The native-audio models think first; on a short reading they can spend the
                // whole turn thinking in text and end it without saying anything.
                "thinkingConfig": {"thinkingBudget": 0},
                "speechConfig": {
                    "voiceConfig": {
                        "prebuiltVoiceConfig": {
                            "voiceName": voice_name
                        }
                    }
                }
            },
            "systemInstruction": {
                "parts": [{"text": instruction}]
            }
        }
    })
}

/// Extract base64-decoded `inlineData` audio chunks and `turnComplete` flag from a Live API frame.
pub fn extract_live_audio_chunks(msg: &serde_json::Value) -> (Vec<(Vec<u8>, String)>, bool) {
    let turn_complete = msg["serverContent"]["turnComplete"].as_bool().unwrap_or(false);
    let mut chunks = vec![];
    if let Some(parts) = msg["serverContent"]["modelTurn"]["parts"].as_array() {
        for part in parts {
            let Some(b64) = part["inlineData"]["data"].as_str().map(str::trim).filter(|s| !s.is_empty()) else {
                continue;
            };
            if let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(b64.as_bytes()) {
                let mime = part["inlineData"]["mimeType"]
                    .as_str()
                    .unwrap_or("audio/pcm;rate=24000")
                    .to_string();
                chunks.push((bytes, mime));
            }
        }
    }
    (chunks, turn_complete)
}

/// Why the server closed the socket: Live puts quota and argument errors in the reason.
fn closed_because(frame: Option<&tokio_tungstenite::tungstenite::protocol::CloseFrame>, when: &str) -> String {
    match frame.filter(|f| !f.reason.is_empty()) {
        Some(f) => format!("closed {when} ({}): {}", u16::from(f.code), f.reason),
        None => format!("WS closed {when}"),
    }
}

fn parse_ws_json(msg: WsMsg) -> Option<serde_json::Value> {
    match msg {
        WsMsg::Text(t) => serde_json::from_str(&t).ok(),
        WsMsg::Binary(b) => std::str::from_utf8(&b).ok().and_then(|s| serde_json::from_str(s).ok()),
        _ => None,
    }
}

fn sanitize_ws_err(err: impl std::fmt::Display, key: &str) -> String {
    let raw = err.to_string();
    if key.is_empty() {
        raw
    } else {
        raw.replace(key, "[REDACTED]")
    }
}

fn gemini_ws_host(settings: &Settings) -> String {
    settings
        .providers
        .get("gemini")
        .and_then(|p| p.base_url.as_deref())
        .map(str::trim)
        .filter(|u| !u.is_empty())
        .and_then(|u| reqwest::Url::parse(u).ok().or_else(|| reqwest::Url::parse(&format!("https://{u}")).ok()))
        .and_then(|u| u.host_str().map(String::from))
        .unwrap_or_else(|| "generativelanguage.googleapis.com".to_string())
}

/// The Live model that spoke last: tried first, so that a reply keeps one voice.
static LIVE_MODEL: LazyLock<Mutex<Option<String>>> = LazyLock::new(Mutex::default);

fn gemini_live_candidates(settings: &Settings) -> Vec<String> {
    let mut candidates: Vec<String> = LIVE_MODEL.lock().unwrap().iter().cloned().collect();
    let configured = voice_cfg_str(settings, "gemini_live_model");
    if !configured.trim().is_empty() && !candidates.contains(&normalize_gemini_live_model(&configured)) {
        candidates.push(normalize_gemini_live_model(&configured));
    }
    for &fallback in GEMINI_LIVE_FALLBACK_MODELS {
        if !candidates.iter().any(|c| c == fallback) {
            candidates.push(fallback.to_string());
        }
    }
    candidates
}

/// The longest silence between two frames of a Live answer.
const LIVE_IDLE: Duration = Duration::from_secs(15);

/// How long a whole Live answer may take: speech runs at about 0.1 s a character.
fn live_audio_limit(text: &str) -> Duration {
    Duration::from_secs_f64((20.0 + 0.2 * text.chars().count() as f64).min(600.0))
}

#[derive(Clone, Copy)]
enum LiveAudioTarget<'a> {
    Buffer,
    Play(&'a Player),
}

enum LiveAudioOutcome {
    Buffered(AudioClip),
    Played(PlayedClip),
}

/// The Gemini Live server and the API key it takes.
struct LiveServer<'a> {
    host: &'a str,
    key: &'a str,
}

async fn gemini_live_once_inner(
    server: &LiveServer<'_>,
    model: &str,
    speech: &Speech,
    language: &str,
    clean: &str,
    voice_name: &str,
    target: LiveAudioTarget<'_>,
) -> Result<LiveAudioOutcome, TtsError> {
    let LiveServer { host, key } = *server;
    let url = format!(
        "wss://{host}/ws/google.ai.generativelanguage.v1beta.GenerativeService.BidiGenerateContent?key={key}"
    );
    let (socket, _) = match tokio::time::timeout(Duration::from_secs(15), tokio_tungstenite::connect_async(url)).await {
        Ok(Ok(conn)) => conn,
        Ok(Err(tokio_tungstenite::tungstenite::Error::Http(resp))) => {
            let status = resp.status().as_u16();
            if status == 401 || status == 403 {
                return Err(TtsError::Unavailable(format!("Gemini Live rejected API key ({status})")));
            }
            return Err(TtsError::Failed(format!("WS handshake HTTP {status}")));
        }
        Ok(Err(e)) => return Err(TtsError::Failed(sanitize_ws_err(e, key))),
        Err(_) => return Err(TtsError::Failed("WS connect timeout".into())),
    };

    let (mut write, mut read) = socket.split();
    let setup_payload = build_gemini_live_setup(model, speech, language).to_string();
    write
        .send(WsMsg::Text(setup_payload.into()))
        .await
        .map_err(|e| TtsError::Failed(sanitize_ws_err(e, key)))?;

    tokio::time::timeout(Duration::from_secs(15), async {
        while let Some(frame) = read.next().await {
            match frame {
                Ok(WsMsg::Close(frame)) => return Err(TtsError::Failed(closed_because(frame.as_ref(), "before setupComplete"))),
                Ok(WsMsg::Ping(payload)) => {
                    let _ = write.send(WsMsg::Pong(payload)).await;
                }
                Ok(msg @ (WsMsg::Text(_) | WsMsg::Binary(_))) => {
                    if let Some(val) = parse_ws_json(msg) {
                        if let Some(err_msg) = val["error"]["message"].as_str() {
                            return Err(TtsError::Failed(err_msg.to_string()));
                        }
                        if val.get("setupComplete").is_some() {
                            return Ok(());
                        }
                    }
                }
                Ok(_) => {}
                Err(e) => return Err(TtsError::Failed(sanitize_ws_err(e, key))),
            }
        }
        Err(TtsError::Failed("WS ended before setupComplete".into()))
    })
    .await
    .map_err(|_| TtsError::Failed("setupComplete timeout".into()))??;

    let turn_payload = json!({
        "clientContent": {
            "turns": [{"role": "user", "parts": [{"text": clean}]}],
            "turnComplete": true
        }
    })
    .to_string();
    write
        .send(WsMsg::Text(turn_payload.into()))
        .await
        .map_err(|e| TtsError::Failed(sanitize_ws_err(e, key)))?;

    let mut pcm_bytes: Vec<u8> = vec![];
    let mut mime = "audio/pcm;rate=24000".to_string();
    let mut stream: Option<PlayerStream> = None;
    let mut stream_rate = 24_000u32;
    let mut streamed_bytes = 0usize;
    let mut riff_fallback = false;

    // Live speaks in real time: a reply of 30 s takes about 30 s to arrive. So the limit is
    // a silence between frames, plus a ceiling that grows with the text.
    let deadline = tokio::time::Instant::now() + live_audio_limit(clean);
    loop {
        let wait = LIVE_IDLE.min(deadline.saturating_duration_since(tokio::time::Instant::now()));
        let frame = match tokio::time::timeout(wait, read.next()).await {
            Ok(Some(frame)) => frame,
            Ok(None) => break,
            Err(_) if tokio::time::Instant::now() >= deadline => {
                return Err(TtsError::Failed("audio stream longer than its limit".into()));
            }
            Err(_) => return Err(TtsError::Failed(format!("no audio for {} s", LIVE_IDLE.as_secs()))),
        };
        match frame {
            Ok(WsMsg::Close(frame)) if pcm_bytes.is_empty() && streamed_bytes == 0 => {
                return Err(TtsError::Failed(closed_because(frame.as_ref(), "before any audio")));
            }
            Ok(WsMsg::Close(_)) => break,
            Ok(WsMsg::Ping(payload)) => {
                let _ = write.send(WsMsg::Pong(payload)).await;
            }
            Ok(msg @ (WsMsg::Text(_) | WsMsg::Binary(_))) => {
                if let Some(val) = parse_ws_json(msg) {
                    if let Some(err_msg) = val["error"]["message"].as_str() {
                        return Err(TtsError::Failed(err_msg.to_string()));
                    }
                    let (chunks, turn_complete) = extract_live_audio_chunks(&val);
                    for (bytes, chunk_mime) in chunks {
                        if !chunk_mime.is_empty() {
                            mime = chunk_mime;
                        }
                        if bytes.is_empty() {
                            continue;
                        }
                        match target {
                            LiveAudioTarget::Play(player) if !riff_fallback => {
                                if stream.is_none() && streamed_bytes == 0 && bytes.starts_with(b"RIFF") {
                                    riff_fallback = true;
                                    pcm_bytes.extend_from_slice(&bytes);
                                    continue;
                                }
                                if stream.is_none() {
                                    stream_rate = parse_pcm_rate(&mime);
                                    stream = Some(
                                        player
                                            .start_stream(stream_rate)
                                            .map_err(|e| TtsError::Playback(e.to_string()))?,
                                    );
                                }
                                if let Some(active) = stream.as_mut() {
                                    active
                                        .write_pcm_bytes(&bytes)
                                        .await
                                        .map_err(|e| TtsError::Playback(e.to_string()))?;
                                    streamed_bytes += bytes.len();
                                }
                            }
                            _ => pcm_bytes.extend_from_slice(&bytes),
                        }
                    }
                    if turn_complete {
                        break;
                    }
                }
            }
            Ok(_) => {}
            Err(e) => return Err(TtsError::Failed(sanitize_ws_err(e, key))),
        }
    }

    let _ = write.close().await;
    if let Some(active) = stream {
        active
            .finish()
            .await
            .map_err(|e| TtsError::Playback(e.to_string()))?;
        return Ok(LiveAudioOutcome::Played(PlayedClip {
            engine: "gemini_live".into(),
            voice: voice_name.into(),
            rate: stream_rate,
            samples: streamed_bytes / 2,
        }));
    }
    if pcm_bytes.is_empty() {
        return Err(TtsError::Failed("returned no audio".into()));
    }
    let (samples, rate) = decode_gemini_audio(&pcm_bytes, &mime)?;
    let clip = AudioClip {
        samples,
        rate,
        engine: "gemini_live".into(),
        voice: voice_name.into(),
    };
    match target {
        LiveAudioTarget::Buffer => Ok(LiveAudioOutcome::Buffered(clip)),
        LiveAudioTarget::Play(player) => {
            let count = clip.samples.len();
            player
                .play(&clip.samples, clip.rate)
                .await
                .map_err(|e| TtsError::Playback(e.to_string()))?;
            Ok(LiveAudioOutcome::Played(PlayedClip {
                engine: clip.engine,
                voice: clip.voice,
                rate: clip.rate,
                samples: count,
            }))
        }
    }
}

async fn gemini_live_tts_with_target(
    settings: &Settings,
    speech: &Speech,
    language: &str,
    text: &str,
    target: LiveAudioTarget<'_>,
) -> Result<LiveAudioOutcome, TtsError> {
    let key = std::env::var("GEMINI_API_KEY")
        .ok()
        .filter(|k| !k.trim().is_empty())
        .ok_or_else(|| TtsError::Unavailable("GEMINI_API_KEY is not set".into()))?;
    let clean = strip_audio_tags(text);
    if clean.is_empty() {
        return Err(TtsError::Failed("nothing to say".into()));
    }
    let host = gemini_ws_host(settings);
    let candidates = gemini_live_candidates(settings);
    let voice_name = gemini_voice_for(&speech.voice.id, &speech.voice.gender);
    let mut errors: Vec<String> = vec![];
    let server = LiveServer { host: &host, key: &key };
    for model in candidates {
        match gemini_live_once_inner(&server, &model, speech, language, &clean, voice_name, target).await {
            Ok(outcome) => {
                *LIVE_MODEL.lock().unwrap() = Some(model);
                return Ok(outcome);
            }
            Err(e @ (TtsError::Unavailable(_) | TtsError::Playback(_))) => return Err(e),
            Err(TtsError::Failed(reason)) => errors.push(format!("{model}: {reason}")),
        }
    }
    Err(TtsError::Failed(format!("Gemini Live: {}", errors.join("; "))))
}

async fn gemini_live_tts(settings: &Settings, speech: &Speech, language: &str, text: &str) -> Result<AudioClip, TtsError> {
    match gemini_live_tts_with_target(settings, speech, language, text, LiveAudioTarget::Buffer).await? {
        LiveAudioOutcome::Buffered(clip) => Ok(clip),
        LiveAudioOutcome::Played(_) => unreachable!("buffer target only returns buffered clips"),
    }
}

async fn gemini_live_play_tts(
    settings: &Settings,
    speech: &Speech,
    language: &str,
    text: &str,
    player: &Player,
) -> Result<PlayedClip, TtsError> {
    match gemini_live_tts_with_target(settings, speech, language, text, LiveAudioTarget::Play(player)).await? {
        LiveAudioOutcome::Played(played) => Ok(played),
        LiveAudioOutcome::Buffered(_) => unreachable!("play target only returns played clips"),
    }
}

const GEMINI_DEFAULT_TTS_MODEL: &str = "gemini-3.8-flash-tts";
const GEMINI_FALLBACK_TTS_MODELS: &[&str] = &[
    "gemini-3.8-flash-tts",
    "gemini-3.8-flash-lite-tts",
    "gemini-3.1-flash-tts-preview",
];

pub fn decode_gemini_audio(raw: &[u8], mime: &str) -> Result<(Vec<i16>, u32), TtsError> {
    if raw.len() >= 12 && &raw[0..4] == b"RIFF" && &raw[8..12] == b"WAVE" {
        let mut pos = 12usize;
        let mut rate = 24_000u32;
        let mut channels = 1usize;
        let mut data_slice: Option<&[u8]> = None;
        while pos + 8 <= raw.len() {
            let id = &raw[pos..pos + 4];
            let size = u32::from_le_bytes([raw[pos + 4], raw[pos + 5], raw[pos + 6], raw[pos + 7]]) as usize;
            let start = pos + 8;
            let end = start.saturating_add(size).min(raw.len());
            if id == b"fmt " && end - start >= 16 {
                let fmt = &raw[start..end];
                channels = (u16::from_le_bytes([fmt[2], fmt[3]]) as usize).max(1);
                let parsed_rate = u32::from_le_bytes([fmt[4], fmt[5], fmt[6], fmt[7]]);
                if (8_000..=96_000).contains(&parsed_rate) {
                    rate = parsed_rate;
                }
            } else if id == b"data" {
                data_slice = Some(&raw[start..end]);
            }
            let padded = size + (size & 1);
            let Some(next) = start.checked_add(padded) else { break };
            if next <= pos {
                break;
            }
            pos = next;
        }
        let pcm = data_slice.ok_or_else(|| TtsError::Failed("Gemini TTS WAV missing data chunk".into()))?;
        let samples: Vec<i16> = if channels == 1 {
            pcm.chunks_exact(2)
                .map(|b| i16::from_le_bytes([b[0], b[1]]))
                .collect()
        } else {
            pcm.chunks_exact(2 * channels)
                .map(|frame| {
                    let sum: i32 = frame
                        .chunks_exact(2)
                        .map(|b| i16::from_le_bytes([b[0], b[1]]) as i32)
                        .sum();
                    (sum / channels as i32) as i16
                })
                .collect()
        };
        if samples.is_empty() {
            return Err(TtsError::Failed("Gemini TTS returned empty WAV audio".into()));
        }
        return Ok((samples, rate));
    }
    let lower_mime = mime.to_ascii_lowercase();
    if lower_mime.contains("mpeg") || lower_mime.contains("mp3") {
        let clip = decode_mp3(raw.to_vec())?;
        return Ok((clip.samples, clip.rate));
    }
    let rate = parse_pcm_rate(mime);
    let samples: Vec<i16> = raw.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect();
    if samples.is_empty() {
        return Err(TtsError::Failed("Gemini TTS returned empty PCM audio".into()));
    }
    Ok((samples, rate))
}

async fn gemini_tts(settings: &Settings, speech: &Speech, language: &str, text: &str) -> Result<AudioClip, TtsError> {
    let key = std::env::var("GEMINI_API_KEY")
        .ok()
        .filter(|k| !k.trim().is_empty())
        .ok_or_else(|| TtsError::Unavailable("GEMINI_API_KEY is not set".into()))?;
    let clean = strip_audio_tags(text);
    if clean.is_empty() {
        return Err(TtsError::Failed("nothing to say".into()));
    }
    let configured = voice_cfg_str(settings, "gemini_tts_model");
    let configured = configured.trim();
    let mut candidates: Vec<String> = vec![];
    if !configured.is_empty() && configured != "gemini-2.5-flash-preview-tts" {
        candidates.push(configured.to_string());
    } else if configured.is_empty() {
        candidates.push(GEMINI_DEFAULT_TTS_MODEL.to_string());
    }
    for &fallback in GEMINI_FALLBACK_TTS_MODELS {
        if !candidates.iter().any(|c| c == fallback) {
            candidates.push(fallback.to_string());
        }
    }
    let base = settings
        .providers
        .get("gemini")
        .and_then(|p| p.base_url.as_deref())
        .filter(|u| !u.trim().is_empty())
        .unwrap_or("https://generativelanguage.googleapis.com/v1beta")
        .trim_end_matches('/');
    let voice_name = gemini_voice_for(&speech.voice.id, &speech.voice.gender);
    let prompt = gemini_tts_prompt(speech, language, &clean);
    let payload = json!({
        "contents": [{"role": "user", "parts": [{"text": prompt}]}],
        "generationConfig": {
            "responseModalities": ["AUDIO"],
            "speechConfig": {
                "voiceConfig": {
                    "prebuiltVoiceConfig": { "voiceName": voice_name }
                }
            }
        }
    });
    let client = reqwest::Client::new();
    let mut errors: Vec<String> = vec![];
    // Models whose daily quota is used up: when it is all of them, the engine is off for now.
    let mut spent = 0;
    for model in candidates {
        let response = match client
            .post(format!("{base}/models/{model}:generateContent"))
            .header("x-goog-api-key", &key)
            .json(&payload)
            .timeout(Duration::from_secs(20))
            .send()
            .await
        {
            Ok(r) => r,
            Err(e) => {
                errors.push(format!("{model}: {e}"));
                continue;
            }
        };
        let status = response.status().as_u16();
        let body = response.text().await.unwrap_or_default();
        if status == 401 || status == 403 {
            return Err(TtsError::Unavailable(format!("Gemini TTS rejected API key ({status})")));
        }
        if status >= 400 {
            if status == 429 && body.contains("exceeded your current quota") {
                spent += 1;
                errors.push(format!("{model}: daily quota used up"));
            } else {
                errors.push(format!("{model} HTTP {status}: {}", body.chars().take(160).collect::<String>()));
            }
            continue;
        }
        let parsed: serde_json::Value = match serde_json::from_str(&body) {
            Ok(v) => v,
            Err(e) => {
                errors.push(format!("{model} JSON: {e}"));
                continue;
            }
        };
        let Some(part) = parsed["candidates"][0]["content"]["parts"]
            .as_array()
            .and_then(|parts| {
                parts
                    .iter()
                    .find(|p| p["inlineData"]["data"].as_str().is_some_and(|s| !s.is_empty()))
            })
        else {
            errors.push(format!("{model}: returned no audio inlineData"));
            continue;
        };
        let b64 = part["inlineData"]["data"].as_str().unwrap_or("");
        let mime = part["inlineData"]["mimeType"].as_str().unwrap_or("audio/L16;codec=pcm;rate=24000");
        let raw = match base64::engine::general_purpose::STANDARD.decode(b64.as_bytes()) {
            Ok(bytes) => bytes,
            Err(e) => {
                errors.push(format!("{model} base64: {e}"));
                continue;
            }
        };
        match decode_gemini_audio(&raw, mime) {
            Ok((samples, rate)) => {
                return Ok(AudioClip {
                    samples,
                    rate,
                    engine: "gemini".into(),
                    voice: voice_name.into(),
                });
            }
            Err(e) => errors.push(format!("{model}: {e}")),
        }
    }
    if spent > 0 && spent == errors.len() {
        // Retrying on every sentence would only add a second of silence each time.
        return Err(TtsError::Unavailable(format!("Gemini TTS: free daily quota used up ({})", errors.join("; "))));
    }
    Err(TtsError::Failed(format!("Gemini TTS: {}", errors.join("; "))))
}

// ------------------------------------------------------------------ ElevenLabs

const ELEVEN_DEFAULT_FEMALE: &str = "EXAVITQu4vr4xnSDxMaL";
const ELEVEN_DEFAULT_MALE: &str = "onwK4e9ZLuTAKqWW03F9";

pub fn resolve_elevenlabs_voice(settings: &Settings, speech: &Speech) -> String {
    mapped_voice(settings, speech, "elevenlabs").unwrap_or_else(|| {
        if speech.voice.gender == "male" { ELEVEN_DEFAULT_MALE.into() } else { ELEVEN_DEFAULT_FEMALE.into() }
    })
}

/// The `[voice] <engine>_voices` entry for this voice, else one of the same dialect and
/// gender, else of the same language and gender, else `<engine>_default_male|female`.
fn mapped_voice(settings: &Settings, speech: &Speech, engine: &str) -> Option<String> {
    let voices = settings
        .raw
        .get("voice")
        .and_then(|v| v.get(format!("{engine}_voices").as_str()))
        .and_then(|v| v.as_table())
        .cloned()
        .unwrap_or_default();
    let pick = |id: &str| {
        voices
            .get(id)
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from)
    };
    if let Some(exact) = pick(&speech.voice.id) {
        return Some(exact);
    }
    if let Some(same_dialect) = speech
        .dialect
        .voices
        .iter()
        .filter(|v| v.gender == speech.voice.gender)
        .find_map(|v| pick(&v.id))
    {
        return Some(same_dialect);
    }
    for d in super::identity::dialects().values() {
        if d.language == speech.dialect.language {
            if let Some(same_lang) = d
                .voices
                .iter()
                .filter(|v| v.gender == speech.voice.gender)
                .find_map(|v| pick(&v.id))
            {
                return Some(same_lang);
            }
        }
    }
    let gender = if speech.voice.gender == "male" { "male" } else { "female" };
    Some(voice_cfg_str(settings, &format!("{engine}_default_{gender}")).trim().to_string()).filter(|v| !v.is_empty())
}

/// What is asked of ElevenLabs for one sentence: the persona's delivery, the dialect's
/// language, and the earlier sentence for models that cannot act out tags.
fn elevenlabs_request(settings: &Settings, speech: &Speech, text: &str, previous: &str) -> serde_json::Value {
    let model = match voice_cfg_str(settings, "elevenlabs_model") { m if m.is_empty() => "eleven_multilingual_v2".to_string(), m => m };
    let v3 = model.starts_with("eleven_v3");
    // v3 and v4 act out [audio tags]; older models would read them aloud.
    let tags = v3 || model.starts_with("eleven_v4");
    let persona = &speech.persona.voice_settings;
    let explicit_stability = voice_cfg_opt_f64(settings, "elevenlabs_stability");
    let mut stability = explicit_stability.or_else(|| persona.get("stability").copied()).unwrap_or(0.5);
    if v3 {
        if speech.dialect.language == "ar" && explicit_stability.is_none() && stability == 0.0 {
            stability = 0.5;
        }
        stability = [0.0, 0.5, 1.0].into_iter().min_by(|a: &f64, b: &f64| (a - stability).abs().total_cmp(&(b - stability).abs())).unwrap();
    }
    // The persona sets the pace and the voice's closeness to itself unless the config does.
    let persona_or = |key: &str, persona_key: &str, default: f64| {
        voice_cfg_opt_f64(settings, key).or_else(|| persona.get(persona_key).copied()).unwrap_or(default)
    };
    let mut payload = json!({
        "text": if tags { text.to_string() } else { strip_audio_tags(text) },
        "model_id": model,
        "voice_settings": {
            "stability": stability,
            "similarity_boost": persona_or("elevenlabs_similarity", "similarity_boost", 0.8),
            "style": persona.get("style").copied().unwrap_or(voice_cfg_f64(settings, "elevenlabs_style", 0.0)),
            "speed": persona_or("elevenlabs_speed", "speed", 1.0),
            "use_speaker_boost": true,
        },
    });
    // Every model but Multilingual v2 takes the language (and ignores one it lacks).
    if !model.starts_with("eleven_multilingual_v2") && !speech.dialect.elevenlabs_language.is_empty() {
        payload["language_code"] = json!(speech.dialect.elevenlabs_language);
    }
    if !tags && !previous.is_empty() {
        let tail: String = previous.chars().rev().take(300).collect::<Vec<_>>().into_iter().rev().collect();
        payload["previous_text"] = json!(tail);
    }
    payload
}

async fn elevenlabs(settings: &Settings, speech: &Speech, text: &str, previous: &str) -> Result<AudioClip, TtsError> {
    let key = std::env::var("ELEVENLABS_API_KEY").ok().filter(|k| !k.trim().is_empty())
        .ok_or_else(|| TtsError::Unavailable("ELEVENLABS_API_KEY is not set".into()))?;
    let voice_id = resolve_elevenlabs_voice(settings, speech);
    let payload = elevenlabs_request(settings, speech, text, previous);
    let response = reqwest::Client::new()
        .post(format!("https://api.elevenlabs.io/v1/text-to-speech/{voice_id}?output_format=pcm_24000"))
        .header("xi-api-key", key)
        .json(&payload)
        .timeout(Duration::from_secs(30))
        .send()
        .await
        .map_err(|e| TtsError::Failed(format!("ElevenLabs: {e}")))?;
    let status = response.status().as_u16();
    let body = response.bytes().await.map_err(|e| TtsError::Failed(e.to_string()))?;
    if status == 401 {
        return Err(TtsError::Unavailable("ElevenLabs rejected the API key (401)".into()));
    }
    if (status == 402 || status == 429) && String::from_utf8_lossy(&body).to_lowercase().contains("quota") {
        return Err(TtsError::Unavailable("ElevenLabs quota exhausted".into()));
    }
    if status >= 400 {
        return Err(TtsError::Failed(format!("ElevenLabs error {status}: {}", String::from_utf8_lossy(&body).chars().take(200).collect::<String>())));
    }
    let samples: Vec<i16> = body.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect();
    if samples.is_empty() {
        return Err(TtsError::Failed("ElevenLabs returned no audio".into()));
    }
    Ok(AudioClip {
        samples,
        rate: 24_000,
        engine: "elevenlabs".into(),
        voice: voice_id,
    })
}

// ------------------------------------------------------------------ Fish Audio

/// Voices from the public Fish library used when none is set, by dialect family and
/// gender: without a voice Fish picks a new one for every request, so each sentence of a
/// reply would sound like someone else. Plain voices, none cloned from a known person.
const FISH_DEFAULTS: &[(&str, &str, &str)] = &[
    ("levantine", "female", "3a50f48ef3aa4bd4b90746466840bc68"),
    ("egyptian", "female", "5f5a3310ec564e3690c75e38051faeae"),
    ("gulf", "female", "0ef625d613804bfea4c7b760afdc4558"),
    ("msa", "female", "3a50f48ef3aa4bd4b90746466840bc68"),
    ("english", "female", "8099a23a0d534ab3ad939403edca0a52"),
    ("gulf", "male", "e3b13d8bc61a45c19ee4ba2e08fb5208"),
    ("english", "male", "83c11d47f0424d5b8f7312a21d716714"),
];
/// Arabic men elsewhere: the library's Levantine and Egyptian men are mostly celebrities.
const FISH_ARABIC_MALE: &str = "97fc56d653504dbdab60624563726bab";

/// The voice for this speech: yours from `[voice.fish_voices]` or `fish_default_*`, else
/// the persona's for this dialect (a female voice), else the default for the dialect.
fn fish_voice(settings: &Settings, speech: &Speech) -> String {
    if let Some(yours) = mapped_voice(settings, speech, "fish") {
        return yours;
    }
    let family = speech.dialect.family.as_str();
    let gender = if speech.voice.gender == "male" { "male" } else { "female" };
    let persona = &speech.persona.fish_voices;
    if gender == "female" {
        if let Some(voice) = persona.get(&speech.dialect.id).or_else(|| persona.get(family)) {
            return voice.clone();
        }
    }
    FISH_DEFAULTS
        .iter()
        .find(|(f, g, _)| *f == family && *g == gender)
        .map(|(_, _, voice)| voice.to_string())
        .unwrap_or_else(|| if gender == "male" { FISH_ARABIC_MALE.into() } else { FISH_DEFAULTS[0].2.into() })
}

/// What is asked of Fish Audio for one sentence. S2 models act out [bracket] cues, so the
/// persona's tags stay, with its own cue before each sentence; its pace goes in the prosody.
fn fish_request(settings: &Settings, speech: &Speech, text: &str) -> serde_json::Value {
    let speed = voice_cfg_opt_f64(settings, "fish_speed")
        .or_else(|| speech.persona.voice_settings.get("speed").copied())
        .unwrap_or(1.0);
    let cue = speech.persona.fish_cue.trim();
    let text = if cue.is_empty() { text.to_string() } else { format!("{cue} {text}") };
    json!({
        "text": text,
        "reference_id": fish_voice(settings, speech),
        "format": "pcm",
        "sample_rate": 24_000,
        "latency": "balanced",
        "normalize": true,
        "prosody": {"speed": speed},
    })
}

/// The free model is the same as s2.1-pro, under fair use; the paid one is `fish_model`.
fn fish_model(settings: &Settings, tier: &str) -> String {
    if tier == "paid" {
        match voice_cfg_str(settings, "fish_model") { m if m.is_empty() => "s2.1-pro".to_string(), m => m }
    } else {
        "s2.1-pro-free".to_string()
    }
}

async fn fish(settings: &Settings, speech: &Speech, text: &str, tier: &str) -> Result<AudioClip, TtsError> {
    let key = std::env::var("FISH_API_KEY").ok().filter(|k| !k.trim().is_empty())
        .ok_or_else(|| TtsError::Unavailable("FISH_API_KEY is not set".into()))?;
    let model = fish_model(settings, tier);
    let payload = fish_request(settings, speech, text);
    let response = reqwest::Client::new()
        .post("https://api.fish.audio/v1/tts")
        .bearer_auth(key)
        .header("model", &model)
        .json(&payload)
        .timeout(Duration::from_secs(30))
        .send()
        .await
        .map_err(|e| TtsError::Failed(format!("Fish Audio: {e}")))?;
    let status = response.status().as_u16();
    let body = response.bytes().await.map_err(|e| TtsError::Failed(e.to_string()))?;
    if status == 401 || status == 402 {
        let why = if status == 401 { "rejected the API key" } else { "has no credit left" };
        return Err(TtsError::Unavailable(format!("Fish Audio {why} ({status})")));
    }
    if status >= 400 {
        return Err(TtsError::Failed(format!("Fish Audio error {status}: {}", String::from_utf8_lossy(&body).chars().take(200).collect::<String>())));
    }
    let samples: Vec<i16> = body.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect();
    if samples.is_empty() {
        return Err(TtsError::Failed("Fish Audio returned no audio".into()));
    }
    Ok(AudioClip {
        samples,
        rate: 24_000,
        engine: "fish".into(),
        voice: payload["reference_id"].as_str().unwrap_or(&model).to_string(),
    })
}

// ------------------------------------------------------------------ Piper (offline)

async fn piper(settings: &Settings, language: &str, text: &str) -> Result<AudioClip, TtsError> {
    let model = voice_cfg_str(settings, if language == "ar" { "piper_model_ar" } else { "piper_model_en" });
    if model.is_empty() {
        return Err(TtsError::Unavailable(format!("no Piper model for {language} ([voice] piper_model_{language})")));
    }
    let program = crate::tools::exec::which("piper").ok_or_else(|| TtsError::Unavailable("piper is not installed".into()))?;
    let model = crate::tools::paths::expand(&model);
    let rate = std::fs::read_to_string(model.with_extension("onnx.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .and_then(|c| c["audio"]["sample_rate"].as_u64())
        .unwrap_or(22_050) as u32;
    let mut child = tokio::process::Command::new(&program)
        .args(["--model".as_ref(), model.as_os_str(), "--output_raw".as_ref()])
        .env_clear()
        .envs(crate::tools::exec::safe_env(&[]))
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| TtsError::Unavailable(format!("piper: {e}")))?;
    if let Some(mut stdin) = child.stdin.take() {
        use tokio::io::AsyncWriteExt;
        let _ = stdin.write_all(strip_audio_tags(text).as_bytes()).await;
    }
    let out = tokio::time::timeout(Duration::from_secs(60), child.wait_with_output())
        .await
        .map_err(|_| TtsError::Failed("piper: timed out".into()))?
        .map_err(|e| TtsError::Failed(format!("piper: {e}")))?;
    if !out.status.success() {
        return Err(TtsError::Failed(format!("piper: {}", String::from_utf8_lossy(&out.stderr).trim())));
    }
    let samples: Vec<i16> = out.stdout.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect();
    if samples.is_empty() {
        return Err(TtsError::Failed("piper returned no audio".into()));
    }
    let voice_label = model.file_name().and_then(|n| n.to_str()).unwrap_or("piper").to_string();
    Ok(AudioClip {
        samples,
        rate,
        engine: "piper".into(),
        voice: voice_label,
    })
}

// ------------------------------------------------------------------ the engine

pub struct TtsEngine {
    pub settings: Settings,
    bus: Option<EventBus>,
    warned: Mutex<HashSet<String>>,
    disabled: Mutex<HashSet<String>>,
    /// Short phrases ("one sec", "let me check") said ahead of time, by voice and text,
    /// so that one plays at once while a reply is still being thought of.
    phrases: Mutex<HashMap<String, AudioClip>>,
    warming: std::sync::atomic::AtomicBool,
    /// The question being answered is serious: speak it calmly, without playful tags.
    serious: std::sync::atomic::AtomicBool,
    /// Engines that just failed a sentence, until when they rest: the rest of the reply
    /// stays with the engine that took over, instead of switching voices back and forth.
    resting: Mutex<HashMap<String, std::time::Instant>>,
}

/// How long an engine that failed a sentence is passed over.
const REST_AFTER_FAILING: Duration = Duration::from_secs(60);

impl TtsEngine {
    pub fn new(settings: Settings, bus: Option<EventBus>) -> Self {
        Self {
            settings,
            bus,
            warned: Mutex::new(HashSet::new()),
            disabled: Mutex::new(HashSet::new()),
            phrases: Mutex::new(HashMap::new()),
            warming: std::sync::atomic::AtomicBool::new(false),
            serious: std::sync::atomic::AtomicBool::new(false),
            resting: Mutex::new(HashMap::new()),
        }
    }

    /// The engines to try now: those not turned off, without the resting ones while
    /// another is left.
    fn usable(&self, order: &[String]) -> Vec<String> {
        let disabled = self.disabled.lock().unwrap();
        let mut resting = self.resting.lock().unwrap();
        let now = std::time::Instant::now();
        resting.retain(|_, until| *until > now);
        let on: Vec<String> = order.iter().filter(|name| !disabled.contains(*name)).cloned().collect();
        let awake: Vec<String> = on.iter().filter(|name| !resting.contains_key(*name)).cloned().collect();
        if awake.is_empty() { on } else { awake }
    }

    /// Speak the next replies calmly (a serious question) or in the persona's own way.
    pub fn set_serious(&self, serious: bool) {
        self.serious.store(serious, std::sync::atomic::Ordering::Relaxed);
    }

    /// The short phrases of this voice's dialect for `language`.
    pub fn phrases_for(identity: &Identity, language: &str) -> Vec<String> {
        let speech = identity.speech(language);
        speech.dialect.fillers.get(&speech.voice.gender).cloned().unwrap_or_default()
    }

    /// Which voice says a phrase: the engine, its effect, the voice and the persona.
    fn phrase_key(identity: &Identity, language: &str, text: &str) -> String {
        let speech = identity.speech(language);
        format!("{}|{}|{}|{}|{text}", identity.tts_engine, identity.voice_fx, speech.voice.id, speech.persona.id)
    }

    /// Say this voice's short phrases now, in both languages, for later: the ones already
    /// said are skipped. One warm-up at a time.
    pub async fn warm_phrases(&self, identity: &Identity) {
        use std::sync::atomic::Ordering;
        // Said now, a phrase would keep the calm voice of a serious answer.
        if self.serious.load(Ordering::Relaxed) || self.warming.swap(true, Ordering::AcqRel) {
            return;
        }
        for language in ["ar", "en"] {
            for text in Self::phrases_for(identity, language) {
                let key = Self::phrase_key(identity, language, &text);
                if self.phrases.lock().unwrap().contains_key(&key) {
                    continue;
                }
                match self.synthesize(&text, Some(language), identity, "").await {
                    Ok(clip) => {
                        self.phrases.lock().unwrap().insert(key, clip);
                    }
                    Err(e) => {
                        tracing::info!("short phrases not ready: {e}");
                        self.warming.store(false, Ordering::Release);
                        return;
                    }
                }
            }
        }
        self.warming.store(false, Ordering::Release);
    }

    /// A short phrase of this voice, said ahead of time; None until one is ready.
    pub fn ready_phrase(&self, identity: &Identity, language: &str) -> Option<AudioClip> {
        use rand::seq::IndexedRandom;
        let phrases = self.phrases.lock().unwrap();
        let ready: Vec<&AudioClip> = Self::phrases_for(identity, language)
            .iter()
            .filter_map(|text| phrases.get(&Self::phrase_key(identity, language, text)))
            .collect();
        ready.choose(&mut rand::rng()).map(|clip| (*clip).clone())
    }

    pub fn order(&self, identity: &Identity) -> Vec<String> {
        let mut order = vec![identity.tts_engine.clone()];
        let fallbacks = self.settings.raw.get("voice").and_then(|v| v.get("tts_fallback")).and_then(|v| v.as_array()).cloned().unwrap_or_default();
        for name in fallbacks.iter().filter_map(|v| v.as_str()).chain(["edge"]) {
            if super::identity::RUST_ENGINES.contains(&name) && !order.iter().any(|o| o == name) {
                order.push(name.to_string());
            }
        }
        if identity.tts_engine == "gemini" && !order.iter().any(|o| o == "gemini_live") {
            order.insert(1, "gemini_live".to_string());
        }
        order
    }

    /// Grammar agreement and dialect numbers for Arabic speech.
    pub fn prepare(&self, text: &str, language: &str, identity: &Identity) -> String {
        if language != "ar" {
            return text.to_string();
        }
        let (fixed, issues) = grammar::auto_fix(text, &identity.grammar("ar"));
        if !issues.is_empty() {
            if let Some(bus) = &self.bus {
                bus.publish("grammar_mismatch", json!({"text": text, "fixed": fixed, "issues": issues}));
            }
        }
        normalize_for_speech(&fixed, &identity.ar.dialect.family)
    }

    /// Whether Gemini Live is still to be tried after `name` in this order.
    fn live_comes_after(&self, order: &[String], name: &str) -> bool {
        let disabled = self.disabled.lock().unwrap();
        order.iter().skip_while(|o| *o != name).skip(1).any(|o| o == "gemini_live" && !disabled.contains(o))
    }

    fn warn_once(&self, name: &str, message: &str) {
        if self.warned.lock().unwrap().insert(name.to_string()) {
            tracing::warn!("tts {name} unavailable: {message}");
            if let Some(bus) = &self.bus {
                bus.publish("error", json!({"message": format!("tts {name}: {message} — using fallback voice")}));
            }
        }
    }

    /// A whole text as one clip, sentence by sentence with a short pause between them.
    /// None when nothing could be said, or when the voices disagree on the sample rate
    /// (a fallback voice took over half way).
    pub async fn render(&self, text: &str, identity: &Identity) -> Option<AudioClip> {
        const PAUSE_SECONDS: f32 = 0.25;
        let (mut sentences, rest) = extract_sentences(&format!("{}\n", text.trim()), 1);
        sentences.push(rest);
        let mut clips: Vec<AudioClip> = vec![];
        let mut previous = String::new();
        for sentence in sentences.into_iter().filter(|s| !s.trim().is_empty()) {
            clips.push(self.synthesize(&sentence, None, identity, &previous).await.ok()?);
            previous = sentence;
        }
        let first = clips.first()?;
        let rate = first.rate;
        let engine = first.engine.clone();
        let voice = first.voice.clone();
        if clips.iter().any(|c| c.rate != rate) {
            return None;
        }
        let pause = vec![0i16; (rate as f32 * PAUSE_SECONDS) as usize];
        let samples = clips.iter().map(|c| c.samples.as_slice()).collect::<Vec<_>>().join(pause.as_slice());
        Some(AudioClip { samples, rate, engine, voice })
    }

    pub async fn synthesize(&self, text: &str, language: Option<&str>, identity: &Identity, previous: &str) -> Result<AudioClip, TtsError> {
        self.synthesize_with_player(text, language, identity, previous, None).await.map(|outcome| match outcome {
            LiveAudioOutcome::Buffered(clip) => clip,
            LiveAudioOutcome::Played(_) => unreachable!("buffer path never yields played outcome"),
        })
    }

    /// Synthesizes `text` and plays it on `player`, streaming Gemini Live chunks as they arrive.
    pub async fn synthesize_and_play(
        &self,
        text: &str,
        language: Option<&str>,
        identity: &Identity,
        previous: &str,
        player: &Player,
    ) -> Result<PlayedClip, TtsError> {
        match self.synthesize_with_player(text, language, identity, previous, Some(player)).await? {
            LiveAudioOutcome::Played(played) => Ok(played),
            LiveAudioOutcome::Buffered(clip) => {
                let count = clip.samples.len();
                player
                    .play(&clip.samples, clip.rate)
                    .await
                    .map_err(|e| TtsError::Playback(e.to_string()))?;
                Ok(PlayedClip {
                    engine: clip.engine,
                    voice: clip.voice,
                    rate: clip.rate,
                    samples: count,
                })
            }
        }
    }

    async fn synthesize_with_player(
        &self,
        text: &str,
        language: Option<&str>,
        identity: &Identity,
        previous: &str,
        player: Option<&Player>,
    ) -> Result<LiveAudioOutcome, TtsError> {
        let language = guess_language(text, language);
        let mut speech = identity.speech(&language).clone();
        let mut spoken = self.prepare(text, &language, identity);
        if self.serious.load(std::sync::atomic::Ordering::Relaxed) {
            // The calm persona's delivery (steadier, a little slower), and no [giggles].
            speech.persona = super::identity::get_persona("calm", "calm");
            spoken = strip_audio_tags(&spoken);
        }
        let mut errors = vec![];
        let order = self.order(identity);
        for name in self.usable(&order) {
            if self.disabled.lock().unwrap().contains(&name) {
                continue;
            }
            let mut said = spoken.clone();
            if language == "ar" && (name == "edge" || name == "piper") {
                said = arabize_latin(&strip_audio_tags(&said), &speech.dialect.family);
            }
            let result: Result<LiveAudioOutcome, TtsError> = match name.as_str() {
                "gemini_live" => match player {
                    Some(p) => gemini_live_play_tts(&self.settings, &speech, &language, &said, p)
                        .await
                        .map(LiveAudioOutcome::Played),
                    None => gemini_live_tts(&self.settings, &speech, &language, &said)
                        .await
                        .map(LiveAudioOutcome::Buffered),
                },
                "gemini" => gemini_tts(&self.settings, &speech, &language, &said)
                    .await
                    .map(LiveAudioOutcome::Buffered),
                "edge" => {
                    let legacy = voice_cfg_str(&self.settings, if language == "ar" { "tts_voice_ar" } else { "tts_voice_en" });
                    let voice = if legacy.is_empty() { speech.voice.edge_voice.clone() } else { legacy };
                    let (rate, pitch) = edge_prosody(&speech, &self.settings, &language);
                    edge(&said, &voice, &rate, &pitch).await.map(LiveAudioOutcome::Buffered)
                }
                "elevenlabs" => elevenlabs(&self.settings, &speech, &said, previous)
                    .await
                    .map(LiveAudioOutcome::Buffered),
                "fish" => fish(&self.settings, &speech, &said, &identity.fish_tier)
                    .await
                    .map(LiveAudioOutcome::Buffered),
                "piper" => piper(&self.settings, &language, &said)
                    .await
                    .map(LiveAudioOutcome::Buffered),
                other => Err(TtsError::Unavailable(format!("unknown engine {other}"))),
            };
            // Gemini TTS hands over to Gemini Live (same key, its own quota) without a word:
            // a warning is only worth showing when Live cannot speak either.
            let quiet = name == "gemini" && self.live_comes_after(&order, &name);
            match result {
                Ok(LiveAudioOutcome::Buffered(clip)) if identity.voice_fx == "jarvis" => {
                    let samples = super::dsp::jarvis_fx(&clip.samples, clip.rate, &language);
                    return Ok(LiveAudioOutcome::Buffered(AudioClip { samples, ..clip }));
                }
                // Gemini Live played as it streamed: the effect cannot reach it.
                Ok(outcome) => return Ok(outcome),
                Err(e @ TtsError::Playback(_)) => {
                    tracing::warn!("{e}");
                    return Err(e);
                }
                Err(TtsError::Unavailable(reason)) => {
                    if quiet {
                        tracing::info!("tts gemini off, Gemini Live speaks instead: {reason}");
                    } else if name == identity.tts_engine {
                        self.warn_once(&name, &reason);
                    }
                    self.disabled.lock().unwrap().insert(name.clone());
                    errors.push(format!("{name}: {reason}"));
                }
                Err(TtsError::Failed(reason)) => {
                    if quiet {
                        tracing::info!("tts gemini failed, Gemini Live speaks instead: {reason}");
                    } else {
                        self.warn_once(&name, &reason);
                    }
                    self.resting.lock().unwrap().insert(name.clone(), std::time::Instant::now() + REST_AFTER_FAILING);
                    errors.push(format!("{name}: {reason}"));
                }
            }
        }
        Err(TtsError::Failed(format!("no voice could speak: {}", errors.join("; "))))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_helpers() {
        // Jarvis's Python `clean_for_speech` gives the same.
        assert_eq!(clean_for_speech("**مرحبا** [الرابط](http://x) 🙂 ..."), "مرحبا الرابط، .");
        assert_eq!(clean_for_speech("hello... world"), "hello, world");
        assert_eq!(clean_for_speech("wait…"), "wait.");
        assert_eq!(strip_audio_tags("[giggles] hello"), "hello");
        assert_eq!(guess_language("مرحبا كيفك", None), "ar");
        let (done, rest) = extract_sentences("الجملة الأولى طويلة كفاية. والثانية لم تنتهِ", 18);
        assert_eq!(done, vec!["الجملة الأولى طويلة كفاية."]);
        assert_eq!(rest, "والثانية لم تنتهِ");
    }

    #[test]
    fn edge_ssml_uses_voice_locale() {
        assert_eq!(voice_locale("ar-JO-SanaNeural"), "ar-JO");
        assert_eq!(voice_locale("ar-LB-LaylaNeural"), "ar-LB");
        assert_eq!(voice_locale("en-GB-RyanNeural"), "en-GB");
        let ssml = build_edge_ssml("مرحبا", "ar-JO-SanaNeural", "+1%", "+2Hz");
        assert!(ssml.contains("xml:lang='ar-JO'"), "{ssml}");
        assert!(!ssml.contains("xml:lang='en-US'"), "{ssml}");
    }

    #[test]
    fn gemini_voices_and_pcm_rate() {
        assert_eq!(gemini_voice_for("jordanian.Sulafat", "female"), "Sulafat");
        assert_eq!(gemini_voice_for("en-US.Enceladus", "male"), "Enceladus");
        assert_eq!(gemini_voice_for("syrian.Achernar", "female"), "Achernar");
        assert_ne!(gemini_voice_for("syrian.f1", "female"), gemini_voice_for("lebanese.f1", "female"));
        assert_ne!(gemini_voice_for("jordanian.f1", "female"), gemini_voice_for("saudi.f1", "female"));
        assert_eq!(gemini_voice_for("unknown.m1", "male"), "Orus");
        assert_eq!(parse_pcm_rate("audio/L16;codec=pcm;rate=24000"), 24_000);
        assert_eq!(parse_pcm_rate("audio/L16;rate=16000"), 16_000);
        assert_eq!(parse_pcm_rate("audio/pcm"), 24_000);
    }

    #[test]
    fn elevenlabs_voice_resolution_fallbacks() {
        let settings = Settings::from_toml(
            r#"
            [models]
            default = "ollama/qwen3:8b"
            [voice.elevenlabs_voices]
            "jordanian.f1" = "custom-jo-f1"
            "#,
        )
        .unwrap();
        let jo = super::super::identity::resolve(&settings, &json!({
            "assistant": {"voice_mode": "custom", "dialect_ar": "jordanian", "voice_ar": "jordanian.f1"}
        }));
        assert_eq!(resolve_elevenlabs_voice(&settings, jo.speech("ar")), "custom-jo-f1");

        // Another Arabic female dialect falls back to configured Arabic female voice before premade default.
        let sy = super::super::identity::resolve(&settings, &json!({
            "assistant": {"voice_mode": "custom", "dialect_ar": "syrian", "voice_ar": "syrian.f1"}
        }));
        assert_eq!(resolve_elevenlabs_voice(&settings, sy.speech("ar")), "custom-jo-f1");

        // Male voice with no Arabic male configured falls back to premade multilingual male voice.
        let sy_m = super::super::identity::resolve(&settings, &json!({
            "assistant": {"voice_mode": "custom", "dialect_ar": "syrian", "voice_ar": "syrian.m1"}
        }));
        assert_eq!(resolve_elevenlabs_voice(&settings, sy_m.speech("ar")), ELEVEN_DEFAULT_MALE);
    }

    #[test]
    fn engine_order_includes_gemini_and_fallbacks() {
        let settings = Settings::from_toml(
            r#"
            [models]
            default = "ollama/qwen3:8b"
            [voice]
            tts_engine = "gemini"
            tts_fallback = ["elevenlabs", "edge", "piper"]
            "#,
        )
        .unwrap();
        let id = super::super::identity::resolve(&settings, &json!({}));
        let tts = TtsEngine::new(settings, None);
        let order = tts.order(&id);
        assert_eq!(order, vec!["gemini", "gemini_live", "elevenlabs", "edge", "piper"]);
        // Gemini TTS hands over to Live quietly, but not once Live is off too.
        assert!(tts.live_comes_after(&order, "gemini"));
        assert!(!tts.live_comes_after(&order, "gemini_live"));
        tts.disabled.lock().unwrap().insert("gemini_live".into());
        assert!(!tts.live_comes_after(&order, "gemini"));
    }

    #[test]
    fn gemini_live_setup_and_parse() {
        assert_eq!(normalize_gemini_live_model(""), GEMINI_LIVE_DEFAULT_MODEL);
        assert_eq!(
            normalize_gemini_live_model("  gemini-2.5-flash-native-audio-latest "),
            "models/gemini-2.5-flash-native-audio-latest"
        );
        assert_eq!(
            normalize_gemini_live_model("models/gemini-2.5-flash-native-audio-preview-12-2025"),
            "models/gemini-2.5-flash-native-audio-preview-12-2025"
        );

        let settings = Settings::from_toml(
            r#"
            [models]
            default = "ollama/qwen3:8b"
            [voice]
            tts_engine = "gemini_live"
            tts_fallback = ["gemini", "elevenlabs", "edge", "piper"]
            "#,
        )
        .unwrap();
        let id = super::super::identity::resolve(
            &settings,
            &json!({"assistant": {"voice_mode": "custom", "dialect_ar": "jordanian", "voice_ar": "jordanian.Sulafat", "persona": "jaree2a"}}),
        );
        let setup = build_gemini_live_setup("gemini-2.5-flash-native-audio-latest", id.speech("ar"), "ar");
        assert_eq!(setup["setup"]["model"], "models/gemini-2.5-flash-native-audio-latest");
        assert_eq!(setup["setup"]["generationConfig"]["thinkingConfig"]["thinkingBudget"], 0);
        assert_eq!(setup["setup"]["generationConfig"]["responseModalities"], json!(["AUDIO"]));
        assert_eq!(
            setup["setup"]["generationConfig"]["speechConfig"]["voiceConfig"]["prebuiltVoiceConfig"]["voiceName"],
            "Sulafat"
        );
        let instr = setup["setup"]["systemInstruction"]["parts"][0]["text"].as_str().unwrap();
        assert!(instr.contains("Jordanian") && instr.contains("Warm") && instr.contains("sultry") && instr.contains("ONLY"), "{instr}");

        let pcm_raw: Vec<u8> = [120i16, -240i16].iter().flat_map(|s| s.to_le_bytes()).collect();
        let b64 = base64::engine::general_purpose::STANDARD.encode(&pcm_raw);
        let frame = json!({
            "serverContent": {
                "modelTurn": {
                    "parts": [{
                        "inlineData": {
                            "mimeType": "audio/pcm;rate=24000",
                            "data": b64
                        }
                    }]
                },
                "turnComplete": true
            }
        });
        let (chunks, done) = extract_live_audio_chunks(&frame);
        assert!(done);
        assert_eq!(chunks.len(), 1);
        assert_eq!(chunks[0].0, pcm_raw);
        assert_eq!(chunks[0].1, "audio/pcm;rate=24000");

        let tts = TtsEngine::new(settings, None);
        assert_eq!(tts.order(&id), vec!["gemini_live", "gemini", "elevenlabs", "edge", "piper"]);

        let legacy_settings = Settings::from_toml(
            r#"
            [models]
            default = "ollama/qwen3:8b"
            [voice]
            tts_engine = "gemini"
            tts_fallback = ["elevenlabs", "edge"]
            "#,
        )
        .unwrap();
        let legacy_id = super::super::identity::resolve(&legacy_settings, &json!({}));
        let legacy_tts = TtsEngine::new(legacy_settings, None);
        assert_eq!(legacy_tts.order(&legacy_id), vec!["gemini", "gemini_live", "elevenlabs", "edge"]);
    }

    #[test]
    fn decode_gemini_audio_wav_and_pcm() {
        let wav = super::super::stt::wav_bytes_at(&[100, -200, 300], 24_000);
        let (samples, rate) = decode_gemini_audio(&wav, "audio/wav").unwrap();
        assert_eq!(rate, 24_000);
        assert_eq!(samples, vec![100, -200, 300]);

        let raw_pcm: Vec<u8> = [500i16, -600i16].iter().flat_map(|s| s.to_le_bytes()).collect();
        let (pcm_samples, pcm_rate) =
            decode_gemini_audio(&raw_pcm, "audio/l16; rate=24000; channels=1").unwrap();
        assert_eq!(pcm_rate, 24_000);
        assert_eq!(pcm_samples, vec![500, -600]);
    }

    #[test]
    fn persona_delivery_and_edge_prosody_differ_by_mood() {
        let settings = Settings::from_toml("[models]\ndefault = \"ollama/qwen3:8b\"").unwrap();
        let make = |persona: &str| {
            super::super::identity::resolve(
                &settings,
                &json!({"assistant": {"voice_mode": "custom", "dialect_ar": "jordanian", "voice_ar": "jordanian.Sulafat", "persona": persona}}),
            )
        };
        assert!(!super::super::identity::personas().contains_key("sexe"));
        assert_eq!(super::super::identity::get_persona("sexe", "natural").id, "jaree2a");

        let jaree2a = make("jaree2a");
        let via_sexe = make("sexe");
        let shaqiyya = make("shaqiyya");
        let calm = make("calm");

        assert_eq!(via_sexe.speech("ar").persona.id, "jaree2a");

        let p_jaree2a = gemini_tts_prompt(jaree2a.speech("ar"), "ar", "أهلين");
        let p_shaqiyya = gemini_tts_prompt(shaqiyya.speech("ar"), "ar", "أهلين");
        let p_calm = gemini_tts_prompt(calm.speech("ar"), "ar", "أهلين");

        assert!(p_jaree2a.contains("sultry") && p_jaree2a.contains("Warm vocal timbre"), "{p_jaree2a}");
        assert!(p_shaqiyya.contains("cheeky"), "{p_shaqiyya}");
        assert!(p_calm.contains("calm, poised"), "{p_calm}");
        assert_ne!(p_jaree2a, p_shaqiyya);

        assert_eq!(edge_prosody(jaree2a.speech("ar"), &settings, "ar"), ("-6%".into(), "-2Hz".into()));
        assert_eq!(edge_prosody(shaqiyya.speech("ar"), &settings, "ar"), ("+4%".into(), "+3Hz".into()));
    }

    /// Talks to Microsoft: run with `cargo test -- --ignored edge_speaks`.
    #[tokio::test]
    #[ignore]
    async fn edge_speaks() {
        let clip = edge("مرحبا، أنا جارفيس.", "ar-JO-TaimNeural", "+0%", "+0Hz").await.unwrap();
        assert_eq!(clip.rate, 24_000);
        assert!(clip.samples.len() > 12_000);
    }

    fn cheerful_jordanian() -> Identity {
        let profile = serde_json::json!({"assistant": {"voice_mode": "custom", "dialect_ar": "jordanian",
            "voice_ar": "jordanian.m1", "persona": "cheerful"}});
        super::super::identity::resolve(&Settings::default(), &profile)
    }

    fn with_voice(pairs: &str) -> Settings {
        Settings { raw: toml::from_str(&format!("[voice]\n{pairs}")).unwrap(), ..Default::default() }
    }

    #[test]
    fn fish_keeps_the_cues_and_takes_the_personas_pace() {
        let id = super::super::identity::resolve(&Settings::default(), &json!({"assistant": {"voice_mode": "custom",
            "dialect_ar": "egyptian", "voice_ar": "egyptian.m1", "persona": "cheerful"}}));
        let speech = id.speech("ar");
        let plain = fish_request(&Settings::default(), speech, "[laughs] أهلا");
        assert_eq!(plain["text"], "[laughs] أهلا");
        assert_eq!(plain["prosody"]["speed"], 1.06);
        assert_eq!(plain["format"], "pcm");
        // Always a voice: without one Fish would pick another for every sentence.
        assert_eq!(plain["reference_id"], FISH_ARABIC_MALE);
        assert_eq!(fish_request(&Settings::default(), speech, "تانية")["reference_id"], plain["reference_id"]);
        let settings = with_voice("fish_default_male = \"abc123\"\nfish_speed = 0.9");
        let mapped = fish_request(&settings, speech, "أهلا");
        assert_eq!(mapped["reference_id"], "abc123");
        assert_eq!(mapped["prosody"]["speed"], 0.9);
    }

    #[test]
    fn the_soft_alluring_voice_on_every_engine() {
        let resolve = |dialect: &str, voice: &str| super::super::identity::resolve(&Settings::default(), &json!({"assistant": {
            "voice_mode": "custom", "dialect_ar": dialect, "voice_ar": voice, "persona": "ghunj"}}));
        let egyptian = resolve("egyptian", "egyptian.f1");
        let speech = egyptian.speech("ar");
        assert_eq!(speech.persona.id, "ghunj");
        // Fish: its cue before the words, and an alluring voice of the dialect.
        let fish = fish_request(&Settings::default(), speech, "أهلا");
        assert!(fish["text"].as_str().unwrap().starts_with("[soft breathy alluring voice"));
        assert_eq!(fish["reference_id"], "1627f68400de4c3bac2a292df93aeddf");
        let jordanian = resolve("jordanian", "jordanian.f1");
        assert_eq!(fish_request(&Settings::default(), jordanian.speech("ar"), "هلا")["reference_id"], "e9c312a0ea784eed99be255c07771268");
        // Gemini is told in words; ElevenLabs and Edge slow down.
        assert!(gemini_tts_prompt(speech, "ar", "أهلا").contains("breathy and velvety"));
        assert!(gemini_tts_prompt(speech, "ar", "أهلا").contains("keep exactly the same voice"));
        assert_eq!(elevenlabs_request(&Settings::default(), speech, "أهلا", "")["voice_settings"]["speed"], 0.9);
        assert_eq!(edge_prosody(speech, &Settings::default(), "ar").0, "-8%");
        // A man's voice never takes it.
        assert_ne!(resolve("egyptian", "egyptian.m1").speech("ar").persona.id, "ghunj");
    }

    #[test]
    fn fish_tier_picks_the_model() {
        assert_eq!(fish_model(&Settings::default(), "free"), "s2.1-pro-free");
        assert_eq!(fish_model(&Settings::default(), "paid"), "s2.1-pro");
        assert_eq!(fish_model(&with_voice("fish_model = \"s2-pro\""), "paid"), "s2-pro");
        assert_eq!(fish_model(&with_voice("fish_model = \"s2-pro\""), "free"), "s2.1-pro-free");
    }

    #[test]
    fn an_engine_that_failed_rests_while_another_is_left() {
        let tts = TtsEngine::new(Settings::default(), None);
        let order: Vec<String> = ["gemini_live", "gemini", "edge"].map(String::from).to_vec();
        assert_eq!(tts.usable(&order), order);
        tts.resting.lock().unwrap().insert("gemini_live".into(), std::time::Instant::now() + REST_AFTER_FAILING);
        assert_eq!(tts.usable(&order), ["gemini", "edge"]);
        // All resting: try them anyway rather than stay silent.
        for name in &order {
            tts.resting.lock().unwrap().insert(name.clone(), std::time::Instant::now() + REST_AFTER_FAILING);
        }
        assert_eq!(tts.usable(&order), order);
    }

    #[test]
    fn elevenlabs_takes_the_personas_delivery() {
        let identity = cheerful_jordanian();
        let speech = identity.speech("ar");
        // v4 acts out tags, keeps stability as it is, and is told the language.
        let v4 = elevenlabs_request(&with_voice("elevenlabs_model = \"eleven_v4_turbo\""), speech, "[laughs] أهلا", "قبل");
        assert_eq!(v4["text"], "[laughs] أهلا");
        assert_eq!(v4["voice_settings"]["stability"], 0.35);
        assert_eq!(v4["voice_settings"]["speed"], 1.06);
        assert_eq!(v4["voice_settings"]["similarity_boost"], 0.8);
        assert_eq!(v4["language_code"], "ar");
        assert!(v4.get("previous_text").is_none());
        // v3 rounds stability to its three steps.
        let v3 = elevenlabs_request(&with_voice("elevenlabs_model = \"eleven_v3\""), speech, "أهلا", "");
        assert_eq!(v3["voice_settings"]["stability"], 0.5);
        // Multilingual v2 reads tags aloud and takes no language: neither is sent.
        let v2 = elevenlabs_request(&with_voice("elevenlabs_model = \"eleven_multilingual_v2\""), speech, "[laughs] أهلا", "قبل");
        assert_eq!(v2["text"], "أهلا");
        assert!(v2.get("language_code").is_none());
        assert_eq!(v2["previous_text"], "قبل");
        // The config still has the last word.
        let fixed = elevenlabs_request(&with_voice("elevenlabs_speed = 0.9\nelevenlabs_similarity = 0.7"), speech, "أهلا", "");
        assert_eq!(fixed["voice_settings"]["speed"], 0.9);
        assert_eq!(fixed["voice_settings"]["similarity_boost"], 0.7);
    }

    #[test]
    fn a_short_phrase_is_ready_once_said() {
        let identity = cheerful_jordanian();
        let engine = TtsEngine::new(Settings::default(), None);
        let phrases = TtsEngine::phrases_for(&identity, "ar");
        assert!(phrases.contains(&"لحظة بس.".to_string()), "{phrases:?}");
        assert!(engine.ready_phrase(&identity, "ar").is_none());
        let clip = AudioClip { samples: vec![1; 10], rate: 24_000, engine: "edge".into(), voice: "v".into() };
        engine.phrases.lock().unwrap().insert(TtsEngine::phrase_key(&identity, "ar", &phrases[0]), clip);
        assert_eq!(engine.ready_phrase(&identity, "ar").unwrap().samples.len(), 10);
        // Another voice has said nothing yet.
        let other = super::super::identity::resolve(&Settings::default(), &serde_json::json!({"assistant": {
            "voice_mode": "custom", "dialect_ar": "jordanian", "voice_ar": "jordanian.m1", "persona": "calm"}}));
        assert!(engine.ready_phrase(&other, "ar").is_none());
        assert!(engine.ready_phrase(&identity, "en").is_none());
    }

    #[test]
    fn the_relaxed_persona() {
        let relaxed = super::super::identity::get_persona("نعسان", "natural");
        assert_eq!(relaxed.id, "relaxed");
        assert_eq!(relaxed.voice_settings["speed"], 0.92);
        assert_eq!(super::super::identity::get_persona("هادئ", "natural").id, "natural");
    }
}
