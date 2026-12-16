//! The game studio: you say what game you want, a model writes it for Godot, and Jarvis
//! plays it on a screen nobody sees, reads what went wrong, and has it mended until it
//! works. Every wish is a version you can go back from.
//!
//! The games are ordinary Godot projects in `[games] folder`; what Jarvis knows of them is
//! in `<data>/games/games.json`.

pub mod engine;
pub mod tools;
pub mod writer;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use include_dir::{include_dir, Dir};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::sync::watch;

use crate::config::Settings;
use crate::connectors::agents::AGENTS;
use crate::events::EventBus;
use crate::life::store::JsonFile;
use crate::studio::director::{verdict, Crew};
use crate::studio::engine::CANCELLED;
use crate::studio::library::new_id;
use crate::studio::Studio;
use crate::tools::exec;
use engine::{Engine, Report, Target, MOMENTS};
use writer::{Agent, Task};

/// Games that run already, to begin with.
static START: Dir = include_dir!("$CARGO_MANIFEST_DIR/src/games/start");
/// Written, tried and mended at most this often for one wish.
pub const MOST_TRIES: usize = 5;
const LONGEST_WISH: usize = 4000;
const GIT_TIME: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    #[default]
    #[serde(rename = "2d")]
    TwoD,
    #[serde(rename = "3d")]
    ThreeD,
}

impl Kind {
    fn folder(self) -> &'static str {
        match self {
            Kind::TwoD => "2d",
            Kind::ThreeD => "3d",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    /// Nothing is being done on it.
    #[default]
    Ready,
    Working,
    /// Cut short, by you or because Jarvis was closed.
    Stopped,
    /// The last wish did not come out right.
    Failed,
}

/// A picture or sound you gave a game.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Asset {
    pub file: String,
    pub about: String,
}

/// The game as it was after a wish.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Version {
    pub commit: String,
    pub wish: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Game {
    pub id: String,
    pub title: String,
    pub kind: Kind,
    /// Its folder's name in the folder of games.
    pub folder: String,
    pub created: f64,
    pub state: State,
    /// What is done now: "write 2", "check 2".
    pub step: String,
    pub error: String,
    /// The wish worked on, or the one that was cut short.
    pub wish: String,
    /// Who writes it: "jarvis" or an agent's name.
    pub writer: String,
    /// The wishes fulfilled; the first version is the game it began as.
    pub versions: Vec<Version>,
    pub assets: Vec<Asset>,
    pub report: Report,
    /// No model could look at the last try: you are the one to judge.
    pub unseen: bool,
    /// What the eye did not like and the writer could not mend.
    pub doubt: String,
    /// Changes with every new set of pictures.
    pub pictures: u32,
    /// Where the exported game is: its program, its web page.
    pub exports: HashMap<String, String>,
}

pub struct Games {
    pub engine: Engine,
    /// The projects.
    folder: PathBuf,
    /// Pictures and what the games save.
    data: PathBuf,
    list: JsonFile,
    crew: Crew,
    agent: Agent,
    /// What one go of Claude Code may cost, in dollars.
    budget: f64,
    agents: bool,
    studio: Arc<Studio>,
    bus: EventBus,
    /// The game in work, and how to stop it.
    running: Mutex<Option<(String, watch::Sender<bool>)>>,
    /// The games whose window is open.
    open: Mutex<HashSet<String>>,
}

impl Games {
    pub fn new(settings: &Settings, crew: Crew, agent: Agent, studio: Arc<Studio>, bus: EventBus) -> Arc<Self> {
        let data = settings.app.data_path().join("games");
        let list = JsonFile::new(data.join("games.json"));
        if list.read::<Vec<Game>>().iter().any(|g| g.state == State::Working) {
            let _ = list.update(|all: &mut Vec<Game>| for game in all.iter_mut().filter(|g| g.state == State::Working) {
                (game.state, game.step) = (State::Stopped, String::new());
            });
        }
        Arc::new(Self {
            engine: Engine::new(settings.games.engine_path()), folder: settings.games.folder_path(), data, list, crew, agent,
            budget: settings.connectors.claude_budget_usd, agents: settings.connectors.enabled, studio, bus,
            running: Mutex::default(), open: Mutex::default(),
        })
    }

    /// The newest first.
    pub fn all(&self) -> Vec<Game> {
        let mut all: Vec<Game> = self.list.read();
        all.reverse();
        all
    }

    /// By id or title; empty or "latest" = the newest.
    pub fn get(&self, name: &str) -> Result<Game, String> {
        let name = name.trim();
        self.all().into_iter().find(|g| name.is_empty() || name == "latest" || g.id == name || g.title == name).ok_or_else(|| "no such game".into())
    }

    pub fn path(&self, game: &Game) -> PathBuf {
        self.folder.join(&game.folder)
    }

    /// A picture of the last try.
    pub fn picture(&self, id: &str, moment: usize) -> Option<PathBuf> {
        let game = self.all().into_iter().find(|g| g.id == id)?;
        Some(self.data.join(game.id).join(format!("{moment}.png"))).filter(|file| moment < MOMENTS && file.is_file())
    }

    /// The writers there are, with what one wish may cost at most (None = nobody limits it).
    pub fn writers(&self) -> Vec<Value> {
        let own = json!({"id": writer::OWN, "name": "Jarvis", "agent": false});
        let agents = AGENTS.iter().filter(|a| self.agents && a.binary().is_some())
            .map(|a| json!({"id": a.name, "name": a.label, "agent": true, "most_usd": self.most_usd(a.name)}));
        std::iter::once(own).chain(agents).collect()
    }

    pub fn most_usd(&self, writer: &str) -> Option<f64> {
        (writer == "claude").then_some(self.budget * MOST_TRIES as f64)
    }

    pub fn overview(&self) -> Value {
        json!({
            "games": self.all(), "missing": self.engine.missing(), "folder": self.folder, "writers": self.writers(),
            "open": *self.open.lock().unwrap(), "tries": MOST_TRIES,
        })
    }

    fn update(&self, id: &str, change: impl FnOnce(&mut Game)) -> Result<Game, String> {
        let changed = self.list.update(|all: &mut Vec<Game>| {
            let game = all.iter_mut().find(|g| g.id == id)?;
            change(game);
            Some(game.clone())
        }).map_err(|e| e.to_string())?.ok_or("no such game")?;
        self.bus.publish("game", json!({"game": changed, "open": self.open.lock().unwrap().contains(id)}));
        Ok(changed)
    }

    /// A game nobody works on now, to be changed.
    fn free(&self, name: &str) -> Result<Game, String> {
        let game = self.get(name)?;
        if game.state == State::Working {
            return Err("the game is being made: stop it first or wait for it".into());
        }
        if !self.path(&game).join("project.godot").is_file() {
            return Err(format!("the game's folder is gone: {}", self.path(&game).display()));
        }
        Ok(game)
    }

    // ------------------------------------------------------------------ begin
    /// A new game that runs already: a small level to build on.
    pub async fn create(&self, title: &str, kind: Kind) -> Result<Game, String> {
        if let Some(problem) = self.engine.missing() {
            return Err(problem);
        }
        let title: String = title.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(60).collect();
        if title.is_empty() {
            return Err("the game needs a name".into());
        }
        let name: String = title.chars().map(|c| if c.is_alphanumeric() { c } else { '-' }).collect::<String>().trim_matches('-').to_lowercase();
        let name = if name.is_empty() { "game".to_string() } else { name };
        let folder = std::iter::once(name.clone()).chain((2..).map(|n| format!("{name}-{n}"))).find(|f| !self.folder.join(f).exists()).unwrap_or(name);
        let mut game = Game { id: new_id(), title, kind, folder, created: crate::events::now(), writer: writer::OWN.into(), ..Default::default() };
        let path = self.path(&game);
        std::fs::create_dir_all(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        for file in START.get_dir(kind.folder()).into_iter().flat_map(|d| d.files()) {
            let name = file.path().file_name().ok_or("a file without a name")?;
            let text = file.contents_utf8().unwrap_or_default().replace("config/name=\"Game\"", &format!("config/name={}", json!(game.title)));
            std::fs::write(path.join(name), text).map_err(|e| e.to_string())?;
        }
        std::fs::write(path.join(".gitignore"), ".godot/\n").map_err(|e| e.to_string())?;
        git(&path, &["init", "-q"]).await?;
        game.versions = vec![Version { commit: keep(&path, "the beginning").await?, wish: String::new() }];
        self.list.update(|all: &mut Vec<Game>| all.push(game.clone())).map_err(|e| e.to_string())?;
        self.update(&game.id, |_| {})
    }

    // ------------------------------------------------------------------ make
    /// Make a wish come true in a game. `writer`: "jarvis", an agent, or empty for the last one.
    pub fn make(self: &Arc<Self>, name: &str, wish: &str, writer: &str) -> Result<Game, String> {
        let game = self.free(name)?;
        let wish = wish.trim();
        // Go on with what was cut short.
        let wish = if wish.is_empty() && game.state != State::Ready { game.wish.clone() } else { wish.to_string() };
        if wish.is_empty() {
            return Err("say what the game should be like".into());
        }
        if wish.chars().count() > LONGEST_WISH {
            return Err(format!("the description is longer than {LONGEST_WISH} characters"));
        }
        let writer = if writer.is_empty() { game.writer.clone() } else { writer.to_string() };
        if let Some(agent) = writer::known(&writer)? {
            let there = AGENTS.iter().find(|a| a.name == agent).is_some_and(|a| a.binary().is_some());
            if !self.agents || !there && !cfg!(test) {
                return Err(format!("the writer {agent} is not installed"));
            }
        }
        if let Some(problem) = self.engine.missing() {
            return Err(problem);
        }
        let (stop, stopped) = watch::channel(false);
        {
            let mut running = self.running.lock().unwrap();
            if running.is_some() {
                return Err("another game is being made: wait for it or stop it".into());
            }
            *running = Some((game.id.clone(), stop));
        }
        let begun = self.update(&game.id, |g| {
            (g.state, g.error, g.doubt, g.wish, g.writer) = (State::Working, String::new(), String::new(), wish, writer);
        });
        if begun.is_err() {
            *self.running.lock().unwrap() = None;
            return begun;
        }
        let (me, id) = (self.clone(), game.id);
        tokio::spawn(async move { me.work(&id, stopped).await });
        begun
    }

    pub fn stop(&self, name: &str) -> Result<Game, String> {
        let game = self.get(name)?;
        match self.running.lock().unwrap().as_ref().filter(|(id, _)| *id == game.id) {
            Some((_, stop)) => { let _ = stop.send(true); }
            None => return Err("the game is not being made".into()),
        }
        Ok(game)
    }

    async fn work(self: Arc<Self>, id: &str, mut stop: watch::Receiver<bool>) {
        let result = tokio::select! {
            result = self.build(id) => result,
            // Dropping the work stops the agent or the game that runs.
            _ = stop.wait_for(|stop| *stop) => Err(CANCELLED.into()),
        };
        if result.as_ref().is_err_and(|e| e == CANCELLED) {
            // Git may have been cut off too, and would wait for itself forever.
            if let Ok(game) = self.get(id) {
                let _ = std::fs::remove_file(self.path(&game).join(".git/index.lock"));
            }
        }
        *self.running.lock().unwrap() = None;
        let ended = self.update(id, |game| {
            game.step = String::new();
            (game.state, game.error) = match &result {
                Ok(()) => (State::Ready, String::new()),
                Err(e) if e == CANCELLED => (State::Stopped, String::new()),
                Err(e) => (State::Failed, e.clone()),
            };
        });
        if let Some(game) = ended.ok().filter(|g| g.state != State::Stopped) {
            self.bus.publish("game_done", json!({"game": game}));
            if !cfg!(test) {
                let note = if result.is_ok() { "جاهزة للعب" } else { "لم تكتمل كما طلبت. التفاصيل في استوديو الألعاب" };
                let _ = crate::tools::system::notify_send("Jarvis", &format!("اللعبة «{}» {note}", game.title)).await;
            }
        }
    }

    async fn build(&self, id: &str) -> Result<(), String> {
        let game = self.get(id)?;
        let path = self.path(&game);
        // What you changed by hand meanwhile is kept apart.
        keep(&path, "your own changes").await?;
        let before: Vec<String> = game.versions.iter().map(|v| v.wish.clone()).filter(|w| !w.is_empty()).collect();
        let (mut problems, mut disliked) = (vec![], false);
        for attempt in 1..=MOST_TRIES {
            self.update(id, |g| g.step = format!("write {attempt}"))?;
            let task = Task { kind: game.kind, wish: &game.wish, before: &before, assets: &game.assets, problems: &problems };
            match self.write(&path, &game.writer, &task).await {
                // An answer that cannot be used is one more thing to mend.
                Err(Trouble::Answer(e)) if attempt < MOST_TRIES => {
                    problems = vec![format!("Your last answer could not be used: {e}")];
                    continue;
                }
                Err(Trouble::Answer(e) | Trouble::Writer(e)) => return Err(e),
                Ok(()) => {}
            }
            self.update(id, |g| g.step = format!("check {attempt}"))?;
            let report = self.try_it(id, &path).await?;
            keep(&path, &format!("{} (try {attempt})", game.wish)).await?;
            problems = faults(&report);
            if problems.is_empty() {
                match self.look(id, &game.wish).await? {
                    // Asked once: a small eye may see faults forever.
                    Some(wrong) if !disliked && attempt < MOST_TRIES => {
                        disliked = true;
                        problems = vec![format!("A look at the running game: {wrong}")];
                        continue;
                    }
                    wrong => {
                        let commit = git(&path, &["rev-parse", "HEAD"]).await?;
                        self.update(id, |g| {
                            g.doubt = wrong.unwrap_or_default();
                            g.versions.push(Version { commit, wish: std::mem::take(&mut g.wish) });
                        })?;
                        return Ok(());
                    }
                }
            }
        }
        Err(format!("after {MOST_TRIES} tries this is still wrong: {}", problems.join(" | ")))
    }

    async fn write(&self, path: &Path, writer: &str, task: &Task<'_>) -> Result<(), Trouble> {
        if let Some(agent) = writer::known(writer).map_err(Trouble::Writer)? {
            return (self.agent)(agent, path.to_path_buf(), task.for_agent(path)).await.map(|_| ()).map_err(Trouble::Writer);
        }
        let question = task.for_model(path).map_err(Trouble::Writer)?;
        let said = (self.crew.mind)(question, writer::ANSWER_TOKENS).await.map_err(Trouble::Writer)?;
        writer::take(path, &said).map(|_| ()).map_err(Trouble::Answer)
    }

    async fn try_it(&self, id: &str, path: &Path) -> Result<Report, String> {
        let report = self.engine.check(path, &self.data.join(id)).await?;
        let kept = report.clone();
        self.update(id, |g| (g.report, g.pictures) = (kept, g.pictures + 1))?;
        Ok(report)
    }

    /// What a model that sees finds wrong in the pictures of the last try.
    async fn look(&self, id: &str, wish: &str) -> Result<Option<String>, String> {
        let pictures = self.data.join(id);
        let sheet = tempfile::Builder::new().suffix(".png").tempfile().map_err(|e| e.to_string())?;
        let file = sheet.path().to_path_buf();
        let said = match side_by_side(&pictures, &file) {
            Ok(()) => (self.crew.eye)(file, look_question(wish)).await,
            Err(e) => Err(e),
        };
        let seen = said.ok().and_then(|said| verdict(&said));
        self.update(id, |g| g.unseen = seen.is_none())?;
        Ok(seen.and_then(Result::err).map(|why| if why.is_empty() { "it does not look like what was asked".into() } else { why }))
    }

    /// Try a game as it is now, say after you changed it.
    pub async fn check(&self, name: &str) -> Result<Report, String> {
        let game = self.free(name)?;
        self.try_it(&game.id, &self.path(&game)).await
    }

    // ------------------------------------------------------------------ use
    /// Open the game's window (or Godot's editor on it).
    pub fn show(self: &Arc<Self>, name: &str, editor: bool) -> Result<Game, String> {
        let game = self.free(name)?;
        if let Some(problem) = self.engine.missing() {
            return Err(problem);
        }
        if !self.open.lock().unwrap().insert(game.id.clone()) {
            return Err("the game is open already".into());
        }
        let shown = self.update(&game.id, |_| {});
        let (me, path) = (self.clone(), self.path(&game));
        let home = self.data.join(if editor { "editor".to_string() } else { format!("{}/saves", game.id) });
        tokio::spawn(async move {
            let ended = me.engine.show(&path, &home, editor).await;
            me.open.lock().unwrap().remove(&game.id);
            let _ = me.update(&game.id, |g| match ended {
                // What broke while you played can be mended with one click.
                Ok(problems) if !editor => (g.report.problems, g.error) = (problems, String::new()),
                Ok(_) => {}
                Err(e) => g.error = e,
            });
        });
        shown
    }

    /// Go back to the game before the last wish.
    pub async fn undo(&self, name: &str) -> Result<Game, String> {
        let game = self.free(name)?;
        let path = self.path(&game);
        // A wish that failed is not a version: first its traces go, then the last good wish.
        let half_done = game.state != State::Ready;
        let target = game.versions.iter().rev().nth(usize::from(!half_done)).ok_or("there is nothing to go back to")?.commit.clone();
        keep(&path, "before going back").await?;
        git(&path, &["read-tree", "--reset", "-u", &target]).await?;
        keep(&path, "back to the version before").await?;
        self.update(&game.id, |g| {
            if !half_done {
                g.versions.pop();
            }
            (g.state, g.error, g.doubt, g.wish, g.report) = (State::Ready, String::new(), String::new(), String::new(), Report::default());
            // What was made for it may have gone with it.
            g.assets.retain(|a| path.join(&a.file).is_file());
        })
    }

    /// Give a game a picture or a sound of the studio.
    pub async fn give(&self, name: &str, thing: &str) -> Result<Game, String> {
        let game = self.free(name)?;
        let path = self.path(&game);
        let thing = thing.trim();
        let newest = thing.is_empty() || thing == "latest";
        let picture = self.studio.library.all().into_iter().find(|p| p.video.is_none() && (newest || p.id == thing));
        std::fs::create_dir_all(path.join("assets")).map_err(|e| e.to_string())?;
        let asset = if let Some(picture) = picture {
            let file = format!("assets/{}.png", picture.id);
            let from = self.studio.library.file(&picture.id).ok_or("the picture is gone")?;
            std::fs::copy(from, path.join(&file)).map_err(|e| e.to_string())?;
            Asset { file, about: format!("picture, {}x{}: {}", picture.width, picture.height, picture.prompt) }
        } else if let Some(sound) = self.studio.sounds.get(thing) {
            // Godot reads no FLAC.
            let file = format!("assets/{}.ogg", sound.id);
            let from = self.studio.sounds.file(&sound.id).ok_or("the sound is gone")?;
            let argv: Vec<String> = ["ffmpeg", "-v", "error", "-y", "-i", &from.display().to_string(), "-c:a", "libvorbis", "-q:a", "5", &path.join(&file).display().to_string()].map(String::from).into();
            let ran = exec::run(&argv, Duration::from_secs(120), None, None, None).await;
            if ran.code != 0 {
                return Err(format!("the sound could not be prepared: {}", ran.stderr));
            }
            Asset { file, about: format!("sound, {:.1} seconds: {}", sound.length, sound.prompt) }
        } else {
            return Err("there is no such picture or sound in the studio".into());
        };
        keep(&path, &format!("add {}", asset.file)).await?;
        self.update(&game.id, |g| if !g.assets.iter().any(|a| a.file == asset.file) { g.assets.push(asset) })
    }

    /// Make a program or a web page of the game. Returns the file that starts it.
    pub async fn export(&self, name: &str, target: Target) -> Result<PathBuf, String> {
        let game = self.free(name)?;
        let name = json!(target).as_str().unwrap_or_default().to_string();
        let file = self.engine.export(&self.path(&game), target, &self.folder.join("exports").join(&game.folder).join(&name)).await?;
        self.update(&game.id, |g| { g.exports.insert(name, file.display().to_string()); })?;
        Ok(file)
    }

    /// Remove a game: its project goes to the wastebasket, what it exported stays.
    pub fn remove(&self, name: &str) -> Result<(), String> {
        let game = self.get(name)?;
        if game.state == State::Working || self.open.lock().unwrap().contains(&game.id) {
            return Err("the game is in use: stop it or close its window first".into());
        }
        let path = self.path(&game);
        if path.exists() {
            crate::tools::files::trash(&path)?;
        }
        let _ = std::fs::remove_dir_all(self.data.join(&game.id));
        self.list.update(|all: &mut Vec<Game>| all.retain(|g| g.id != game.id)).map_err(|e| e.to_string())
    }
}

/// Why nothing was written: the answer was unusable, or the writer did not work at all.
enum Trouble {
    Answer(String),
    Writer(String),
}

/// What must be mended before a game is called finished.
fn faults(report: &Report) -> Vec<String> {
    let mut faults = report.problems.clone();
    if faults.is_empty() && !report.moved {
        let keys = if report.keys.is_empty() { "no action was found in the input map".to_string() } else { format!("pressed: {}", report.keys.join(", ")) };
        faults.push(format!("The game runs, but nothing on the screen changed while its keys were pressed ({keys})."));
    }
    faults
}

fn look_question(wish: &str) -> String {
    format!(
        "These are three moments of one small video game, from left to right, while its keys were pressed. It was made for this wish: {wish}\nIt is drawn with simple \
         shapes, which is fine. Wrong is: the screen is empty or broken, the player cannot be seen, things lie over each other so that it cannot be played, or it is \
         clearly another game. Begin your answer with OK or BAD, and after BAD say in one short English sentence what is wrong."
    )
}

/// The pictures of a try in one row.
fn side_by_side(folder: &Path, to: &Path) -> Result<(), String> {
    let pictures = (0..MOMENTS).map(|i| image::open(folder.join(format!("{i}.png"))).map(|p| p.thumbnail(640, 640).to_rgb8()).map_err(|e| e.to_string())).collect::<Result<Vec<_>, _>>()?;
    let mut sheet = image::RgbImage::new(pictures.iter().map(|p| p.width() + 8).sum(), pictures.iter().map(|p| p.height()).max().unwrap_or(1));
    let mut at = 0;
    for picture in &pictures {
        image::imageops::replace(&mut sheet, picture, at, 0);
        at += i64::from(picture.width()) + 8;
    }
    sheet.save(to).map_err(|e| e.to_string())
}

// ------------------------------------------------------------------ the history

/// Git in a game's folder, with none of your settings or hooks.
async fn git(project: &Path, args: &[&str]) -> Result<String, String> {
    let mut argv: Vec<String> = ["git", "-c", "core.hooksPath=/dev/null", "-c", "core.fsmonitor=false", "-c", "commit.gpgsign=false",
        "-c", "user.name=Jarvis", "-c", "user.email=jarvis@localhost"].map(String::from).into();
    argv.extend(args.iter().map(|a| a.to_string()));
    let ran = exec::run(&argv, GIT_TIME, Some(project), None, None).await;
    if ran.code == 0 { Ok(ran.stdout) } else { Err(format!("git {}: {}", args[0], ran.stderr)) }
}

/// Keep everything as it is now. Returns the commit, the last one when nothing changed.
async fn keep(project: &Path, about: &str) -> Result<String, String> {
    git(project, &["add", "-A"]).await?;
    if !git(project, &["status", "--porcelain"]).await?.is_empty() {
        let line: String = about.lines().next().unwrap_or("").chars().take(100).collect();
        git(project, &["commit", "-q", "-m", &line]).await?;
    }
    git(project, &["rev-parse", "HEAD"]).await
}

#[cfg(test)]
mod tests;
