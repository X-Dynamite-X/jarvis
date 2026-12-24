//! Speech to text: whisper.cpp on this machine, or Groq Whisper / ElevenLabs Scribe.
//! Arabic can be tried first on a small model that takes 0.1 s (`quick_stt`); Whisper goes
//! on when that one is not sure.
//!
//! The local model is a ggml file in `<data>/models/` (`jarvis voice-setup` downloads
//! large-v3-turbo, about 550 MB). A hint with names and dialect words helps Whisper spell
//! them; transcripts Whisper invents for silence ("thanks for watching") are dropped.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use serde_json::Value;
use whisper_rs::{FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters};

use super::audio::RATE;
use super::quick_stt::{self, QuickStt};

/// What `jarvis voice-setup` downloads (874 MB). On the i5-1335U it was about 13% quicker
/// than q5_0 with the same text.
pub const MODEL_FILE: &str = "ggml-large-v3-turbo-q8_0.bin";
pub const MODEL_URL: &str = "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-large-v3-turbo-q8_0.bin";
/// The smaller model earlier versions downloaded, still used when it is the one there.
const OLDER_MODEL_FILE: &str = "ggml-large-v3-turbo-q5_0.bin";

/// The Whisper model in `<data>/models`: q8_0, else the older q5_0 (q8_0's path when neither is).
pub fn model_path(data: &std::path::Path) -> std::path::PathBuf {
    let folder = data.join("models");
    [MODEL_FILE, OLDER_MODEL_FILE].iter().map(|f| folder.join(f)).find(|p| p.is_file()).unwrap_or_else(|| folder.join(MODEL_FILE))
}

const PHANTOMS: &[&str] = &[
    "شكرا", "شكرا لكم", "شكرا للمشاهدة", "شكرا على المشاهدة", "اشتركوا في القناة", "ترجمة نانسي قنقر",
    "موسيقى", "you", "thank you", "thanks for watching", "bye", "music",
];

fn plain(text: &str) -> String {
    text.to_lowercase()
        .chars()
        .filter(|c| !matches!(*c as u32, 0x064B..=0x0652 | 0x0640))
        .collect::<String>()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// Whisper's usual guess at noise and silence.
pub fn is_phantom(text: &str) -> bool {
    let p = plain(text);
    p.is_empty() || PHANTOMS.iter().any(|ph| plain(ph) == p)
}

pub fn wav_bytes(samples: &[i16]) -> Vec<u8> {
    wav_bytes_at(samples, RATE)
}

/// 16-bit mono WAV at any sample rate.
pub fn wav_bytes_at(samples: &[i16], rate: u32) -> Vec<u8> {
    let data_len = (samples.len() * 2) as u32;
    let mut out = Vec::with_capacity(44 + data_len as usize);
    out.extend(b"RIFF");
    out.extend((36 + data_len).to_le_bytes());
    out.extend(b"WAVEfmt ");
    out.extend(16u32.to_le_bytes());
    out.extend(1u16.to_le_bytes());
    out.extend(1u16.to_le_bytes());
    out.extend(rate.to_le_bytes());
    out.extend((rate * 2).to_le_bytes());
    out.extend(2u16.to_le_bytes());
    out.extend(16u16.to_le_bytes());
    out.extend(b"data");
    out.extend(data_len.to_le_bytes());
    for s in samples {
        out.extend(s.to_le_bytes());
    }
    out
}

fn normalize_language(value: &str, text: &str) -> Option<String> {
    let v = value.to_lowercase();
    if v.starts_with("ar") || v == "arabic" {
        return Some("ar".into());
    }
    if v.starts_with("en") || v == "english" {
        return Some("en".into());
    }
    if text.chars().any(|c| ('\u{600}'..='\u{6ff}').contains(&c)) {
        Some("ar".into())
    } else if text.chars().any(|c| c.is_ascii_alphabetic()) {
        Some("en".into())
    } else {
        None
    }
}

pub struct Transcriber {
    pub engine: String,
    pub model_path: PathBuf,
    pub beam: i32,
    context: Mutex<Option<Arc<WhisperContext>>>,
    /// The small model's folder; None when it is not to be tried.
    quick_folder: Option<PathBuf>,
    /// The small model once loaded (None inside when it is not there or cannot be read).
    quick: OnceLock<Option<Mutex<QuickStt>>>,
}

impl Transcriber {
    pub fn new(engine: &str, data: &std::path::Path, beam: i32) -> Self {
        Self {
            engine: if engine.is_empty() { "local".into() } else { engine.into() },
            model_path: model_path(data),
            beam: beam.clamp(1, 10),
            context: Mutex::new(None),
            quick_folder: None,
            quick: OnceLock::new(),
        }
    }

    /// Try the small Arabic model first, when it is in `<data>/models`.
    pub fn quick_first(mut self, data: &std::path::Path) -> Self {
        self.quick_folder = (self.engine == "local").then(|| quick_stt::folder(data));
        self
    }

    /// Why it cannot listen yet ("" when it can).
    pub fn problem(&self) -> String {
        match self.engine.as_str() {
            "groq" if std::env::var("GROQ_API_KEY").map(|k| k.trim().is_empty()).unwrap_or(true) => "GROQ_API_KEY is not set".into(),
            "elevenlabs" if std::env::var("ELEVENLABS_API_KEY").map(|k| k.trim().is_empty()).unwrap_or(true) => "ELEVENLABS_API_KEY is not set".into(),
            "local" if !self.model_path.is_file() => format!("the Whisper model is missing: run `jarvis voice-setup` ({MODEL_FILE})"),
            _ => String::new(),
        }
    }

    fn whisper(&self) -> anyhow::Result<Arc<WhisperContext>> {
        let mut slot = self.context.lock().unwrap();
        if let Some(ctx) = slot.as_ref() {
            return Ok(ctx.clone());
        }
        let ctx_params = WhisperContextParameters::default();
        let ctx = WhisperContext::new_with_params(&self.model_path.to_string_lossy(), ctx_params)
            .map_err(|e| anyhow::anyhow!("loading {}: {e}", self.model_path.display()))?;
        let ctx = Arc::new(ctx);
        *slot = Some(ctx.clone());
        Ok(ctx)
    }

    /// Load the local model now (it takes a few seconds), not on the first sentence.
    pub fn warm_up(&self) -> anyhow::Result<()> {
        if self.engine == "local" {
            self.whisper()?;
            self.quick_model();
        }
        Ok(())
    }

    fn quick_model(&self) -> Option<&Mutex<QuickStt>> {
        let folder = self.quick_folder.as_ref()?;
        let load = || {
            let loaded = QuickStt::load(folder).unwrap_or_else(|e| {
                tracing::warn!("the quick speech-to-text model: {e}");
                None
            });
            loaded.map(Mutex::new)
        };
        self.quick.get_or_init(load).as_ref()
    }

    /// The small model's text, only when it is sure of all of it.
    fn quickly(&self, audio: &[i16], language: Option<&str>) -> Option<String> {
        if language != Some("ar") {
            return None;
        }
        let heard = self.quick_model()?.lock().unwrap_or_else(|e| e.into_inner()).hear(audio);
        match heard {
            Ok(heard) => heard.filter(|h| h.sure()).map(|h| h.text),
            Err(e) => {
                tracing::warn!("the quick speech-to-text model: {e}");
                None
            }
        }
    }

    fn local(&self, audio: &[i16], language: Option<&str>, hint: &str) -> anyhow::Result<(String, Option<String>)> {
        let ctx = self.whisper()?;
        let mut state = ctx.create_state()?;
        let mut params = if self.beam > 1 {
            FullParams::new(SamplingStrategy::BeamSearch { beam_size: self.beam, patience: -1.0 })
        } else {
            FullParams::new(SamplingStrategy::Greedy { best_of: 1 })
        };
        params.set_language(language.or(Some("auto")));
        // Measured on the i5-1335U (2 fast + 8 efficient cores): 10 threads was quickest.
        let cores = std::thread::available_parallelism().map(|n| n.get() as i32).unwrap_or(4).clamp(1, 10);
        params.set_n_threads(std::env::var("JARVIS_RS_STT_THREADS").ok().and_then(|v| v.parse().ok()).unwrap_or(cores));
        params.set_print_progress(false);
        params.set_print_realtime(false);
        params.set_print_timestamps(false);
        params.set_suppress_blank(true);
        params.set_no_context(true);
        if !hint.is_empty() {
            params.set_initial_prompt(hint);
        }
        let samples: Vec<f32> = audio.iter().map(|s| *s as f32 / 32768.0).collect();
        state.full(params, &samples)?;
        let mut text = String::new();
        for i in 0..state.full_n_segments() {
            if let Some(segment) = state.get_segment(i) {
                text.push_str(&segment.to_str_lossy().unwrap_or_default());
            }
        }
        let detected = whisper_rs::get_lang_str(state.full_lang_id_from_state()).unwrap_or("");
        let text = text.trim().to_string();
        let lang = normalize_language(language.unwrap_or(detected), &text);
        Ok((text, lang))
    }

    async fn cloud(&self, audio: &[i16], language: Option<&str>, hint: &str) -> anyhow::Result<(String, Option<String>)> {
        let wav = reqwest::multipart::Part::bytes(wav_bytes(audio)).file_name("speech.wav").mime_str("audio/wav")?;
        let mut form = reqwest::multipart::Form::new().part("file", wav);
        let (url, key_name, lang_field) = if self.engine == "elevenlabs" {
            form = form.text("model_id", "scribe_v1").text("tag_audio_events", "false");
            ("https://api.elevenlabs.io/v1/speech-to-text", "ELEVENLABS_API_KEY", "language_code")
        } else {
            form = form.text("model", "whisper-large-v3-turbo").text("response_format", "verbose_json").text("temperature", "0");
            if !hint.is_empty() {
                form = form.text("prompt", hint.to_string());
            }
            ("https://api.groq.com/openai/v1/audio/transcriptions", "GROQ_API_KEY", "language")
        };
        if let Some(lang) = language {
            form = form.text(lang_field, lang.to_string());
        }
        let key = std::env::var(key_name).unwrap_or_default();
        let mut request = reqwest::Client::new().post(url).multipart(form).timeout(Duration::from_secs(30));
        request = if self.engine == "elevenlabs" { request.header("xi-api-key", key) } else { request.bearer_auth(key) };
        let response = request.send().await?;
        let status = response.status().as_u16();
        let body: Value = response.json().await.unwrap_or_default();
        if status >= 400 {
            anyhow::bail!("{} speech-to-text error {status}: {}", self.engine, body);
        }
        let text = body["text"].as_str().unwrap_or("").trim().to_string();
        let lang = normalize_language(body[lang_field].as_str().or(language).unwrap_or(""), &text);
        Ok((text, lang))
    }

    /// (text, language) — empty text when nothing real was said.
    pub async fn transcribe(self: &Arc<Self>, audio: Vec<i16>, language: Option<String>, hint: String) -> anyhow::Result<(String, Option<String>)> {
        self.read(audio, language, hint, true).await
    }

    /// The same without the small model: for a "yes" that lets something dangerous happen.
    pub async fn transcribe_carefully(self: &Arc<Self>, audio: Vec<i16>, language: Option<String>) -> anyhow::Result<(String, Option<String>)> {
        self.read(audio, language, String::new(), false).await
    }

    async fn read(self: &Arc<Self>, audio: Vec<i16>, language: Option<String>, hint: String, quick: bool) -> anyhow::Result<(String, Option<String>)> {
        let (text, lang) = if self.engine == "local" {
            let me = self.clone();
            let listen = move || match quick.then(|| me.quickly(&audio, language.as_deref())).flatten() {
                Some(text) => Ok((text, language)),
                None => me.local(&audio, language.as_deref(), &hint),
            };
            tokio::task::spawn_blocking(listen).await??
        } else {
            self.cloud(&audio, language.as_deref(), &hint).await?
        };
        if is_phantom(&text) {
            return Ok((String::new(), lang));
        }
        Ok((text, lang))
    }
}

/// Adaptive energy voice detection (no model).
#[derive(Debug, Clone)]
pub struct EnergyVad {
    pub noise_floor: f32,
    pub min_speech_rms: f32,
    pub noise_multiplier: f32,
}

impl EnergyVad {
    pub fn new(min_speech_rms: f32, noise_multiplier: f32) -> Self {
        Self { noise_floor: 0.003, min_speech_rms, noise_multiplier }
    }
    pub fn update_noise(&mut self, frame: &[i16]) {
        let level = super::audio::rms(frame);
        self.noise_floor = (0.95 * self.noise_floor + 0.05 * level).clamp(1e-4, 0.012);
    }
    pub fn threshold(&self) -> f32 {
        self.min_speech_rms.max(self.noise_floor * self.noise_multiplier)
    }
    pub fn is_speech(&self, frame: &[i16]) -> bool {
        super::audio::rms(frame) > self.threshold()
    }
}

impl Default for EnergyVad {
    fn default() -> Self {
        Self::new(0.008, 2.5)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phantoms_wav_and_vad() {
        assert!(is_phantom("شكراً") && is_phantom("Thank you.") && is_phantom("  "));
        assert!(!is_phantom("افتح الموسيقى"));
        let wav = wav_bytes(&[0, 1, 2]);
        assert_eq!(&wav[..4], b"RIFF");
        assert_eq!(wav.len(), 44 + 6);
        let vad = EnergyVad::default();
        assert!(vad.is_speech(&[8000; 1280]) && !vad.is_speech(&[20; 1280]));
        assert_eq!(normalize_language("arabic", ""), Some("ar".into()));
    }
}

#[cfg(test)]
mod live {
    use super::*;

    /// Needs the model in ~/.local/share/jarvis-rs/models and the network (edge voice):
    /// `cargo test --release -- --ignored whisper_hears -- --nocapture`
    #[tokio::test]
    #[ignore]
    async fn whisper_hears() {
        let data = dirs::data_dir().unwrap().join("jarvis-rs");
        let stt = Arc::new(Transcriber::new("local", &data, 1));
        let raw = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/hey_jarvis_16k.raw")).unwrap();
        let english: Vec<i16> = raw.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect();
        let started = std::time::Instant::now();
        stt.warm_up().unwrap();
        println!("model loaded in {:?}", started.elapsed());
        let started = std::time::Instant::now();
        let (text, lang) = stt.transcribe(english, None, String::new()).await.unwrap();
        println!("en: {text:?} {lang:?} in {:?}", started.elapsed());
        assert!(text.to_lowercase().contains("jarvis"), "{text}");
        assert_eq!(lang.as_deref(), Some("en"));

        let clip = crate::voice::tts::edge("ذكّرني بكرة الساعة عشرة بالاجتماع", "ar-JO-TaimNeural", "+0%", "+0Hz").await.unwrap();
        let arabic = crate::voice::audio::resample(&clip.samples, clip.rate, 16_000);
        let started = std::time::Instant::now();
        let (text, lang) = stt.transcribe(arabic, Some("ar".into()), "جارفيس، اجتماع".into()).await.unwrap();
        println!("ar: {text:?} {lang:?} in {:?}", started.elapsed());
        assert!(text.contains("الاجتماع") || text.contains("اجتماع"), "{text}");
    }

    /// Sentences the small model's limit was not chosen on: how many it takes, and how it
    /// writes them. Needs `scripts/quick_stt_model.py` to have run, and the network.
    /// `cargo test -p jarvis-core --lib quick_model_hears -- --ignored --nocapture`
    #[tokio::test]
    #[ignore]
    async fn quick_model_hears() {
        let data = dirs::data_dir().unwrap().join("jarvis-rs");
        let stt = Transcriber::new("local", &data, 5).quick_first(&data);
        assert!(stt.quick_model().is_some(), "no model in {}", quick_stt::folder(&data).display());
        let voices = ["ar-LB-RamiNeural", "ar-LB-LaylaNeural", "ar-JO-TaimNeural", "ar-SY-AmanyNeural", "ar-SY-LaithNeural"];
        let said = [
            "شغل أغنية هادية", "اقفل الشاشة", "كم الساعة هلق", "فيقني بكرة الساعة تمانية إلا خمسة", "ذكرني الساعة تسعة وربع أحكي مع أمي",
            "حط مؤقت عشر دقايق", "شو الأخبار اليوم", "افتح مجلد التنزيلات", "خفض سطوع الشاشة للنص", "بدي أعرف سعر الذهب",
            "قديش تلاتة وعشرين ضرب سبعتاش", "اقرأ آخر رسالة وصلتني", "افتح VS Code", "شغل فيديو على YouTube", "دور على ملف اسمه ميزانية",
            "مين رئيس فرنسا", "امسح كل المهام القديمة", "اعمل صورة قطة عم تشرب قهوة", "كيف حالك اليوم", "شو بتقدر تعمل",
            "ضيف موعد عند الدكتور نهار التلاتا الساعة خمسة ونص", "وقف", "كمل", "سكر المتصفح وافتح الطرفية", "شو في على شاشتي",
        ];
        let mut sure = 0;
        for (n, line) in said.iter().enumerate() {
            let clip = crate::voice::tts::edge(line, voices[n % voices.len()], "+0%", "+0Hz").await.unwrap();
            let sound = crate::voice::audio::resample(&clip.samples, clip.rate, RATE);
            let started = std::time::Instant::now();
            let heard = stt.quick_model().unwrap().lock().unwrap().hear(&sound).unwrap().unwrap();
            sure += heard.sure() as usize;
            println!("{} {:.2} {:.2?} {line} => {}", if heard.sure() { "sure " } else { "     " }, heard.surety, started.elapsed(), heard.text);
        }
        println!("{sure} of {} without Whisper", said.len());
        for (name, sound) in [("silence", vec![0; 32_000]), ("click", [vec![0; 16_000], vec![9_000; 200], vec![0; 16_000]].concat())] {
            assert!(stt.quickly(&sound, Some("ar")).is_none(), "{name}");
        }
        assert!(stt.quickly(&vec![0; 32_000], Some("en")).is_none());
    }
}
