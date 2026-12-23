//! The voice loop: wake word → listen until a pause → transcribe → stream the reply into
//! sentences → speak them, one ahead of the other. Speaking over a reply (with
//! headphones or echo cancellation) interrupts it; the dashboard's stop button always
//! does. Questions from the permission engine are asked aloud: a spoken yes/no answers
//! ordinary ones, a dangerous action is only ever approved on the screen.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use tokio::sync::{mpsc, Mutex, Notify};

use super::audio::{self, Mic, Player, BLOCK_MS};
use super::identity::{self, Identity};
use super::aec;
use super::speaker::{Level, SpeakerId, SPEAKER};
use super::stt::{EnergyVad, Transcriber};
use super::tts::{clean_for_speech, extract_sentences, strip_audio_tags, AudioClip, TtsEngine};
use super::endpoint::{End, Endpoint};
use super::wake::{WakeGate, WakeWord, WAKE_FRAMES};
use crate::assistant::{load_profile, Assistant};
use crate::config::Settings;
use crate::events::EventBus;
use crate::permissions::{ConfirmationRequest, PermissionManager};

/// How long a reply may take to start before a short phrase fills the wait
/// (`[voice] phrase_after_ms`; 0 turns the phrases off).
const PHRASE_AFTER_MS: f64 = 1200.0;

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
    /// The microphone to record from (the echo canceller's with `echo_guard = "aec"`).
    input_device: String,
    /// The echo canceller is in use; None when it is not asked for, Err when it failed.
    aec: Option<Result<(), String>>,
    /// Talking over a reply interrupts it (only where Jarvis cannot hear itself).
    barge_in: bool,
    barge_vad: EnergyVad,
    /// A permission question is being asked: the barge-in watch leaves the microphone alone.
    asking: AtomicBool,
    /// The speech that interrupted a reply: the start of the next question.
    barge_preroll: std::sync::Mutex<Vec<i16>>,
    /// Whose voice it is, with `[voice] speaker_id = true`.
    speaker_id: Option<Arc<SpeakerId>>,
    /// The level of the turn being answered (None: not checked). Kept here as well as in
    /// the task-local, since the voice confirmer answers from another task.
    speaker: std::sync::Mutex<Option<Level>>,
    /// When each step of the turn being answered happened (see `TurnClock`).
    clock: std::sync::Mutex<TurnClock>,
}

/// Where a voice turn's time goes: the speech ended, its words were read, the model wrote
/// its first word, the first sound played (a short phrase counts), the reply itself began.
#[derive(Default, Clone, Copy)]
struct TurnClock {
    heard: Option<Instant>,
    read: Option<Instant>,
    first_word: Option<Instant>,
    first_sound: Option<Instant>,
    first_reply_sound: Option<Instant>,
}

impl TurnClock {
    fn mark(slot: &mut Option<Instant>) {
        slot.get_or_insert_with(Instant::now);
    }

    /// Milliseconds from the end of speech to each step; None when the turn was not timed.
    fn report(&self) -> Option<Value> {
        let heard = self.heard?;
        let ms = |at: Option<Instant>| at.map(|t| t.duration_since(heard).as_millis() as u64);
        Some(json!({
            "transcribed_ms": ms(self.read),
            "first_word_ms": ms(self.first_word),
            "first_sound_ms": ms(self.first_sound),
            "reply_sound_ms": ms(self.first_reply_sound),
        }))
    }
}

impl VoicePipeline {
    pub fn new(settings: Settings, assistant: Arc<Assistant>, bus: EventBus, permissions: PermissionManager) -> Arc<Self> {
        let data = settings.app.data_path();
        let mut stt = Transcriber::new(&voice_str(&settings, "stt_engine"), &data, voice_f64(&settings, "stt_beam", 1.0) as i32);
        if voice_bool(&settings, "stt_quick", true) {
            stt = stt.quick_first(&data);
        }
        if let Some(percent) = load_profile(&settings)["voice"]["speaking_volume"].as_u64() {
            super::audio::set_speaking_volume(percent as u32);
        }
        let speaker_id = voice_bool(&settings, "speaker_id", false).then(|| Arc::new(SpeakerId::from_settings(&settings)));
        let guard = voice_str(&settings, "echo_guard");
        let aec = (guard == "aec").then(aec::ensure);
        let cancelled = matches!(aec, Some(Ok(())));
        let (input_device, output_device) = if cancelled {
            (aec::SOURCE.to_string(), aec::SINK.to_string())
        } else {
            (voice_str(&settings, "input_device"), voice_str(&settings, "output_device"))
        };
        let barge_in = voice_bool(&settings, "barge_in", true)
            && match guard.as_str() {
                "headphones" => true,
                "aec" => cancelled, // off again if the canceller could not be loaded
                "speakers" => false,
                _ => aec::private_output(&output_device),
            };
        // Little of Jarvis gets back to the microphone: quieter speech counts.
        let quiet_mic = guard == "headphones" || cancelled;
        let barge_vad = if quiet_mic { EnergyVad::new(0.020, 6.0) } else { EnergyVad::new(0.032, 7.5) };
        Arc::new(Self {
            tts: Arc::new(TtsEngine::new(settings.clone(), Some(bus.clone()))),
            stt: Arc::new(stt),
            player: Player::new(&output_device),
            settings,
            assistant,
            bus,
            permissions,
            running: Arc::new(AtomicBool::new(false)),
            interrupt: Arc::new(Notify::new()),
            interrupted: Arc::new(AtomicBool::new(false)),
            mic: Arc::new(Mutex::new(None)),
            task: std::sync::Mutex::new(None),
            input_device,
            aec,
            barge_in,
            barge_vad,
            asking: AtomicBool::new(false),
            barge_preroll: std::sync::Mutex::new(vec![]),
            speaker_id,
            speaker: std::sync::Mutex::new(None),
            clock: std::sync::Mutex::new(TurnClock::default()),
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
        *self.mic.lock().await = Some(Mic::start(&self.input_device)?);
        self.running.store(true, Ordering::Relaxed);
        self.attach_confirmer();
        self.warm_phrases();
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
        let barge = match (&self.aec, self.barge_in) {
            (Some(Err(e)), _) => Some(("error", format!("echo cancellation unavailable: {e}"))),
            (Some(Ok(())), _) => Some(("log", "barge-in enabled (echo cancellation)".into())),
            (None, true) => Some(("log", "barge-in enabled (private/headphone output)".into())),
            (None, false) if voice_bool(&self.settings, "barge_in", true) => {
                Some(("log", "barge-in idle: set voice.echo_guard = 'headphones' or 'aec' to enable it".into()))
            }
            _ => None,
        };
        if let Some((kind, message)) = barge {
            self.bus.publish(kind, json!({"message": message}));
        }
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
        let mut gate = WakeGate::new(voice_f64(&self.settings, "wake_frames", f64::from(WAKE_FRAMES)) as u32);
        while self.active() {
            let Some(wake_model) = wake.as_mut() else {
                self.turn(&mut vad, false).await;
                continue;
            };
            let Some(frame) = self.next_frame().await else { break };
            if frame.is_empty() {
                continue;
            }
            let score = wake_model.score(&frame)?;
            if gate.heard(score, threshold) {
                self.bus.publish("wake", json!({"score": (score * 1000.0).round() / 1000.0}));
                self.bus.set_state("listening");
                if voice_bool(&self.settings, "wake_chime", true) {
                    let _ = self.player.play(&audio::chime(), audio::RATE).await;
                    self.flush_mic().await;
                }
                self.turn(&mut vad, true).await;
                gate.rest();
            } else {
                vad.update_noise(&frame);
            }
        }
        Ok(())
    }

    /// Record until the speaker pauses; empty when nobody spoke. `start` is speech already
    /// heard (the words that interrupted a reply).
    async fn record(&self, vad: &mut EnergyVad, start: Vec<i16>) -> Vec<i16> {
        self.record_within(vad, start, Duration::from_secs(5)).await
    }

    /// As `record`, giving up when nobody spoke within `wait`.
    async fn record_within(&self, vad: &mut EnergyVad, start: Vec<i16>, wait: Duration) -> Vec<i16> {
        let silence_ms = voice_f64(&self.settings, "silence_ms", 700.0) as u32;
        let max = Duration::from_secs_f64(voice_f64(&self.settings, "max_record_s", 20.0));
        let started = Instant::now();
        let mut endpoint = Endpoint::new(silence_ms, &start);
        let mut audio = start;
        while self.active() && started.elapsed() < max {
            let Some(frame) = self.next_frame().await else { break };
            if frame.is_empty() {
                continue;
            }
            audio.extend_from_slice(&frame);
            match endpoint.frame(audio::rms(&frame), vad.is_speech(&frame)) {
                Some(End::Silence) => break,
                Some(End::Noise(level)) => {
                    // That is the room now: the next words have to rise above it.
                    vad.noise_floor = vad.noise_floor.max(level);
                    break;
                }
                None => {}
            }
            if !endpoint.speech() && started.elapsed() > wait {
                return vec![]; // woken, but nobody spoke
            }
        }
        if endpoint.speech() { audio } else { vec![] }
    }

    /// How long the microphone stays open after a reply to a wake word (0: not at all).
    fn follow_up(&self) -> Duration {
        let chosen = load_profile(&self.settings)["voice"]["follow_up"].as_bool();
        let on = chosen.unwrap_or_else(|| voice_bool(&self.settings, "follow_up", true));
        let seconds = voice_f64(&self.settings, "follow_up_s", 4.0);
        if on { Duration::from_secs_f64(seconds.clamp(0.0, 15.0)) } else { Duration::ZERO }
    }

    /// One conversation: the question, the questions said over the answers, and with
    /// `woken` the questions asked right after an answer without the wake word.
    async fn turn(self: &Arc<Self>, vad: &mut EnergyVad, woken: bool) {
        self.bus.set_state("listening");
        let mut audio = self.record(vad, vec![]).await;
        // Each pass answers one question; talking over the answer asks the next one.
        let mut follow_up = false;
        while !audio.is_empty() && self.active() {
            *self.clock.lock().unwrap() = TurnClock { heard: Some(Instant::now()), ..Default::default() };
            self.bus.set_state("thinking");
            let language = self.speech_language();
            let hint = self.stt_hint(language.as_deref());
            let audio_copy = if self.speaker_id.is_some() { audio.clone() } else { vec![] };
            let (text, spoken) = match self.stt.transcribe(audio, language, hint).await {
                Ok(result) => result,
                Err(e) => {
                    self.bus.publish("error", json!({"message": format!("speech-to-text: {e}")}));
                    break;
                }
            };
            if text.trim().is_empty() {
                break;
            }
            TurnClock::mark(&mut self.clock.lock().unwrap().read);
            if std::mem::replace(&mut follow_up, true) && crate::instant::is_stop(&text) {
                break; // talking over the reply already stopped it
            }
            // The follow-up may be someone else: each question is checked on its own.
            let level = self.identify(audio_copy).await;
            *self.speaker.lock().unwrap() = level;
            let barged = match level {
                Some(level) => SPEAKER.scope(level, self.converse(&text, spoken.as_deref())).await,
                None => self.converse(&text, spoken.as_deref()).await,
            };
            *self.speaker.lock().unwrap() = None;
            self.bus.set_state("listening");
            if barged {
                let start = std::mem::take(&mut *self.barge_preroll.lock().unwrap());
                audio = self.record(&mut EnergyVad::default(), start).await;
                continue;
            }
            let wait = if woken { self.follow_up() } else { Duration::ZERO };
            if wait.is_zero() {
                break;
            }
            self.bus.publish("follow_up", json!({"seconds": wait.as_secs_f64()}));
            audio = self.record_within(vad, vec![], wait).await;
        }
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

    // -- held-key turns (point and ask) ------------------------------------------------
    /// A microphone of its own, on the input the voice loop uses, for a turn recorded while
    /// a key is held.
    pub fn open_mic(&self) -> std::io::Result<Mic> {
        Mic::start(&self.input_device)
    }

    /// Load the speech-to-text model ahead of the first turn (it takes a while once).
    pub async fn warm_up(&self) -> anyhow::Result<()> {
        let problem = self.stt.problem();
        if !problem.is_empty() {
            anyhow::bail!(problem);
        }
        let stt = self.stt.clone();
        tokio::task::spawn_blocking(move || stt.warm_up()).await?
    }

    /// The words in `audio`, and the language they were spoken in.
    pub async fn transcribe(&self, audio: Vec<i16>) -> anyhow::Result<(String, Option<String>)> {
        let language = self.speech_language();
        let hint = self.stt_hint(language.as_deref());
        self.stt.transcribe(audio, language, hint).await
    }

    /// Answer aloud a question that comes with images (what the user showed on the screen).
    /// Nothing listens for barge-in here: the key is held again to ask the next question.
    pub async fn answer_with_images(self: &Arc<Self>, turn: crate::assistant::UserTurn, spoken: Option<&str>) {
        let language = self.reply_language(spoken);
        self.tts.set_serious(identity::is_serious(&turn.text));
        let (tx, rx) = mpsc::unbounded_channel::<String>();
        let speaker = {
            let me = self.clone();
            tokio::spawn(async move { me.speak_stream(rx, &language).await })
        };
        let send = move |delta: &str| {
            let _ = tx.send(delta.to_string());
        };
        self.interrupted.store(false, Ordering::Relaxed);
        if let Err(e) = self.assistant.ask_turn(turn, Some(&send), true).await {
            tracing::warn!("point reply failed: {}", e.message);
        }
        drop(send);
        let _ = speaker.await;
    }

    /// Answer `text` aloud: the reply streams into sentences that are spoken in order.
    /// True when the user talked over it (the reply stopped; their words are in
    /// `barge_preroll`).
    pub async fn converse(self: &Arc<Self>, text: &str, spoken: Option<&str>) -> bool {
        let language = self.reply_language(spoken);
        self.tts.set_serious(identity::is_serious(text));
        let (tx, rx) = mpsc::unbounded_channel::<String>();
        let speaker = {
            let me = self.clone();
            let language = language.clone();
            tokio::spawn(async move { me.speak_stream(rx, &language).await })
        };
        tokio::pin!(speaker);
        let send = move |delta: &str| {
            TurnClock::mark(&mut self.clock.lock().unwrap().first_word);
            let _ = tx.send(delta.to_string());
        };
        self.interrupted.store(false, Ordering::Relaxed);
        let mut barged = {
            let ask = self.assistant.ask_full(text, Some(&send), true);
            tokio::select! {
                answered = ask => {
                    if let Err(e) = answered {
                        tracing::warn!("voice reply failed: {}", e.message);
                    }
                    false
                }
                // The rest of the reply is not wanted: stop writing it too.
                barged = self.barge_watch() => barged,
            }
        };
        drop(send);
        if !barged {
            // The last sentences may still be playing.
            barged = tokio::select! {
                _ = &mut speaker => false,
                barged = self.barge_watch() => barged,
            };
        }
        let _ = speaker.await;
        let clock = std::mem::take(&mut *self.clock.lock().unwrap());
        if let Some(report) = clock.report() {
            self.bus.publish("voice_timing", report);
        }
        if !barged {
            self.flush_mic().await;
        }
        barged
    }

    /// Wait until the user talks over the reply being played, then stop it. Only frames heard
    /// while audio plays count, so talk during thinking or tool calls cuts nothing short.
    /// Never returns while barge-in is off; false when the voice loop stops.
    async fn barge_watch(&self) -> bool {
        if !self.barge_in {
            return std::future::pending().await;
        }
        let needed = voice_f64(&self.settings, "barge_in_ms", 350.0) as u32;
        let (mut speech_ms, mut preroll) = (0u32, Vec::<Vec<i16>>::new());
        while self.active() {
            if self.asking.load(Ordering::Relaxed) {
                // The permission question records its own answer.
                tokio::time::sleep(Duration::from_millis(100)).await;
                (speech_ms, preroll) = (0, vec![]);
                continue;
            }
            let Some(frame) = self.next_frame().await else { break };
            if frame.is_empty() || !self.player.playing() {
                (speech_ms, preroll) = (0, vec![]);
                continue;
            }
            let loud = self.barge_vad.is_speech(&frame);
            preroll.push(frame);
            if preroll.len() > 20 {
                preroll.remove(0); // about 1.6 s
            }
            if loud {
                speech_ms += BLOCK_MS;
            } else {
                speech_ms = 0;
                // A short lead-in only: earlier frames hold Jarvis's own voice.
                preroll.drain(..preroll.len().saturating_sub(2));
            }
            if speech_ms >= needed {
                *self.barge_preroll.lock().unwrap() = preroll.concat();
                self.interrupted.store(true, Ordering::Relaxed);
                self.interrupt.notify_waiters();
                self.player.stop();
                self.bus.publish("barge_in", json!({}));
                return true;
            }
        }
        false
    }

    /// Say this voice's short phrases ahead of time, in the background (see `speak_stream`).
    fn warm_phrases(&self) {
        if voice_f64(&self.settings, "phrase_after_ms", PHRASE_AFTER_MS) <= 0.0 {
            return;
        }
        let (tts, identity) = (self.tts.clone(), self.identity());
        tokio::spawn(async move { tts.warm_phrases(&identity).await });
    }

    /// What is being said, written on the screen while it is heard (the overlay shows it
    /// at the bottom of each monitor). `[voice] captions = false` turns it off.
    fn caption(&self, sentence: &str, seconds: f64) {
        if !voice_bool(&self.settings, "captions", true) {
            return;
        }
        let text = strip_audio_tags(sentence);
        let text = text.trim();
        if !text.is_empty() {
            // A little longer than the sound: the next sentence replaces it anyway.
            self.bus.publish("caption", json!({"phase": "show", "text": text, "seconds": seconds.ceil() as u64 + 1}));
        }
    }

    /// Cut off: the caption goes with the voice.
    fn caption_gone(&self) {
        if voice_bool(&self.settings, "captions", true) {
            self.bus.publish("caption", json!({"phase": "hide"}));
        }
    }

    /// Play one clip with its caption.
    async fn play_said(&self, clip: &AudioClip, said: &str) -> std::io::Result<()> {
        // Which engine and voice said each sentence: a reply that changes voice shows here.
        tracing::info!("speak: {} ({})", clip.engine, clip.voice);
        self.caption(said, clip.samples.len() as f64 / f64::from(clip.rate.max(1)));
        self.player.play(&clip.samples, clip.rate).await
    }

    async fn speak_stream(self: &Arc<Self>, mut rx: mpsc::UnboundedReceiver<String>, language: &str) {
        let identity = self.identity();
        // A changed voice gets its phrases ready for the next turns.
        self.warm_phrases();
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
                        let clip = tts.synthesize(&clean, Some(&language), &identity, &previous).await.ok()?;
                        Some((clip, clean))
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
        // A reply slow to start (tools, a long think) opens with a short phrase said ahead
        // of time: "one sec", "let me check". Once per turn; none when it is quick.
        let after = voice_f64(&self.settings, "phrase_after_ms", PHRASE_AFTER_MS);
        let mut first = None;
        if after > 0.0 {
            match tokio::time::timeout(Duration::from_millis(after as u64), clips_rx.recv()).await {
                Ok(clip) => first = Some(clip),
                Err(_) => {
                    if let Some(phrase) = self.tts.ready_phrase(&identity, language) {
                        if !self.interrupted.load(Ordering::Relaxed) {
                            self.bus.set_state("speaking");
                            speaking = true;
                            self.bus.publish("tts", json!({"state": "speaking", "phrase": true}));
                            TurnClock::mark(&mut self.clock.lock().unwrap().first_sound);
                            let _ = self.player.play(&phrase.samples, phrase.rate).await;
                        }
                    }
                }
            }
        }
        loop {
            let next = match first.take() {
                Some(clip) => clip,
                None => clips_rx.recv().await,
            };
            let Some((clip, said)) = next else { break };
            if self.interrupted.load(Ordering::Relaxed) {
                break;
            }
            if !speaking {
                self.bus.set_state("speaking");
                speaking = true;
            }
            self.bus.publish("tts", json!({"state": "speaking"}));
            {
                let mut clock = self.clock.lock().unwrap();
                TurnClock::mark(&mut clock.first_sound);
                TurnClock::mark(&mut clock.first_reply_sound);
            }
            let _ = self.play_said(&clip, &said).await;
        }
        producer.abort();
        if self.interrupted.load(Ordering::Relaxed) {
            self.caption_gone();
        }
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
                // Played as it arrives, so its length is not known yet: about 14 letters a second.
                self.caption(&sentence, sentence.chars().count() as f64 / 14.0);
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
                    if clips_tx.send(clip.map(|clip| (clip, sentence.clone()))).await.is_err() {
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
                Ok((clip, said)) => {
                    let seconds = clip.samples.len() as f64 / f64::from(clip.rate.max(1));
                    tracing::info!("say: {} ({}) {seconds:.1} s", clip.engine, clip.voice);
                    if let Err(e) = self.play_said(&clip, &said).await {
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
        if self.interrupted.load(Ordering::Relaxed) {
            self.caption_gone();
        }
    }

    /// A question from the permission engine, asked aloud.
    async fn ask_permission(self: &Arc<Self>, request: ConfirmationRequest) -> bool {
        /// Clears the flag however the question ends (it may wait forever and be dropped).
        struct Asking<'a>(&'a AtomicBool);
        impl Drop for Asking<'_> {
            fn drop(&mut self) {
                self.0.store(false, Ordering::Relaxed);
            }
        }
        self.asking.store(true, Ordering::Relaxed);
        let _asking = Asking(&self.asking);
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
        let mut vad = EnergyVad::default();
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
            let audio = self.record(&mut vad, vec![]).await;
            if audio.is_empty() {
                return false;
            }
            let Ok((heard, _)) = self.stt.transcribe_carefully(audio, self.speech_language()).await else { return false };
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
