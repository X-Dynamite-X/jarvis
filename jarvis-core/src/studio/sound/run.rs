//! Running the programs that make sounds: one process for each piece of work, its log read
//! for how far it is, ended with everything it started when it must stop.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use serde_json::json;
use tokio::sync::watch;

use super::super::engine::{Health, Progress, CANCELLED, GENTLE};
use super::super::has_arabic;
use super::cards::{Program, SoundCard};
use crate::tools::exec::{kill_group, safe_env};

const LIMIT: Duration = Duration::from_secs(2 * 3600);
const LOOK_EVERY: Duration = Duration::from_millis(400);
/// ACE-Step writes a song down in this many codes a second before it plays it.
const CODES: f64 = 5.0;
/// What ACE-Step reads as "nobody sings".
const NO_VOICE: &str = "[Instrumental]";

/// Where the programs are.
#[derive(Debug, Clone)]
pub struct Programs {
    /// The folder with `ace-lm` and `ace-synth`.
    pub acestep: PathBuf,
    /// `sa3-generate`.
    pub sa3: PathBuf,
}

impl Programs {
    /// The files of a program that must be there.
    fn files(&self, program: Program) -> Vec<PathBuf> {
        match program {
            Program::Acestep => vec![self.acestep.join("ace-lm"), self.acestep.join("ace-synth")],
            Program::Sa3 => vec![self.sa3.clone()],
        }
    }

    pub fn missing(&self, program: Program) -> Option<PathBuf> {
        self.files(program).into_iter().find(|file| !file.is_file())
    }
}

/// What a model is asked for.
pub struct Wish<'a> {
    pub card: &'a SoundCard,
    /// Part → file, in full.
    pub files: Vec<(&'a str, PathBuf)>,
    pub prompt: &'a str,
    pub lyrics: &'a str,
    pub seconds: f64,
    pub seed: u64,
}

impl Wish<'_> {
    /// Make the sound in `place`, a folder of its own: the WAV that came out.
    pub async fn make(&self, programs: &Programs, place: &Path, stop: watch::Receiver<bool>, tell: &mut (impl FnMut(Progress) + Send)) -> Result<PathBuf, String> {
        match self.card.engine {
            Program::Acestep => self.song(programs, place, stop, tell).await,
            Program::Sa3 => self.effect(programs, place, stop, tell).await,
        }
    }

    async fn effect(&self, programs: &Programs, place: &Path, stop: watch::Receiver<bool>, tell: &mut (impl FnMut(Progress) + Send)) -> Result<PathBuf, String> {
        let out = place.join("sound.wav");
        let mut arguments: Vec<String> = self.files.iter().flat_map(|(part, file)| [format!("--{part}"), file.to_string_lossy().into_owned()]).collect();
        // One that begins with a dash would be taken for an option.
        arguments.extend(["--prompt".into(), self.prompt.trim_start_matches('-').to_string()]);
        arguments.extend(["--duration".into(), format!("{:.2}", self.seconds), "--steps".into(), self.card.steps.to_string()]);
        arguments.extend(["--seed".into(), self.seed.to_string(), "--out".into(), out.to_string_lossy().into_owned()]);
        run(&programs.sa3, &arguments, place, stop, self.seconds, tell).await?;
        Ok(out)
    }

    async fn song(&self, programs: &Programs, place: &Path, stop: watch::Receiver<bool>, tell: &mut (impl FnMut(Progress) + Send)) -> Result<PathBuf, String> {
        // The programs take a folder and pick what they find: one with this card's files only.
        let models = place.join("models");
        let wanted = place.join("song-.json");
        let mut names = std::collections::BTreeMap::new();
        std::fs::create_dir(&models).map_err(|e| e.to_string())?;
        for (part, file) in &self.files {
            let name = file.file_name().ok_or("a part has no file")?;
            std::os::unix::fs::symlink(file, models.join(name)).map_err(|e| e.to_string())?;
            names.insert(*part, name.to_string_lossy().into_owned());
        }
        let mut request = json!({
            // Rewritten by the model, a caption that asked for a woman's voice gave a man's.
            "caption": self.prompt, "use_cot_caption": false,
            "lyrics": if self.lyrics.is_empty() { NO_VOICE } else { self.lyrics },
            "duration": self.seconds, "inference_steps": self.card.steps, "shift": 3.0, "seed": self.seed, "output_format": "wav16",
            "lm_model": names.get("lm"), "synth_model": names.get("dit"),
        });
        if has_arabic(self.lyrics) {
            request["vocal_language"] = json!("ar");
        }
        std::fs::write(&wanted, request.to_string()).map_err(|e| e.to_string())?;
        for (program, request) in [("ace-lm", "song-.json"), ("ace-synth", "song-0.json")] {
            let arguments = ["--models".to_string(), models.to_string_lossy().into_owned(), "--request".into(), place.join(request).to_string_lossy().into_owned()];
            run(&programs.acestep.join(program), &arguments, place, stop.clone(), self.seconds, tell).await?;
        }
        Ok(place.join("song-00.wav"))
    }
}

/// Ends a program with all it started, also when its work is dropped half-way.
struct Group(u32);

impl Drop for Group {
    fn drop(&mut self) {
        if self.0 != 0 {
            kill_group(self.0, libc::SIGKILL);
        }
    }
}

async fn run(
    program: &Path, arguments: &[String], place: &Path, mut stop: watch::Receiver<bool>, seconds: f64, tell: &mut (impl FnMut(Progress) + Send),
) -> Result<(), String> {
    let log = place.join("log.txt");
    let file = std::fs::File::create(&log).map_err(|e| e.to_string())?;
    let gentle: Vec<(&str, String)> = GENTLE.iter().map(|(name, value)| (*name, value.to_string())).collect();
    let mut child = tokio::process::Command::new(program)
        .args(arguments)
        .current_dir(place)
        .env_clear()
        .envs(safe_env(&gentle))
        .stdin(Stdio::null())
        .stdout(file.try_clone().map_err(|e| e.to_string())?)
        .stderr(file)
        .process_group(0)
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| format!("cannot start {}: {e}", program.display()))?;
    let _group = Group(child.id().unwrap_or(0));
    let (began, mut health) = (Instant::now(), Health::new());
    loop {
        let ended = tokio::select! {
            biased;
            _ = stop.wait_for(|stop| *stop) => return Err(CANCELLED.into()),
            ended = tokio::time::timeout(LOOK_EVERY, child.wait()) => ended,
        };
        let said = std::fs::read(&log).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
        match ended {
            Ok(Ok(status)) if status.success() => return Ok(()),
            Ok(Ok(_)) => return Err(format!("the sound model failed: {}", last_words(&said))),
            Ok(Err(e)) => return Err(e.to_string()),
            Err(_) => {}
        }
        if let Some(progress) = how_far(&said, seconds) {
            tell(progress);
        }
        if began.elapsed() > LIMIT {
            return Err("it took too long and was stopped".into());
        }
        health.check().await?;
    }
}

/// Read from a program's log: the newest line that counts something.
fn how_far(log: &str, seconds: f64) -> Option<Progress> {
    log.split(['\n', '\r']).rev().find_map(|line| {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("[LM-Phase2] Step ") {
            let codes = rest.split(", ").find_map(|part| part.strip_suffix(" total codes"))?.parse().ok()?;
            return Some(Progress { stage: "composing".into(), done: Some(codes), total: Some((seconds * CODES) as u64) });
        }
        if line.starts_with("[LM-Phase1]") {
            return Some(Progress { stage: "composing".into(), done: None, total: None });
        }
        let rest = line.strip_prefix("[DiT] Step ").or_else(|| line.strip_prefix("step "))?;
        let (done, total) = rest.split_whitespace().next()?.split_once('/')?;
        Some(Progress { stage: "sampling".into(), done: done.parse().ok(), total: total.parse().ok() })
    })
}

fn last_words(log: &str) -> String {
    let lines: Vec<&str> = log.split(['\n', '\r']).map(str::trim).filter(|l| !l.is_empty()).collect();
    let last = lines.iter().rev().find(|l| l.to_lowercase().contains("error")).or(lines.last());
    last.map_or("it said nothing".into(), |l| l.chars().take(300).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_programs_logs_tell_how_far_they_are() {
        let told = |log: &str| how_far(log, 30.0).map(|p| (p.stage, p.done, p.total));
        assert_eq!(told("[Request] dit: steps=8"), None);
        assert_eq!(told("[LM-Phase1] Step 100, 1 active, 6.8 tok/s\n"), Some(("composing".into(), None, None)));
        assert_eq!(told("[LM-Phase2] Step 50, 1 active, 51 total codes, 6.5 tok/s\n[x]"), Some(("composing".into(), Some(51), Some(150))));
        assert_eq!(told("[DiT] Step 1/8 t=1.000\n[DiT] Step 2/8 t=0.955"), Some(("sampling".into(), Some(2), Some(8))));
        assert_eq!(told("  step 3/8  t=0.9845\r"), Some(("sampling".into(), Some(3), Some(8))));
    }
}
