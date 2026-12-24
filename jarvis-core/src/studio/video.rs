//! Moving pictures: what is known of a video, and the work ffmpeg does on them. A model's
//! clip becomes an MP4 that opens everywhere; pictures and clips are joined to one film,
//! with a moving camera, soft changes and a sound of yours. No model is needed for a film.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::tools::exec::{run, which};

/// A film's pictures in a second.
const FILM_FPS: u32 = 30;
/// How long one part turns into the next.
const FADE: f64 = 0.6;
/// The sound goes away over the film's end.
const SOUND_END: f64 = 1.5;
/// How far the camera goes into a picture.
const ZOOM: f64 = 0.15;
const FFMPEG_LIMIT: Duration = Duration::from_secs(1800);
pub const MOST_PARTS: usize = 40;
pub const PART_SECONDS: std::ops::RangeInclusive<f64> = 1.0..=30.0;

/// What makes a picture of the library a video.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Footage {
    /// How long it plays.
    pub length: f64,
    pub fps: u32,
    pub frames: u32,
    /// The steps it was drawn with; 0 for a film.
    pub steps: u32,
}

impl Footage {
    /// How much a model worked for it: the time of another clip is told from this.
    pub fn load(&self, width: u32, height: u32) -> f64 {
        f64::from(width) * f64::from(height) * f64::from(self.frames) * f64::from(self.steps)
    }
}

/// How the camera moves over a picture of a film.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Movement {
    /// Another one for each picture.
    #[default]
    Mixed,
    In,
    Out,
    Left,
    Right,
    Still,
}

impl Movement {
    pub const NAMES: &[&str] = &["mixed", "in", "out", "left", "right", "still"];

    pub fn named(name: &str) -> Result<Self, String> {
        if name.trim().is_empty() {
            return Ok(Self::default());
        }
        serde_json::from_value(name.trim().into()).map_err(|_| format!("unknown movement {name:?}"))
    }

    /// For the picture at this place in the film.
    fn at(self, place: usize) -> Self {
        match self {
            Self::Mixed => [Self::In, Self::Right, Self::Out, Self::Left][place % 4],
            one => one,
        }
    }

    /// ffmpeg's zoom and horizontal place, over `frames` pictures.
    fn path(self, frames: u32) -> (String, &'static str, String) {
        const MIDDLE: &str = "iw/2-(iw/zoom/2)";
        let last = frames.max(2) - 1;
        let near = 1.0 + ZOOM;
        match self {
            Self::In | Self::Mixed => (format!("1+{ZOOM}*on/{last}"), "ih/2-(ih/zoom/2)", MIDDLE.into()),
            Self::Out => (format!("{near}-{ZOOM}*on/{last}"), "ih/2-(ih/zoom/2)", MIDDLE.into()),
            Self::Right => (near.to_string(), "ih/2-(ih/zoom/2)", format!("(iw-iw/zoom)*on/{last}")),
            Self::Left => (near.to_string(), "ih/2-(ih/zoom/2)", format!("(iw-iw/zoom)*(1-on/{last})")),
            Self::Still => ("1".into(), "0", "0".into()),
        }
    }
}

/// One part of a film.
#[derive(Debug, Clone, PartialEq)]
pub struct Part {
    pub file: PathBuf,
    /// How long it is seen.
    pub seconds: f64,
    /// A clip plays; a picture is moved over.
    pub clip: bool,
    /// A clip's last picture stands this long after it ended; part of `seconds`.
    pub hold: f64,
}

pub struct Film {
    pub parts: Vec<Part>,
    pub width: u32,
    pub height: u32,
    pub movement: Movement,
    pub fade: bool,
    pub sound: Option<PathBuf>,
}

impl Film {
    fn fade(&self) -> f64 {
        // A part is never shorter than the change into it and out of it.
        let shortest = self.parts.iter().map(|p| p.seconds).fold(f64::MAX, f64::min);
        if self.fade && self.parts.len() > 1 { FADE.min(shortest / 3.0) } else { 0.0 }
    }

    /// When each part begins.
    pub fn starts(&self) -> Vec<f64> {
        let fade = self.fade();
        self.parts.iter().scan(0.0, |at, part| {
            let start = *at;
            *at += part.seconds - fade;
            Some(start)
        }).collect()
    }

    /// How long the film plays.
    pub fn length(&self) -> f64 {
        let all: f64 = self.parts.iter().map(|p| p.seconds).sum();
        all - self.fade() * self.parts.len().saturating_sub(1) as f64
    }

    pub fn footage(&self) -> Footage {
        let length = self.length();
        Footage { length, fps: FILM_FPS, frames: (length * f64::from(FILM_FPS)).round() as u32, steps: 0 }
    }

    fn part_filter(&self, place: usize, part: &Part) -> String {
        let (w, h) = (self.width, self.height);
        // All of it is seen: where its shape is another one, it lies on a blurred copy of itself.
        let whole = |w: u32, h: u32| {
            let (low_w, low_h) = (w.div_ceil(16).next_multiple_of(2), h.div_ceil(16).next_multiple_of(2));
            format!(
                "[{place}:v]split[a{place}][b{place}];\
                 [a{place}]scale={low_w}:{low_h}:force_original_aspect_ratio=increase,crop={low_w}:{low_h},boxblur=3:2,scale={w}:{h},setsar=1[c{place}];\
                 [b{place}]scale={w}:{h}:force_original_aspect_ratio=decrease:flags=lanczos,setsar=1[d{place}];\
                 [c{place}][d{place}]overlay=(W-w)/2:(H-h)/2"
            )
        };
        let end = format!("fps={FILM_FPS},settb=1/{FILM_FPS},format=yuv420p,setsar=1[p{place}];");
        if part.clip {
            let hold = if part.hold > 0.0 { format!("tpad=stop_mode=clone:stop_duration={:.3},", part.hold) } else { String::new() };
            return format!("{},{hold}{end}", whole(w, h));
        }
        let frames = (part.seconds * f64::from(FILM_FPS)).round() as u32;
        let (zoom, y, x) = self.movement.at(place).path(frames);
        // Moved over four times as large: the camera's steps are then smaller than a pixel.
        format!("{},zoompan=z='{zoom}':x='{x}':y='{y}':d={frames}:s={w}x{h}:fps={FILM_FPS},{end}", whole(w * 4, h * 4))
    }

    /// The whole ffmpeg command.
    fn command(&self, to: &Path) -> Vec<String> {
        let mut filters: String = self.parts.iter().enumerate().map(|(i, part)| self.part_filter(i, part)).collect();
        let fade = self.fade();
        if fade > 0.0 {
            let mut at = 0.0;
            let mut before = "p0".to_string();
            for i in 1..self.parts.len() {
                at += self.parts[i - 1].seconds - fade;
                filters += &format!("[{before}][p{i}]xfade=transition=fade:duration={fade:.3}:offset={at:.3}[x{i}];");
                before = format!("x{i}");
            }
            filters += &format!("[{before}]format=yuv420p[film]");
        } else {
            let all: String = (0..self.parts.len()).map(|i| format!("[p{i}]")).collect();
            filters += &format!("{all}concat=n={}:v=1:a=0[film]", self.parts.len());
        }
        let mut command = ffmpeg();
        for part in &self.parts {
            command.extend(["-i".into(), input(&part.file)]);
        }
        if let Some(sound) = &self.sound {
            command.extend(["-stream_loop".into(), "-1".into(), "-i".into(), input(sound)]);
        }
        command.extend(["-filter_complex".into(), filters, "-map".into(), "[film]".into()]);
        let length = self.length();
        if self.sound.is_some() {
            let from = (length - SOUND_END).max(0.0);
            command.extend(["-map".into(), format!("{}:a:0", self.parts.len()), "-af".into(), format!("afade=t=out:st={from:.3}:d={SOUND_END}")]);
            command.extend(["-c:a", "aac", "-b:a", "160k"].map(String::from));
        }
        command.extend(["-t".into(), format!("{length:.3}")]);
        command.extend(mp4(to));
        command
    }

    pub async fn make(&self, to: &Path) -> Result<(), String> {
        ffmpeg_run(&self.command(to)).await
    }
}

pub(super) fn ffmpeg() -> Vec<String> {
    // Two threads: the film is made beside your work, not instead of it.
    ["ffmpeg", "-nostdin", "-y", "-loglevel", "error", "-threads", "2", "-filter_complex_threads", "2"].map(String::from).to_vec()
}

/// A path ffmpeg takes for a file and nothing else (no "concat:", no "http:").
pub(super) fn input(path: &Path) -> String {
    format!("file:{}", path.display())
}

/// H.264 that phones, browsers and chats play.
fn mp4(to: &Path) -> Vec<String> {
    let mut tail = ["-c:v", "libx264", "-preset", "medium", "-crf", "18", "-pix_fmt", "yuv420p", "-threads", "2", "-movflags", "+faststart"].map(String::from).to_vec();
    tail.push(input(to));
    tail
}

pub(super) async fn ffmpeg_run(command: &[String]) -> Result<(), String> {
    if which("ffmpeg").is_none() {
        return Err("ffmpeg is not installed: sudo apt install ffmpeg".into());
    }
    let out = run(command, FFMPEG_LIMIT, None, None, None).await;
    if out.code == 0 {
        return Ok(());
    }
    let last = out.stderr.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("no reason given");
    Err(format!("ffmpeg failed: {}", last.chars().take(300).collect::<String>()))
}

/// What ffprobe says of a file, one value a line; empty when it cannot be read.
pub(super) async fn probe(file: &Path, what: &[&str]) -> String {
    let mut command = ["ffprobe", "-v", "error"].map(String::from).to_vec();
    command.extend(what.iter().map(|w| w.to_string()));
    command.extend(["-of", "default=nw=1:nk=1"].map(String::from));
    command.push(input(file));
    run(&command, Duration::from_secs(60), None, None, None).await.stdout
}

/// A model's clip as an MP4.
pub async fn to_mp4(from: &Path, to: &Path) -> Result<(), String> {
    let mut command = ffmpeg();
    command.extend(["-i".into(), input(from), "-an".into()]);
    command.extend(mp4(to));
    ffmpeg_run(&command).await
}

/// The picture a video is shown by: the one at its middle.
pub async fn poster(video: &Path, length: f64, to: &Path) -> Result<(), String> {
    let mut command = ffmpeg();
    command.extend(["-ss".into(), format!("{:.3}", length / 2.0), "-i".into(), input(video)]);
    command.extend(["-frames:v".into(), "1".into(), input(to)]);
    ffmpeg_run(&command).await
}

/// Three moments of a video side by side, for someone to look at.
pub async fn moments(video: &Path, length: f64, to: &Path) -> Result<(), String> {
    let mut command = ffmpeg();
    command.extend(["-i".into(), input(video), "-vf".into()]);
    command.push(format!("fps={:.4}:start_time=0:round=down,scale=480:-2,tile=3x1", 3.0 / length.max(0.1)));
    command.extend(["-frames:v".into(), "1".into(), input(to)]);
    ffmpeg_run(&command).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn film(seconds: &[f64], fade: bool) -> Film {
        let parts = seconds.iter().map(|s| Part { file: "a b.png".into(), seconds: *s, clip: false, hold: 0.0 }).collect();
        Film { parts, width: 640, height: 360, movement: Movement::Mixed, fade, sound: None }
    }

    #[test]
    fn a_film_is_as_long_as_its_parts_less_what_they_share() {
        assert_eq!(film(&[3.0, 3.0, 3.0], false).length(), 9.0);
        assert!((film(&[3.0, 3.0, 3.0], true).length() - 7.8).abs() < 1e-9);
        assert!((film(&[3.0, 3.0, 3.0], true).starts()[2] - 4.8).abs() < 1e-9);
        assert_eq!(film(&[3.0], true).length(), 3.0);
        // A very short clip gives no more than a third of itself away.
        assert!((film(&[3.0, 0.9], true).length() - 3.6).abs() < 1e-9);
    }

    #[test]
    fn files_are_named_as_files_and_movements_by_name() {
        let mut one = film(&[3.0, 3.0], true);
        one.sound = Some("-evil.mp3".into());
        let command = one.command(Path::new("out.mp4"));
        assert_eq!(command.iter().filter(|c| *c == "file:a b.png").count(), 2);
        assert!(command.contains(&"file:-evil.mp3".to_string()));
        assert_eq!(command.last().unwrap(), "file:out.mp4");
        assert!(Movement::NAMES.iter().all(|name| Movement::named(name).is_ok()));
        assert!(Movement::named("spin").is_err());
    }
}
