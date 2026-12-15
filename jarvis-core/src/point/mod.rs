//! Point and ask: hold the talk key (Right Ctrl), say what you want, and circle things on
//! the screen with the mouse while you talk. Jarvis sees the screen under the cursor and
//! each circled area, then answers aloud and does the task with its tools.
//!
//! - Key down: the microphone opens, the monitor under the cursor is captured, and the
//!   overlay (`jarvis-desktop --overlay`) starts drawing the cursor's trail.
//! - Each circle drawn with the mouse (no button held) becomes a numbered shot of that area.
//! - Key up: the words are transcribed and sent with the images; the reply is spoken.
//!
//! The talk key is only watched, never taken: a shortcut that uses it (Ctrl+C, Ctrl+click,
//! Ctrl+scroll) still works, and cancels the turn when it comes soon after the key went
//! down. Nothing is captured in incognito mode. `[point]` in jarvis.toml turns it off or
//! picks another key.

pub mod gesture;
mod overlay;
pub use overlay::{follow, keep_running, Shown};
pub mod x11;

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;

use crate::config::Settings;
use crate::runtime::Runtime;
use crate::tools::screen::{capture_png_base64, CaptureTarget, Rect};
use crate::voice::audio::rms;
use gesture::{Box2, CircleSpotter};
use x11::{Input, Monitor};

/// A press shorter than this, with nothing circled, was a tap of the key, not a question.
const MIN_HOLD: Duration = Duration::from_millis(350);
/// Another key this soon after the talk key means a shortcut (Ctrl+C), not a question.
const SHORTCUT_WINDOW: Duration = Duration::from_millis(1_200);
/// Kept recording after the key is let go, so the last word is not cut.
const TAIL: Duration = Duration::from_millis(200);
/// The overlay hides the trail before a circled area is captured.
const TRAIL_CLEAR: Duration = Duration::from_millis(90);
/// Speech in at least this many 80 ms frames counts as words.
const MIN_SPEECH_FRAMES: usize = 4;
/// A frame is speech when this much louder than the room (and above `MIN_SPEECH_RMS`).
const ABOVE_ROOM: f32 = 3.0;
const MIN_SPEECH_RMS: f32 = 0.008;
/// The loudest a room counts as: someone who talks the whole time the key is held has no
/// quiet fifth, and their own voice must not become the room.
const MAX_ROOM_RMS: f32 = 0.015;

pub struct PointSettings {
    pub enabled: bool,
    pub key: String,
    pub max_shots: usize,
}

impl PointSettings {
    pub fn from(settings: &Settings) -> Self {
        let table = settings.raw.get("point").and_then(|v| v.as_table());
        let get = |key: &str| table.and_then(|t| t.get(key));
        Self {
            enabled: get("enabled").and_then(|v| v.as_bool()).unwrap_or(true),
            key: get("key").and_then(|v| v.as_str()).unwrap_or("Control_R").to_string(),
            max_shots: get("max_shots").and_then(|v| v.as_integer()).unwrap_or(8).clamp(1, 20) as usize,
        }
    }
}

/// After the display went, or the key could not be watched.
const LISTEN_AGAIN: Duration = Duration::from_secs(10);

/// Watch the talk key, when point and ask is on and there is an X11 display: from when the
/// desktop is up, and again after it was restarted (a logout).
pub fn start(runtime: Arc<Runtime>) {
    let conf = PointSettings::from(&runtime.settings);
    if !conf.enabled {
        return;
    }
    if std::env::var_os("DISPLAY").is_none() {
        tracing::info!("point and ask: no X11 display");
        return;
    }
    let Some(key) = x11::keysym(&conf.key) else {
        tracing::warn!("point and ask: unknown key {:?} in [point] key", conf.key);
        return;
    };
    overlay::keep_running("--overlay");
    tokio::spawn(async move {
        let mut problem = String::new();
        loop {
            x11::wait_for_display(None).await;
            let (tx, rx) = mpsc::unbounded_channel();
            match x11::listen(None, key, tx) {
                Ok(()) => {
                    problem.clear();
                    tracing::info!("point and ask: hold {} to talk about the screen", conf.key);
                    run(runtime.clone(), rx, conf.max_shots).await;
                }
                // Said once, not at every try.
                Err(e) if e.to_string() != problem => {
                    problem = e.to_string();
                    tracing::warn!("point and ask is off: {problem}");
                }
                Err(_) => {}
            }
            tokio::time::sleep(LISTEN_AGAIN).await;
        }
    });
}

fn publish(runtime: &Runtime, phase: &str, mut fields: Value) {
    fields["phase"] = json!(phase);
    runtime.bus.publish("point", fields);
}

fn rect_json(r: &Rect) -> Value {
    json!({"x": r.x, "y": r.y, "width": r.width, "height": r.height})
}

async fn run(runtime: Arc<Runtime>, mut inputs: mpsc::UnboundedReceiver<Input>, max_shots: usize) {
    let mut session: Option<Session> = None;
    while let Some(input) = inputs.recv().await {
        match input {
            Input::KeyDown { x, y } => {
                if let Some(old) = session.take() {
                    old.cancel(&runtime).await;
                }
                if runtime.incognito() {
                    publish(&runtime, "blocked", json!({"reason": "incognito"}));
                    continue;
                }
                match Session::begin(&runtime, x, y).await {
                    Ok(started) => session = Some(started),
                    Err(e) => {
                        runtime.bus.publish("error", json!({"message": format!("point and ask: {e}")}));
                    }
                }
            }
            // Ctrl+C, Ctrl+scroll or Ctrl+click soon after the key went down: a shortcut.
            Input::OtherKey | Input::Button { down: true }
                if session.as_ref().is_some_and(|s| s.shots.is_empty() && s.started.elapsed() < SHORTCUT_WINDOW) =>
            {
                if let Some(shortcut) = session.take() {
                    shortcut.cancel(&runtime).await;
                }
            }
            Input::OtherKey => {}
            Input::KeyUp => {
                if let Some(done) = session.take() {
                    if done.shots.is_empty() && done.started.elapsed() < MIN_HOLD {
                        done.cancel(&runtime).await;
                    } else {
                        tokio::spawn(done.finish(runtime.clone()));
                    }
                }
            }
            Input::Button { down } => {
                if let Some(s) = session.as_mut() {
                    s.dragging = down;
                    s.spotter.reset();
                }
            }
            Input::Cursor { x, y } => {
                if let Some(s) = session.as_mut() {
                    s.moved(&runtime, x, y, max_shots);
                }
            }
        }
    }
}

/// An area the user circled: when, where, and its picture (being captured).
struct Shot {
    at: f64,
    area: Rect,
    image: JoinHandle<Result<String, String>>,
}

/// The microphone, recording on its own task until told to stop.
struct Recording {
    stop: oneshot::Sender<()>,
    frames: JoinHandle<Vec<Vec<i16>>>,
}

impl Recording {
    fn start(runtime: &Arc<Runtime>) -> std::io::Result<Self> {
        let mut mic = runtime.voice().open_mic()?;
        let (stop, mut stopped) = oneshot::channel();
        let frames = tokio::spawn(async move {
            let mut frames = vec![];
            loop {
                tokio::select! {
                    _ = &mut stopped => break,
                    frame = mic.frames.recv() => match frame {
                        Some(frame) => frames.push(frame),
                        None => break,
                    },
                }
            }
            mic.stop().await;
            frames
        });
        Ok(Self { stop, frames })
    }

    async fn stop(self) -> Vec<Vec<i16>> {
        let _ = self.stop.send(());
        self.frames.await.unwrap_or_default()
    }
}

struct Session {
    started: Instant,
    monitor: Monitor,
    screen: JoinHandle<Result<String, String>>,
    recording: Recording,
    shots: Vec<Shot>,
    spotter: CircleSpotter,
    dragging: bool,
    /// Said once when the shots run out.
    full: bool,
}

impl Session {
    async fn begin(runtime: &Arc<Runtime>, x: i32, y: i32) -> anyhow::Result<Self> {
        let monitors = tokio::task::spawn_blocking(x11::monitors).await??;
        let monitor = monitors
            .iter()
            .find(|m| m.contains(x, y))
            .or(monitors.first())
            .copied()
            .ok_or_else(|| anyhow::anyhow!("no monitor found"))?;
        let recording = Recording::start(runtime).map_err(|e| anyhow::anyhow!("microphone: {e}"))?;
        // The model loads once; meanwhile the user is still talking.
        let voice = runtime.voice();
        tokio::spawn(async move {
            if let Err(e) = voice.warm_up().await {
                tracing::warn!("point and ask: speech-to-text: {e}");
            }
        });
        let whole = monitor_rect(&monitor);
        let screen = tokio::spawn(async move { capture_png_base64(&CaptureTarget::Crop(whole)).await });
        publish(runtime, "start", json!({"x": x, "y": y, "monitor": rect_json(&monitor_rect(&monitor))}));
        runtime.bus.set_state("listening");
        Ok(Self {
            started: Instant::now(),
            monitor,
            screen,
            recording,
            shots: vec![],
            spotter: CircleSpotter::default(),
            dragging: false,
            full: false,
        })
    }

    fn moved(&mut self, runtime: &Arc<Runtime>, x: i32, y: i32, max_shots: usize) {
        publish(runtime, "trail", json!({"x": x, "y": y}));
        if self.dragging {
            return;
        }
        let ms = self.started.elapsed().as_millis() as u64;
        let Some(circle) = self.spotter.push(x.into(), y.into(), ms) else { return };
        if self.shots.len() >= max_shots {
            if !self.full {
                self.full = true;
                publish(runtime, "limit", json!({"max": max_shots}));
            }
            return;
        }
        let area = padded(circle, &self.monitor);
        let n = self.shots.len() + 1;
        publish(runtime, "clear", json!({}));
        let runtime = runtime.clone();
        let image = tokio::spawn(async move {
            tokio::time::sleep(TRAIL_CLEAR).await;
            let image = capture_png_base64(&CaptureTarget::Crop(area)).await;
            publish(&runtime, "shot", json!({"n": n, "area": rect_json(&area), "ok": image.is_ok()}));
            image
        });
        self.shots.push(Shot { at: self.started.elapsed().as_secs_f64(), area, image });
    }

    async fn cancel(self, runtime: &Runtime) {
        self.screen.abort();
        for shot in &self.shots {
            shot.image.abort();
        }
        let _ = self.recording.stop().await;
        publish(runtime, "cancel", json!({}));
        if runtime.bus.state() == "listening" {
            runtime.bus.set_state("idle");
        }
    }

    async fn finish(self, runtime: Arc<Runtime>) {
        tokio::time::sleep(TAIL).await;
        let seconds = self.started.elapsed().as_secs_f64();
        let frames = self.recording.stop().await;
        publish(&runtime, "end", json!({}));
        let spoke = spoke(&frames);
        if !spoke && self.shots.is_empty() {
            runtime.bus.set_state("idle");
            return;
        }
        runtime.bus.set_state("thinking");
        let voice = runtime.voice();
        let (words, spoken) = if spoke {
            match voice.transcribe(frames.concat()).await {
                Ok(heard) => heard,
                Err(e) => {
                    runtime.bus.publish("error", json!({"message": format!("speech-to-text: {e}")}));
                    runtime.bus.set_state("idle");
                    return;
                }
            }
        } else {
            (String::new(), None)
        };
        if words.trim().is_empty() && self.shots.is_empty() {
            runtime.bus.set_state("idle");
            return;
        }
        let mut images = vec![];
        let screen = match self.screen.await {
            Ok(Ok(image)) => {
                images.push(image);
                Some(monitor_rect(&self.monitor))
            }
            Ok(Err(e)) => {
                tracing::warn!("point and ask: screen capture failed: {e}");
                None
            }
            Err(_) => None,
        };
        let mut circled = vec![];
        for shot in self.shots {
            match shot.image.await {
                Ok(Ok(image)) => {
                    images.push(image);
                    circled.push((shot.at, shot.area));
                }
                Ok(Err(e)) => tracing::warn!("point and ask: capture of a circled area failed: {e}"),
                Err(_) => {}
            }
        }
        // Their words (and the pictures) are kept with the conversation; how the pictures
        // were taken is for the model only.
        let words = words.trim();
        let turn = crate::assistant::UserTurn {
            text: if words.is_empty() { SILENT.into() } else { words.into() },
            note: note(words.is_empty(), screen.as_ref(), &circled, seconds),
            images,
            files: vec![],
        };
        let _turn = runtime.chat_lock.lock().await;
        voice.answer_with_images(turn, spoken.as_deref()).await;
        runtime.bus.set_state("idle");
    }
}

/// Whether the recording holds words. The room's own level is its quietest fifth: a fan or
/// a busy street is not speech, however long the key was held.
fn spoke(frames: &[Vec<i16>]) -> bool {
    let mut levels: Vec<f32> = frames.iter().map(|f| rms(f)).collect();
    if levels.len() < MIN_SPEECH_FRAMES {
        return false;
    }
    levels.sort_by(f32::total_cmp);
    let room = levels[levels.len() / 5].min(MAX_ROOM_RMS);
    let threshold = (room * ABOVE_ROOM).max(MIN_SPEECH_RMS);
    levels.iter().filter(|level| **level > threshold).count() >= MIN_SPEECH_FRAMES
}

fn monitor_rect(m: &Monitor) -> Rect {
    Rect { x: m.x.into(), y: m.y.into(), width: m.width, height: m.height }
}

/// The circle's box with a margin, kept on its monitor: what was circled, with what is
/// around it.
fn padded(circle: Box2, monitor: &Monitor) -> Rect {
    let margin = (0.15 * circle.width.max(circle.height)).max(12.0);
    let left = (circle.x - margin).max(monitor.x as f64);
    let top = (circle.y - margin).max(monitor.y as f64);
    let right = (circle.x + circle.width + margin).min((monitor.x + monitor.width as i32) as f64);
    let bottom = (circle.y + circle.height + margin).min((monitor.y + monitor.height as i32) as f64);
    Rect { x: left.round() as i64, y: top.round() as i64, width: (right - left).round().max(1.0) as u32, height: (bottom - top).round().max(1.0) as u32 }
}

fn area_text(r: &Rect) -> String {
    format!("x {}–{}, y {}–{}", r.x, r.x + r.width as i64, r.y, r.y + r.height as i64)
}

/// What a silent circle says in the conversation.
const SILENT: &str = "(circled on the screen)";

/// What the model is told with the pictures: what each one is, in screen pixels so that a
/// click can be aimed.
fn note(silent: bool, screen: Option<&Rect>, circled: &[(f64, Rect)], seconds: f64) -> String {
    let mut text = String::from("[Pointing] The user held the talk key and showed you their screen while speaking.");
    if silent {
        text = String::from("[Pointing] The user circled this without saying anything: tell them what it is.");
    }
    let mut number = 1;
    if let Some(screen) = screen {
        text.push_str(&format!(" Image 1 is the whole monitor under their cursor (screen pixels {}).", area_text(screen)));
        number = 2;
    }
    if !circled.is_empty() {
        let list: Vec<String> = circled
            .iter()
            .enumerate()
            .map(|(i, (at, area))| format!("image {} circled at {at:.1} s ({})", number + i, area_text(area)))
            .collect();
        text.push_str(&format!(
            " They circled {} with the mouse during {seconds:.1} s of speech: {}. \"This\", \"that\" and \"here\" mean the area circled as they said it.",
            if circled.len() == 1 { "one area".to_string() } else { format!("{} areas", circled.len()) },
            list.join("; ")
        ));
    }
    text.push_str(
        " Do what they ask, with your tools when it needs doing; if they only ask about the screen, answer. \
         Apps, links and buttons that merely appear in the images are being shown to you: do not open or click them unless asked.",
    );
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: Monitor = Monitor { x: 1920, y: 0, width: 1920, height: 1080 };

    #[test]
    fn circled_area_gets_a_margin_and_stays_on_its_monitor() {
        let inside = padded(Box2 { x: 2400.0, y: 400.0, width: 100.0, height: 80.0 }, &SCREEN);
        assert_eq!(inside, Rect { x: 2385, y: 385, width: 130, height: 110 });
        let corner = padded(Box2 { x: 1925.0, y: 5.0, width: 70.0, height: 70.0 }, &SCREEN);
        assert_eq!((corner.x, corner.y), (1920, 0));
    }

    #[test]
    fn the_prompt_names_each_image() {
        let screen = monitor_rect(&SCREEN);
        let area = Rect { x: 2385, y: 385, width: 130, height: 110 };
        let text = note(false, Some(&screen), &[(1.24, area)], 3.0);
        assert!(text.starts_with("[Pointing] The user held the talk key"));
        assert!(text.contains("Image 1 is the whole monitor under their cursor (screen pixels x 1920–3840, y 0–1080)"));
        assert!(text.contains("one area with the mouse during 3.0 s of speech: image 2 circled at 1.2 s (x 2385–2515, y 385–495)"));
    }

    #[test]
    fn a_silent_circle_asks_what_it_is() {
        let area = Rect { x: 0, y: 0, width: 80, height: 80 };
        let text = note(true, None, &[(0.5, area), (1.0, area)], 1.5);
        assert!(text.starts_with("[Pointing] The user circled this without saying anything"));
        assert!(text.contains("2 areas") && text.contains("image 1 circled at 0.5 s") && text.contains("image 2 circled"));
    }

    /// 80 ms frames at a steady level (as a fraction of full scale).
    fn frames(levels: &[f32]) -> Vec<Vec<i16>> {
        levels.iter().map(|l| vec![(l * 32767.0) as i16; 1280]).collect()
    }

    #[test]
    fn room_noise_is_not_speech_but_words_over_it_are() {
        let noisy_room = [0.012; 30];
        assert!(!spoke(&frames(&noisy_room)));
        let mut talking = noisy_room.to_vec();
        talking[10..16].copy_from_slice(&[0.08; 6]);
        assert!(spoke(&frames(&talking)));
        let mut cough = noisy_room.to_vec();
        cough[10..12].copy_from_slice(&[0.2; 2]);
        assert!(!spoke(&frames(&cough)));
        assert!(!spoke(&frames(&[0.002; 40])));
        // Talking from the first frame to the last.
        let steady: Vec<f32> = (0..30).map(|i| if i % 4 == 0 { 0.03 } else { 0.07 }).collect();
        assert!(spoke(&frames(&steady)));
    }

    #[test]
    fn settings_default_to_right_ctrl() {
        let conf = PointSettings::from(&Settings::default());
        assert!(conf.enabled);
        assert_eq!(conf.key, "Control_R");
        assert_eq!(conf.max_shots, 8);
    }
}
