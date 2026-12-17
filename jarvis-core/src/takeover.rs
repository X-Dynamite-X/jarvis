//! Your hands come first: while Jarvis operates the screen (clicks, keys, typing), moving
//! the mouse, clicking, or pressing Escape twice stops it.
//!
//! Jarvis acts through XTest, and X11 names the device behind each raw event, so its own
//! clicks are never taken for yours. Once you took over, nothing more is pressed until
//! your next message. While a confirmation waits, the mouse is yours to answer it with.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use tokio::sync::watch;
use x11rb::connection::Connection;
use x11rb::protocol::xinput::{self, ConnectionExt as _, Fp3232};
use x11rb::protocol::Event;
use x11rb::rust_connection::RustConnection;

use crate::point::x11::keycodes;

/// The tools that press, click or type on your screen.
pub const CONTROL: &[&str] = &["ui_run", "ui_goal", "ui_click_at", "type_text", "press_keys"];

/// Mouse travel (device units, about pixels) within `MOVE_WINDOW` that means a hand moved
/// it, not a bumped table.
const MOVED: f64 = 60.0;
const MOVE_WINDOW: Duration = Duration::from_millis(300);
const DOUBLE_PRESS: Duration = Duration::from_millis(700);
/// A decision slower than this was a question to you.
const ASKED: Duration = Duration::from_millis(300);
/// After you answered, the hand is still leaving the mouse.
const AFTER_ANSWER: Duration = Duration::from_millis(1_200);
const POLL: Duration = Duration::from_millis(15);
const ESCAPE: u32 = 0xff1b;

tokio::task_local! {
    static TURN: Arc<Hands>;
}

/// How you took over.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Taken {
    Mouse,
    Escape,
}

impl Taken {
    /// What the model is told.
    pub fn for_model(self) -> &'static str {
        match self {
            Taken::Mouse => "stopped: the user took the mouse. Do not press, click or type any more now; say what was done and ask how to go on",
            Taken::Escape => "stopped: the user pressed Escape twice. Do not press, click or type any more now; say what was done and ask how to go on",
        }
    }

    /// What you read on the screen.
    pub fn caption(self) -> &'static str {
        match self {
            Taken::Mouse => "توقفت: الفأرة معك",
            Taken::Escape => "توقفت: ضغطت Esc مرتين",
        }
    }
}

/// One turn's control of the screen, and whether you took it back.
pub struct Hands {
    taken: watch::Sender<Option<Taken>>,
    watching: AtomicBool,
    announced: AtomicBool,
    /// Questions waiting for your answer.
    asking: AtomicU32,
    quiet_until: Mutex<Instant>,
}

impl Default for Hands {
    fn default() -> Self {
        Self {
            taken: watch::channel(None).0,
            watching: false.into(),
            announced: false.into(),
            asking: 0.into(),
            quiet_until: Mutex::new(Instant::now()),
        }
    }
}

impl Hands {
    pub fn taken(&self) -> Option<Taken> {
        *self.taken.borrow()
    }

    pub fn take(&self, how: Taken) {
        self.taken.send_if_modified(|now| now.is_none() && { *now = Some(how); true });
    }

    /// Ends when you take over; never when you do not.
    pub async fn wait_taken(&self) -> Taken {
        let mut news = self.taken.subscribe();
        let taken = news.wait_for(Option::is_some).await.ok().and_then(|t| *t);
        match taken {
            Some(how) => how,
            None => std::future::pending().await,
        }
    }

    /// True once: the first to notice says it.
    pub fn announce(&self) -> bool {
        !self.announced.swap(true, Ordering::SeqCst)
    }

    /// Held while a confirmation may be waiting for you.
    pub fn asking(self: &Arc<Self>) -> Asking {
        self.asking.fetch_add(1, Ordering::SeqCst);
        Asking { hands: self.clone(), since: Instant::now() }
    }

    fn listening(&self, now: Instant) -> bool {
        self.asking.load(Ordering::SeqCst) == 0 && now >= *self.quiet_until.lock().unwrap()
    }

    /// Start watching your mouse and keyboard, once. Without X11 nothing is watched.
    pub fn watch(self: &Arc<Self>) {
        // Tests press nothing real, and the hand on the mouse is not part of them.
        if cfg!(test) || self.watching.swap(true, Ordering::SeqCst) {
            return;
        }
        if let Err(e) = spawn_watcher(None, Arc::downgrade(self)) {
            tracing::warn!("your mouse cannot interrupt Jarvis: {e}");
        }
    }
}

pub struct Asking {
    hands: Arc<Hands>,
    since: Instant,
}

impl Drop for Asking {
    fn drop(&mut self) {
        if self.since.elapsed() > ASKED {
            *self.hands.quiet_until.lock().unwrap() = Instant::now() + AFTER_ANSWER;
        }
        self.hands.asking.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Run one turn: its tool calls share one [`Hands`].
pub async fn turn<F: std::future::Future>(work: F) -> F::Output {
    within(Arc::default(), work).await
}

pub async fn within<F: std::future::Future>(hands: Arc<Hands>, work: F) -> F::Output {
    TURN.scope(hands, work).await
}

/// This turn's hands, when a turn is running.
pub fn current() -> Option<Arc<Hands>> {
    TURN.try_with(Clone::clone).ok()
}

/// Let go of the modifiers a stopped `xdotool` may have left down.
pub async fn release_keys() {
    let argv = ["xdotool", "keyup", "Shift_L", "Control_L", "Alt_L", "Super_L"].map(String::from);
    crate::tools::exec::run(&argv, Duration::from_secs(3), None, None, None).await;
}

/// Tells a hand taking over from a bump or a single Escape.
#[derive(Default)]
struct Spotter {
    travel: f64,
    moving_since: Option<Instant>,
    escape: Option<Instant>,
}

impl Spotter {
    fn moved(&mut self, distance: f64, now: Instant) -> Option<Taken> {
        if self.moving_since.is_none_or(|since| now - since > MOVE_WINDOW) {
            (self.moving_since, self.travel) = (Some(now), 0.0);
        }
        self.travel += distance;
        (self.travel >= MOVED).then_some(Taken::Mouse)
    }

    fn pressed(&mut self, escape: bool, now: Instant) -> Option<Taken> {
        if !escape {
            self.escape = None;
            return None;
        }
        let again = self.escape.replace(now).is_some_and(|before| now - before <= DOUBLE_PRESS);
        again.then_some(Taken::Escape)
    }
}

/// The ids of the devices XTest acts through.
fn synthetic_devices(conn: &RustConnection) -> anyhow::Result<Vec<u16>> {
    let devices = conn.xinput_xi_query_device(xinput::Device::ALL)?.reply()?.infos;
    Ok(devices.iter().filter(|d| String::from_utf8_lossy(&d.name).contains("XTEST")).map(|d| d.deviceid).collect())
}

fn spawn_watcher(display: Option<&str>, hands: Weak<Hands>) -> anyhow::Result<()> {
    let (conn, screen) = x11rb::connect(display)?;
    let root = conn.setup().roots[screen].root;
    conn.xinput_xi_query_version(2, 2)?.reply()?;
    let escape = keycodes(&conn, ESCAPE)?;
    let synthetic = synthetic_devices(&conn)?;
    let mask = xinput::XIEventMask::RAW_MOTION | xinput::XIEventMask::RAW_BUTTON_PRESS | xinput::XIEventMask::RAW_KEY_PRESS;
    conn.xinput_xi_select_events(root, &[xinput::EventMask { deviceid: xinput::Device::ALL_MASTER.into(), mask: vec![mask] }])?;
    conn.flush()?;
    std::thread::Builder::new().name("takeover-x11".into()).spawn(move || {
        if let Err(e) = follow(&conn, &escape, &synthetic, &hands) {
            tracing::warn!("your mouse can no longer interrupt Jarvis: {e}");
        }
    })?;
    Ok(())
}

/// Until you take over or the turn ends.
fn follow(conn: &RustConnection, escape: &[u32], synthetic: &[u16], hands: &Weak<Hands>) -> anyhow::Result<()> {
    let mut spotter = Spotter::default();
    loop {
        let Some(hands) = hands.upgrade() else { return Ok(()) };
        while let Some(event) = conn.poll_for_event()? {
            let now = Instant::now();
            let found = match event {
                Event::XinputRawMotion(e) if !synthetic.contains(&e.sourceid) => spotter.moved(distance(&e.axisvalues_raw), now),
                Event::XinputRawButtonPress(e) if !synthetic.contains(&e.sourceid) => Some(Taken::Mouse),
                Event::XinputRawKeyPress(e) if !synthetic.contains(&e.sourceid) => spotter.pressed(escape.contains(&e.detail), now),
                _ => None,
            };
            if !hands.listening(now) {
                spotter = Spotter::default();
            } else if let Some(how) = found {
                hands.take(how);
                return Ok(());
            }
        }
        drop(hands);
        std::thread::sleep(POLL);
    }
}

fn distance(axes: &[Fp3232]) -> f64 {
    axes.iter().map(|v| (f64::from(v.integral) + f64::from(v.frac) / 4_294_967_296.0).abs()).sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bump_is_not_a_hand() {
        let (mut spotter, start) = (Spotter::default(), Instant::now());
        assert_eq!(spotter.moved(20.0, start), None);
        assert_eq!(spotter.moved(50.0, start + Duration::from_millis(900)), None);
        assert_eq!(spotter.moved(15.0, start + Duration::from_millis(1_000)), Some(Taken::Mouse));
    }

    #[test]
    fn escape_counts_twice_in_a_row_only() {
        let (mut spotter, start) = (Spotter::default(), Instant::now());
        let at = |ms| start + Duration::from_millis(ms);
        assert_eq!(spotter.pressed(true, at(0)), None);
        assert_eq!(spotter.pressed(true, at(1_000)), None); // too late: the first of a new pair
        assert_eq!(spotter.pressed(false, at(1_100)), None);
        assert_eq!(spotter.pressed(true, at(1_200)), None); // another key came between
        assert_eq!(spotter.pressed(true, at(1_400)), Some(Taken::Escape));
    }

    #[tokio::test]
    async fn the_mouse_is_free_while_a_question_waits() {
        let hands = Arc::new(Hands::default());
        assert!(hands.listening(Instant::now()));
        let question = hands.asking();
        assert!(!hands.listening(Instant::now()));
        drop(question); // decided at once: nobody was asked
        assert!(hands.listening(Instant::now()));
        let mut question = hands.asking();
        question.since -= Duration::from_secs(2);
        drop(question); // you answered: the hand is still on the mouse
        assert!(!hands.listening(Instant::now()));
        assert!(hands.listening(Instant::now() + AFTER_ANSWER));
    }

    /// Live, only listening: move the real mouse within 25 s.
    /// `cargo test -p jarvis-core --lib a_real_hand -- --ignored --nocapture`
    #[tokio::test]
    #[ignore = "needs a hand on the mouse"]
    async fn a_real_hand_stops_it() {
        let hands = Arc::new(Hands::default());
        spawn_watcher(None, Arc::downgrade(&hands)).unwrap();
        let how = tokio::time::timeout(Duration::from_secs(25), hands.wait_taken()).await;
        println!("taken over by {:?}", how.expect("nobody moved the mouse"));
    }

    /// What Jarvis itself does through XTest never counts as you.
    #[tokio::test]
    async fn its_own_clicks_do_not_stop_it() {
        const DISPLAY: &str = ":189";
        use crate::tools::exec::which;
        if which("Xvfb").is_none() || which("xdotool").is_none() {
            return;
        }
        let mut server = tokio::process::Command::new("Xvfb").args([DISPLAY, "-nolisten", "tcp"])
            .stderr(std::process::Stdio::null()).kill_on_drop(true).spawn().unwrap();
        crate::point::x11::wait_for_display(Some(DISPLAY)).await;
        let hands = Arc::new(Hands::default());
        spawn_watcher(Some(DISPLAY), Arc::downgrade(&hands)).unwrap();
        let done = tokio::process::Command::new("xdotool").env("DISPLAY", DISPLAY)
            .args(["mousemove", "500", "400", "click", "1", "key", "Escape", "key", "Escape", "mousemove", "10", "10"])
            .status().await.unwrap();
        assert!(done.success());
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(hands.taken(), None);
        // SAFETY: only sends a signal, to the child started above.
        unsafe { libc::kill(server.id().unwrap() as i32, libc::SIGTERM) };
        server.wait().await.unwrap();
    }
}
