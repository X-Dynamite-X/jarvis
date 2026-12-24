//! The director: you say what film you want, and Jarvis does the rest in the studio. It
//! writes the shots down, tells how long they will take, and after your yes makes them one
//! by one, looks at each, draws again what came out wrong, reads the narration, makes the
//! effects and the music, and puts all of it together.
//!
//! What it did is kept after every step in `<data>/studio/projects.json`: a film that was
//! stopped, or cut off by a restart, goes on from there.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::future::BoxFuture;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::sync::watch;

use super::engine::CANCELLED;
use super::library::new_id;
use super::models::Work;
use super::sound::{MixOrder, SoundOrder, TrackOrder};
use super::{video, FilmOrder, Job, Order, Place, Source, Studio, Workplace, SHAPES, STYLES};
use crate::life::store::JsonFile;

/// Looks at a picture file and answers a question about it.
pub type Eye = Arc<dyn Fn(PathBuf, String) -> BoxFuture<'static, Result<String, String>> + Send + Sync>;

/// Answers a question in at most so many tokens.
pub type Mind = Arc<dyn Fn(String, u32) -> BoxFuture<'static, Result<String, String>> + Send + Sync>;

/// Who helps the director: one that writes and one that sees.
#[derive(Clone)]
pub struct Crew {
    pub mind: Mind,
    pub eye: Eye,
}

impl Crew {
    /// The conversation's model writes; the config's `vision` model sees, else the same one.
    pub fn new(catalog: Arc<crate::providers::Catalog>, quick: Arc<crate::quick::QuickModel>, vision: String) -> Self {
        let writer = quick.clone();
        let mind: Mind = Arc::new(move |question, most| {
            let quick = writer.clone();
            Box::pin(async move { quick.ask(&question, most).await.map_err(|e| e.to_string()) })
        });
        let eye: Eye = Arc::new(move |file, question| {
            let (catalog, model) = (catalog.clone(), if vision.is_empty() { quick.reference() } else { vision.clone() });
            Box::pin(async move {
                let picture = crate::tools::screen::picture_for_vision(&file).await?;
                crate::tools::screen::vision_describe(&catalog, || async { model }, &picture, &question, "").await
            })
        });
        Self { mind, eye }
    }
}

const MOST_SHOTS: usize = 12;
const LONGEST_TASK: usize = 4000;
/// Projects kept; the oldest that is over goes first.
const MOST_PROJECTS: usize = 40;
/// The longer side of a shot's picture: a clip and the film are about as large.
const PICTURE_SIZE: u32 = 832;
const FILM_SIZE: u32 = 1280;
/// Silence before and after what is said in a shot.
const BREATH: f64 = 0.4;
/// A clip that came out wrong is made again only if that takes less than this: else you decide.
const SHORT_CLIP: f64 = 600.0;
const MUSIC_VOLUME: f64 = 0.4;
/// Told when nothing like it was made yet (Z-Image at 832, measured 2026-12-15).
const PICTURE_GUESS: f64 = 200.0;
const CLIP_GUESS: f64 = 1800.0;
const SOUND_GUESS: f64 = 20.0;
const MUSIC_GUESS: f64 = 120.0;
const LOOK_EVERY: Duration = Duration::from_millis(300);

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    /// Written down, waits for your yes.
    #[default]
    Draft,
    Working,
    /// By you, or because Jarvis was closed; goes on from where it was.
    Stopped,
    Failed,
    Done,
}

/// One shot: what was planned, and what was made of it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Shot {
    /// What is seen, in English, complete in itself.
    pub scene: String,
    /// What moves.
    pub motion: String,
    pub seconds: f64,
    /// What the narrator says.
    pub say: String,
    /// What is heard.
    pub effect: String,

    pub picture: Option<String>,
    pub clip: Option<String>,
    pub voice: Option<String>,
    pub noise: Option<String>,
    /// What was seen to be wrong and could not be made right.
    pub doubt: String,
    /// No model could look at what was made last: you are the one to judge.
    pub unseen: bool,
}

/// What the eye said of a shot.
enum Seen {
    Right,
    Wrong(String),
    /// There is no eye, or it did not answer the question.
    Not,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Project {
    pub id: String,
    /// As you said it.
    pub task: String,
    /// Moving pictures only, no clips drawn by a model: far quicker.
    pub quick: bool,
    pub state: State,
    pub created: f64,
    pub title: String,
    pub style: String,
    pub shape: String,
    /// What the music is like; empty = none.
    pub music: String,
    pub shots: Vec<Shot>,
    pub tune: Option<String>,
    /// The film without and with its sound.
    pub film: Option<String>,
    pub result: Option<String>,
    /// What is done now.
    pub step: String,
    pub error: String,
    /// How long it should take, in seconds; not `sure` when nothing like it was made yet.
    pub expected: f64,
    pub sure: bool,
}

/// The plan as the model writes it.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Written {
    title: String,
    style: String,
    shape: String,
    music: String,
    shots: Vec<Shot>,
}

/// The JSON in an answer that may have words around it.
fn read_plan(said: &str) -> Result<Written, String> {
    let (from, to) = said.find('{').zip(said.rfind('}')).filter(|(from, to)| from < to).ok_or("there is no JSON object in the answer")?;
    let mut plan: Written = serde_json::from_str(&said[from..=to]).map_err(|e| e.to_string())?;
    plan.shots.retain(|shot| !shot.scene.trim().is_empty());
    if plan.shots.is_empty() {
        return Err("the plan has no shots".into());
    }
    plan.shots.truncate(MOST_SHOTS);
    for shot in &mut plan.shots {
        // Only the plan is the model's to write, never what was made.
        *shot = Shot {
            scene: cut(&shot.scene, 1500), motion: cut(&shot.motion, 500), say: cut(&shot.say, 500), effect: cut(&shot.effect, 500),
            seconds: if shot.seconds.is_finite() && shot.seconds > 0.0 { shot.seconds.clamp(2.0, 12.0) } else { 4.0 }, ..Default::default()
        };
    }
    plan.title = cut(&plan.title, 120);
    plan.music = cut(&plan.music, 500);
    if !STYLES.iter().any(|(name, _)| *name == plan.style) {
        plan.style = "cinematic".into();
    }
    if !SHAPES.iter().any(|(name, _)| *name == plan.shape) {
        plan.shape = "wide".into();
    }
    Ok(plan)
}

fn cut(text: &str, most: usize) -> String {
    text.trim().chars().take(most).collect()
}

fn plan_question(task: &str, quick: bool, clip_seconds: f64, before: &str) -> String {
    let names = |list: &mut dyn Iterator<Item = &'static str>| list.collect::<Vec<_>>().join(", ");
    let length = if quick { "2 to 12".to_string() } else { format!("2 to {clip_seconds:.0}") };
    format!(
        "You direct a short film made by local image, video and sound models. Plan it for this task:\n<task>\n{task}\n</task>\n{before}\
         Answer with one JSON object and nothing else:\n\
         {{\"title\": \"in the task's language\", \"style\": \"one of: {}\", \"shape\": \"one of: {}\", \
         \"music\": \"English: style, instruments, mood; empty for none\", \
         \"shots\": [{{\"scene\": \"\", \"motion\": \"\", \"seconds\": 4, \"say\": \"\", \"effect\": \"\"}}]}}\n\
         Rules:\n\
         - What the task says comes first: its number of shots, its length, and what it does not want (no narration: every say is empty; \
         no music: music is empty).\n\
         - scene: English, one picture: who or what, where, light, camera. The model sees one scene at a time and remembers nothing: \
         describe a person or animal that returns in the same full words each time. No text or letters in the picture.\n\
         - motion: English, one simple movement the subject makes in the shot.\n\
         - seconds: {length}. The whole film is as long as the task asks, or 15 to 30 seconds. At most {MOST_SHOTS} shots, each showing something new.\n\
         - say: what the narrator reads in this shot: one full, natural sentence in the task's language, about two words for each second, and together \
         the sentences tell one story. Never a lone word or a label. Empty when the task wants no narration.\n\
         - effect: English, what is heard in the shot (not music, not speech). Empty for none.",
        names(&mut STYLES.iter().map(|s| s.0)), names(&mut SHAPES.iter().map(|s| s.0)),
    )
}

/// Is the answer about a picture a yes? None when it is neither.
pub(crate) fn verdict(said: &str) -> Option<Result<(), String>> {
    let said = said.trim().trim_start_matches(['*', '"', '`', ' ']);
    let start: String = said.chars().take(3).collect::<String>().to_uppercase();
    if start.starts_with("OK") {
        return Some(Ok(()));
    }
    (start == "BAD").then(|| Err(cut(said[3..].trim_start_matches([':', '-', '.', ',', '*', ' ', '\n']), 300)))
}

fn look_question(scene: &str, clip: bool) -> String {
    let what = if clip { "These are three moments of one video clip, from left to right. Each" } else { "This picture" };
    format!(
        "{what} should show: {scene}\nJudge like a film director. Wrong is: the main subject is missing or another one, a body has missing, extra or \
         melted parts, or the picture is broken. Small differences are fine. Begin your answer with OK or BAD, and after BAD say in one \
         short English sentence what is wrong."
    )
}

pub struct Director {
    studio: Arc<Studio>,
    projects: JsonFile,
    crew: Crew,
    /// The films in work, and how to stop them.
    running: Mutex<HashMap<String, watch::Sender<bool>>>,
}

impl Director {
    pub fn new(studio: Arc<Studio>, crew: Crew) -> Arc<Self> {
        let projects = JsonFile::new(studio.folder.join("projects.json"));
        // Nothing works on them any more: Jarvis was closed meanwhile.
        if projects.read::<Vec<Project>>().iter().any(|p| p.state == State::Working) {
            let _ = projects.update(|all: &mut Vec<Project>| for project in all.iter_mut().filter(|p| p.state == State::Working) {
                (project.state, project.step) = (State::Stopped, String::new());
            });
        }
        Arc::new(Self { studio, projects, crew, running: Mutex::default() })
    }

    /// The newest first.
    pub fn all(&self) -> Vec<Project> {
        let mut all: Vec<Project> = self.projects.read();
        all.reverse();
        all
    }

    /// By id; empty or "latest" = the newest.
    pub fn get(&self, id: &str) -> Result<Project, String> {
        let id = id.trim();
        self.all().into_iter().find(|p| id.is_empty() || id == "latest" || p.id == id).ok_or_else(|| "no such film project".into())
    }

    /// Change a project, keep it and tell the page.
    fn update(&self, id: &str, change: impl FnOnce(&mut Project)) -> Result<Project, String> {
        let changed = self.projects.update(|all: &mut Vec<Project>| {
            let project = all.iter_mut().find(|p| p.id == id)?;
            change(project);
            Some(project.clone())
        }).map_err(|e| e.to_string())?.ok_or("no such film project")?;
        self.tell(&changed);
        Ok(changed)
    }

    fn tell(&self, project: &Project) {
        self.studio.bus.publish("studio_project", json!({"project": project}));
    }

    // ------------------------------------------------------------------ the plan
    async fn write(&self, task: &str, quick: bool, before: &str) -> Result<Written, String> {
        let longest = self.studio.models.for_work(Work::Video).ok().and_then(|card| card.video).map_or(5.0, |clips| f64::from(clips.max_frames) / f64::from(clips.fps));
        let question = plan_question(task, quick, longest, before);
        let said = (self.crew.mind)(question.clone(), 6000).await.map_err(|e| format!("the plan could not be written: {e}"))?;
        let wrong = match read_plan(&said) {
            Ok(plan) => return Ok(plan),
            Err(wrong) => wrong,
        };
        let again = format!("{question}\n\nYour last answer could not be used: {wrong}. Answer with the JSON object alone.");
        let said = (self.crew.mind)(again, 6000).await.map_err(|e| format!("the plan could not be written: {e}"))?;
        read_plan(&said).map_err(|e| format!("the plan could not be written: {e}"))
    }

    /// Plan a film. Nothing is made before [`Director::start`].
    pub async fn plan(&self, task: &str, quick: bool) -> Result<Project, String> {
        let task = task.trim();
        if task.is_empty() {
            return Err("say what the film is about".into());
        }
        if task.chars().count() > LONGEST_TASK {
            return Err(format!("the description is longer than {LONGEST_TASK} characters"));
        }
        let plan = self.write(task, quick, "").await?;
        let mut project = Project { id: new_id(), task: task.into(), quick, created: crate::events::now(), ..Default::default() };
        self.take(&mut project, plan);
        self.projects.update(|all: &mut Vec<Project>| {
            while all.len() >= MOST_PROJECTS {
                let Some(old) = all.iter().position(|p| p.state != State::Working) else { break };
                all.remove(old);
            }
            all.push(project.clone());
        }).map_err(|e| e.to_string())?;
        self.tell(&project);
        Ok(project)
    }

    /// Change the plan of a film that was not begun, as you wish.
    pub async fn revise(&self, id: &str, wish: &str) -> Result<Project, String> {
        let project = self.get(id)?;
        if project.state != State::Draft {
            return Err("the film was begun: ask for a change of one shot".into());
        }
        if wish.trim().is_empty() {
            return Err("say what should change".into());
        }
        let shots: Vec<Value> = project.shots.iter().map(|s| json!({"scene": s.scene, "motion": s.motion, "seconds": s.seconds, "say": s.say, "effect": s.effect})).collect();
        let plan = json!({"title": project.title, "style": project.style, "shape": project.shape, "music": project.music, "shots": shots});
        let before = format!("The plan until now:\n{plan}\nChange it as follows and keep the rest of it:\n<change>\n{}\n</change>\n", cut(wish, LONGEST_TASK));
        let plan = self.write(&project.task, project.quick, &before).await?;
        self.update(&project.id, |project| if project.state == State::Draft { self.take(project, plan) })
    }

    fn take(&self, project: &mut Project, plan: Written) {
        (project.title, project.style, project.shape, project.music, project.shots) = (plan.title, plan.style, plan.shape, plan.music, plan.shots);
        (project.expected, project.sure) = self.time(project);
    }

    /// How long what is left of it will take, told from what was made before.
    fn time(&self, project: &Project) -> (f64, bool) {
        let (mut seconds, mut sure) = (0.0, true);
        let mut add = |told: Result<Option<f64>, String>, guess: f64| match told {
            Ok(Some(told)) => seconds += told,
            _ => (seconds, sure) = (seconds + guess, false),
        };
        for shot in &project.shots {
            if shot.picture.is_none() && self.begins_with_picture(project) {
                add(self.studio.estimate(picture_order(project, shot, "")), PICTURE_GUESS);
            }
            if shot.clip.is_none() && !project.quick {
                // Without its first picture: that is not there yet, and changes the time little.
                add(self.studio.estimate(clip_order(project, shot, None)), CLIP_GUESS);
            }
            if !shot.effect.is_empty() && shot.noise.is_none() {
                add(self.studio.estimate_sound(&effect_order(shot)), SOUND_GUESS);
            }
        }
        if !project.music.is_empty() && project.tune.is_none() {
            let length = project.shots.iter().map(|s| s.seconds).sum();
            add(self.studio.estimate_sound(&self.music_order(project, length)), MUSIC_GUESS);
        }
        (seconds, sure)
    }

    /// Is a picture drawn first? Not when the video model cannot begin with one.
    fn begins_with_picture(&self, project: &Project) -> bool {
        project.quick || self.studio.models.for_work(Work::Video).is_ok_and(|card| card.video.is_some_and(|clips| clips.from_picture))
    }

    fn music_order(&self, project: &Project, length: f64) -> SoundOrder {
        let most = self.studio.sound_models.for_work(Work::Music).map_or(30.0, |card| card.max_seconds);
        SoundOrder { seconds: Some(length.clamp(1.0, most)), ..SoundOrder::new(Work::Music, &project.music) }
    }

    // ------------------------------------------------------------------ your word
    /// Begin, or go on where it was.
    pub fn start(self: &Arc<Self>, id: &str) -> Result<Project, String> {
        let project = self.get(id)?;
        let (stop, stopped) = watch::channel(false);
        {
            let mut running = self.running.lock().unwrap();
            if running.contains_key(&project.id) {
                return Err("the film is being made already".into());
            }
            // Two at once would only wait for each other.
            if !running.is_empty() {
                return Err("another film is being made: wait for it or stop it".into());
            }
            if project.state == State::Done {
                return Err("the film is finished: ask for a change of one shot".into());
            }
            running.insert(project.id.clone(), stop);
        }
        let begun = self.update(&project.id, |p| (p.state, p.error) = (State::Working, String::new()));
        if begun.is_err() {
            self.running.lock().unwrap().remove(&project.id);
        }
        let (me, id) = (self.clone(), project.id);
        tokio::spawn(async move { me.work(&id, stopped).await });
        begun
    }

    pub fn stop(&self, id: &str) -> Result<Project, String> {
        let project = self.get(id)?;
        match self.running.lock().unwrap().get(&project.id) {
            Some(stop) => { let _ = stop.send(true); }
            None => return Err("the film is not being made".into()),
        }
        Ok(project)
    }

    /// Make one shot (the first is 1) anew, with what should be other in it.
    pub async fn redo(self: &Arc<Self>, id: &str, shot: usize, wish: &str) -> Result<Project, String> {
        let project = self.get(id)?;
        if project.state == State::Working {
            return Err("the film is being made: stop it first or wait for it".into());
        }
        let before = shot.checked_sub(1).and_then(|i| project.shots.get(i)).ok_or("there is no such shot")?;
        let scene = if wish.trim().is_empty() { before.scene.clone() } else {
            let ask = format!(
                "This text describes a picture for an image model:\n{}\n\nWrite it again in English with this change, and keep every other detail. \
                 Answer with the new text alone.\n<change>\n{}\n</change>", before.scene, cut(wish, 1000)
            );
            let said = (self.crew.mind)(ask, 800).await.map_err(|e| format!("the plan could not be written: {e}"))?;
            cut(said.trim().trim_matches('"'), 1500)
        };
        if scene.is_empty() {
            return Err("the plan could not be written: the answer was empty".into());
        }
        self.update(&project.id, |p| {
            if let Some(shot) = p.shots.get_mut(shot - 1) {
                (shot.scene, shot.picture, shot.clip, shot.doubt) = (scene, None, None, String::new());
            }
            (p.film, p.result, p.error) = (None, None, String::new());
            if p.state != State::Draft {
                p.state = State::Stopped;
            }
            (p.expected, p.sure) = self.time(p);
        })
    }

    /// Forget a project. What was made for it stays in the library.
    pub fn remove(&self, id: &str) -> Result<(), String> {
        if self.running.lock().unwrap().contains_key(id) {
            return Err("the film is being made: stop it first or wait for it".into());
        }
        let gone = self.projects.update(|all: &mut Vec<Project>| {
            let before = all.len();
            all.retain(|p| p.id != id);
            before != all.len()
        }).map_err(|e| e.to_string())?;
        if gone { Ok(()) } else { Err("no such film project".into()) }
    }

    // ------------------------------------------------------------------ the work
    async fn work(self: Arc<Self>, id: &str, stop: watch::Receiver<bool>) {
        let result = self.make(id, &stop).await;
        self.running.lock().unwrap().remove(id);
        let ended = self.update(id, |project| {
            project.step = String::new();
            match &result {
                Ok(film) => (project.state, project.result) = (State::Done, Some(film.clone())),
                Err(e) if e == CANCELLED => project.state = State::Stopped,
                Err(e) => (project.state, project.error) = (State::Failed, e.clone()),
            }
            (project.expected, project.sure) = self.time(project);
        });
        let note = match (&result, ended) {
            (Ok(film), _) => {
                if let Some(picture) = self.studio.library.get(film) {
                    self.studio.bus.publish("studio_done", json!({"picture": picture}));
                }
                "الفيلم جاهز في الاستوديو"
            }
            (Err(e), _) if e == CANCELLED => return,
            (Err(_), _) => "توقف العمل على الفيلم. التفاصيل في الاستوديو",
        };
        if !cfg!(test) {
            let _ = crate::tools::system::notify_send("Jarvis", note).await;
        }
    }

    fn step(&self, id: &str, step: String) {
        let _ = self.update(id, |project| project.step = step);
    }

    /// Wait for a job of this film. Stops it when the film is stopped.
    async fn done(&self, id: &str, job: Job, stop: &watch::Receiver<bool>) -> Result<Job, String> {
        self.studio.update(&job.id, |job| job.project = Some(id.into()));
        loop {
            if *stop.borrow() {
                self.studio.cancel(Some(&job.id));
                return Err(CANCELLED.into());
            }
            match self.studio.jobs().into_iter().find(|j| j.id == job.id) {
                None => return Err("the work was lost".into()),
                Some(job) if job.is_over() => return match job.state {
                    "done" => Ok(job),
                    CANCELLED => Err(CANCELLED.into()),
                    _ => Err(job.error),
                },
                Some(_) => tokio::time::sleep(LOOK_EVERY).await,
            }
        }
    }

    /// Do a piece of work, and once more if it fails.
    async fn twice(&self, id: &str, stop: &watch::Receiver<bool>, start: impl Fn() -> Result<Job, String>) -> Result<Job, String> {
        match self.done(id, start()?, stop).await {
            Err(e) if e != CANCELLED => {
                tracing::warn!("film {id}: {e}; once more");
                self.done(id, start()?, stop).await
            }
            result => result,
        }
    }

    async fn make(&self, id: &str, stop: &watch::Receiver<bool>) -> Result<String, String> {
        let count = self.get(id)?.shots.len();
        // First what is said: a shot is as long as its words.
        for i in 0..count {
            self.speak(id, i, stop).await?;
        }
        if self.begins_with_picture(&self.get(id)?) {
            for i in 0..count {
                self.draw(id, i, stop).await?;
            }
        }
        if !self.get(id)?.quick {
            for i in 0..count {
                self.film_shot(id, i, stop).await?;
            }
        }
        for i in 0..count {
            self.hear(id, i, stop).await?;
        }
        self.join(id, stop).await
    }

    /// A shot's words, effects and music are worth having, but no reason to lose the film.
    fn without(&self, id: &str, i: Option<usize>, what: &str, problem: String) -> Result<(), String> {
        if problem == CANCELLED {
            return Err(problem);
        }
        let _ = self.update(id, |project| match i.and_then(|i| project.shots.get_mut(i)) {
            Some(shot) => shot.doubt = format!("{what}: {problem}"),
            None => project.error = format!("{what}: {problem}"),
        });
        Ok(())
    }

    async fn speak(&self, id: &str, i: usize, stop: &watch::Receiver<bool>) -> Result<(), String> {
        let shot = self.get(id)?.shots[i].clone();
        if shot.say.is_empty() || shot.voice.as_ref().is_some_and(|voice| self.studio.sounds.get(voice).is_some()) {
            return Ok(());
        }
        self.step(id, format!("voice {}", i + 1));
        match self.twice(id, stop, || self.studio.start_sound(SoundOrder::new(Work::Voice, &shot.say))).await {
            Ok(job) => self.update(id, |p| p.shots[i].voice = job.sound).map(|_| ()),
            Err(e) => self.without(id, Some(i), "no narration", e),
        }
    }

    async fn look(&self, file: PathBuf, scene: &str, clip: bool) -> Seen {
        match (self.crew.eye)(file, look_question(scene, clip)).await {
            Ok(said) => match verdict(&said) {
                Some(Ok(())) => Seen::Right,
                Some(Err(why)) => Seen::Wrong(why),
                None => Seen::Not,
            },
            Err(e) => {
                tracing::info!("a shot was not looked at: {e}");
                Seen::Not
            }
        }
    }

    async fn draw(&self, id: &str, i: usize, stop: &watch::Receiver<bool>) -> Result<(), String> {
        let project = self.get(id)?;
        let shot = &project.shots[i];
        let there = |made: &Option<String>| made.as_ref().is_some_and(|id| self.studio.library.get(id).is_some());
        if there(&shot.picture) || there(&shot.clip) {
            return Ok(());
        }
        self.step(id, format!("picture {}", i + 1));
        let mut wrong = String::new();
        for _ in 0..2 {
            let job = self.twice(id, stop, || self.studio.start(picture_order(&project, shot, &wrong))).await?;
            let picture = job.picture.ok_or("no picture came back")?;
            let file = self.studio.library.file(&picture).ok_or("the picture is gone")?;
            let seen = self.look(file, &shot.scene, false).await;
            self.update(id, |p| {
                p.shots[i].picture = Some(picture);
                p.shots[i].unseen = matches!(seen, Seen::Not);
                match &seen {
                    Seen::Wrong(why) => p.shots[i].doubt = why.clone(),
                    _ if !wrong.is_empty() => p.shots[i].doubt.clear(),
                    _ => {}
                }
            })?;
            match seen {
                Seen::Wrong(why) => wrong = why,
                _ => break,
            }
        }
        Ok(())
    }

    async fn film_shot(&self, id: &str, i: usize, stop: &watch::Receiver<bool>) -> Result<(), String> {
        let project = self.get(id)?;
        let shot = &project.shots[i];
        if shot.clip.as_ref().is_some_and(|clip| self.studio.library.get(clip).is_some()) {
            return Ok(());
        }
        self.step(id, format!("clip {}", i + 1));
        loop {
            let began = std::time::Instant::now();
            let order = || clip_order(&project, shot, shot.picture.as_deref());
            let job = match self.twice(id, stop, || self.studio.start(order())).await {
                Ok(job) => job,
                // Its picture, with a moving camera, takes the clip's place.
                Err(e) if shot.picture.is_some() => return self.without(id, Some(i), "no clip", e),
                Err(e) => return Err(e),
            };
            let clip = job.picture.ok_or("no picture came back")?;
            let seen = self.look_at_clip(&clip, &shot.scene).await;
            let first = self.get(id)?.shots[i].clip.is_none();
            self.update(id, |p| {
                p.shots[i].clip = Some(clip);
                p.shots[i].unseen = matches!(seen, Seen::Not);
                if let Seen::Wrong(why) = &seen {
                    p.shots[i].doubt = why.clone();
                }
            })?;
            if !matches!(seen, Seen::Wrong(_)) || !first || began.elapsed().as_secs_f64() > SHORT_CLIP {
                return Ok(());
            }
        }
    }

    async fn look_at_clip(&self, clip: &str, scene: &str) -> Seen {
        let made = self.studio.library.get(clip).and_then(|p| p.video).zip(self.studio.library.video_file(clip));
        let Some((footage, file)) = made else { return Seen::Not };
        let Ok(place) = Workplace::new(&self.studio.folder, &new_id()) else { return Seen::Not };
        let sheet = place.file("moments.png");
        if let Err(e) = video::moments(&file, footage.length, &sheet).await {
            tracing::info!("a clip was not looked at: {e}");
            return Seen::Not;
        }
        self.look(sheet, scene, true).await
    }

    async fn hear(&self, id: &str, i: usize, stop: &watch::Receiver<bool>) -> Result<(), String> {
        let shot = self.get(id)?.shots[i].clone();
        if shot.effect.is_empty() || shot.noise.as_ref().is_some_and(|noise| self.studio.sounds.get(noise).is_some()) {
            return Ok(());
        }
        self.step(id, format!("effect {}", i + 1));
        match self.twice(id, stop, || self.studio.start_sound(effect_order(&shot))).await {
            Ok(job) => self.update(id, |p| p.shots[i].noise = job.sound).map(|_| ()),
            Err(e) => self.without(id, Some(i), "no effect", e),
        }
    }

    /// The shots joined, then all that is heard laid under them.
    async fn join(&self, id: &str, stop: &watch::Receiver<bool>) -> Result<String, String> {
        let project = self.get(id)?;
        let said = |shot: &Shot| shot.voice.as_ref().and_then(|voice| self.studio.sounds.get(voice)).map(|s| s.length);
        let order = || -> Result<FilmOrder, String> {
            let parts = project.shots.iter().map(|s| s.clip.clone().or(s.picture.clone())).collect::<Option<Vec<_>>>().ok_or("a shot has no picture")?;
            let lengths = project.shots.iter().map(|s| s.seconds.max(said(s).map_or(0.0, |s| s + 2.0 * BREATH)).clamp(1.0, 30.0)).collect();
            Ok(FilmOrder { title: project.title.clone(), parts, lengths, fade: true, shape: project.shape.clone(), size: Some(FILM_SIZE), ..Default::default() })
        };
        let plan = self.studio.film_plan(order()?)?.film;
        self.step(id, "film".into());
        let film = self.twice(id, stop, || self.studio.start_film(order()?)).await?.picture.ok_or("no picture came back")?;
        self.update(id, |p| p.film = Some(film.clone()))?;

        if !project.music.is_empty() && project.tune.as_ref().is_none_or(|tune| self.studio.sounds.get(tune).is_none()) {
            self.step(id, "music".into());
            match self.twice(id, stop, || self.studio.start_sound(self.music_order(&project, plan.length()))).await {
                Ok(job) => self.update(id, |p| p.tune = job.sound).map(|_| ())?,
                Err(e) => self.without(id, None, "no music", e)?,
            }
        }
        let project = self.get(id)?;
        let mut tracks = vec![];
        for (shot, at) in project.shots.iter().zip(plan.starts()) {
            tracks.extend(shot.voice.clone().map(|sound| TrackOrder { sound, at: at + BREATH, ..Default::default() }));
            tracks.extend(shot.noise.clone().map(|sound| TrackOrder { sound, at, fade: true, ..Default::default() }));
        }
        tracks.extend(project.tune.clone().map(|sound| TrackOrder { sound, volume: Some(MUSIC_VOLUME), repeat: true, fade: true, ..Default::default() }));
        // A sound may have been deleted meanwhile.
        tracks.retain(|track| self.studio.sounds.get(&track.sound).is_some());
        if tracks.is_empty() {
            return Ok(film);
        }
        self.step(id, "mix".into());
        let mix = MixOrder { video: film, tracks, keep: false };
        self.twice(id, stop, || self.studio.start_mix(mix.clone())).await?.picture.ok_or_else(|| "no picture came back".into())
    }
}

fn picture_order(project: &Project, shot: &Shot, wrong: &str) -> Order {
    // The eye's words tell the model what to watch out for.
    let prompt = if wrong.is_empty() { shot.scene.clone() } else { format!("{}. Important, correct this: {wrong}", shot.scene) };
    Order { prompt, style: project.style.clone(), shape: project.shape.clone(), size: Some(PICTURE_SIZE), ..Default::default() }
}

fn clip_order(project: &Project, shot: &Shot, picture: Option<&str>) -> Order {
    let prompt = if shot.motion.is_empty() { shot.scene.clone() } else { format!("{} {}", shot.motion, shot.scene) };
    Order {
        prompt, style: project.style.clone(), shape: project.shape.clone(), video: true, seconds: Some(shot.seconds),
        source: picture.map(|id| Source { picture: id.into(), place: Place::Whole }), ..Default::default()
    }
}

fn effect_order(shot: &Shot) -> SoundOrder {
    SoundOrder { seconds: Some(shot.seconds), ..SoundOrder::new(Work::Effect, &shot.effect) }
}

#[cfg(test)]
mod tests;
