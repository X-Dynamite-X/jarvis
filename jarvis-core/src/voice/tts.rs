//! Text to speech: Microsoft edge voices (free, the fallback), ElevenLabs, and Piper
//! (offline, when its program and a model are installed).
//!
//! Before speaking, Arabic text is fixed for gender agreement, digits become dialect
//! words, and — for voices that cannot read Latin letters — Latin words are spelled in
//! Arabic. A failing engine is passed over for the next in `[voice] tts_fallback`, with
//! one warning per session.

use std::collections::HashSet;
use std::io::Cursor;
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

use futures::{SinkExt, StreamExt};
use regex::Regex;
use serde_json::json;
use tokio_tungstenite::tungstenite::{client::IntoClientRequest, Message as WsMsg};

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
}

#[derive(Debug, thiserror::Error)]
pub enum TtsError {
    /// Not configured or switched off for this session: try the next engine quietly.
    #[error("{0}")]
    Unavailable(String),
    #[error("{0}")]
    Failed(String),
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
    Ok(AudioClip { samples, rate })
}

fn voice_cfg_str(settings: &Settings, key: &str) -> String {
    settings.raw.get("voice").and_then(|v| v.get(key)).and_then(|v| v.as_str()).unwrap_or("").to_string()
}

fn voice_cfg_f64(settings: &Settings, key: &str, default: f64) -> f64 {
    settings.raw.get("voice").and_then(|v| v.get(key)).and_then(|v| v.as_float()).unwrap_or(default)
}

// ------------------------------------------------------------------ edge

fn xml_escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

fn js_date() -> String {
    chrono::Utc::now().format("%a %b %d %Y %H:%M:%S GMT+0000 (Coordinated Universal Time)").to_string()
}

fn edge_prosody(speech: &Speech, settings: &Settings, language: &str) -> (String, String) {
    let mut rate = voice_cfg_str(settings, "tts_rate");
    let mut pitch = "+0Hz".to_string();
    if speech.persona.id == "jarvis" {
        if rate.is_empty() || rate == "+0%" || rate == "0%" {
            rate = if language == "ar" { "-5%".into() } else { "-4%".into() };
        }
        pitch = if language == "ar" { "-5Hz".into() } else { "-4Hz".into() };
    }
    if rate.is_empty() {
        rate = "+0%".into();
    }
    (rate, pitch)
}

pub async fn edge(text: &str, voice: &str, rate: &str, pitch: &str) -> Result<AudioClip, TtsError> {
    let text = strip_audio_tags(text);
    if text.is_empty() {
        return Err(TtsError::Failed("nothing to say".into()));
    }
    for attempt in 0..2 {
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
            ("Accept-Language", "en-US,en;q=0.9".to_string()),
            ("Cookie", format!("muid={};", uuid::Uuid::new_v4().simple().to_string().to_uppercase())),
        ] {
            headers.insert(k, v.parse().map_err(|_| TtsError::Failed("header".into()))?);
        }
        let socket = match tokio::time::timeout(Duration::from_secs(15), tokio_tungstenite::connect_async(request)).await {
            Ok(Ok((socket, _))) => socket,
            Ok(Err(tokio_tungstenite::tungstenite::Error::Http(resp))) if resp.status() == 403 && attempt == 0 => {
                // Our clock is off: take the service's and try once more.
                if let Some(date) = resp.headers().get("date").and_then(|d| d.to_str().ok()) {
                    if let Ok(server) = chrono::DateTime::parse_from_rfc2822(date) {
                        edge_token::adjust_skew(server.timestamp() as f64);
                        continue;
                    }
                }
                return Err(TtsError::Failed("edge-tts refused the token (403)".into()));
            }
            Ok(Err(e)) => return Err(TtsError::Failed(format!("edge-tts: {e}"))),
            Err(_) => return Err(TtsError::Failed("edge-tts: no connection (timeout)".into())),
        };
        let (mut write, mut read) = socket.split();
        let config = format!(
            "X-Timestamp:{}\r\nContent-Type:application/json; charset=utf-8\r\nPath:speech.config\r\n\r\n\
             {{\"context\":{{\"synthesis\":{{\"audio\":{{\"metadataoptions\":{{\"sentenceBoundaryEnabled\":\"true\",\
             \"wordBoundaryEnabled\":\"false\"}},\"outputFormat\":\"audio-24khz-48kbitrate-mono-mp3\"}}}}}}}}\r\n",
            js_date()
        );
        let ssml = format!(
            "<speak version='1.0' xmlns='http://www.w3.org/2001/10/synthesis' xml:lang='en-US'><voice name='{voice}'>\
             <prosody pitch='{pitch}' rate='{rate}' volume='+0%'>{}</prosody></voice></speak>",
            xml_escape(&text)
        );
        let message = format!(
            "X-RequestId:{}\r\nContent-Type:application/ssml+xml\r\nX-Timestamp:{}Z\r\nPath:ssml\r\n\r\n{ssml}",
            uuid::Uuid::new_v4().simple(), js_date()
        );
        write.send(WsMsg::Text(config.into())).await.map_err(|e| TtsError::Failed(e.to_string()))?;
        write.send(WsMsg::Text(message.into())).await.map_err(|e| TtsError::Failed(e.to_string()))?;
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
            return Err(TtsError::Failed("edge-tts returned no audio (network error?)".into()));
        }
        return tokio::task::spawn_blocking(move || decode_mp3(mp3)).await.map_err(|e| TtsError::Failed(e.to_string()))?;
    }
    Err(TtsError::Failed("edge-tts refused the token (403)".into()))
}

// ------------------------------------------------------------------ ElevenLabs

async fn elevenlabs(settings: &Settings, speech: &Speech, text: &str, previous: &str) -> Result<AudioClip, TtsError> {
    let key = std::env::var("ELEVENLABS_API_KEY").ok().filter(|k| !k.trim().is_empty())
        .ok_or_else(|| TtsError::Unavailable("ELEVENLABS_API_KEY is not set".into()))?;
    let voices = settings.raw.get("voice").and_then(|v| v.get("elevenlabs_voices")).and_then(|v| v.as_table()).cloned().unwrap_or_default();
    let pick = |id: &str| voices.get(id).and_then(|v| v.as_str()).map(String::from);
    let voice_id = pick(&speech.voice.id)
        .or_else(|| speech.dialect.voices.iter().filter(|v| v.gender == speech.voice.gender).find_map(|v| pick(&v.id)))
        .ok_or_else(|| TtsError::Unavailable(format!("no ElevenLabs voice set for {}", speech.voice.id)))?;
    let model = match voice_cfg_str(settings, "elevenlabs_model") { m if m.is_empty() => "eleven_multilingual_v2".to_string(), m => m };
    let v3 = model.starts_with("eleven_v3");
    let mut stability = speech.persona.voice_settings.get("stability").copied().unwrap_or(voice_cfg_f64(settings, "elevenlabs_stability", 0.5));
    if v3 {
        stability = [0.0, 0.5, 1.0].into_iter().min_by(|a: &f64, b: &f64| (a - stability).abs().total_cmp(&(b - stability).abs())).unwrap();
    }
    let mut payload = json!({
        "text": if v3 { text.to_string() } else { strip_audio_tags(text) },
        "model_id": model,
        "voice_settings": {
            "stability": stability,
            "similarity_boost": voice_cfg_f64(settings, "elevenlabs_similarity", 0.75),
            "style": speech.persona.voice_settings.get("style").copied().unwrap_or(voice_cfg_f64(settings, "elevenlabs_style", 0.5)),
            "speed": voice_cfg_f64(settings, "elevenlabs_speed", 1.0),
            "use_speaker_boost": true,
        },
    });
    if !v3 && !previous.is_empty() {
        let tail: String = previous.chars().rev().take(300).collect::<Vec<_>>().into_iter().rev().collect();
        payload["previous_text"] = json!(tail);
    }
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
    Ok(AudioClip { samples, rate: 24_000 })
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
    Ok(AudioClip { samples, rate })
}

// ------------------------------------------------------------------ the engine

pub struct TtsEngine {
    pub settings: Settings,
    bus: Option<EventBus>,
    warned: Mutex<HashSet<String>>,
    disabled: Mutex<HashSet<String>>,
}

impl TtsEngine {
    pub fn new(settings: Settings, bus: Option<EventBus>) -> Self {
        Self { settings, bus, warned: Mutex::new(HashSet::new()), disabled: Mutex::new(HashSet::new()) }
    }

    pub fn order(&self, identity: &Identity) -> Vec<String> {
        let mut order = vec![identity.tts_engine.clone()];
        let fallbacks = self.settings.raw.get("voice").and_then(|v| v.get("tts_fallback")).and_then(|v| v.as_array()).cloned().unwrap_or_default();
        for name in fallbacks.iter().filter_map(|v| v.as_str()).chain(["edge"]) {
            if super::identity::RUST_ENGINES.contains(&name) && !order.iter().any(|o| o == name) {
                order.push(name.to_string());
            }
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
        let rate = clips.first()?.rate;
        if clips.iter().any(|c| c.rate != rate) {
            return None;
        }
        let pause = vec![0i16; (rate as f32 * PAUSE_SECONDS) as usize];
        let samples = clips.iter().map(|c| c.samples.as_slice()).collect::<Vec<_>>().join(pause.as_slice());
        Some(AudioClip { samples, rate })
    }

    pub async fn synthesize(&self, text: &str, language: Option<&str>, identity: &Identity, previous: &str) -> Result<AudioClip, TtsError> {
        let language = guess_language(text, language);
        let speech = identity.speech(&language).clone();
        let spoken = self.prepare(text, &language, identity);
        let mut errors = vec![];
        for name in self.order(identity) {
            if self.disabled.lock().unwrap().contains(&name) {
                continue;
            }
            let mut said = spoken.clone();
            if language == "ar" && (name == "edge" || name == "piper") {
                said = arabize_latin(&strip_audio_tags(&said), &speech.dialect.family);
            }
            let result = match name.as_str() {
                "edge" => {
                    let legacy = voice_cfg_str(&self.settings, if language == "ar" { "tts_voice_ar" } else { "tts_voice_en" });
                    let voice = if legacy.is_empty() { speech.voice.edge_voice.clone() } else { legacy };
                    let (rate, pitch) = edge_prosody(&speech, &self.settings, &language);
                    edge(&said, &voice, &rate, &pitch).await
                }
                "elevenlabs" => elevenlabs(&self.settings, &speech, &said, previous).await,
                "piper" => piper(&self.settings, &language, &said).await,
                other => Err(TtsError::Unavailable(format!("unknown engine {other}"))),
            };
            match result {
                Ok(clip) => return Ok(clip),
                Err(TtsError::Unavailable(reason)) => {
                    if name == identity.tts_engine {
                        self.warn_once(&name, &reason);
                    }
                    self.disabled.lock().unwrap().insert(name.clone());
                    errors.push(format!("{name}: {reason}"));
                }
                Err(TtsError::Failed(reason)) => {
                    self.warn_once(&name, &reason);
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

    /// Talks to Microsoft: run with `cargo test -- --ignored edge_speaks`.
    #[tokio::test]
    #[ignore]
    async fn edge_speaks() {
        let clip = edge("مرحبا، أنا جارفيس.", "ar-JO-TaimNeural", "+0%", "+0Hz").await.unwrap();
        assert_eq!(clip.rate, 24_000);
        assert!(clip.samples.len() > 12_000);
    }
}
