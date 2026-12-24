//! The work ffmpeg does on sounds: a model's WAV or a file of yours becomes a tidy FLAC,
//! and sounds are laid under a video, where music gives way to whoever speaks.

use std::path::{Path, PathBuf};

use super::super::models::Work;
use super::super::video::{ffmpeg, ffmpeg_run, input, probe};
use super::library::Sound;
use crate::tools::exec::run;

const RATE: u32 = 48_000;
/// Softer than this is silence.
const SILENCE: &str = "-55dB";
/// The loudest point of a sound that is kept, and how much one may be raised, in dB.
const PEAK: f64 = -1.5;
const MOST_GAIN: f64 = 24.0;
/// How long a soft beginning and end of a track are.
const FADE_IN: f64 = 0.4;
const FADE_OUT: f64 = 1.5;
/// Speech may run over the end of the video by this much.
const OVER: f64 = 0.3;

/// How long a file plays; None when it has no sound that can be read.
pub async fn length(file: &Path) -> Option<f64> {
    if !has_sound(file).await {
        return None;
    }
    probe(file, &["-show_entries", "format=duration"]).await.trim().parse().ok().filter(|s: &f64| *s > 0.0)
}

pub async fn has_sound(file: &Path) -> bool {
    !probe(file, &["-select_streams", "a:0", "-show_entries", "stream=codec_type"]).await.trim().is_empty()
}

/// The loudest point of a file, in dB.
async fn peak(file: &Path) -> Option<f64> {
    let mut command = ["ffmpeg", "-nostdin", "-hide_banner", "-threads", "2", "-i"].map(String::from).to_vec();
    command.push(input(file));
    command.extend(["-vn", "-map", "0:a:0", "-af", "volumedetect", "-f", "null", "-"].map(String::from));
    let said = run(&command, std::time::Duration::from_secs(600), None, None, None).await.stderr;
    let loudest = said.lines().find_map(|l| l.split_once("max_volume:"))?.1;
    loudest.trim().trim_end_matches("dB").trim().parse().ok()
}

/// A FLAC of it at the loudness every sound here has. One a model made also loses the
/// silence at its ends, and what is longer than `most` seconds.
pub async fn tidy(from: &Path, to: &Path, made: Option<f64>) -> Result<f64, String> {
    let gain = peak(from).await.map_or(0.0, |peak| (PEAK - peak).clamp(-MOST_GAIN, MOST_GAIN));
    let mut filters = vec![];
    if let Some(most) = made {
        let silence = format!("silenceremove=start_periods=1:start_threshold={SILENCE}");
        // Backwards, the end is a beginning.
        filters.extend([silence.clone(), format!("atrim=0:{most:.3}"), "areverse".into(), silence, "afade=t=in:d=0.05".into(), "areverse".into()]);
    }
    filters.push(format!("volume={gain:.2}dB"));
    let mut command = ffmpeg();
    command.extend(["-i".into(), input(from), "-vn".into(), "-map".into(), "0:a:0".into(), "-af".into(), filters.join(",")]);
    command.extend(["-ar".into(), RATE.to_string()]);
    command.extend(["-ac", "2", "-sample_fmt", "s16", "-map_metadata", "-1", "-f", "flac"].map(String::from));
    command.push(input(to));
    ffmpeg_run(&command).await?;
    length(to).await.filter(|s| *s > 0.1).ok_or_else(|| "the sound is silent: describe it in other words".into())
}

/// A sound laid under a video.
#[derive(Debug, Clone)]
pub struct Track {
    pub file: PathBuf,
    pub work: Option<Work>,
    /// How long the sound plays.
    pub length: f64,
    /// Where in the video it begins, in seconds.
    pub at: f64,
    /// 1 = as loud as it is.
    pub volume: f64,
    /// Again and again, to the end of the video.
    pub repeat: bool,
    /// A soft beginning and end.
    pub fade: bool,
}

/// How loud a sound of this kind is under a video, unless you say.
pub fn usual_volume(sound: &Sound) -> f64 {
    match sound.work {
        Some(Work::Music) => 0.5,
        Some(Work::Effect) => 0.8,
        Some(_) => 1.0,
        None => 0.7,
    }
}

pub struct Mix {
    pub video: PathBuf,
    /// How long the video plays.
    pub length: f64,
    /// Keep the sound the video has.
    pub keep: bool,
    pub tracks: Vec<Track>,
}

impl Mix {
    /// Is every track somewhere it is heard?
    pub fn check(&self) -> Result<(), String> {
        for track in &self.tracks {
            if !(0.0..self.length).contains(&track.at) {
                return Err("a sound begins after the end of the video".into());
            }
            if !(0.0..=4.0).contains(&track.volume) {
                return Err("the volume must be 0 to 4".into());
            }
            let over = track.at + track.length - self.length;
            if track.work == Some(Work::Voice) && over > OVER {
                return Err(format!("the narration ends {over:.1} seconds after the video: shorten the text or begin it earlier"));
            }
        }
        Ok(())
    }

    fn filter(&self, has_sound: bool) -> String {
        let length = self.length;
        let whole = format!("aresample={RATE},aformat=sample_fmts=fltp:channel_layouts=stereo");
        let mut filters = vec![];
        // Who speaks, what gives way to them, and what does not.
        let (mut speech, mut under, mut over) = (vec![], vec![], vec![]);
        if self.keep && has_sound {
            filters.push(format!("[0:a:0]{whole},apad=whole_dur={length:.3}[own]"));
            under.push("[own]".to_string());
        }
        for (i, track) in self.tracks.iter().enumerate() {
            let left = length - track.at;
            let plays = if track.repeat { left } else { left.min(track.length) };
            let mut steps = format!("[{}:a:0]{whole},atrim=0:{plays:.3},asetpts=PTS-STARTPTS,volume={:.3}", i + 1, track.volume);
            if track.fade {
                let (rise, fall) = (FADE_IN.min(plays / 4.0), FADE_OUT.min(plays / 3.0));
                steps += &format!(",afade=t=in:d={rise:.3},afade=t=out:st={:.3}:d={fall:.3}", plays - fall);
            }
            filters.push(format!("{steps},adelay={:.0}:all=1,apad=whole_dur={length:.3}[t{i}]", track.at * 1000.0));
            match track.work {
                Some(Work::Voice) => speech.push(format!("[t{i}]")),
                Some(Work::Effect) => over.push(format!("[t{i}]")),
                _ => under.push(format!("[t{i}]")),
            }
        }
        let mut join = |parts: &[String], to: &str| filters.push(format!("{}amix=inputs={}:normalize=0[{to}]", parts.concat(), parts.len()));
        if !speech.is_empty() && !under.is_empty() {
            join(&speech, "said");
            join(&under, "low");
            filters.push("[said]asplit[voice][key]".into());
            filters.push("[low][key]sidechaincompress=threshold=0.02:ratio=6:attack=40:release=600[bed]".into());
            over.extend(["[voice]".into(), "[bed]".into()]);
        } else {
            over.extend(speech);
            over.extend(under);
        }
        filters.push(format!("{}amix=inputs={}:normalize=0,alimiter=limit=0.95:level=0[sound]", over.concat(), over.len()));
        filters.join(";")
    }

    /// The video as it is, with its new sound.
    pub async fn make(&self, to: &Path) -> Result<(), String> {
        let mut command = ffmpeg();
        command.extend(["-i".into(), input(&self.video)]);
        for track in &self.tracks {
            if track.repeat {
                command.extend(["-stream_loop", "-1"].map(String::from));
            }
            command.extend(["-i".into(), input(&track.file)]);
        }
        let has_sound = self.keep && has_sound(&self.video).await;
        command.extend(["-filter_complex".into(), self.filter(has_sound)]);
        command.extend(["-map", "0:v:0", "-map", "[sound]", "-c:v", "copy", "-c:a", "aac", "-b:a", "192k"].map(String::from));
        command.extend(["-t".into(), format!("{:.3}", self.length), "-movflags".into(), "+faststart".into(), input(to)]);
        ffmpeg_run(&command).await
    }
}
