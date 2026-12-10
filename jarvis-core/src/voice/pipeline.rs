//! The voice loop: wake word → listen until a pause → transcribe → stream the reply into
//! sentences → speak them, one ahead of the other. Speaking over a reply (with
//! headphones or echo cancellation) interrupts it; the dashboard's stop button always
//! does. Questions from the permission engine are asked aloud: a spoken yes/no answers
//! ordinary ones, a dangerous action is only ever approved on the screen.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

use serde_json::json;
use tokio::sync::{mpsc, Mutex, Notify};

use super::audio::{self, Mic, Player, BLOCK_MS};
use super::identity::{self, Identity};
use super::speaker::{Level, SpeakerId, SPEAKER};
use super::stt::{EnergyVad, Transcriber};
use super::tts::{clean_for_speech, extract_sentences, TtsEngine};
use super::wake::WakeWord;
use crate::assistant::{load_profile, Assistant};
use crate::config::Settings;
use crate::events::EventBus;
use crate::permissions::{ConfirmationRequest, PermissionManager};

fn voice_f64(settings: &Settings, key: &str, default: f64) -> f64 {
    settings.raw.get("voice").and_then(|v| v.get(key)).and_then(|v| v.as_float().or(v.as_integer().map(|i| i as f64))).unwrap_or(default)
}

pub fn voice_str(settings: &Settings, key: &str) -> String {
    settings.raw.get("voice").and_then(|v| v.get(key)).and_then(|v| v.as_str()).unwrap_or("").to_string()
}

fn voice_bool(settings: &Settings, key: &str, default: bool) -> bool {
    settings.raw.get("voice").and_then(|v| v.get(key)).and_then(|v| v.as_bool()).unwrap_or(default)
}

static APPROVE: LazyLock<Vec<&str>> = LazyLock::new(|| {
    "allow approve approved ok okay sure yeah yep yes yup أجل أفعل أكيد أيوه اجل افعل اكيد ايوه تمام طيب موافق نعم وافق".split(' ').collect()
});
static DENY: LazyLock<Vec<&str>> =
    LazyLock::new(|| "cancel deny don't dont never no nope stop ألغ إلغاء الغ الغاء توقف لأ لا ممنوع".split(' ').collect());

/// A spoken answer: Some(true) yes, Some(false) no, None unclear.
pub fn verdict(text: &str) -> Option<bool> {
    let lower: String = text.to_lowercase().chars().filter(|c| !matches!(*c as u32, 0x064B..=0x065F | 0x0670 | 0x0640)).collect();
    let tokens: Vec<&str> = lower.split(|c: char| !(c.is_alphanumeric() || c == '\'' || c == '_')).filter(|t| !t.is_empty()).collect();
    if tokens.iter().any(|t| DENY.contains(t)) {
        return Some(false);
    }
    if tokens.iter().any(|t| APPROVE.contains(t)) {
        return Some(true);
    }
    None
}

pub struct VoicePipeline {
    settings: Settings,
    assistant: Arc<Assistant>,
    bus: EventBus,
    permissions: PermissionManager,
    pub tts: Arc<TtsEngine>,
    pub stt: Arc<Transcriber>,
    pub player: Player,
    running: Arc<AtomicBool>,
    interrupt: Arc<Notify>,
    interrupted: Arc<AtomicBool>,
    mic: Arc<Mutex<Option<Mic>>>,
    task: std::sync::Mutex<Option<tokio::task::JoinHandle<()>>>,
    /// Whose voice it is, with `[voice] speaker_id = true`.
    speaker_id: Option<Arc<SpeakerId>>,
    /// The level of the turn being answered (None: not checked). Kept here as well as in
    /// the task-local, since the voice confirmer answers from another task.
    speaker: std::sync::Mutex<Option<Level>>,
}

impl VoicePipeline {
    pub fn new(settings: Settings, assistant: Arc<Assistant>, bus: EventBus, permissions: PermissionManager) -> Arc<Self> {
        let data = settings.app.data_path();
        let stt = Transcriber::new(&voice_str(&settings, "stt_engine"), &data, voice_f64(&settings, "stt_beam", 1.0) as i32);
        let speaker_id = voice_bool(&settings, "speaker_id", false).then(|| Arc::new(SpeakerId::from_settings(&settings)));
        Arc::new(Self {
            tts: Arc::new(TtsEngine::new(settings.clone(), Some(bus.clone()))),
            stt: Arc::new(stt),
            player: Player::new(&voice_str(&settings, "output_device")),
            settings,
            assistant,
            bus,
            permissions,
            running: Arc::new(AtomicBool::new(false)),
            interrupt: Arc::new(Notify::new()),
            interrupted: Arc::new(AtomicBool::new(false)),
            mic: Arc::new(Mutex::new(None)),
            task: std::sync::Mutex::new(None),
            speaker_id,
            speaker: std::sync::Mutex::new(None),
        })
    }

    pub fn active(&self) -> bool {
        self.running.load(Ordering::Relaxed)
    }

    fn identity(&self) -> Identity {
        identity::resolve(&self.settings, &load_profile(&self.settings))
    }

    fn reply_language(&self, spoken: Option<&str>) -> String {
        let id = self.identity();
        match id.reply_language.as_str() {
            "ar" | "en" => id.reply_language,
            _ => if spoken.unwrap_or("ar").starts_with("en") { "en".into() } else { "ar".into() },
        }
    }

    fn speech_language(&self) -> Option<String> {
        match self.identity().speech_language.as_str() {
            l @ ("ar" | "en") => Some(l.to_string()),
            _ => None,
        }
    }

    fn stt_hint(&self, language: Option<&str>) -> String {
        let words: Vec<String> = self.settings.raw.get("voice").and_then(|v| v.get("stt_words")).and_then(|v| v.as_array())
            .map(|a| a.iter().filter_map(|w| w.as_str().map(String::from)).filter(|w| !w.trim().is_empty()).collect()).unwrap_or_default();
        match language {
            Some("ar") => {
                let mut parts: Vec<String> = ["جارفيس", "سبوتيفاي", "يوتيوب", "المتصفح"].iter().map(|s| s.to_string()).collect();
                parts.extend(words);
                let dialect = self.identity().ar.dialect.stt_hint.clone();
                let mut hint = parts.join("، ");
                if !dialect.is_empty() {
                    hint.push_str(&format!("، {dialect}"));
                }
                hint
            }
            Some("en") => {
                let mut parts: Vec<String> = ["Jarvis", "Spotify", "YouTube", "browser"].iter().map(|s| s.to_string()).collect();
                parts.extend(words);
                parts.join(", ")
            }
            _ => String::new(),
        }
    }

    // -- lifecycle -------------------------------------------------------------------
    pub async fn start(self: &Arc<Self>, no_wake: bool) -> anyhow::Result<()> {
        if self.active() {
            return Ok(());
        }
        let problem = self.stt.problem();
        if !problem.is_empty() {
            anyhow::bail!(problem);
        }
        self.bus.publish("voice", json!({"active": false, "loading": true}));
        let stt = self.stt.clone();
        tokio::task::spawn_blocking(move || stt.warm_up()).await??;
        let wake = if no_wake { None } else { Some(tokio::task::spawn_blocking(WakeWord::new).await??) };
        *self.mic.lock().await = Some(Mic::start(&voice_str(&self.settings, "input_device"))?);
        self.running.store(true, Ordering::Relaxed);
        self.attach_confirmer();
        let me = self.clone();
        let task = tokio::spawn(async move {
            if let Err(e) = me.run(wake).await {
                me.bus.publish("error", json!({"message": format!("voice loop: {e}")}));
                me.bus.set_state("error");
            }
            me.running.store(false, Ordering::Relaxed);
        });
        *self.task.lock().unwrap() = Some(task);
        self.bus.publish("voice", json!({"active": true, "wake_word": !no_wake}));
        self.bus.set_state("idle");
        Ok(())
    }

    /// One turn without the wake word: listen, answer, then stop.
    pub async fn push_to_talk(self: &Arc<Self>) -> anyhow::Result<()> {
        let mut events = self.bus.subscribe();
        self.start(true).await?;
        // Done when the loop is back to idle after a reply (or nothing was said for 2 minutes).
        let mut heard = false;
        while let Ok(Ok(event)) = tokio::time::timeout(Duration::from_secs(120), events.recv()).await {
            if event["type"] == "state" {
                match event["state"].as_str() {
                    Some("thinking") | Some("speaking") => heard = true,
                    Some("idle") if heard => break,
                    _ => {}
                }
            }
        }
        self.stop().await;
        Ok(())
    }

    pub async fn stop(&self) {
        self.running.store(false, Ordering::Relaxed);
        self.permissions.set_confirmer("", None);
        self.player.stop();
        if let Some(task) = self.task.lock().unwrap().take() {
            task.abort();
        }
        if let Some(mic) = self.mic.lock().await.take() {
            mic.stop().await;
        }
        self.bus.publish("voice", json!({"active": false}));
        self.bus.set_state("idle");
    }

    /// The stop button: end the current reply and listen once more.
    pub fn interrupt_speech(&self) -> bool {
        if !self.active() {
            return false;
        }
        self.interrupted.store(true, Ordering::Relaxed);
        self.interrupt.notify_waiters();
        self.player.stop();
        self.bus.publish("speech_interrupted", json!({}));
        true
    }

    fn attach_confirmer(self: &Arc<Self>) {
        let me = Arc::downgrade(self);
        self.permissions.set_confirmer("voice", Some(Arc::new(move |request: ConfirmationRequest| {
            let me = me.clone();
            Box::pin(async move {
                match me.upgrade() {
                    Some(pipeline) => pipeline.ask_permission(request).await,
                    None => false,
                }
            })
        })));
    }

    // -- the loop --------------------------------------------------------------------
    async fn next_frame(&self) -> Option<Vec<i16>> {
        let mut guard = self.mic.lock().await;
        let mic = guard.as_mut()?;
        match tokio::time::timeout(Duration::from_millis(500), mic.frames.recv()).await {
            Ok(frame) => frame,
            Err(_) => Some(vec![]),
        }
    }

    async fn flush_mic(&self) {
        if let Some(mic) = self.mic.lock().await.as_mut() {
            mic.flush();
        }
    }

    async fn run(self: &Arc<Self>, mut wake: Option<WakeWord>) -> anyhow::Result<()> {
        let threshold = voice_f64(&self.settings, "wake_threshold", 0.55) as f32;
        let mut vad = EnergyVad::default();
        while self.active() {
            let Some(wake_model) = wake.as_mut() else {
                self.turn(&mut vad).await;
                continue;
            };
            let Some(frame) = self.next_frame().await else { break };
            if frame.is_empty() {
                continue;
            }
            let score = wake_model.score(&frame)?;
            if score >= threshold {
                self.bus.publish("wake", json!({"score": (score * 1000.0).round() / 1000.0}));
                self.bus.set_state("listening");
                if voice_bool(&self.settings, "wake_chime", true) {
                    let _ = self.player.play(&audio::chime(), audio::RATE).await;
                    self.flush_mic().await;
                }
                self.turn(&mut vad).await;
            } else {
                vad.update_noise(&frame);
            }
        }
        Ok(())
    }

    /// Record until the speaker pauses; empty when nobody spoke.
    async fn record(&self, vad: &EnergyVad) -> Vec<i16> {
        let silence_ms = voice_f64(&self.settings, "silence_ms", 700.0) as u32;
        let max = Duration::from_secs_f64(voice_f64(&self.settings, "max_record_s", 20.0));
        let started = Instant::now();
        let (mut audio, mut speech, mut silence) = (Vec::new(), false, 0u32);
        while self.active() && started.elapsed() < max {
            let Some(frame) = self.next_frame().await else { break };
            if frame.is_empty() {
                continue;
            }
            let loud = vad.is_speech(&frame);
            audio.extend_from_slice(&frame);
            if loud {
                speech = true;
                silence = 0;
            } else if speech {
                silence += BLOCK_MS;
                if silence >= silence_ms {
                    break;
                }
            } else if started.elapsed() > Duration::from_secs(5) {
                return vec![]; // woken, but nobody spoke
            }
        }
        if speech { audio } else { vec![] }
    }

    async fn turn(self: &Arc<Self>, vad: &mut EnergyVad) {
        self.bus.set_state("listening");
        let audio = self.record(vad).await;
        if audio.is_empty() || !self.active() {
            self.bus.set_state("idle");
            return;
        }
        self.bus.set_state("thinking");
        let language = self.speech_language();
        let hint = self.stt_hint(language.as_deref());
        let audio_copy = if self.speaker_id.is_some() { audio.clone() } else { vec![] };
        let (text, spoken) = match self.stt.transcribe(audio, language, hint).await {
            Ok(result) => result,
            Err(e) => {
                self.bus.publish("error", json!({"message": format!("speech-to-text: {e}")}));
                self.bus.set_state("idle");
                return;
            }
        };
        if text.trim().is_empty() {
            self.bus.set_state("idle");
            return;
        }
        let level = self.identify(audio_copy).await;
        *self.speaker.lock().unwrap() = level;
        match level {
            Some(level) => SPEAKER.scope(level, self.converse(&text, spoken.as_deref())).await,
            None => self.converse(&text, spoken.as_deref()).await,
        }
        *self.speaker.lock().unwrap() = None;
        self.bus.set_state("idle");
    }

    /// known / unsure / stranger for this utterance; None when the check is off.
    async fn identify(&self, audio: Vec<i16>) -> Option<Level> {
        let ids = self.speaker_id.clone().filter(|ids| ids.enrolled())?;
        let checked = tokio::task::spawn_blocking(move || ids.check(&audio)).await;
        match checked.map_err(|e| e.to_string()).and_then(|verdict| verdict) {
            Ok(verdict) => {
                self.bus.publish("speaker", json!({"level": verdict.level.as_str(), "score": (verdict.score * 1000.0).round() / 1000.0}));
                Some(verdict.level)
            }
            // A broken check must not silence Jarvis, nor let a voice approve anything.
            Err(e) => {
                tracing::warn!("speaker check failed: {e}");
                Some(Level::Unsure)
            }
        }
    }

    /// Answer `text` aloud: the reply streams into sentences that are spoken in order.
    pub async fn converse(self: &Arc<Self>, text: &str, spoken: Option<&str>) {
        let language = self.reply_language(spoken);
        let (tx, rx) = mpsc::unbounded_channel::<String>();
        let speaker = {
            let me = self.clone();
            let language = language.clone();
            tokio::spawn(async move { me.speak_stream(rx, &language).await })
        };
        let send = move |delta: &str| {
            let _ = tx.send(delta.to_string());
        };
        self.interrupted.store(false, Ordering::Relaxed);
        if let Err(e) = self.assistant.ask_full(text, Some(&send), true).await {
            tracing::warn!("voice reply failed: {}", e.message);
        }
        drop(send);
        let _ = speaker.await;
        self.flush_mic().await;
    }

    async fn speak_stream(self: &Arc<Self>, mut rx: mpsc::UnboundedReceiver<String>, language: &str) {
        let identity = self.identity();
        let (clips_tx, mut clips_rx) = mpsc::channel(2);
        let min_chars = (voice_f64(&self.settings, "tts_chunk_chars", 180.0) / 3.0).clamp(45.0, 90.0) as usize;
        // Synthesis runs one sentence ahead of playback.
        let producer = {
            let tts = self.tts.clone();
            let identity = identity.clone();
            let language = language.to_string();
            let interrupted = self.interrupted.clone();
            tokio::spawn(async move {
                let mut buffer = String::new();
                let mut previous = String::new();
                let say = |sentence: String, previous: String| {
                    let tts = tts.clone();
                    let identity = identity.clone();
                    let language = language.clone();
                    async move {
                        let clean = clean_for_speech(&sentence);
                        if clean.is_empty() { return None; }
                        tts.synthesize(&clean, Some(&language), &identity, &previous).await.ok()
                    }
                };
                while let Some(delta) = rx.recv().await {
                    if interrupted.load(Ordering::Relaxed) { return; }
                    buffer.push_str(&delta);
                    let (sentences, rest) = extract_sentences(&buffer, min_chars);
                    buffer = rest;
                    for sentence in sentences {
                        if let Some(clip) = say(sentence.clone(), previous.clone()).await {
                            if clips_tx.send(clip).await.is_err() { return; }
                        }
                        previous = sentence;
                    }
                }
                if !buffer.trim().is_empty() && !interrupted.load(Ordering::Relaxed) {
                    if let Some(clip) = say(buffer, previous).await {
                        let _ = clips_tx.send(clip).await;
                    }
                }
            })
        };
        let mut speaking = false;
        while let Some(clip) = clips_rx.recv().await {
            if self.interrupted.load(Ordering::Relaxed) {
                break;
            }
            if !speaking {
                self.bus.set_state("speaking");
                speaking = true;
            }
            self.bus.publish("tts", json!({"state": "speaking"}));
            let _ = self.player.play(&clip.samples, clip.rate).await;
        }
        producer.abort();
        self.bus.publish("tts", json!({"state": "done"}));
    }

    /// Say one text (announcements, questions).
    pub async fn say(&self, text: &str, language: Option<&str>) {
        let identity = self.identity();
        let clean = clean_for_speech(text);
        // Read sentence by sentence, one sentence made ahead of the one playing: the first is
        // heard in seconds, and no single request carries a long message (Gemini Live sends
        // its audio in real time, so a whole message would take as long as reading it).
        let min_chars = (voice_f64(&self.settings, "tts_chunk_chars", 180.0) / 3.0).clamp(45.0, 90.0) as usize;
        let (mut sentences, rest) = extract_sentences(&clean, min_chars);
        if !rest.trim().is_empty() {
            sentences.push(rest);
        }
        self.player.stop();
        self.interrupted.store(false, Ordering::Relaxed);
        if identity.tts_engine == "gemini_live" {
            let mut previous = String::new();
            let mut reported = false;
            for sentence in sentences {
                if self.interrupted.load(Ordering::Relaxed) {
                    break;
                }
                match self
                    .tts
                    .synthesize_and_play(&sentence, language, &identity, &previous, &self.player)
                    .await
                {
                    Ok(clip) => {
                        let seconds = clip.samples as f64 / f64::from(clip.rate.max(1));
                        tracing::info!("say: {} ({}) {seconds:.1} s", clip.engine, clip.voice);
                    }
                    Err(e) if !reported => {
                        reported = true;
                        self.bus.publish("error", json!({"message": e.to_string()}));
                    }
                    Err(_) => {}
                }
                previous = sentence;
            }
            return;
        }
        let (clips_tx, mut clips_rx) = mpsc::channel(2);
        let producer = {
            let tts = self.tts.clone();
            let language = language.map(str::to_string);
            tokio::spawn(async move {
                let mut previous = String::new();
                for sentence in sentences {
                    let clip = tts.synthesize(&sentence, language.as_deref(), &identity, &previous).await;
                    if clips_tx.send(clip).await.is_err() {
                        return;
                    }
                    previous = sentence;
                }
            })
        };
        let mut reported = false;
        while let Some(clip) = clips_rx.recv().await {
            if self.interrupted.load(Ordering::Relaxed) {
                break;
            }
            match clip {
                Ok(clip) => {
                    let seconds = clip.samples.len() as f64 / f64::from(clip.rate.max(1));
                    tracing::info!("say: {} ({}) {seconds:.1} s", clip.engine, clip.voice);
                    if let Err(e) = self.player.play(&clip.samples, clip.rate).await {
                        tracing::warn!("say: playing failed: {e}");
                        if !reported {
                            reported = true;
                            self.bus.publish("error", json!({"message": format!("audio playback: {e}")}));
                        }
                    }
                }
                // One card for a message, not one per sentence.
                Err(e) if !reported => {
                    reported = true;
                    self.bus.publish("error", json!({"message": e.to_string()}));
                }
                Err(_) => {}
            }
        }
        producer.abort();
    }

    /// A question from the permission engine, asked aloud.
    async fn ask_permission(self: &Arc<Self>, request: ConfirmationRequest) -> bool {
        let identity = self.identity();
        let arabic = self.reply_language(None) == "ar";
        let female = identity.user_gender == "female";
        // The voice did not sound like the owner's: a spoken yes does not count. And anyone
        // in the room (or a TV) can say "yes": a dangerous action is decided on the screen.
        let unknown_voice = !matches!(*self.speaker.lock().unwrap(), None | Some(Level::Known));
        if unknown_voice || request.risk == "danger" {
            let why = match (unknown_voice, arabic) {
                (true, true) => "لم أتعرّف على صوتك",
                (true, false) => "I did not recognise your voice",
                (false, true) => "هذا إجراء خطير",
                (false, false) => "This is a dangerous action",
            };
            let text = match (arabic, female) {
                (true, true) => format!("{why}: {}. وافقي عليه من الشاشة إن أردتِ.", request.summary),
                (true, false) => format!("{why}: {}. وافق عليه من الشاشة إن أردت.", request.summary),
                _ => format!("{why}: {}. Approve it on the screen.", request.summary),
            };
            self.bus.publish("confirm_voice", json!({"tool": request.tool, "summary": request.summary, "screen": true}));
            self.say(&text, Some(if arabic { "ar" } else { "en" })).await;
            futures::future::pending::<()>().await; // answered on the screen
            return false;
        }
        let question = match (arabic, female) {
            (true, true) => format!("هل تسمحين لي بـ {}؟ قولي نعم أو لا.", request.summary),
            (true, false) => format!("هل تسمح لي بـ {}؟ قل نعم أو لا.", request.summary),
            _ => format!("Do you want me to {}? Say yes or no.", request.summary),
        };
        self.bus.publish("confirm_voice", json!({"tool": request.tool, "summary": request.summary}));
        let vad = EnergyVad::default();
        for attempt in 0..2 {
            let prompt = if attempt == 0 {
                question.clone()
            } else if arabic {
                if female { "لم أفهم بوضوح، قولي نعم أو لا.".into() } else { "لم أفهم بوضوح، قل نعم أو لا.".into() }
            } else {
                "Please say yes or no.".into()
            };
            while self.player.playing() {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            self.say(&prompt, Some(if arabic { "ar" } else { "en" })).await;
            self.flush_mic().await;
            let audio = self.record(&vad).await;
            if audio.is_empty() {
                return false;
            }
            let Ok((heard, _)) = self.stt.transcribe(audio, self.speech_language(), String::new()).await else { return false };
            if let Some(answer) = verdict(&heard) {
                self.bus.publish("confirm_voice_answer", json!({"tool": request.tool, "approved": answer, "text": heard}));
                return answer;
            }
        }
        self.bus.publish("confirm_voice_answer", json!({"tool": request.tool, "approved": false, "text": ""}));
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spoken_answers() {
        assert_eq!(verdict("نعم أكيد"), Some(true));
        assert_eq!(verdict("لا؟"), Some(false));
        assert_eq!(verdict("yes, but no"), Some(false)); // a no anywhere wins
        assert_eq!(verdict("Okay."), Some(true));
        assert_eq!(verdict("ممم"), None);
    }
}
