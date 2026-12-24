//! The studio's sounds: music and effects made by local models, texts read by Jarvis's
//! voices, files of yours, and all of them laid under a video.
//!
//! - [`cards`]: the models, and which one makes what;
//! - [`run`]: the programs that run them;
//! - [`library`]: the sounds;
//! - [`mix`]: ffmpeg's part.

pub mod cards;
pub mod library;
pub mod mix;
pub mod run;

use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

use futures::future::BoxFuture;
use serde::Serialize;
use serde_json::{json, Value};
use tokio::sync::watch;

use super::engine::{Progress, CANCELLED};
use super::library::Picture;
use super::models::{ModelCard, Work};
use super::{Job, Studio, Task, Workplace, LONGEST_PROMPT};
use crate::voice::stt::wav_bytes_at;
use crate::voice::tts::AudioClip;
use cards::{Program, SoundCard};
use library::Sound;
use mix::{Mix, Track};

/// Reads a text aloud, in one of Jarvis's voices (its id; empty = the one Jarvis has now).
pub type Narrator = Arc<dyn Fn(String, String) -> BoxFuture<'static, Result<AudioClip, String>> + Send + Sync>;

/// Asked longer than wanted by this: these models end in silence, which is cut away.
const SPARE: f64 = 1.0;
const MOST_TRACKS: usize = 24;
/// A file of yours may play this long.
const LONGEST_BROUGHT: f64 = 3600.0;

/// A sound to make. Empty or None = the usual.
pub struct SoundOrder {
    /// `Music`, `Effect` or `Voice`.
    pub work: Work,
    /// The description, or the text to read.
    pub prompt: String,
    /// What is sung; empty = nobody sings.
    pub lyrics: String,
    pub seconds: Option<f64>,
    pub model: String,
    /// For `Voice`: one of [`voices`].
    pub voice: String,
    pub seed: Option<u64>,
}

impl SoundOrder {
    pub fn new(work: Work, prompt: &str) -> Self {
        Self { work, prompt: prompt.into(), lyrics: String::new(), seconds: None, model: String::new(), voice: String::new(), seed: None }
    }
}

/// One sound of a video, as ordered.
#[derive(Debug, Clone, Default, serde::Deserialize, Serialize)]
#[serde(default)]
pub struct TrackOrder {
    pub sound: String,
    pub at: f64,
    /// None = what suits its kind.
    pub volume: Option<f64>,
    pub repeat: bool,
    pub fade: bool,
}

/// Sounds to lay under a video of the studio. The video itself stays as it was.
#[derive(Debug, Clone, Default)]
pub struct MixOrder {
    pub video: String,
    pub tracks: Vec<TrackOrder>,
    /// Keep the sound the video has.
    pub keep: bool,
}

/// A checked order for a model.
pub(super) struct SoundPlan {
    work: Work,
    card: SoundCard,
    prompt: String,
    lyrics: String,
    seconds: f64,
    seed: u64,
}

pub(super) struct VoicePlan {
    text: String,
    voice: String,
}

pub(super) struct MixPlan {
    mix: Mix,
    about: Picture,
}

/// The voices that can read a text: id, name, whose and of which dialect.
pub fn voices() -> Vec<Value> {
    crate::voice::identity::dialects().values().flat_map(|dialect| dialect.voices.iter().map(move |voice| json!({
        "id": voice.id, "name": voice.label, "gender": voice.gender, "dialect": dialect.label_native, "language": dialect.language,
    }))).collect()
}

impl Studio {
    fn sound_plan(&self, order: &SoundOrder) -> Result<SoundPlan, String> {
        let prompt = order.prompt.trim();
        if prompt.is_empty() {
            return Err("describe the sound".into());
        }
        if prompt.chars().count() > LONGEST_PROMPT || order.lyrics.chars().count() > LONGEST_PROMPT {
            return Err(format!("the description is longer than {LONGEST_PROMPT} characters"));
        }
        let card = if order.model.trim().is_empty() { self.sound_models.for_work(order.work)? } else { self.sound_models.find(&order.model)? };
        card.must(order.work)?;
        if !order.lyrics.trim().is_empty() && card.engine != Program::Acestep {
            return Err(format!("{} cannot sing; choose another model for it", card.name));
        }
        if let Some(program) = self.programs.missing(card.engine) {
            return Err(format!("the sound program is not at {} ([studio] in jarvis.toml)", program.display()));
        }
        let missing = self.sound_models.missing(&card);
        if !missing.is_empty() {
            return Err(format!("{} needs files that are not in {}: {}", card.name, self.sound_models.folder().display(), missing.join(", ")));
        }
        let seconds = order.seconds.unwrap_or(card.seconds);
        if !(0.5..=card.max_seconds).contains(&seconds) {
            return Err(format!("{} makes sounds of 0.5 to {} seconds", card.name, card.max_seconds));
        }
        let seed = order.seed.unwrap_or_else(|| u64::from(rand::random::<u32>() >> 1));
        Ok(SoundPlan { work: order.work, card, prompt: prompt.into(), lyrics: order.lyrics.trim().into(), seconds, seed })
    }

    /// Told from the last sound by this model.
    fn expected_sound(&self, plan: &SoundPlan) -> Option<f64> {
        let last = self.sounds.all().into_iter().find(|s| s.model == plan.card.name && s.seconds > 0.0 && s.length > 0.0)?;
        // Short ones take nearly as long as longer ones: most of it is reading the model.
        Some(last.seconds * (plan.seconds / last.length).max(0.8))
    }

    /// How long that sound would take, told from the last one. Starts nothing.
    pub fn estimate_sound(&self, order: &SoundOrder) -> Result<Option<f64>, String> {
        self.sound_plan(order).map(|plan| self.expected_sound(&plan))
    }

    /// Make a sound in the background, when its turn comes.
    pub fn start_sound(self: &Arc<Self>, order: SoundOrder) -> Result<Job, String> {
        if order.work == Work::Voice {
            let (text, voice) = (order.prompt.trim().to_string(), order.voice.trim().to_string());
            if text.is_empty() {
                return Err("write the text to read".into());
            }
            if text.chars().count() > LONGEST_PROMPT {
                return Err(format!("the description is longer than {LONGEST_PROMPT} characters"));
            }
            let name = if voice.is_empty() { String::new() } else { crate::voice::identity::find_voice(&voice).ok_or("no such voice")?.label.clone() };
            return self.queue(Work::Voice, text.clone(), name, None, Task::Voice(VoicePlan { text, voice }));
        }
        let plan = self.sound_plan(&order)?;
        let expected = self.expected_sound(&plan);
        self.queue(plan.work, plan.prompt.clone(), plan.card.name.clone(), expected, Task::Sound(Box::new(plan)))
    }

    /// Lay sounds under a video, in the background: a new video comes out.
    pub fn start_mix(self: &Arc<Self>, order: MixOrder) -> Result<Job, String> {
        let video = self.library.get(&order.video).ok_or("no such picture in the studio")?;
        let (Some(footage), Some(file)) = (&video.video, self.library.video_file(&order.video)) else {
            return Err("that is a picture: choose a video".into());
        };
        if order.tracks.is_empty() {
            return Err("choose the sounds of the video".into());
        }
        if order.tracks.len() > MOST_TRACKS {
            return Err(format!("a video takes at most {MOST_TRACKS} sounds"));
        }
        let tracks = order.tracks.iter().map(|track| {
            let sound = self.sounds.get(&track.sound).ok_or("no such sound")?;
            let file = self.sounds.file(&track.sound).ok_or("no such sound")?;
            let volume = track.volume.unwrap_or_else(|| mix::usual_volume(&sound));
            Ok(Track { file, work: sound.work, length: sound.length, at: track.at, volume, repeat: track.repeat, fade: track.fade })
        }).collect::<Result<Vec<Track>, String>>()?;
        let mix = Mix { video: file, length: footage.length, keep: order.keep, tracks };
        mix.check()?;
        let about = Picture { prompt: video.prompt.clone(), parent: Some(video.id.clone()), video: video.video.clone(), ..Default::default() };
        self.queue(Work::Mix, video.prompt, String::new(), None, Task::Mix(Box::new(MixPlan { mix, about })))
    }

    pub(super) async fn make_sound(&self, id: &str, plan: SoundPlan, stop: watch::Receiver<bool>) -> Result<Sound, String> {
        let from = Instant::now();
        self.update(id, |job| job.stage = "reading".into());
        let mut early = stop.clone();
        let sent = tokio::select! {
            biased;
            _ = early.wait_for(|stop| *stop) => return Err(CANCELLED.into()),
            sent = self.in_english(&plan.prompt) => sent,
        };
        self.update(id, |job| job.stage = "starting".into());
        self.engine.make_way(plan.card.memory_gb).await?;
        let place = Workplace::new(&self.folder, id).map_err(|e| e.to_string())?;
        let files = plan.card.files.iter().map(|(part, file)| (part.as_str(), self.sound_models.path_of(file))).collect();
        let seconds = (plan.seconds + SPARE).clamp(plan.card.min_seconds, plan.card.max_seconds.max(plan.seconds));
        let wish = run::Wish { card: &plan.card, files, prompt: &sent, lyrics: &plan.lyrics, seconds, seed: plan.seed };
        let mut tell = |Progress { stage, done, total }| self.update(id, |job| (job.stage, job.done, job.total) = (stage, done, total));
        let raw = wish.make(&self.programs, &place.0, stop, &mut tell).await?;
        self.update(id, |job| (job.stage, job.done, job.total) = ("joining".into(), None, None));
        let about = Sound {
            work: Some(plan.work), sent, prompt: plan.prompt, lyrics: plan.lyrics, model: plan.card.name, seed: plan.seed, ..Default::default()
        };
        self.keep_sound(&place, &raw, Some(plan.seconds), about, from).await
    }

    pub(super) async fn read_aloud(&self, id: &str, plan: VoicePlan) -> Result<Sound, String> {
        let from = Instant::now();
        self.update(id, |job| job.stage = "speaking".into());
        let clip = (self.narrator)(plan.text.clone(), plan.voice).await?;
        let place = Workplace::new(&self.folder, id).map_err(|e| e.to_string())?;
        let raw = place.file("voice.wav");
        tokio::fs::write(&raw, wav_bytes_at(&clip.samples, clip.rate)).await.map_err(|e| e.to_string())?;
        let about = Sound { work: Some(Work::Voice), prompt: plan.text, model: format!("{} · {}", clip.voice, clip.engine), ..Default::default() };
        self.keep_sound(&place, &raw, Some(LONGEST_BROUGHT), about, from).await
    }

    async fn keep_sound(&self, place: &Workplace, raw: &Path, made: Option<f64>, mut about: Sound, from: Instant) -> Result<Sound, String> {
        let file = place.file("kept.flac");
        about.length = mix::tidy(raw, &file, made).await?;
        about.seconds = from.elapsed().as_secs_f64();
        self.sounds.add(&file, about)
    }

    pub(super) async fn mix(&self, id: &str, plan: MixPlan) -> Result<Picture, String> {
        let from = Instant::now();
        self.update(id, |job| job.stage = "mixing".into());
        let place = Workplace::new(&self.folder, id).map_err(|e| e.to_string())?;
        let file = place.file("mixed.mp4");
        plan.mix.make(&file).await?;
        self.keep_video(&place, &file, Picture { seconds: from.elapsed().as_secs_f64(), ..plan.about }).await
    }

    /// Bring a sound of yours (or the sound of a video of yours) into the studio.
    pub async fn bring_sound(&self, bytes: Vec<u8>, name: &str) -> Result<Sound, String> {
        let place = Workplace::new(&self.folder, &super::library::new_id()).map_err(|e| e.to_string())?;
        let raw = place.file("brought");
        tokio::fs::write(&raw, bytes).await.map_err(|e| e.to_string())?;
        match mix::length(&raw).await {
            None => return Err("there is no sound in that file that can be read".into()),
            Some(long) if long > LONGEST_BROUGHT => return Err("the sound is longer than an hour".into()),
            Some(_) => {}
        }
        // Made elsewhere: it tells nothing of how long work takes here.
        let mut about = Sound { prompt: name.trim().chars().take(200).collect(), ..Default::default() };
        let file = place.file("kept.flac");
        about.length = mix::tidy(&raw, &file, None).await?;
        self.sounds.add(&file, about)
    }

    /// What the page shows of sounds.
    pub(super) fn sound_overview(&self) -> Value {
        let chosen = |work| self.sound_models.for_work(work).map(|c| c.id).unwrap_or_default();
        let parts: Value = Program::ALL.iter().map(|p| (json!(p).as_str().unwrap_or_default().to_string(), json!(p.parts()))).collect::<serde_json::Map<_, _>>().into();
        let gone: Vec<_> = self.sound_models.all().iter().filter_map(|card| self.programs.missing(card.engine)).collect();
        json!({
            "sounds": self.sounds.all(), "models": super::shown_cards(&self.sound_models), "parts": parts, "voices": voices(),
            "chosen": {"music": chosen(Work::Music), "effect": chosen(Work::Effect)}, "missing": gone.first(),
        })
    }
}

#[cfg(test)]
pub mod tests;
