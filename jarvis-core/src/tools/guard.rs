//! Watching the desk while its owner is away.
//!
//! `guard` on: after a short delay (time to leave) the screen is locked and the webcam is
//! watched. When someone stays in view, a picture is kept in `<data>/guard/` (the last
//! 100, readable by you only), the screen is locked again, and the picture goes to the
//! owner on Telegram when the bot is connected. With an enrolled face (`face_id`) the owner
//! raises no alarm. Unlocking the screen ends the guard; so does asking.
//!
//! Frames are looked at on this machine; only an alarm's picture is kept or sent.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use tokio::sync::mpsc;

use super::exec::which;
use super::face::{FaceId, Who};
use super::system::{cmd, lock_screen, notify_send};
use super::{arg_i64, arg_str, schema, Assessment, Registry, Tool};
use crate::connectors::telegram::BotSlot;
use crate::events::EventBus;
use crate::gestures::body::BodyTracker;
use crate::gestures::camera::{Camera, Frame};
use crate::gestures::Gestures;
use crate::permissions::Risk;

const LOOK_EVERY: Duration = Duration::from_millis(500);
/// An alarm needs this much: each look at a stranger in a row counts 2, at someone who
/// cannot be made out 1 (so the owner, coming back, has time to look at the camera).
const SURE: u32 = 6;
/// After the owner was recognised, someone who cannot be made out (looking down, turned
/// away) is taken for them until nobody was in view for this long.
const OWNER_GONE: Duration = Duration::from_secs(10);
/// Between two alarms.
const REST: Duration = Duration::from_secs(60);
const KEEP: usize = 100;
const DEFAULT_DELAY: i64 = 15;

/// Decides when what the camera sees is an alarm.
#[derive(Default)]
struct Alarm {
    seen: u32,
    last: Option<Instant>,
    owner: Option<Instant>,
}

impl Alarm {
    fn look(&mut self, who: Who, now: Instant) -> bool {
        let owner_here = self.owner.is_some_and(|at| now.duration_since(at) < OWNER_GONE);
        self.seen = match who {
            Who::Someone => self.seen + 2,
            Who::Unclear if !owner_here => self.seen + 1,
            _ => 0,
        };
        if who == Who::Owner || who == Who::Unclear && owner_here {
            self.owner = Some(now);
        }
        if self.seen < SURE || self.last.is_some_and(|at| now.duration_since(at) < REST) {
            return false;
        }
        self.last = Some(now);
        true
    }
}

pub struct Guard {
    folder: PathBuf,
    device: String,
    bus: EventBus,
    face: Arc<FaceId>,
    gestures: Arc<Gestures>,
    telegram: BotSlot,
    /// Set to stop the one that is running.
    running: Mutex<Option<Arc<AtomicBool>>>,
}

/// Whether the screen is locked, as far as the desktop tells.
async fn locked() -> bool {
    // A screensaver that does not lock says nothing: touching the mouse ends it.
    let locks = || async { cmd(&["xfconf-query", "-c", "xfce4-screensaver", "-p", "/lock/enabled"], 5, None).await.stdout.trim() != "false" };
    if which("xfce4-screensaver-command").is_some() && locks().await {
        let out = cmd(&["xfce4-screensaver-command", "--query"], 5, None).await;
        if out.code == 0 && out.stdout.contains("is active") {
            return true;
        }
    }
    let session = std::env::var("XDG_SESSION_ID").unwrap_or_else(|_| "auto".into());
    cmd(&["loginctl", "show-session", &session, "--property=LockedHint", "--value"], 5, None).await.stdout.trim() == "yes"
}

fn save(folder: &Path, frame: Frame) -> Result<PathBuf, String> {
    use std::os::unix::fs::PermissionsExt;
    let private = |path: &Path, mode| std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).map_err(|e| e.to_string());
    std::fs::create_dir_all(folder).map_err(|e| e.to_string())?;
    private(folder, 0o700)?;
    let picture = image::RgbImage::from_raw(frame.width as u32, frame.height as u32, frame.rgb).ok_or("a broken frame")?;
    let path = folder.join(format!("{}.jpg", chrono::Local::now().format("%Y%m%d-%H%M%S")));
    // The camera's frames are mirrored; a picture of someone should not be.
    image::imageops::flip_horizontal(&picture).save(&path).map_err(|e| e.to_string())?;
    private(&path, 0o600)?;
    let pictures = pictures(folder);
    for old in pictures.iter().skip(KEEP) {
        let _ = std::fs::remove_file(old);
    }
    Ok(path)
}

/// The kept pictures, the newest first.
fn pictures(folder: &Path) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = std::fs::read_dir(folder).into_iter().flatten().flatten().map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "jpg")).collect();
    found.sort();
    found.reverse();
    found
}

/// The camera loop, on its own thread: pictures of alarms go to `alarms` until `stop`.
fn watch(device: &str, face: Option<&FaceId>, stop: &AtomicBool, alarms: &mpsc::UnboundedSender<Frame>) -> anyhow::Result<()> {
    let camera = Camera::open(device, 640, 360)?;
    let mut body = BodyTracker::new()?;
    let mut alarm = Alarm::default();
    let mut last = Instant::now() - LOOK_EVERY;
    while !stop.load(Ordering::Relaxed) {
        let Some(frame) = camera.next(Duration::from_secs(1))? else { continue };
        if last.elapsed() < LOOK_EVERY {
            continue;
        }
        last = Instant::now();
        let who = match face.map(|f| f.who(&frame)) {
            // Without an enrolled face anybody is a stranger.
            None => if body.body(&frame)?.is_some() { Who::Someone } else { Who::Nobody },
            Some(Ok(Who::Nobody)) => if body.body(&frame)?.is_some() { Who::Unclear } else { Who::Nobody },
            Some(Ok(who)) => who,
            Some(Err(e)) => anyhow::bail!(e),
        };
        if alarm.look(who, Instant::now()) && alarms.send(frame).is_err() {
            break;
        }
    }
    Ok(())
}

impl Guard {
    pub fn new(data: &Path, device: String, bus: EventBus, face: Arc<FaceId>, gestures: Arc<Gestures>, telegram: BotSlot) -> Arc<Self> {
        Arc::new(Self { folder: data.join("guard"), device, bus, face, gestures, telegram, running: Mutex::default() })
    }

    pub fn active(&self) -> bool {
        self.running.lock().unwrap().as_ref().is_some_and(|stop| !stop.load(Ordering::Relaxed))
    }

    pub fn stop(&self) -> bool {
        let running = self.running.lock().unwrap().take();
        running.is_some_and(|stop| !stop.swap(true, Ordering::Relaxed))
    }

    fn start(self: &Arc<Self>, delay: Duration) -> Result<String, String> {
        if self.active() {
            return Ok("the guard is already on".into());
        }
        if !Path::new(&self.device).exists() {
            return Err(format!("no camera at {}", self.device));
        }
        let stop = Arc::new(AtomicBool::new(false));
        *self.running.lock().unwrap() = Some(stop.clone());
        tokio::spawn(self.clone().run(stop, delay));
        let phone = if self.telegram.read().unwrap().is_some() { "pictures of an alarm are sent on Telegram" } else { "Telegram is not connected, so pictures are only kept here" };
        Ok(format!("the guard starts in {} seconds and locks the screen; {phone}. Unlocking the screen ends it", delay.as_secs()))
    }

    async fn run(self: Arc<Self>, stop: Arc<AtomicBool>, delay: Duration) {
        tokio::time::sleep(delay).await;
        if stop.load(Ordering::Relaxed) {
            return;
        }
        // Gesture mode holds the camera.
        if self.gestures.active() {
            self.gestures.stop();
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        let _ = lock_screen().await;
        self.bus.publish("guard", json!({"active": true}));
        let (send, mut alarms) = mpsc::unbounded_channel();
        let me = self.clone();
        let flag = stop.clone();
        let mut camera = tokio::task::spawn_blocking(move || {
            let face = me.face.enrolled().then_some(&*me.face);
            watch(&me.device, face, &flag, &send)
        });
        let mut was_locked = false;
        let mut clock = tokio::time::interval(Duration::from_secs(2));
        let why = loop {
            tokio::select! {
                ended = &mut camera => break match ended {
                    Ok(Ok(())) => "off".to_string(),
                    Ok(Err(e)) => format!("error: {e}"),
                    Err(e) => format!("error: {e}"),
                },
                Some(frame) = alarms.recv() => self.raise(frame).await,
                _ = clock.tick() => {
                    let now = locked().await;
                    if was_locked && !now {
                        break "unlocked".to_string();
                    }
                    was_locked |= now;
                }
            }
        };
        stop.store(true, Ordering::Relaxed);
        if let Some(problem) = why.strip_prefix("error: ") {
            // A guard that fell over must not look like one that is watching.
            tracing::warn!("guard stopped: {problem}");
            let text = format!("توقفت الحراسة: {problem}");
            let _ = notify_send("Jarvis", &text).await;
            let bot = self.telegram.read().unwrap().clone();
            if let Some(bot) = bot {
                bot.notify(&format!("⚠ {text}")).await;
            }
        }
        self.bus.publish("guard", json!({"active": false, "reason": why}));
    }

    async fn raise(&self, frame: Frame) {
        // Asked of a locked screen, it would lock once more after the owner unlocks.
        if !locked().await {
            let _ = lock_screen().await;
        }
        let when = chrono::Local::now().format("%H:%M:%S").to_string();
        let text = format!("شخص أمام جهازك الساعة {when}");
        let folder = self.folder.clone();
        let saved = tokio::task::spawn_blocking(move || save(&folder, frame)).await.unwrap_or_else(|e| Err(e.to_string()));
        let path = match &saved {
            Ok(path) => path.display().to_string(),
            Err(e) => { tracing::warn!("guard picture: {e}"); String::new() }
        };
        self.bus.publish("guard_alert", json!({"text": text, "path": path}));
        let bot = self.telegram.read().unwrap().clone();
        if let Some(bot) = bot {
            match saved {
                Ok(path) => { bot.send_photo(&path, &format!("🚨 {text}")).await; }
                Err(_) => { bot.notify(&format!("🚨 {text}")).await; }
            }
        }
    }

    /// For the dashboard: whether it watches, and the names of the kept pictures.
    pub fn state(&self) -> Value {
        let names: Vec<String> = pictures(&self.folder).iter().filter_map(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()).collect();
        json!({"active": self.active(), "camera": Path::new(&self.device).exists(), "face": self.face.enrolled(), "pictures": names})
    }

    /// The kept picture of that name: only one this guard lists, never a path.
    pub fn picture(&self, name: &str) -> Option<PathBuf> {
        pictures(&self.folder).into_iter().find(|p| p.file_name().is_some_and(|n| n == name))
    }

    fn status(&self) -> String {
        let kept = pictures(&self.folder);
        let mut lines = vec![format!("guard: {}", if self.active() { "on" } else { "off" })];
        lines.push(format!("owner's face: {}", if self.face.enrolled() { "known" } else { "not enrolled (anyone raises the alarm)" }));
        lines.push(format!("alarm pictures kept: {}", kept.len()));
        lines.extend(kept.iter().take(5).map(|p| format!("- {}", p.display())));
        lines.join("\n")
    }
}

pub fn register(registry: &mut Registry, guard: Arc<Guard>) {
    registry.add(
        Tool::new("guard", "Watch the desk while the user is away (احرس الجهاز): locks the screen, watches the webcam, and when someone comes keeps a \
            picture and sends it to the user's own Telegram. on / off / status (with the last pictures).",
            schema(json!({
                "action": {"type": "string", "enum": ["on", "off", "status"]},
                "delay_seconds": {"type": "integer", "description": "time to leave before it starts; default 15"}}), &["action"]),
            Risk::Write,
            move |a| {
                let guard = guard.clone();
                async move {
                    match arg_str(&a, "action").as_str() {
                        "on" => guard.start(Duration::from_secs(arg_i64(&a, "delay_seconds", DEFAULT_DELAY).clamp(0, 600) as u64)),
                        "off" => Ok(if guard.stop() { "the guard is off" } else { "the guard was not on" }.into()),
                        _ => Ok(guard.status()),
                    }
                }
            })
            .with_assess(|a: &Value| Assessment::of(if arg_str(a, "action") == "status" { Risk::Read } else { Risk::Write }))
            .with_summary(|a| if arg_str(a, "action") == "off" { "إيقاف الحراسة".into() } else { "تشغيل الحراسة: قفل الشاشة ومراقبة الكاميرا وإرسال صورة من يقترب إلى تيليجرام".into() })
            .tags(&["security", "vision"]),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn someone_must_stay_and_alarms_rest() {
        let mut alarm = Alarm::default();
        let now = Instant::now();
        use Who::*;
        let looks: Vec<bool> = [Someone, Someone, Nobody, Someone, Someone, Owner, Someone, Someone, Someone, Someone].into_iter().map(|w| alarm.look(w, now)).collect();
        assert_eq!(looks.iter().position(|a| *a), Some(8));
        assert!(!looks[9]);
        assert!(alarm.look(Someone, now + REST));
    }

    #[test]
    fn the_owner_may_turn_away() {
        let start = Instant::now();
        let at = |seconds| start + Duration::from_secs(seconds);
        let mut alarm = Alarm::default();
        assert!(!alarm.look(Who::Owner, start));
        assert!((1..120).all(|s| !alarm.look(Who::Unclear, at(s))), "it is still the owner");
        // A clear stranger is told at once, whoever was there before.
        assert_eq!((0..3).map(|_| alarm.look(Who::Someone, at(120))).collect::<Vec<_>>(), [false, false, true]);
        // The owner left; who comes now is not taken for them.
        assert!(!alarm.look(Who::Owner, at(200)) && !alarm.look(Who::Nobody, at(201)));
        assert!((0..6).any(|_| alarm.look(Who::Unclear, at(215))));
        // Nobody known, and never a clear face: told, only later.
        let mut alarm = Alarm::default();
        assert_eq!((0..6).map(|_| alarm.look(Who::Unclear, start)).position(|a| a), Some(5));
    }

    #[test]
    fn pictures_are_private_and_not_mirrored() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("guard");
        // Left half white, right half black, as the mirrored camera gives it.
        let rgb = (0..32 * 16).flat_map(|i| if i % 32 < 16 { [255u8; 3] } else { [0; 3] }).collect();
        let path = save(&folder, Frame { width: 32, height: 16, rgb }).unwrap();
        assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, 0o600);
        let back = image::open(&path).unwrap().to_rgb8();
        assert!(back.get_pixel(2, 8)[0] < 60 && back.get_pixel(29, 8)[0] > 200);
        assert_eq!(pictures(&folder), vec![path]);
    }
}
