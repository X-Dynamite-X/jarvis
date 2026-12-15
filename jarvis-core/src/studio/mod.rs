//! The studio: pictures made and changed on this computer, by an open-source engine and
//! whatever model you choose.
//!
//! - [`models`]: the models as cards, and which one does which work;
//! - [`engine`]: the program that draws;
//! - [`area`]: changing one thing and nothing else;
//! - [`library`]: the pictures;
//! - [`tools`]: what Jarvis itself may do here.
//!
//! One picture is made at a time, in the order asked: the computer cannot bear two.

pub mod area;
pub mod engine;
pub mod library;
pub mod models;
pub mod tools;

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

/// Finished jobs remembered for the page.
const REMEMBERED: usize = 20;
/// Waiting jobs; more are a mistake.
const MOST_WAITING: usize = 10;
const LONGEST_PROMPT: usize = 4000;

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
    /// The picture to change; None = a new one.
    pub source: Option<Source>,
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
}

pub struct Studio {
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

fn step16(length: f64) -> u32 {
    ((length / 16.0).round() as u32 * 16).max(64)
}

/// The size to draw at: `size` is the longer side, in steps the models can draw.
fn dimensions(size: u32, ratio: f64) -> (u32, u32) {
    let (long, short) = (f64::from(size), f64::from(size) * ratio.min(1.0 / ratio));
    if ratio >= 1.0 { (step16(long), step16(short)) } else { (step16(short), step16(long)) }
}

fn has_arabic(text: &str) -> bool {
    text.chars().any(|c| ('\u{0600}'..='\u{06FF}').contains(&c))
}

impl Studio {
    pub fn new(settings: &Settings, quick: Arc<QuickModel>, bus: EventBus) -> Arc<Self> {
        let folder = settings.app.data_path().join("studio");
        let config = &settings.studio;
        Arc::new(Self {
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
        let work = if order.source.is_some() { Work::Edit } else { Work::Create };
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
        if work == Work::Edit && !card.edits {
            return Err(format!("{} cannot change pictures; choose another model for it", card.name));
        }
        let missing = self.models.missing(&card);
        if !missing.is_empty() {
            return Err(format!("{} needs files that are not in {}: {}", card.name, self.models.folder().display(), missing.join(", ")));
        }
        let listed = |what: &str, name: &str| format!("unknown {what} {name:?}");
        let style = match order.style.trim() {
            "" => "",
            name => STYLES.iter().find(|s| s.0 == name).ok_or_else(|| listed("style", name))?.1,
        };
        let ratio = match order.shape.trim() {
            "" => 1.0,
            name => SHAPES.iter().find(|s| s.0 == name).ok_or_else(|| listed("shape", name))?.1,
        };
        if let Some(source) = &order.source {
            let picture = self.library.get(&source.picture).ok_or("no such picture in the studio")?;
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
        Ok((Plan { card, size, ratio, style, seed, prompt: order.prompt.trim().into(), source: order.source }, work))
    }

    /// How long the last picture by this model of about this size took.
    fn expected(&self, plan: &Plan) -> Option<f64> {
        let changed = plan.source.is_some();
        let alike = |p: &Picture| {
            let long = p.width.max(p.height);
            p.model == plan.card.name && p.seconds > 0.0 && p.parent.is_some() == changed && (changed || long.abs_diff(plan.size) <= 64)
        };
        self.library.all().into_iter().find(alike).map(|p| p.seconds)
    }

    /// Take an order: it is drawn in the background when its turn comes.
    pub fn start(self: &Arc<Self>, order: Order) -> Result<Job, String> {
        let (plan, work) = self.plan(order)?;
        let (stop, stopped) = watch::channel(false);
        let job = Job {
            id: uuid::Uuid::new_v4().simple().to_string()[..8].to_string(),
            work,
            prompt: plan.prompt.clone(),
            model: plan.card.name.clone(),
            state: "waiting",
            stage: String::new(),
            done: None,
            total: None,
            started: None,
            expected: self.expected(&plan),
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
        tokio::spawn(async move { me.work(&id, plan, stopped).await });
        Ok(job)
    }

    async fn work(self: Arc<Self>, id: &str, plan: Plan, mut stop: watch::Receiver<bool>) {
        let _turn = tokio::select! {
            biased;
            _ = stop.wait_for(|stop| *stop) => return self.update(id, |job| job.state = CANCELLED),
            turn = self.turn.lock() => turn,
        };
        self.update(id, |job| {
            job.state = "working";
            job.started = Some(crate::events::now());
        });
        let result = self.make(id, plan, stop).await;
        *self.last_work.lock().unwrap() = Instant::now();
        self.rest_later();
        match result {
            Ok(picture) => {
                self.update(id, |job| {
                    job.state = "done";
                    job.picture = Some(picture.id.clone());
                });
                self.bus.publish("studio_done", json!({"picture": picture}));
                if !cfg!(test) {
                    let _ = crate::tools::system::notify_send("Jarvis", "الصورة جاهزة في الاستوديو").await;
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
        let card = &plan.card;
        let mut order = json!({
            "prompt": sent, "width": width, "height": height, "seed": plan.seed, "batch_count": 1,
            "sample_params": {"sample_steps": card.steps, "guidance": {"txt_cfg": card.cfg}},
            "vae_tiling_params": {"enabled": true},
            "output_format": "png", "embed_image_metadata": false,
        });
        if !card.sampler.is_empty() {
            order["sample_params"]["sample_method"] = json!(card.sampler);
        }
        if let Some(shown) = shown {
            order["ref_images"] = json!([base64::engine::general_purpose::STANDARD.encode(shown)]);
        }
        self.update(id, |job| job.stage = "starting".into());
        let tell = |Progress { stage, done, total }| self.update(id, |job| {
            (job.stage, job.done, job.total) = (stage, done, total);
        });
        let bytes = self.engine.draw(&self.models, card, &order, stop, tell).await?;
        blocking(move || library::read_picture(&bytes)).await?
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
            "chosen": {"create": chosen(Work::Create), "edit": chosen(Work::Edit)},
            "files": self.models.files(),
            "parts": models::PARTS,
            "styles": STYLES.iter().map(|s| s.0).collect::<Vec<_>>(),
            "shapes": SHAPES.iter().map(|s| s.0).collect::<Vec<_>>(),
            "jobs": self.jobs(),
            "pictures": self.library.all(),
        })
    }
}

/// Work on pixels, off the threads that answer requests.
async fn blocking<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Result<T, String> {
    tokio::task::spawn_blocking(work).await.map_err(|e| e.to_string())
}

#[cfg(test)]
pub mod tests;
