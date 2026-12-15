//! Hand and arm gestures: with gesture mode on, the webcam watches your hands (and arms)
//! and you control the desktop in the air.
//!
//! - Pinch (thumb + index) and move: drag the focused window, onto another monitor too;
//!   let go at the view's edge to snap it to that half (top edge: maximize). A short
//!   pinch clicks; thumb on the middle fingertip right-clicks.
//! - Point with the index finger: the mouse follows it. Two fingers (✌) up/down: scroll.
//! - Thumb, index and middle tips gathered, moving up or down: the window grows or shrinks.
//! - Both hands pinching hold the window like a picture on a tablet: pull them apart to
//!   grow it, together to shrink it, move them both to move it. A second hand pinching
//!   while the first drags takes the window into both.
//! - Both fists held a second: pause, and again to resume.
//! - Point at a window and tell Jarvis what to do to "this" one (the `pointed_window` tool).
//! - Set in `[gestures]` (defaults): a held window thrown, let go mid-flight (minimize),
//!   the open palm turned like a dial (volume), open palm swiped up/down/left/right (maximize,
//!   minimize, to the left/right monitor), a fist then open (app menu), ✌ held still
//!   (fullscreen), the palm held still (show the desktop), three fingers swiped sideways
//!   (previous/next window), thumb up/down (volume), the right/left arm raised
//!   (next/previous workspace), both arms raised (the window list), arms crossed (stop).
//!
//! Gesture mode is turned on by voice or text (the `gesture_control` tool), by the island's
//! hand button, or by `jarvis gestures` (a keyboard shortcut can run it). It turns itself
//! off after `idle_minutes` without a hand in view. Frames stay in memory and are never
//! saved or sent anywhere. The overlay shows a ring where the hand is.

mod arms;
pub mod body;
pub mod camera;
pub mod crop;
mod desktop;
mod filter;
pub mod hands;
mod pose;
mod recognize;
#[cfg(test)]
mod record;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::config::Settings;
use crate::events::EventBus;
use crate::permissions::Risk;
use crate::tools::{schema, Registry, Tool};
pub use desktop::Action;
use desktop::{action_for, Actions};
use recognize::{Command, Slot};

pub struct GestureSettings {
    pub enabled: bool,
    pub camera: String,
    pub width: usize,
    pub height: usize,
    pub fps: u32,
    pub idle_minutes: u64,
    pub speed: f32,
    pub two_hands: bool,
    /// Watch the arms too (the body model, every `body_every` frames).
    pub arms: bool,
    pub body_every: u32,
    /// The action of each configurable gesture.
    pub actions: Actions,
}

impl GestureSettings {
    pub fn from(settings: &Settings) -> Result<Self, String> {
        let table = settings.raw.get("gestures").and_then(|v| v.as_table());
        let get = |key: &str| table.and_then(|t| t.get(key));
        let text = |key: &str, default: &str| get(key).and_then(|v| v.as_str()).unwrap_or(default).to_string();
        let number = |key: &str, default: i64| get(key).and_then(|v| v.as_integer()).unwrap_or(default);
        let action = |key: &str, default: &str| Action::parse(&text(key, default)).map_err(|e| format!("[gestures] {key}: {e}"));
        Ok(Self {
            enabled: get("enabled").and_then(|v| v.as_bool()).unwrap_or(true),
            camera: text("camera", "/dev/video0"),
            width: number("width", 640).clamp(160, 1920) as usize,
            height: number("height", 360).clamp(120, 1080) as usize,
            fps: number("fps", 20).clamp(5, 30) as u32,
            idle_minutes: number("idle_minutes", 2).clamp(0, 600) as u64,
            speed: get("speed").and_then(|v| v.as_float().or_else(|| v.as_integer().map(|i| i as f64))).unwrap_or(1.2).clamp(0.2, 5.0) as f32,
            two_hands: get("two_hands").and_then(|v| v.as_bool()).unwrap_or(true),
            arms: get("arms").and_then(|v| v.as_bool()).unwrap_or(true),
            body_every: number("body_every", 3).clamp(1, 30) as u32,
            actions: Slot::ALL
                .iter()
                .map(|&slot| {
                    let (key, default) = slot.key();
                    action(key, default).map(|a| (slot, a))
                })
                .collect::<Result<_, _>>()?,
        })
    }
}

struct Worker {
    stop: Arc<AtomicBool>,
    thread: std::thread::JoinHandle<()>,
}

/// Gesture mode: off, or one worker thread reading the camera.
pub struct Gestures {
    settings: Settings,
    bus: EventBus,
    worker: Mutex<Option<Worker>>,
    last_error: Arc<Mutex<Option<String>>>,
}

impl Gestures {
    pub fn new(settings: &Settings, bus: EventBus) -> Arc<Self> {
        Arc::new(Self { settings: settings.clone(), bus, worker: Mutex::default(), last_error: Arc::default() })
    }

    pub fn active(&self) -> bool {
        self.worker.lock().unwrap().as_ref().is_some_and(|w| !w.thread.is_finished())
    }

    pub fn status(&self) -> Value {
        let conf = GestureSettings::from(&self.settings);
        json!({
            "active": self.active(),
            "enabled": conf.as_ref().is_ok_and(|c| c.enabled),
            "camera": conf.as_ref().map(|c| c.camera.clone()).unwrap_or_default(),
            "error": self.last_error.lock().unwrap().clone().or_else(|| conf.err()),
        })
    }

    /// Turn gesture mode on or off; None flips it. Says what happened.
    pub fn set(&self, on: Option<bool>) -> Result<String, String> {
        let mut worker = self.worker.lock().unwrap();
        let running = worker.as_ref().is_some_and(|w| !w.thread.is_finished());
        match (on.unwrap_or(!running), running) {
            (true, true) => Ok("gesture mode is already on".into()),
            (false, false) => Ok("gesture mode is already off".into()),
            (false, true) => {
                if let Some(old) = worker.take() {
                    old.stop.store(true, Ordering::Relaxed);
                }
                Ok("gesture mode off".into())
            }
            (true, false) => {
                let conf = GestureSettings::from(&self.settings)?;
                if !conf.enabled {
                    return Err("gestures are turned off in jarvis.toml ([gestures] enabled = false)".into());
                }
                if std::env::var_os("DISPLAY").is_none() {
                    return Err("gestures need an X11 desktop".into());
                }
                if !std::path::Path::new(&conf.camera).exists() {
                    return Err(format!("no camera at {}", conf.camera));
                }
                let idle = conf.idle_minutes;
                let stop = Arc::new(AtomicBool::new(false));
                let (flag, bus, errors) = (stop.clone(), self.bus.clone(), self.last_error.clone());
                *errors.lock().unwrap() = None;
                let thread = std::thread::Builder::new()
                    .name("gestures".into())
                    .spawn(move || {
                        bus.publish("gestures", json!({"active": true}));
                        let ended = watch(&conf, &flag, &bus);
                        if let Err(e) = &ended {
                            tracing::warn!("gestures stopped: {e}");
                            *errors.lock().unwrap() = Some(e.to_string());
                        }
                        let why = match ended {
                            Ok(Ended::Asked) => "off",
                            Ok(Ended::Idle) => "idle",
                            Err(_) => "error",
                        };
                        bus.publish("gestures", json!({"active": false, "reason": why}));
                    })
                    .map_err(|e| e.to_string())?;
                *worker = Some(Worker { stop, thread });
                let after = if idle > 0 { format!("; it turns off after {idle} minutes without a hand in view") } else { String::new() };
                Ok(format!("gesture mode on{after}"))
            }
        }
    }

    pub fn stop(&self) {
        let _ = self.set(Some(false));
    }
}

enum Ended {
    Asked,
    Idle,
}

/// The camera loop: frames → hands (and arms) → gestures → the desktop, until stopped or
/// idle.
fn watch(conf: &GestureSettings, stop: &AtomicBool, bus: &EventBus) -> anyhow::Result<Ended> {
    let mut tracker = hands::Tracker::new(if conf.two_hands { 2 } else { 1 })?;
    let mut bodies = if conf.arms {
        body::BodyTracker::new().map_err(|e| tracing::warn!("gestures: no arms ({e})")).ok()
    } else {
        None
    };
    let mut desktop = desktop::Desktop::connect(conf.speed)?;
    let camera = camera::Camera::open(&conf.camera, conf.width, conf.height)?;
    let mut recognizer = recognize::Recognizer::default();
    let started = Instant::now();
    let mut hand_seen = Instant::now();
    let mut cursor = Cursor::default();
    let idle = Duration::from_secs(conf.idle_minutes * 60);
    let frame_time = Duration::from_secs_f32(1.0 / conf.fps as f32);
    let aspect = conf.width as f32 / conf.height as f32;
    let mut frames: u32 = 0;
    let mut steady = pose::Steady::default();
    tracing::info!("gestures: watching {}", conf.camera);
    while !stop.load(Ordering::Relaxed) {
        if conf.idle_minutes > 0 && hand_seen.elapsed() > idle {
            return Ok(Ended::Idle);
        }
        let began = Instant::now();
        let Some(frame) = camera.next(Duration::from_millis(500))? else { continue };
        frames = frames.wrapping_add(1);
        let mut found = tracker.hands(&frame)?;
        // The raised hand is the one gesturing; the other rests lower down.
        found.sort_by(|a, b| a.points[0].y.total_cmp(&b.points[0].y));
        if !found.is_empty() {
            hand_seen = Instant::now();
        }
        // The arms change slowly: the body model runs on some frames only.
        let arms = match &mut bodies {
            Some(tracker) if frames.is_multiple_of(conf.body_every) => {
                Some(tracker.body(&frame)?.map_or(arms::Arms::Down, |b| arms::arms(&b, aspect)))
            }
            _ => None,
        };
        // Each pinch lets go a little later than it closed; the other hand's only while
        // the window is in both.
        let mut seen: Vec<pose::Seen> = found
            .iter()
            .enumerate()
            .map(|(i, hand)| pose::seen(hand, if i == 0 { recognizer.pinching() } else { recognizer.stretching() }))
            .collect();
        let held = steady.feed(seen.first().map(|s| s.pose));
        if let Some(main) = seen.first_mut() {
            main.pose = held.unwrap_or(pose::Pose::Other);
        }
        for command in recognizer.feed(started.elapsed().as_secs_f32(), &seen, arms) {
            if let Command::Gesture(slot) = command {
                if *action_for(&conf.actions, slot) == Action::Stop {
                    bus.publish("gesture", json!({"text": Action::Stop.label()}));
                    return Ok(Ended::Asked);
                }
            }
            if matches!(command, Command::Pause | Command::Resume) {
                bus.publish("gestures", json!({"active": true, "paused": command == Command::Pause}));
            }
            match desktop.apply(command, &conf.actions) {
                Ok(Some(done)) => {
                    bus.publish("gesture", json!({"text": done}));
                }
                Ok(None) => {}
                Err(e) => tracing::warn!("gesture {command:?}: {e}"),
            }
        }
        let other = seen.get(1).filter(|_| recognizer.stretching());
        cursor.show(bus, &desktop, seen.first(), other, recognizer.paused());
        if let Some(rest) = frame_time.checked_sub(began.elapsed()) {
            std::thread::sleep(rest);
        }
    }
    Ok(Ended::Asked)
}

/// The ring the overlay draws where the hand is: about ten updates a second while a hand
/// is in view, and one to hide it when the hand goes. With the window in both hands, the
/// other hand gets a ring too.
#[derive(Default)]
struct Cursor {
    shown: bool,
    frames: u32,
}

impl Cursor {
    fn show(&mut self, bus: &EventBus, desktop: &desktop::Desktop, hand: Option<&pose::Seen>, other: Option<&pose::Seen>, paused: bool) {
        let Some(hand) = hand else {
            if std::mem::take(&mut self.shown) {
                bus.publish("hand", json!({"hidden": true}));
            }
            return;
        };
        self.frames = self.frames.wrapping_add(1);
        if self.shown && !self.frames.is_multiple_of(2) {
            return;
        }
        self.shown = true;
        let (low, high) = recognize::POINTER_BOX;
        let fit = |v: f32| ((v - low) / (high - low)).clamp(0.0, 1.0);
        let (x, y) = if hand.pose == pose::Pose::Point { hand.tip } else { hand.palm };
        let (x, y) = desktop.desktop_point(fit(x), fit(y));
        let pose = format!("{:?}", hand.pose).to_lowercase();
        let mut event = json!({"x": x.round(), "y": y.round(), "pose": pose, "paused": paused});
        if let Some(other) = other {
            let (ox, oy) = desktop.desktop_point(fit(other.palm.0), fit(other.palm.1));
            event["other"] = json!({"x": ox.round(), "y": oy.round()});
        }
        bus.publish("hand", event);
    }
}

pub fn register(gestures: &Arc<Gestures>, registry: &mut Registry) {
    let control = gestures.clone();
    registry.add(
        Tool::new(
            "gesture_control",
            "Gesture mode: the webcam watches the user's hands and arms to move, snap, maximize, minimize, fullscreen and resize windows (pinching with both hands stretches one like a picture on a tablet), move them between monitors, switch windows and workspaces, scroll, click, change the volume, open the app menu and move the mouse. Turn it on or off (omit `on` to flip it).",
            schema(json!({"on": {"type": "boolean"}}), &[]),
            Risk::Safe,
            move |a| {
                let control = control.clone();
                async move { control.set(a["on"].as_bool()) }
            },
        )
        .with_summary(|a| if a["on"].as_bool() == Some(false) { "إيقاف التحكم بالإيماءات".into() } else { "تشغيل التحكم بالإيماءات".into() })
        .tags(&["desktop"]),
    );
    registry.add(
        Tool::new(
            "pointed_window",
            "The window the user points at: the one under the mouse pointer, which follows their index finger in gesture mode. Use it when they say this/that window (هذه، هذي، هذا، هاي) while pointing: `info` (the default) names it; the other actions do that to it. For what the finger points at inside a window, use screen_point.",
            schema(json!({"action": {"type": "string", "enum": desktop::POINTED_ACTIONS, "default": "info"}}), &[]),
            Risk::Safe,
            |a| async move {
                let action = a["action"].as_str().unwrap_or("info").to_string();
                tokio::task::spawn_blocking(move || desktop::pointed(&action)).await.map_err(|e| e.to_string())?
            },
        )
        .with_summary(|a| match a["action"].as_str().unwrap_or("info") {
            "info" => "معرفة النافذة المشار إليها".into(),
            "focus" => "إظهار النافذة المشار إليها".into(),
            other => format!("{} للنافذة المشار إليها", Action::parse(other).map(|a| a.label()).unwrap_or_default()),
        })
        .tags(&["desktop"]),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(toml: &str) -> Settings {
        Settings { raw: toml::from_str(toml).unwrap(), ..Settings::default() }
    }

    #[test]
    fn defaults_and_config() {
        let conf = GestureSettings::from(&settings("")).unwrap();
        assert!(conf.enabled);
        assert_eq!(conf.camera, "/dev/video0");
        assert_eq!(conf.actions.len(), Slot::ALL.len());
        assert_eq!(*action_for(&conf.actions, Slot::SwipeUp), Action::Maximize);
        assert_eq!(*action_for(&conf.actions, Slot::VictoryHold), Action::Fullscreen);
        assert_eq!(*action_for(&conf.actions, Slot::ArmsCrossed), Action::Stop);
        let conf = GestureSettings::from(&settings("[gestures]\nfist_open = \"open:firefox\"\nspeed = 2\nfps = 99\n")).unwrap();
        assert_eq!(*action_for(&conf.actions, Slot::FistOpen), Action::Open(vec!["firefox".into()]));
        assert_eq!((conf.speed, conf.fps), (2.0, 30));
        assert!(GestureSettings::from(&settings("[gestures]\nswipe_up = \"fly\"\n")).is_err());
    }

    #[test]
    fn turned_off_in_the_config_it_does_not_start() {
        let gestures = Gestures::new(&settings("[gestures]\nenabled = false\n"), EventBus::new());
        assert!(gestures.set(Some(true)).unwrap_err().contains("enabled = false"));
        assert_eq!(gestures.set(Some(false)).unwrap(), "gesture mode is already off");
        assert!(!gestures.active());
    }
}
