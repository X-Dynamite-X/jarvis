//! The studio: pictures and videos made and changed on this computer, by an open-source
//! engine and whatever model you choose.
//!
//! - [`models`]: the models as cards, and which one does which work;
//! - [`engine`]: the program that draws;
//! - [`area`]: changing one thing and nothing else;
//! - [`library`]: the pictures and videos;
//! - [`video`]: films joined from them, and the files of videos;
//! - [`tools`]: what Jarvis itself may do here.
//!
//! One thing is made at a time, in the order asked: the computer cannot bear two.

pub mod area;
pub mod engine;
pub mod library;
pub mod models;
pub mod tools;
pub mod video;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use base64::Engine as _;
use image::{GrayImage, RgbImage};
use serde::Serialize;
use serde_json::{json, Value};
use tokio::sync::watch;

use crate::config::Settings;
use crate::events::EventBus;
use crate::quick::QuickModel;
use area::Rect;
use engine::{Engine, Progress, CANCELLED};
use library::{Library, Picture};
use models::{Card, Models, Work, SMALLEST};
use video::{Film, Footage, Movement, Part};

/// Finished jobs remembered for the page.
const REMEMBERED: usize = 20;
/// Waiting jobs; more are a mistake.
const MOST_WAITING: usize = 10;
const LONGEST_PROMPT: usize = 4000;
/// A film's longer side: the usual one and the longest.
const FILM_SIZE: u32 = 1280;
const FILM_LARGEST: u32 = 1920;
/// How long a film shows each picture, unless asked otherwise.
const FILM_SECONDS: f64 = 4.0;
/// A clip's time grows faster than its pixels: 12 times the pixels took about 26 times as
/// long with FastWan 2.2 (measured 2026-12-16).
const CLIP_GROWTH: f64 = 1.3;

/// Ready-made looks: what is added to the prompt.
pub const STYLES: &[(&str, &str)] = &[
    ("cinematic", "cinematic film still, dramatic lighting, shallow depth of field, 35mm lens, color graded"),
    ("photo", "realistic photograph, natural light, sharp focus, fine detail, 50mm lens"),
    ("portrait", "professional portrait photograph, soft studio lighting, 85mm lens, blurred background"),
    ("product", "commercial product photography, clean seamless background, softbox lighting, crisp reflections"),
    ("anime", "anime illustration, clean line art, vivid colors, detailed background"),
    ("cartoon", "cartoon illustration, bold outlines, flat bright colors, exaggerated friendly shapes"),
    ("comic", "comic book panel, inked lines, halftone shading, dynamic composition"),
    ("pixel", "pixel art, 16-bit video game sprite style, large visible square pixels, limited color palette, no anti-aliasing"),
    ("3d", "polished 3D render, soft global illumination, smooth materials"),
    ("watercolor", "watercolor painting, soft washes, visible paper texture, bleeding edges"),
    ("oil", "oil painting on canvas, visible thick brush strokes, rich colors"),
    ("sketch", "pencil sketch on white paper, hand-drawn lines, cross-hatching, black and white"),
    ("game", "video game asset, clear silhouette, plain background, stylized"),
    ("logo", "minimal flat vector logo, simple shapes, plain background, high contrast"),
];

/// Width to height.
pub const SHAPES: &[(&str, f64)] = &[("square", 1.0), ("landscape", 4.0 / 3.0), ("wide", 16.0 / 9.0), ("portrait", 3.0 / 4.0), ("tall", 9.0 / 16.0)];

/// Where a picture is to change.
pub enum Place {
    /// Wherever the model's answer really differs.
    Found,
    /// The picture as a whole (its style, its background).
    Whole,
    /// Only where this mask (as large as the picture) is white.
    Marked(GrayImage),
}

pub struct Source {
    pub picture: String,
    pub place: Place,
}

/// What to make. Empty or None = the usual.
#[derive(Default)]
pub struct Order {
    pub prompt: String,
    pub model: String,
    /// The longer side.
    pub size: Option<u32>,
    pub shape: String,
    pub style: String,
    pub seed: Option<u64>,
    /// The picture to change; None = a new one. For a clip: the picture it begins with.
    pub source: Option<Source>,
    /// A clip instead of a picture, and how long it plays.
    pub video: bool,
    pub seconds: Option<f64>,
}

/// Pictures and clips of the studio to join, in this order.
#[derive(Default)]
pub struct FilmOrder {
    pub title: String,
    pub parts: Vec<String>,
    /// How long each picture is shown; a clip plays as long as it is.
    pub seconds: Option<f64>,
    pub movement: String,
    /// One part turns softly into the next.
    pub fade: bool,
    /// Empty = the shape of the first part.
    pub shape: String,
    pub size: Option<u32>,
    /// An audio file's bytes.
    pub sound: Option<Vec<u8>>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Job {
    pub id: String,
    pub work: Work,
    pub prompt: String,
    pub model: String,
    /// "waiting" | "working" | "done" | "failed" | "cancelled"
    pub state: &'static str,
    pub stage: String,
    pub done: Option<u64>,
    pub total: Option<u64>,
    /// When the drawing began.
    pub started: Option<f64>,
    /// How long the last picture like it took.
    pub expected: Option<f64>,
    pub picture: Option<String>,
    pub error: String,
}

impl Job {
    fn is_over(&self) -> bool {
        matches!(self.state, "done" | "failed" | "cancelled")
    }
}

struct Entry {
    job: Job,
    stop: watch::Sender<bool>,
}

/// A checked order, ready to be drawn.
struct Plan {
    card: Card,
    size: u32,
    ratio: f64,
    style: &'static str,
    seed: u64,
    prompt: String,
    source: Option<Source>,
    /// Set for a clip.
    footage: Option<Footage>,
}

impl Plan {
    fn clip_size(&self) -> (u32, u32) {
        on_grid(self.size, self.ratio, self.card.video.as_ref().map_or(16, |clips| clips.grid))
    }
}

struct FilmPlan {
    title: String,
    film: Film,
    sound: Option<Vec<u8>>,
}

enum Task {
    Draw(Box<Plan>),
    Film(FilmPlan),
}

/// A folder for half-made files, gone with the work.
struct Workplace(PathBuf);

impl Workplace {
    fn new(studio: &Path, job: &str) -> std::io::Result<Self> {
        use std::os::unix::fs::DirBuilderExt;
        let folder = studio.join(format!("making-{job}"));
        std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&folder)?;
        Ok(Self(folder))
    }

    fn file(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for Workplace {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub struct Studio {
    folder: PathBuf,
    pub models: Models,
    pub library: Library,
    pub engine: Engine,
    jobs: Mutex<Vec<Entry>>,
    /// Held by the job that draws; the others wait for it in turn.
    turn: tokio::sync::Mutex<()>,
    last_work: Mutex<Instant>,
    idle: Duration,
    translate: bool,
    quick: Arc<QuickModel>,
    bus: EventBus,
}

fn step(length: f64, grid: u32) -> u32 {
    ((length / f64::from(grid)).round() as u32 * grid).max(64)
}

/// The size to draw at: `size` is the longer side, in steps the models can draw.
fn dimensions(size: u32, ratio: f64) -> (u32, u32) {
    on_grid(size, ratio, 16)
}

fn on_grid(size: u32, ratio: f64, grid: u32) -> (u32, u32) {
    let (long, short) = (f64::from(size), f64::from(size) * ratio.min(1.0 / ratio));
    if ratio >= 1.0 { (step(long, grid), step(short, grid)) } else { (step(short, grid), step(long, grid)) }
}

fn ratio_of(shape: &str, usual: f64) -> Result<f64, String> {
    match shape.trim() {
        "" => Ok(usual),
        name => SHAPES.iter().find(|s| s.0 == name).map(|s| s.1).ok_or_else(|| format!("unknown shape {name:?}")),
    }
}

fn has_arabic(text: &str) -> bool {
    text.chars().any(|c| ('\u{0600}'..='\u{06FF}').contains(&c))
}

impl Studio {
    pub fn new(settings: &Settings, quick: Arc<QuickModel>, bus: EventBus) -> Arc<Self> {
        let folder = settings.app.data_path().join("studio");
        let config = &settings.studio;
        Arc::new(Self {
            folder: folder.clone(),
            models: Models::new(&folder, config.models_path()),
            library: Library::new(&folder),
            engine: Engine::new(config.engine_path(), &folder, crate::knowledge::ollama_base(settings)),
            jobs: Mutex::default(),
            turn: tokio::sync::Mutex::new(()),
            last_work: Mutex::new(Instant::now()),
            idle: Duration::from_secs(config.idle_minutes.max(1) * 60),
            translate: config.translate,
            quick,
            bus,
        })
    }

    /// The jobs, the newest first.
    pub fn jobs(&self) -> Vec<Job> {
        self.jobs.lock().unwrap().iter().rev().map(|e| e.job.clone()).collect()
    }

    /// Change a job and tell the dashboard.
    fn update(&self, id: &str, change: impl FnOnce(&mut Job)) {
        let mut jobs = self.jobs.lock().unwrap();
        let Some(entry) = jobs.iter_mut().find(|e| e.job.id == id) else { return };
        let before = serde_json::to_value(&entry.job).unwrap_or_default();
        change(&mut entry.job);
        let after = serde_json::to_value(&entry.job).unwrap_or_default();
        if before != after {
            self.bus.publish("studio", json!({"job": after}));
        }
    }

    fn plan(&self, order: Order) -> Result<(Plan, Work), String> {
        let work = match (order.video, &order.source) {
            (true, _) => Work::Video,
            (false, Some(_)) => Work::Edit,
            (false, None) => Work::Create,
        };
        if order.prompt.trim().is_empty() {
            return Err("say what to draw or what to change".into());
        }
        if order.prompt.chars().count() > LONGEST_PROMPT {
            return Err(format!("the description is longer than {LONGEST_PROMPT} characters"));
        }
        if !self.engine.installed() {
            return Err(format!("the drawing program is not at {} ([studio] engine in jarvis.toml)", self.engine.binary().display()));
        }
        let card = if order.model.trim().is_empty() { self.models.for_work(work)? } else { self.models.find(&order.model)? };
        card.must(work)?;
        if order.source.is_some() && card.video.as_ref().is_some_and(|clips| !clips.from_picture) {
            return Err(format!("{} cannot begin a video with a picture; choose another model for it", card.name));
        }
        let missing = self.models.missing(&card);
        if !missing.is_empty() {
            return Err(format!("{} needs files that are not in {}: {}", card.name, self.models.folder().display(), missing.join(", ")));
        }
        let style = match order.style.trim() {
            "" => "",
            name => STYLES.iter().find(|s| s.0 == name).ok_or_else(|| format!("unknown style {name:?}"))?.1,
        };
        let mut ratio = ratio_of(&order.shape, if order.video { 16.0 / 9.0 } else { 1.0 })?;
        if let Some(source) = &order.source {
            let picture = self.library.get(&source.picture).ok_or("no such picture in the studio")?;
            if picture.video.is_some() {
                return Err("that is a video: choose a picture".into());
            }
            if order.video {
                ratio = f64::from(picture.width) / f64::from(picture.height);
            }
            if let Place::Marked(mask) = &source.place {
                if mask.dimensions() != (picture.width, picture.height) {
                    return Err("the marked place does not fit the picture".into());
                }
                if area::bounds(mask).is_none() {
                    return Err("nothing is marked".into());
                }
            }
        }
        let size = order.size.unwrap_or(card.size).clamp(SMALLEST, card.max_size);
        // Kept below 2^32: some engines read the seed as that.
        let seed = order.seed.unwrap_or_else(|| u64::from(rand::random::<u32>()));
        let footage = card.video.as_ref().map(|clips| {
            let frames = clips.frames_for(order.seconds);
            Footage { length: f64::from(frames) / f64::from(clips.fps), fps: clips.fps, frames, steps: card.steps }
        });
        Ok((Plan { card, size, ratio, style, seed, prompt: order.prompt.trim().into(), source: order.source, footage }, work))
    }

    /// How long the last picture by this model of about this size took.
    fn expected(&self, plan: &Plan) -> Option<f64> {
        if let Some(footage) = &plan.footage {
            let (width, height) = plan.clip_size();
            let load = footage.load(width, height);
            return self.library.all().into_iter().filter(|p| p.model == plan.card.name && p.seconds > 0.0).find_map(|p| {
                let before = p.video?.load(p.width, p.height);
                (before > 0.0).then(|| p.seconds * (load / before).powf(CLIP_GROWTH))
            });
        }
        let changed = plan.source.is_some();
        let alike = |p: &Picture| {
            let long = p.width.max(p.height);
            p.model == plan.card.name && p.seconds > 0.0 && p.parent.is_some() == changed && (changed || long.abs_diff(plan.size) <= 64)
        };
        self.library.all().into_iter().find(alike).map(|p| p.seconds)
    }

    /// How long this order would take, told from the last one like it. Starts nothing.
    pub fn estimate(&self, order: Order) -> Result<Option<f64>, String> {
        self.plan(order).map(|(plan, _)| self.expected(&plan))
    }

    /// Take an order: it is drawn in the background when its turn comes.
    pub fn start(self: &Arc<Self>, order: Order) -> Result<Job, String> {
        let (plan, work) = self.plan(order)?;
        let (prompt, model, expected) = (plan.prompt.clone(), plan.card.name.clone(), self.expected(&plan));
        self.queue(work, prompt, model, expected, Task::Draw(Box::new(plan)))
    }

    /// Join pictures and clips to a film, in the background when its turn comes.
    pub fn start_film(self: &Arc<Self>, order: FilmOrder) -> Result<Job, String> {
        if order.parts.is_empty() {
            return Err("choose the pictures and clips of the film".into());
        }
        if order.parts.len() > video::MOST_PARTS {
            return Err(format!("a film has at most {} parts", video::MOST_PARTS));
        }
        let seconds = order.seconds.unwrap_or(FILM_SECONDS);
        if !video::PART_SECONDS.contains(&seconds) {
            return Err("a picture is shown for 1 to 30 seconds".into());
        }
        let parts = order.parts.iter().map(|id| {
            let picture = self.library.get(id)?;
            Some(match (&picture.video, self.library.video_file(id)) {
                (Some(footage), Some(file)) => Part { file, seconds: footage.length, clip: true },
                _ => Part { file: self.library.file(id)?, seconds, clip: false },
            })
        }).collect::<Option<Vec<Part>>>().ok_or("no such picture in the studio")?;
        let size = order.size.unwrap_or(FILM_SIZE).clamp(SMALLEST, FILM_LARGEST);
        let first = order.parts.first().and_then(|id| self.library.get(id)).map_or(1.0, |p| f64::from(p.width) / f64::from(p.height));
        let (width, height) = dimensions(size, ratio_of(&order.shape, first.clamp(0.5, 2.0))?);
        let film = Film { parts, width, height, movement: Movement::named(&order.movement)?, fade: order.fade, sound: None };
        let title: String = order.title.trim().chars().take(200).collect();
        self.queue(Work::Film, title.clone(), String::new(), None, Task::Film(FilmPlan { title, film, sound: order.sound }))
    }

    fn queue(self: &Arc<Self>, work: Work, prompt: String, model: String, expected: Option<f64>, task: Task) -> Result<Job, String> {
        let (stop, stopped) = watch::channel(false);
        let job = Job {
            id: uuid::Uuid::new_v4().simple().to_string()[..8].to_string(),
            work,
            prompt,
            model,
            state: "waiting",
            stage: String::new(),
            done: None,
            total: None,
            started: None,
            expected,
            picture: None,
            error: String::new(),
        };
        {
            let mut jobs = self.jobs.lock().unwrap();
            if jobs.iter().filter(|e| !e.job.is_over()).count() >= MOST_WAITING {
                return Err("too many pictures are waiting already".into());
            }
            while jobs.len() >= REMEMBERED {
                let Some(old) = jobs.iter().position(|e| e.job.is_over()) else { break };
                jobs.remove(old);
            }
            jobs.push(Entry { job: job.clone(), stop });
        }
        self.bus.publish("studio", json!({"job": job}));
        let (me, id) = (self.clone(), job.id.clone());
        tokio::spawn(async move { me.work(&id, task, stopped).await });
        Ok(job)
    }

    async fn work(self: Arc<Self>, id: &str, task: Task, mut stop: watch::Receiver<bool>) {
        let _turn = tokio::select! {
            biased;
            _ = stop.wait_for(|stop| *stop) => return self.update(id, |job| job.state = CANCELLED),
            turn = self.turn.lock() => turn,
        };
        self.update(id, |job| {
            job.state = "working";
            job.started = Some(crate::events::now());
        });
        let result = match task {
            Task::Draw(plan) => self.make(id, *plan, stop).await,
            Task::Film(plan) => tokio::select! {
                biased;
                _ = stop.wait_for(|stop| *stop) => Err(CANCELLED.into()),
                made = self.join(id, plan) => made,
            },
        };
        *self.last_work.lock().unwrap() = Instant::now();
        self.rest_later();
        match result {
            Ok(picture) => {
                self.update(id, |job| {
                    job.state = "done";
                    job.picture = Some(picture.id.clone());
                });
                let ready = if picture.video.is_some() { "الفيديو جاهز في الاستوديو" } else { "الصورة جاهزة في الاستوديو" };
                self.bus.publish("studio_done", json!({"picture": picture}));
                if !cfg!(test) {
                    let _ = crate::tools::system::notify_send("Jarvis", ready).await;
                }
            }
            Err(error) => self.update(id, |job| {
                job.state = if error == CANCELLED { CANCELLED } else { "failed" };
                job.error = if error == CANCELLED { String::new() } else { error };
            }),
        }
    }

    /// Without work for a while the engine is stopped: its memory is yours again.
    fn rest_later(self: &Arc<Self>) {
        let me = Arc::downgrade(self);
        let idle = self.idle;
        tokio::spawn(async move {
            tokio::time::sleep(idle).await;
            let Some(me) = me.upgrade() else { return };
            let Ok(_turn) = me.turn.try_lock() else { return };
            if me.last_work.lock().unwrap().elapsed() >= idle {
                me.engine.stop();
            }
        });
    }

    /// The description in English, which these models understand best.
    async fn in_english(&self, text: &str) -> String {
        if !self.translate || !has_arabic(text) {
            return text.to_string();
        }
        let ask = format!(
            "Translate this request to an image model into English. Keep every detail and add nothing. \
             Answer with the translation alone, on one line.\n\n{text}"
        );
        match self.quick.ask(&ask, 400).await {
            Ok(said) if !said.trim().is_empty() && !has_arabic(&said) => said.trim().trim_matches('"').to_string(),
            // The model gets it as you said it.
            _ => text.to_string(),
        }
    }

    async fn make(&self, id: &str, plan: Plan, stop: watch::Receiver<bool>) -> Result<Picture, String> {
        let from = Instant::now();
        self.update(id, |job| job.stage = "reading".into());
        let mut early = stop.clone();
        let mut sent = tokio::select! {
            biased;
            _ = early.wait_for(|stop| *stop) => return Err(CANCELLED.into()),
            sent = self.in_english(&plan.prompt) => sent,
        };
        if !plan.style.is_empty() {
            sent = format!("{sent}, {}", plan.style);
        }
        let mut about = Picture { prompt: plan.prompt.clone(), model: plan.card.name.clone(), seed: plan.seed, ..Default::default() };
        if let Some(footage) = plan.footage.clone() {
            (about.sent, about.video) = (sent, Some(footage));
            return self.clip(id, &plan, about, from, stop).await;
        }
        let image = match &plan.source {
            None => {
                let image = self.draw(id, &plan, dimensions(plan.size, plan.ratio), &sent, None, stop).await?;
                about.sent = sent;
                image
            }
            Some(source) => {
                let file = self.library.file(&source.picture).ok_or("the picture is gone")?;
                let bytes = tokio::fs::read(file).await.map_err(|e| e.to_string())?;
                let original = blocking(move || library::read_picture(&bytes)).await??;
                about.parent = Some(source.picture.clone());
                if !matches!(source.place, Place::Whole) {
                    sent = format!("{sent}. Keep everything else in the picture exactly the same.");
                }
                let image = self.change(id, &plan, &source.place, original, &sent, stop).await?;
                about.sent = sent;
                image
            }
        };
        about.seconds = from.elapsed().as_secs_f64();
        self.library.add(&image, about)
    }

    /// Draw a clip and keep it as an MP4.
    async fn clip(&self, id: &str, plan: &Plan, mut about: Picture, from: Instant, mut stop: watch::Receiver<bool>) -> Result<Picture, String> {
        let footage = about.video.clone().unwrap_or_default();
        let (width, height) = plan.clip_size();
        let mut order = order_for(plan, (width, height), &about.sent);
        order["video_frames"] = json!(footage.frames);
        order["fps"] = json!(footage.fps);
        order["output_format"] = json!("webm");
        if let Some(shift) = plan.card.video.as_ref().and_then(|clips| clips.flow_shift) {
            order["sample_params"]["flow_shift"] = json!(shift);
        }
        if let Some(source) = &plan.source {
            let file = self.library.file(&source.picture).ok_or("the picture is gone")?;
            let bytes = tokio::fs::read(file).await.map_err(|e| e.to_string())?;
            let first = blocking(move || library::png(&area::fit(&library::read_picture(&bytes)?, width, height))).await??;
            order["init_image"] = json!(base64::engine::general_purpose::STANDARD.encode(first));
            about.parent = Some(source.picture.clone());
        }
        let bytes = self.run_engine(id, &plan.card, &order, stop.clone()).await?;
        let place = Workplace::new(&self.folder, id).map_err(|e| e.to_string())?;
        self.update(id, |job| (job.stage, job.done, job.total) = ("joining".into(), None, None));
        let (raw, file) = (place.file("clip.webm"), place.file("clip.mp4"));
        tokio::fs::write(&raw, bytes).await.map_err(|e| e.to_string())?;
        tokio::select! {
            biased;
            _ = stop.wait_for(|stop| *stop) => return Err(CANCELLED.into()),
            made = video::to_mp4(&raw, &file) => made?,
        }
        about.seconds = from.elapsed().as_secs_f64();
        self.keep_video(&place, &file, about).await
    }

    /// Join a film.
    async fn join(&self, id: &str, plan: FilmPlan) -> Result<Picture, String> {
        let from = Instant::now();
        self.update(id, |job| job.stage = "joining".into());
        let place = Workplace::new(&self.folder, id).map_err(|e| e.to_string())?;
        let FilmPlan { title, mut film, sound } = plan;
        if let Some(sound) = sound {
            let file = place.file("sound");
            tokio::fs::write(&file, sound).await.map_err(|e| e.to_string())?;
            film.sound = Some(file);
        }
        let file = place.file("film.mp4");
        film.make(&file).await?;
        let about = Picture { prompt: title, seconds: from.elapsed().as_secs_f64(), video: Some(film.footage()), ..Default::default() };
        self.keep_video(&place, &file, about).await
    }

    async fn keep_video(&self, place: &Workplace, file: &Path, about: Picture) -> Result<Picture, String> {
        let shown = place.file("poster.png");
        video::poster(file, about.video.as_ref().map_or(0.0, |v| v.length), &shown).await?;
        let bytes = tokio::fs::read(&shown).await.map_err(|e| e.to_string())?;
        let shown = blocking(move || library::read_picture(&bytes)).await??;
        self.library.add_video(file, &shown, about)
    }

    async fn change(
        &self, id: &str, plan: &Plan, place: &Place, original: RgbImage, sent: &str, stop: watch::Receiver<bool>,
    ) -> Result<RgbImage, String> {
        let (width, height) = original.dimensions();
        let part = match place {
            Place::Marked(mask) => area::surroundings(area::bounds(mask).ok_or("nothing is marked")?, width, height),
            _ => Rect { x: 0, y: 0, width, height },
        };
        // The model sees the part at the size it draws best; the answer goes back at its own.
        let work = dimensions(plan.size, f64::from(part.width) / f64::from(part.height));
        let (original, shown) = blocking(move || {
            let cut = image::imageops::crop_imm(&original, part.x, part.y, part.width, part.height).to_image();
            library::png(&area::fit(&cut, work.0, work.1)).map(|shown| (original, shown))
        }).await??;
        let drawn = self.draw(id, plan, work, sent, Some(&shown), stop).await?;
        let marked = match place {
            Place::Whole => return Ok(drawn),
            Place::Marked(mask) => Some(mask.clone()),
            Place::Found => None,
        };
        blocking(move || {
            let mask = match marked {
                Some(mask) => mask,
                None => area::changed_place(&original, &area::fit(&drawn, width, height))
                    .ok_or("the model changed nothing: say it in other words, or mark the place")?,
            };
            Ok(area::paste(&original, &drawn, part, &mask))
        }).await?
    }

    async fn draw(
        &self, id: &str, plan: &Plan, (width, height): (u32, u32), sent: &str, shown: Option<&[u8]>, stop: watch::Receiver<bool>,
    ) -> Result<RgbImage, String> {
        let mut order = order_for(plan, (width, height), sent);
        order["batch_count"] = json!(1);
        order["output_format"] = json!("png");
        order["embed_image_metadata"] = json!(false);
        if let Some(shown) = shown {
            order["ref_images"] = json!([base64::engine::general_purpose::STANDARD.encode(shown)]);
        }
        let bytes = self.run_engine(id, &plan.card, &order, stop).await?;
        blocking(move || library::read_picture(&bytes)).await?
    }

    async fn run_engine(&self, id: &str, card: &Card, order: &Value, stop: watch::Receiver<bool>) -> Result<Vec<u8>, String> {
        self.update(id, |job| job.stage = "starting".into());
        let tell = |Progress { stage, done, total }| self.update(id, |job| {
            (job.stage, job.done, job.total) = (stage, done, total);
        });
        self.engine.draw(&self.models, card, order, stop, tell).await
    }

    /// Stop one job, or (`None`) the one that draws and all that wait. How many it were.
    pub fn cancel(&self, id: Option<&str>) -> usize {
        let jobs = self.jobs.lock().unwrap();
        let chosen = jobs.iter().filter(|e| !e.job.is_over() && id.is_none_or(|id| e.job.id == id));
        chosen.filter(|e| e.stop.send(true).is_ok()).count()
    }

    /// Bring a picture of yours into the studio.
    pub async fn bring(&self, bytes: Vec<u8>) -> Result<Picture, String> {
        let image = blocking(move || library::read_picture(&bytes)).await??;
        self.library.add(&image, Picture::default())
    }

    pub fn close(&self) {
        self.cancel(None);
        self.engine.stop();
    }

    /// Everything the page shows.
    pub fn overview(&self) -> Value {
        let cards: Vec<Value> = self.models.all().iter().map(|card| {
            let mut shown = json!(card);
            shown["missing"] = json!(self.models.missing(card));
            shown["mine"] = json!(self.models.is_mine(&card.id));
            shown
        }).collect();
        let chosen = |work| self.models.for_work(work).map(|c| c.id).unwrap_or_default();
        json!({
            "installed": self.engine.installed(),
            "engine": self.engine.binary(),
            "folder": self.models.folder(),
            "running": self.engine.is_running(),
            "models": cards,
            "chosen": {"create": chosen(Work::Create), "edit": chosen(Work::Edit), "video": chosen(Work::Video)},
            "files": self.models.files(),
            "parts": models::PARTS,
            "styles": STYLES.iter().map(|s| s.0).collect::<Vec<_>>(),
            "shapes": SHAPES.iter().map(|s| s.0).collect::<Vec<_>>(),
            "movements": Movement::NAMES,
            "jobs": self.jobs(),
            "pictures": self.library.all(),
        })
    }
}

/// What every order to the engine says.
fn order_for(plan: &Plan, (width, height): (u32, u32), sent: &str) -> Value {
    let card = &plan.card;
    let mut order = json!({
        "prompt": sent, "negative_prompt": card.negative, "width": width, "height": height, "seed": plan.seed,
        "sample_params": {"sample_steps": card.steps, "guidance": {"txt_cfg": card.cfg}},
        "vae_tiling_params": {"enabled": true},
    });
    if !card.sampler.is_empty() {
        order["sample_params"]["sample_method"] = json!(card.sampler);
    }
    if !card.sigmas.is_empty() {
        order["sample_params"]["custom_sigmas"] = json!(card.sigmas);
    }
    order
}

/// Work on pixels, off the threads that answer requests.
async fn blocking<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Result<T, String> {
    tokio::task::spawn_blocking(work).await.map_err(|e| e.to_string())
}

#[cfg(test)]
pub mod tests;
