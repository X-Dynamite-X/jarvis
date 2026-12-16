//! The program that draws: stable-diffusion.cpp's `sd-server`, started when there is work,
//! with the files of the model's card, and stopped after a while without any. Another model
//! is another start. It listens on this computer only and wants a key made for that start.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use tokio::sync::watch;

use super::models::{Card, Models};
use crate::tools::exec::{kill_group, run, safe_env};

/// The desktop draws with the same graphics chip. With the engine's usual long jobs it
/// froze until the computer was restarted; short ones, one after the other, leave it room.
pub(super) const GENTLE: &[(&str, &str)] = &[("GGML_VK_MAX_NODES_PER_SUBMIT", "4"), ("GGML_VK_SERIALIZE_SUBMISSIONS", "1")];
const START_LIMIT: Duration = Duration::from_secs(90);
const JOB_LIMIT: Duration = Duration::from_secs(2 * 3600);
/// A clip is many pictures.
const CLIP_LIMIT: Duration = Duration::from_secs(8 * 3600);
const LOOK_EVERY: Duration = Duration::from_millis(700);
/// How often the kernel's log is read for a graphics chip that is stuck.
const CHIP_EVERY: Duration = Duration::from_secs(5);
/// Less free memory than this while drawing: stop before the whole computer crawls.
const LOWEST_GB: f64 = 0.8;

pub const CANCELLED: &str = "cancelled";

struct Running {
    child: tokio::process::Child,
    pid: u32,
    /// What it was started with; another card needs another start.
    arguments: Vec<String>,
    base: String,
    key: String,
}

impl Drop for Running {
    fn drop(&mut self) {
        if self.pid != 0 && matches!(self.child.try_wait(), Ok(None)) {
            kill_group(self.pid, libc::SIGKILL);
        }
    }
}

/// How far a picture is.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Progress {
    pub stage: String,
    pub done: Option<u64>,
    pub total: Option<u64>,
}

pub struct Engine {
    binary: PathBuf,
    folder: PathBuf,
    ollama: String,
    running: Mutex<Option<Running>>,
    client: reqwest::Client,
}

/// Memory a program could get now, in GB.
pub fn free_memory_gb() -> Option<f64> {
    let text = std::fs::read_to_string("/proc/meminfo").ok()?;
    let line = text.lines().find_map(|l| l.strip_prefix("MemAvailable:"))?;
    line.trim().trim_end_matches("kB").trim().parse::<f64>().ok().map(|kb| kb / 1_048_576.0)
}

impl Engine {
    pub fn new(binary: PathBuf, folder: &Path, ollama: String) -> Self {
        // Only ever this computer: no proxy in between.
        let client = reqwest::Client::builder().no_proxy().build().unwrap_or_default();
        Self { binary, folder: folder.to_path_buf(), ollama, running: Mutex::new(None), client }
    }

    pub fn installed(&self) -> bool {
        self.binary.is_file()
    }

    pub fn binary(&self) -> &Path {
        &self.binary
    }

    pub fn is_running(&self) -> bool {
        self.running.lock().unwrap().as_mut().is_some_and(|r| matches!(r.child.try_wait(), Ok(None)))
    }

    pub fn stop(&self) {
        self.running.lock().unwrap().take();
    }

    /// Free enough memory for the work, letting Ollama's idle models go when it is short.
    async fn make_room(&self, needed: f64) -> Result<(), String> {
        let Some(free) = free_memory_gb() else { return Ok(()) };
        // A running engine's own memory is part of what the work needs.
        if free >= needed || self.is_running() {
            return Ok(());
        }
        self.unload_ollama().await;
        for _ in 0..20 {
            if free_memory_gb().is_none_or(|free| free >= needed) {
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        let free = free_memory_gb().unwrap_or_default();
        Err(format!("not enough free memory: {free:.1} GB, {needed:.1} GB needed. Close some programs or ask for a smaller picture"))
    }

    /// Room for another program's work: an engine that rests here makes way first. Only for
    /// the job whose turn it is.
    pub(super) async fn make_way(&self, needed: f64) -> Result<(), String> {
        if free_memory_gb().is_some_and(|free| free < needed) {
            self.stop();
        }
        self.make_room(needed).await
    }

    /// Ask Ollama to let its loaded models go; each finishes its answer first.
    async fn unload_ollama(&self) {
        let get = self.client.get(format!("{}/api/ps", self.ollama)).timeout(Duration::from_secs(5)).send().await;
        let Ok(answer) = get else { return };
        let loaded: Value = answer.json().await.unwrap_or_default();
        for model in loaded["models"].as_array().into_iter().flatten().filter_map(|m| m["name"].as_str()) {
            let request = self.client.post(format!("{}/api/generate", self.ollama)).json(&json!({"model": model, "keep_alive": 0}));
            let _ = request.timeout(Duration::from_secs(20)).send().await;
        }
    }

    /// The engine with this card's model: its address and key.
    async fn ready(&self, models: &Models, card: &Card) -> Result<(String, String), String> {
        let mut arguments: Vec<String> = card.files.iter()
            .flat_map(|(part, file)| [format!("--{part}"), models.path_of(file).to_string_lossy().into_owned()])
            .collect();
        if card.video.is_some() {
            // The usual attention wants a buffer that grows with the square of a clip's length.
            arguments.extend(["--attn-type", "auto,diffusion=flash"].map(String::from));
        }
        if self.is_running() {
            if let Some(running) = self.running.lock().unwrap().as_ref().filter(|r| r.arguments == arguments) {
                return Ok((running.base.clone(), running.key.clone()));
            }
        }
        self.stop();
        // Another program may take the port in the moment before the engine does: once more then.
        match self.started(arguments.clone()).await {
            Err(_) if !self.is_running() => self.started(arguments).await,
            result => result,
        }
    }

    async fn started(&self, arguments: Vec<String>) -> Result<(String, String), String> {
        let (base, key) = self.start(arguments).await.map_err(|e| e.to_string())?;
        let from = Instant::now();
        loop {
            let asked = self.client.get(format!("{base}/sdcpp/v1/models/status")).bearer_auth(&key).timeout(Duration::from_secs(5)).send().await;
            if asked.is_ok_and(|a| a.status().is_success()) {
                return Ok((base, key));
            }
            if !self.is_running() {
                return Err(format!("the model did not start: {}", self.last_words()));
            }
            if from.elapsed() > START_LIMIT {
                self.stop();
                return Err("the drawing program did not answer in time".into());
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    }

    /// End an engine left running by a Jarvis that crashed or was killed.
    fn end_leftover(&self) {
        let Ok(text) = std::fs::read_to_string(self.folder.join("engine.pid")) else { return };
        let mut pids = text.split_whitespace().map_while(|pid| pid.parse::<i32>().ok());
        let (Some(engine), Some(owner)) = (pids.next(), pids.next()) else { return };
        let owned = Path::new(&format!("/proc/{owner}")).exists();
        // The number may belong to another program by now.
        let ours = std::fs::read(format!("/proc/{engine}/cmdline"))
            .is_ok_and(|line| line.split(|b| *b == 0).any(|word| word == self.binary.as_os_str().as_encoded_bytes()));
        if engine > 1 && !owned && ours {
            tracing::info!("ending the studio engine a stopped Jarvis left (pid {engine})");
            unsafe { libc::kill(engine, libc::SIGKILL) };
        }
    }

    async fn start(&self, arguments: Vec<String>) -> std::io::Result<(String, String)> {
        use std::os::unix::fs::OpenOptionsExt;
        std::fs::create_dir_all(&self.folder)?;
        self.end_leftover();
        let private = |name: &str| std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(self.folder.join(name));
        let key = crate::server::new_token();
        std::io::Write::write_all(&mut private("engine.key")?, key.as_bytes())?;
        let log = private("engine.log")?;
        // A free port: taken for a moment, then left to the engine.
        let port = std::net::TcpListener::bind("127.0.0.1:0")?.local_addr()?.port();
        let gentle: Vec<(&str, String)> = GENTLE.iter().map(|(name, value)| (*name, value.to_string())).collect();
        let child = tokio::process::Command::new(&self.binary)
            .args(&arguments)
            .args(["--listen-ip", "127.0.0.1", "--listen-port", &port.to_string()])
            .args(["--api-key-file", "engine.key", "--no-media-view"])
            // Read each part from the disk when its turn comes: far less memory at once.
            .args(["--params-backend", "disk"])
            .current_dir(&self.folder)
            .env_clear()
            .envs(safe_env(&gentle))
            .stdin(Stdio::null())
            .stdout(log.try_clone()?)
            .stderr(log)
            .process_group(0)
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| std::io::Error::other(format!("cannot start {}: {e}", self.binary.display())))?;
        let pid = child.id().unwrap_or(0);
        std::fs::write(self.folder.join("engine.pid"), format!("{pid} {}", std::process::id()))?;
        let base = format!("http://127.0.0.1:{port}");
        *self.running.lock().unwrap() = Some(Running { child, pid, arguments, base: base.clone(), key: key.clone() });
        Ok((base, key))
    }

    /// The engine's last error, else its last line.
    fn last_words(&self) -> String {
        let text = std::fs::read(self.folder.join("engine.log")).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
        let lines: Vec<&str> = text.split(['\n', '\r']).map(str::trim).filter(|l| !l.is_empty()).collect();
        let last = lines.iter().rev().find(|l| l.contains("[E]") || l.to_lowercase().contains("error")).or(lines.last());
        last.map_or("it said nothing".into(), |l| l.chars().take(300).collect())
    }

    /// Draw one picture (the bytes of a PNG) or one clip (of a WebM). Ends early when `stop`
    /// turns true.
    pub async fn draw(
        &self, models: &Models, card: &Card, order: &Value, mut stop: watch::Receiver<bool>, mut tell: impl FnMut(Progress) + Send,
    ) -> Result<Vec<u8>, String> {
        let side = |name: &str| order[name].as_u64().unwrap_or(512) as u32;
        let work = async {
            // A clip longer than usual weighs like a larger picture.
            let longer = card.video.as_ref().map_or(1, |clips| order["video_frames"].as_u64().unwrap_or(0).div_ceil(u64::from(clips.frames)).max(1) as u32);
            self.make_room(card.memory_for(side("width"), side("height") * longer)).await?;
            let (base, key) = self.ready(models, card).await?;
            let way = if card.video.is_some() { "vid_gen" } else { "img_gen" };
            self.follow(&base, &key, way, order, &mut tell).await
        };
        let limit = if card.video.is_some() { CLIP_LIMIT } else { JOB_LIMIT };
        let result = tokio::select! {
            biased;
            _ = stop.wait_for(|stop| *stop) => Err(CANCELLED.to_string()),
            result = tokio::time::timeout(limit, work) => result.unwrap_or_else(|_| Err("it took too long and was stopped".into())),
        };
        // Its work is cut short only with the program itself.
        if result.is_err() {
            self.stop();
        }
        result
    }

    async fn follow(&self, base: &str, key: &str, way: &str, order: &Value, tell: &mut (impl FnMut(Progress) + Send)) -> Result<Vec<u8>, String> {
        let lost = |e: reqwest::Error| format!("the drawing program stopped: {} ({})", self.last_words(), e.without_url());
        let sent = self.client.post(format!("{base}/sdcpp/v1/{way}")).bearer_auth(key).json(order).send().await.map_err(lost)?;
        let accepted = sent.status().is_success();
        let answer: Value = sent.json().await.map_err(lost)?;
        let Some(id) = answer["id"].as_str().filter(|_| accepted) else {
            return Err(format!("the drawing program refused: {answer}"));
        };
        let url = format!("{base}/sdcpp/v1/jobs/{id}");
        let mut health = Health::new();
        loop {
            tokio::time::sleep(LOOK_EVERY).await;
            let job: Value = self.client.get(&url).bearer_auth(key).send().await.map_err(lost)?.json().await.map_err(lost)?;
            match job["status"].as_str().unwrap_or("") {
                "completed" => {
                    use base64::Engine as _;
                    let result = &job["result"];
                    let b64 = result["b64_json"].as_str().or(result["images"][0]["b64_json"].as_str()).ok_or("no picture came back")?;
                    return base64::engine::general_purpose::STANDARD.decode(b64).map_err(|e| e.to_string());
                }
                "failed" | "cancelled" => return Err(format!("the model failed: {}", job["error"]["message"].as_str().unwrap_or("no reason given"))),
                _ => {}
            }
            let progress = &job["progress"];
            tell(Progress {
                stage: progress["stage"].as_str().unwrap_or("").into(),
                done: progress["completed"].as_u64(),
                total: progress["total"].as_u64(),
            });
            health.check().await?;
        }
    }
}

/// Watches the computer while a model works on it.
pub(super) struct Health {
    began: f64,
    looked: Instant,
}

impl Health {
    pub(super) fn new() -> Self {
        Self { began: crate::events::now(), looked: Instant::now() }
    }

    /// Why the work must end now, if it must.
    pub(super) async fn check(&mut self) -> Result<(), String> {
        if free_memory_gb().is_some_and(|free| free < LOWEST_GB) {
            return Err("stopped: the computer was running out of memory".into());
        }
        if self.looked.elapsed() > CHIP_EVERY {
            self.looked = Instant::now();
            if chip_stuck(self.began).await {
                return Err("stopped: the graphics chip was getting stuck. Try a smaller picture or another model".into());
            }
        }
        Ok(())
    }
}

/// Has the kernel complained about the graphics chip since then?
async fn chip_stuck(since: f64) -> bool {
    let argv = ["journalctl", "-k", "-q", "--no-pager", "-o", "cat", "--since", &format!("@{}", since as i64)].map(String::from);
    let out = run(&argv, Duration::from_secs(4), None, None, None).await;
    out.stdout.lines().any(|l| l.contains("Fence expiration") || l.contains("GPU HANG"))
}
