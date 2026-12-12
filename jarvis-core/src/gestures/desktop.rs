//! What gestures do to the desktop, through X11 directly (EWMH messages to the window
//! manager, XTest for clicks and the wheel): a drag sends a move every frame, and starting
//! a program for each would lag.

use std::process::{Command as Process, Stdio};

use x11rb::connection::Connection;
use x11rb::protocol::xproto::{AtomEnum, ClientMessageEvent, ConnectionExt as _, EventMask, Window};
use x11rb::protocol::xtest::ConnectionExt as _;
use x11rb::rust_connection::RustConnection;
use x11rb::NONE;

use super::recognize::{Command, Edge, Slot};

/// What a configurable gesture does, from `[gestures]` in jarvis.toml.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    None,
    Maximize,
    Minimize,
    /// Back to its size before it was maximized.
    Restore,
    Fullscreen,
    /// Move the window to the monitor on its left or right.
    MonitorLeft,
    MonitorRight,
    NextWindow,
    PrevWindow,
    NextDesktop,
    PrevDesktop,
    ShowDesktop,
    /// The list of open windows.
    Windows,
    /// The app menu (Whisker menu, else the app finder).
    Launcher,
    VolumeUp,
    VolumeDown,
    /// Close the window (the app may ask to save first).
    Close,
    /// Turn gesture mode off.
    Stop,
    /// Start a program: `open:firefox`.
    Open(Vec<String>),
    /// Press keys with xdotool: `keys:super+d`.
    Keys(String),
}

const NAMES: &[(&str, Action)] = &[
    ("none", Action::None),
    ("maximize", Action::Maximize),
    ("minimize", Action::Minimize),
    ("restore", Action::Restore),
    ("fullscreen", Action::Fullscreen),
    ("monitor_left", Action::MonitorLeft),
    ("monitor_right", Action::MonitorRight),
    ("next_window", Action::NextWindow),
    ("prev_window", Action::PrevWindow),
    ("next_desktop", Action::NextDesktop),
    ("prev_desktop", Action::PrevDesktop),
    ("show_desktop", Action::ShowDesktop),
    ("windows", Action::Windows),
    ("launcher", Action::Launcher),
    ("volume_up", Action::VolumeUp),
    ("volume_down", Action::VolumeDown),
    ("close", Action::Close),
    ("stop", Action::Stop),
];

impl Action {
    pub fn parse(text: &str) -> Result<Self, String> {
        let text = text.trim();
        if text.is_empty() {
            return Ok(Self::None);
        }
        if let Some((_, action)) = NAMES.iter().find(|(name, _)| *name == text) {
            return Ok(action.clone());
        }
        if let Some(program) = text.strip_prefix("open:") {
            let argv = shlex::split(program).filter(|a| !a.is_empty()).ok_or_else(|| format!("bad program in {text:?}"))?;
            return Ok(Self::Open(argv));
        }
        if let Some(keys) = text.strip_prefix("keys:").filter(|k| !k.trim().is_empty()) {
            return Ok(Self::Keys(keys.trim().to_string()));
        }
        let names: Vec<&str> = NAMES.iter().map(|(name, _)| *name).collect();
        Err(format!("unknown gesture action {text:?}: {}, open:<program>, keys:<keys>", names.join(", ")))
    }

    /// Done to one window (the active one, or the one pointed at).
    pub fn on_a_window(&self) -> bool {
        matches!(
            self,
            Self::Maximize | Self::Minimize | Self::Restore | Self::Fullscreen | Self::MonitorLeft | Self::MonitorRight | Self::Close
        )
    }

    /// For the island, in Arabic.
    pub fn label(&self) -> String {
        match self {
            Self::None => String::new(),
            Self::Maximize => "تكبير".into(),
            Self::Minimize => "تصغير".into(),
            Self::Restore => "استعادة الحجم".into(),
            Self::Fullscreen => "ملء الشاشة".into(),
            Self::MonitorLeft => "إلى الشاشة اليسرى".into(),
            Self::MonitorRight => "إلى الشاشة اليمنى".into(),
            Self::NextWindow => "النافذة التالية".into(),
            Self::PrevWindow => "النافذة السابقة".into(),
            Self::NextDesktop => "سطح المكتب التالي".into(),
            Self::PrevDesktop => "سطح المكتب السابق".into(),
            Self::ShowDesktop => "سطح المكتب".into(),
            Self::Windows => "النوافذ المفتوحة".into(),
            Self::Launcher => "قائمة التطبيقات".into(),
            Self::VolumeUp => "الصوت +".into(),
            Self::VolumeDown => "الصوت −".into(),
            Self::Close => "إغلاق النافذة".into(),
            Self::Stop => "إيقاف الإيماءات".into(),
            Self::Open(argv) => format!("فتح {}", argv[0]),
            Self::Keys(keys) => keys.clone(),
        }
    }
}

/// The actions of the configurable gestures, one per `Slot`.
pub type Actions = Vec<(Slot, Action)>;

pub fn action_for(actions: &Actions, slot: Slot) -> &Action {
    actions.iter().find(|(s, _)| *s == slot).map_or(&Action::None, |(_, a)| a)
}

/// A rectangle in desktop pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    fn centre(self) -> (f32, f32) {
        (self.x + self.w / 2.0, self.y + self.h / 2.0)
    }

    fn contains(self, (x, y): (f32, f32)) -> bool {
        x >= self.x && y >= self.y && x < self.x + self.w && y < self.y + self.h
    }

    /// The part of `self` inside `other`.
    fn within(self, other: Rect) -> Rect {
        let (x, y) = (self.x.max(other.x), self.y.max(other.y));
        let (r, b) = ((self.x + self.w).min(other.x + other.w), (self.y + self.h).min(other.y + other.h));
        Rect { x, y, w: (r - x).max(0.0), h: (b - y).max(0.0) }
    }
}

/// The monitor holding `point` (else the first), and the one beside it towards `left`.
pub fn neighbour(monitors: &[Rect], point: (f32, f32), left: bool) -> Option<(Rect, Rect)> {
    let here = *monitors.iter().find(|m| m.contains(point)).or_else(|| monitors.first())?;
    let beside = monitors
        .iter()
        .filter(|m| if left { m.x + m.w <= here.x + 1.0 } else { m.x >= here.x + here.w - 1.0 })
        .min_by(|a, b| (a.x - here.x).abs().total_cmp(&(b.x - here.x).abs()))?;
    Some((here, *beside))
}

/// The same place on another monitor: kept at its offset, made to fit.
pub fn carry(window: Rect, from: Rect, to: Rect) -> Rect {
    let (w, h) = (window.w.min(to.w), window.h.min(to.h));
    let x = (to.x + (window.x - from.x)).clamp(to.x, to.x + to.w - w);
    let y = (to.y + (window.y - from.y)).clamp(to.y, to.y + to.h - h);
    Rect { x, y, w, h }
}

/// The half (or all) of `area` a window snaps to at `edge`.
/// `from` grown `scale` times about its middle, the middle moved by `moved` (pixels): no
/// smaller than `MIN_SIZE`, no larger than the desktop, its title bar on it.
pub fn stretched(from: Rect, scale: f32, moved: (f32, f32), desktop: (f32, f32)) -> Rect {
    let w = (from.w * scale).clamp(MIN_SIZE.0, desktop.0);
    let h = (from.h * scale).clamp(MIN_SIZE.1, desktop.1);
    let (cx, cy) = (from.x + from.w / 2.0 + moved.0, from.y + from.h / 2.0 + moved.1);
    let x = (cx - w / 2.0).clamp(-w / 2.0, desktop.0 - w / 2.0);
    let y = (cy - h / 2.0).clamp(0.0, desktop.1 - 40.0);
    Rect { x, y, w, h }
}

pub fn snapped(area: Rect, edge: Edge) -> Rect {
    match edge {
        Edge::Left => Rect { w: area.w / 2.0, ..area },
        Edge::Right => Rect { x: area.x + area.w / 2.0, w: area.w / 2.0, ..area },
        Edge::Top => area,
    }
}

struct Atoms {
    active: u32,
    state: u32,
    max_vert: u32,
    max_horz: u32,
    fullscreen: u32,
    move_resize: u32,
    change_state: u32,
    window_type: u32,
    type_desktop: u32,
    type_dock: u32,
    frame_extents: u32,
    current_desktop: u32,
    desktops: u32,
    showing_desktop: u32,
    workarea: u32,
    stacking: u32,
    wm_desktop: u32,
    hidden: u32,
    close: u32,
    name: u32,
    utf8: u32,
}

pub struct Desktop {
    conn: RustConnection,
    root: Window,
    size: (f32, f32),
    atoms: Atoms,
    /// The window being dragged or resized, and where it was put last.
    held: Option<(Window, Rect)>,
    /// The size of the window when the resize began.
    resize_from: Option<Rect>,
    /// How many desktop widths the window moves for a hand moving across the whole view.
    speed: f32,
}

const MIN_SIZE: (f32, f32) = (320.0, 240.0);
/// `_NET_MOVERESIZE_WINDOW`: StaticGravity (the window's inside, not its frame), x, y,
/// width and height given, sent by a pager.
const MOVE_FLAGS: u32 = 10 | (0b1111 << 8) | (2 << 12);
const ICONIC_STATE: u32 = 3;
/// `_NET_WM_STATE` actions.
const REMOVE: u32 = 0;
const ADD: u32 = 1;
const TOGGLE: u32 = 2;
/// XTest event kinds and mouse buttons.
const BUTTON_PRESS: u8 = 4;
const BUTTON_RELEASE: u8 = 5;
const LEFT: u8 = 1;
const RIGHT: u8 = 3;
const WHEEL_UP: u8 = 4;
const WHEEL_DOWN: u8 = 5;

fn launcher() -> Option<&'static str> {
    ["xfce4-popup-whiskermenu", "xfce4-appfinder"].into_iter().find(|p| crate::tools::exec::which(p).is_some())
}

/// Start a program and leave it running; a thread collects it when it ends.
fn spawn(argv: &[&str]) -> anyhow::Result<()> {
    let (program, args) = argv.split_first().ok_or_else(|| anyhow::anyhow!("nothing to start"))?;
    let mut child = Process::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| anyhow::anyhow!("{program}: {e}"))?;
    std::thread::spawn(move || child.wait());
    Ok(())
}

/// What `pointed_window` can do to the window pointed at.
pub const POINTED_ACTIONS: &[&str] =
    &["info", "focus", "maximize", "minimize", "restore", "fullscreen", "monitor_left", "monitor_right", "close"];

/// Do `action` (one of `POINTED_ACTIONS`) to the window under the pointer; says what was
/// done, to whom.
pub fn pointed(action: &str) -> Result<String, String> {
    let fail = |e: anyhow::Error| e.to_string();
    let desktop = Desktop::connect(1.0).map_err(fail)?;
    let Some((window, title)) = desktop.window_at_pointer().map_err(fail)? else {
        return Err("the pointer is not over any window; ask the user to point at one".into());
    };
    match action {
        "info" => Ok(format!("the user points at the window {title:?}")),
        "focus" => desktop.focus(window).map(|()| format!("focused {title:?}")).map_err(fail),
        _ => {
            let todo = Action::parse(action).ok().filter(Action::on_a_window).ok_or_else(|| format!("unknown action {action:?}: {}", POINTED_ACTIONS.join(", ")))?;
            if desktop.on_window(window, &todo).map_err(fail)? {
                Ok(format!("{action}: {title:?}"))
            } else {
                Err(format!("no monitor that way for {title:?}"))
            }
        }
    }
}

impl Desktop {
    pub fn connect(speed: f32) -> anyhow::Result<Self> {
        let (conn, screen) = x11rb::connect(None)?;
        let (root, size) = {
            let screen = &conn.setup().roots[screen];
            (screen.root, (f32::from(screen.width_in_pixels), f32::from(screen.height_in_pixels)))
        };
        let atom = |name: &str| -> anyhow::Result<u32> { Ok(conn.intern_atom(false, name.as_bytes())?.reply()?.atom) };
        let atoms = Atoms {
            active: atom("_NET_ACTIVE_WINDOW")?,
            state: atom("_NET_WM_STATE")?,
            max_vert: atom("_NET_WM_STATE_MAXIMIZED_VERT")?,
            max_horz: atom("_NET_WM_STATE_MAXIMIZED_HORZ")?,
            fullscreen: atom("_NET_WM_STATE_FULLSCREEN")?,
            move_resize: atom("_NET_MOVERESIZE_WINDOW")?,
            change_state: atom("WM_CHANGE_STATE")?,
            window_type: atom("_NET_WM_WINDOW_TYPE")?,
            type_desktop: atom("_NET_WM_WINDOW_TYPE_DESKTOP")?,
            type_dock: atom("_NET_WM_WINDOW_TYPE_DOCK")?,
            frame_extents: atom("_NET_FRAME_EXTENTS")?,
            current_desktop: atom("_NET_CURRENT_DESKTOP")?,
            desktops: atom("_NET_NUMBER_OF_DESKTOPS")?,
            showing_desktop: atom("_NET_SHOWING_DESKTOP")?,
            workarea: atom("_NET_WORKAREA")?,
            stacking: atom("_NET_CLIENT_LIST_STACKING")?,
            wm_desktop: atom("_NET_WM_DESKTOP")?,
            hidden: atom("_NET_WM_STATE_HIDDEN")?,
            close: atom("_NET_CLOSE_WINDOW")?,
            name: atom("_NET_WM_NAME")?,
            utf8: atom("UTF8_STRING")?,
        };
        Ok(Self { conn, root, size, atoms, held: None, resize_from: None, speed })
    }

    /// Where the pointer is for (x, y) from 0 to 1 across the desktop.
    pub fn desktop_point(&self, x: f32, y: f32) -> (f32, f32) {
        (x * (self.size.0 - 1.0), y * (self.size.1 - 1.0))
    }

    /// Carry out one command (`Gesture`s with their action from `actions`). Returns what
    /// to show on the island, if anything.
    pub fn apply(&mut self, command: Command, actions: &Actions) -> anyhow::Result<Option<String>> {
        match command {
            Command::DragStart => {
                self.held = self.grab()?;
                return Ok(self.held.map(|_| "سحب النافذة".into()));
            }
            Command::DragBy { dx, dy } => {
                if let Some((window, mut rect)) = self.held {
                    rect.x = (rect.x + dx * self.size.0 * self.speed).clamp(-rect.w / 2.0, self.size.0 - rect.w / 2.0);
                    rect.y = (rect.y + dy * self.size.1 * self.speed).clamp(0.0, self.size.1 - 40.0);
                    self.place(window, rect)?;
                    self.held = Some((window, rect));
                }
            }
            Command::DragEnd { edge } => {
                let held = self.held.take();
                if let (Some((window, rect)), Some(edge)) = (held, edge) {
                    return self.snap(window, rect, edge);
                }
            }
            Command::ResizeEnd => {
                self.held = None;
                self.resize_from = None;
            }
            Command::ResizeStart => {
                self.held = self.grab()?;
                self.resize_from = self.held.map(|(_, rect)| rect);
                return Ok(self.held.map(|_| "تغيير الحجم".into()));
            }
            Command::Resize { scale } => {
                if let (Some((window, _)), Some(from)) = (self.held, self.resize_from) {
                    let w = (from.w * scale).clamp(MIN_SIZE.0, self.size.0);
                    let h = (from.h * scale).clamp(MIN_SIZE.1, self.size.1);
                    let rect = Rect { x: from.x + (from.w - w) / 2.0, y: (from.y + (from.h - h) / 2.0).max(0.0), w, h };
                    self.place(window, rect)?;
                    self.held = Some((window, rect));
                }
            }
            Command::Stretch { scale, dx, dy } => {
                if let (Some((window, _)), Some(from)) = (self.held, self.resize_from) {
                    let rect = stretched(from, scale, (dx * self.size.0 * self.speed, dy * self.size.1 * self.speed), self.size);
                    self.place(window, rect)?;
                    self.held = Some((window, rect));
                }
            }
            Command::Pointer { x, y } => {
                let (px, py) = self.desktop_point(x, y);
                self.conn.warp_pointer(NONE, self.root, 0, 0, 0, 0, px as i16, py as i16)?;
                self.conn.flush()?;
            }
            Command::Click => {
                self.press(LEFT, 1)?;
                return Ok(Some("نقرة".into()));
            }
            Command::RightClick => {
                self.press(RIGHT, 1)?;
                return Ok(Some("نقرة يمين".into()));
            }
            Command::Scroll { clicks } => {
                self.press(if clicks > 0 { WHEEL_UP } else { WHEEL_DOWN }, clicks.unsigned_abs())?;
            }
            Command::Pause => {
                self.held = None;
                return Ok(Some("إيقاف مؤقت ✊✊".into()));
            }
            Command::Resume => return Ok(Some("استئناف".into())),
            Command::Gesture(slot) => return self.act(action_for(actions, slot)),
        }
        Ok(None)
    }

    /// Press and let go of a mouse button `times` times.
    fn press(&self, button: u8, times: u32) -> anyhow::Result<()> {
        for _ in 0..times {
            for kind in [BUTTON_PRESS, BUTTON_RELEASE] {
                self.conn.xtest_fake_input(kind, button, x11rb::CURRENT_TIME, self.root, 0, 0, 0)?;
            }
        }
        self.conn.flush()?;
        Ok(())
    }

    fn act(&mut self, action: &Action) -> anyhow::Result<Option<String>> {
        match action {
            Action::None | Action::Stop => return Ok(None),
            _ if action.on_a_window() => {
                let Some(window) = self.active()? else { return Ok(None) };
                if !self.on_window(window, action)? {
                    return Ok(None);
                }
            }
            Action::NextDesktop | Action::PrevDesktop => self.switch_desktop(*action == Action::NextDesktop)?,
            Action::ShowDesktop => {
                let showing = self.cardinal(self.root, self.atoms.showing_desktop)?.unwrap_or(0);
                self.message(self.root, self.atoms.showing_desktop, [u32::from(showing == 0), 0, 0, 0, 0])?;
            }
            Action::Windows => spawn(&["xfdesktop", "--windowlist"])?,
            Action::Launcher => spawn(&[launcher().ok_or_else(|| anyhow::anyhow!("no app menu found (xfce4-appfinder)"))?])?,
            Action::NextWindow => spawn(&["xdotool", "key", "alt+Tab"])?,
            Action::PrevWindow => spawn(&["xdotool", "key", "alt+shift+Tab"])?,
            Action::VolumeUp => spawn(&["pactl", "set-sink-volume", "@DEFAULT_SINK@", "+5%"])?,
            Action::VolumeDown => spawn(&["pactl", "set-sink-volume", "@DEFAULT_SINK@", "-5%"])?,
            Action::Open(argv) => spawn(&argv.iter().map(String::as_str).collect::<Vec<_>>())?,
            Action::Keys(keys) => spawn(&["xdotool", "key", keys])?,
            _ => unreachable!("window actions are handled above"),
        }
        Ok(Some(action.label()))
    }

    /// Do a window action (`Action::on_a_window`) to `window`; false when it could not
    /// (no monitor that way).
    pub fn on_window(&self, window: Window, action: &Action) -> anyhow::Result<bool> {
        match action {
            Action::Maximize => self.state(window, ADD, self.atoms.max_vert, self.atoms.max_horz)?,
            Action::Restore => self.state(window, REMOVE, self.atoms.max_vert, self.atoms.max_horz)?,
            Action::Fullscreen => self.state(window, TOGGLE, self.atoms.fullscreen, 0)?,
            Action::Minimize => self.message(window, self.atoms.change_state, [ICONIC_STATE, 0, 0, 0, 0])?,
            Action::MonitorLeft | Action::MonitorRight => return self.to_monitor(window, *action == Action::MonitorLeft),
            // Sent as a pager: the window manager asks the app to close.
            Action::Close => self.message(window, self.atoms.close, [x11rb::CURRENT_TIME, 2, 0, 0, 0])?,
            _ => anyhow::bail!("{action:?} is not something done to one window"),
        }
        Ok(true)
    }

    /// Bring `window` to the front with the focus.
    pub fn focus(&self, window: Window) -> anyhow::Result<()> {
        self.message(window, self.atoms.active, [2, x11rb::CURRENT_TIME, 0, 0, 0])
    }

    /// The window under the mouse pointer (which follows the finger while pointing), and
    /// its title: the topmost one on this workspace, frame included, not minimized.
    pub fn window_at_pointer(&self) -> anyhow::Result<Option<(Window, String)>> {
        let pointer = self.conn.query_pointer(self.root)?.reply()?;
        let at = (f32::from(pointer.root_x), f32::from(pointer.root_y));
        let list = self.conn.get_property(false, self.root, self.atoms.stacking, AtomEnum::WINDOW, 0, 1024)?.reply()?;
        let stacked: Vec<Window> = list.value32().into_iter().flatten().collect();
        let workspace = self.cardinal(self.root, self.atoms.current_desktop)?;
        // Bottom to top: the topmost is last.
        for &window in stacked.iter().rev() {
            // A window can close while we look: skip it.
            let under = || -> anyhow::Result<bool> {
                if !self.ordinary(window)? || self.has_state(window, self.atoms.hidden)? {
                    return Ok(false);
                }
                const EVERY_WORKSPACE: u32 = u32::MAX;
                if self.cardinal(window, self.atoms.wm_desktop)?.is_some_and(|d| d != EVERY_WORKSPACE && Some(d) != workspace) {
                    return Ok(false);
                }
                let (inside, [left, right, top, bottom]) = (self.rect(window)?, self.frame(window)?);
                let outer = Rect { x: inside.x - left, y: inside.y - top, w: inside.w + left + right, h: inside.h + top + bottom };
                Ok(outer.contains(at))
            };
            if under().unwrap_or(false) {
                return Ok(Some((window, self.title(window)?)));
            }
        }
        Ok(None)
    }

    fn title(&self, window: Window) -> anyhow::Result<String> {
        let wide = self.conn.get_property(false, window, self.atoms.name, self.atoms.utf8, 0, 256)?.reply()?;
        if !wide.value.is_empty() {
            return Ok(String::from_utf8_lossy(&wide.value).into_owned());
        }
        let old = self.conn.get_property(false, window, AtomEnum::WM_NAME, AtomEnum::STRING, 0, 256)?.reply()?;
        Ok(String::from_utf8_lossy(&old.value).into_owned())
    }

    /// Not the desktop and not a panel.
    fn ordinary(&self, window: Window) -> anyhow::Result<bool> {
        let kinds = self.conn.get_property(false, window, self.atoms.window_type, AtomEnum::ATOM, 0, 8)?.reply()?;
        let skip = [self.atoms.type_desktop, self.atoms.type_dock];
        Ok(!kinds.value32().is_some_and(|mut v| v.any(|k| skip.contains(&k))))
    }

    fn has_state(&self, window: Window, state: u32) -> anyhow::Result<bool> {
        let reply = self.conn.get_property(false, window, self.atoms.state, AtomEnum::ATOM, 0, 32)?.reply()?;
        Ok(reply.value32().is_some_and(|mut v| v.any(|s| s == state)))
    }

    /// The window that has the focus, unless it is the desktop or a panel.
    fn active(&self) -> anyhow::Result<Option<Window>> {
        let Some(window) = self.cardinal(self.root, self.atoms.active)?.filter(|&w| w != 0) else { return Ok(None) };
        Ok(self.ordinary(window)?.then_some(window))
    }

    /// The first 32-bit value of a property, of any type.
    fn cardinal(&self, window: Window, property: u32) -> anyhow::Result<Option<u32>> {
        let reply = self.conn.get_property(false, window, property, AtomEnum::ANY, 0, 1)?.reply()?;
        Ok(reply.value32().and_then(|mut v| v.next()))
    }

    /// Where `window` is (its inside, without the frame).
    fn rect(&self, window: Window) -> anyhow::Result<Rect> {
        let geometry = self.conn.get_geometry(window)?.reply()?;
        let at = self.conn.translate_coordinates(window, self.root, 0, 0)?.reply()?;
        Ok(Rect { x: at.dst_x.into(), y: at.dst_y.into(), w: geometry.width.into(), h: geometry.height.into() })
    }

    /// Left, right, top, bottom of the frame around `window`.
    fn frame(&self, window: Window) -> anyhow::Result<[f32; 4]> {
        let reply = self.conn.get_property(false, window, self.atoms.frame_extents, AtomEnum::CARDINAL, 0, 4)?.reply()?;
        let values: Vec<f32> = reply.value32().into_iter().flatten().map(|v| v as f32).collect();
        Ok(<[f32; 4]>::try_from(values).unwrap_or_default())
    }

    /// The area free of panels, from `_NET_WORKAREA` (the whole desktop if unknown).
    fn workarea(&self) -> anyhow::Result<Rect> {
        let reply = self.conn.get_property(false, self.root, self.atoms.workarea, AtomEnum::CARDINAL, 0, 4)?.reply()?;
        let v: Vec<f32> = reply.value32().into_iter().flatten().map(|v| v as f32).collect();
        Ok(match v[..] {
            [x, y, w, h] => Rect { x, y, w, h },
            _ => Rect { x: 0.0, y: 0.0, w: self.size.0, h: self.size.1 },
        })
    }

    fn monitors(&self) -> anyhow::Result<Vec<Rect>> {
        let free = self.workarea()?;
        Ok(crate::point::x11::monitors()?
            .into_iter()
            .map(|m| Rect { x: m.x as f32, y: m.y as f32, w: m.width as f32, h: m.height as f32 }.within(free))
            .collect())
    }

    /// The active window, no longer maximized, and where it is.
    fn grab(&self) -> anyhow::Result<Option<(Window, Rect)>> {
        let Some(window) = self.active()? else { return Ok(None) };
        if self.maximized(window)? {
            self.state(window, REMOVE, self.atoms.max_vert, self.atoms.max_horz)?;
            // The window manager puts it back at its old size first.
            std::thread::sleep(std::time::Duration::from_millis(80));
        }
        Ok(Some((window, self.rect(window)?)))
    }

    fn maximized(&self, window: Window) -> anyhow::Result<bool> {
        Ok(self.has_state(window, self.atoms.max_vert)? || self.has_state(window, self.atoms.max_horz)?)
    }

    /// Add, remove or toggle one or two `_NET_WM_STATE`s.
    fn state(&self, window: Window, action: u32, first: u32, second: u32) -> anyhow::Result<()> {
        self.message(window, self.atoms.state, [action, first, second, 2, 0])
    }

    /// The dragged window let go at the view's edge: half of its monitor, or all of it.
    fn snap(&self, window: Window, rect: Rect, edge: Edge) -> anyhow::Result<Option<String>> {
        if edge == Edge::Top {
            self.state(window, ADD, self.atoms.max_vert, self.atoms.max_horz)?;
            return Ok(Some("تكبير".into()));
        }
        let monitors = self.monitors()?;
        let Some(area) = monitors.iter().find(|m| m.contains(rect.centre())).or_else(|| monitors.first()) else {
            return Ok(None);
        };
        let [left, right, top, bottom] = self.frame(window)?;
        let half = snapped(*area, edge);
        let inside = Rect { x: half.x + left, y: half.y + top, w: half.w - left - right, h: half.h - top - bottom };
        self.place(window, inside)?;
        Ok(Some(if edge == Edge::Left { "النصف الأيسر".into() } else { "النصف الأيمن".into() }))
    }

    /// Move `window` to the monitor beside its own; false when there is none that way.
    fn to_monitor(&self, window: Window, left: bool) -> anyhow::Result<bool> {
        let was_maximized = self.maximized(window)?;
        if was_maximized {
            self.state(window, REMOVE, self.atoms.max_vert, self.atoms.max_horz)?;
            std::thread::sleep(std::time::Duration::from_millis(80));
        }
        let rect = self.rect(window)?;
        let Some((here, there)) = neighbour(&self.monitors()?, rect.centre(), left) else { return Ok(false) };
        self.place(window, carry(rect, here, there))?;
        if was_maximized {
            std::thread::sleep(std::time::Duration::from_millis(80));
            self.state(window, ADD, self.atoms.max_vert, self.atoms.max_horz)?;
        }
        Ok(true)
    }

    fn switch_desktop(&self, next: bool) -> anyhow::Result<()> {
        let count = self.cardinal(self.root, self.atoms.desktops)?.unwrap_or(1).max(1);
        let now = self.cardinal(self.root, self.atoms.current_desktop)?.unwrap_or(0);
        let to = if next { (now + 1) % count } else { (now + count - 1) % count };
        self.message(self.root, self.atoms.current_desktop, [to, x11rb::CURRENT_TIME, 0, 0, 0])
    }

    fn place(&self, window: Window, rect: Rect) -> anyhow::Result<()> {
        let n = |v: f32| v.round() as i32 as u32;
        self.message(window, self.atoms.move_resize, [MOVE_FLAGS, n(rect.x), n(rect.y), n(rect.w), n(rect.h)])
    }

    /// A request to the window manager about `window`.
    fn message(&self, window: Window, kind: u32, data: [u32; 5]) -> anyhow::Result<()> {
        let event = ClientMessageEvent::new(32, window, kind, data);
        let mask = EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY;
        self.conn.send_event(false, self.root, mask, event)?;
        self.conn.flush()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LAPTOP: Rect = Rect { x: 0.0, y: 35.0, w: 1920.0, h: 1045.0 };
    const SCREEN: Rect = Rect { x: 1920.0, y: 35.0, w: 1920.0, h: 1045.0 };

    #[test]
    fn actions_from_the_config() {
        assert_eq!(Action::parse("maximize"), Ok(Action::Maximize));
        assert_eq!(Action::parse("fullscreen"), Ok(Action::Fullscreen));
        assert_eq!(Action::parse(" none "), Ok(Action::None));
        assert_eq!(Action::parse("open:code --new-window"), Ok(Action::Open(vec!["code".into(), "--new-window".into()])));
        assert_eq!(Action::parse("keys:super+d"), Ok(Action::Keys("super+d".into())));
        assert!(Action::parse("open:").is_err());
        assert!(Action::parse("keys: ").is_err());
        assert!(Action::parse("explode").unwrap_err().contains("monitor_left"));
        assert_eq!(Action::parse("close"), Ok(Action::Close));
        // The window actions are the ones `pointed_window` offers.
        let on_window: Vec<&str> = NAMES.iter().filter(|(_, a)| a.on_a_window()).map(|(n, _)| *n).collect();
        assert!(on_window.iter().all(|n| POINTED_ACTIONS.contains(n)), "{on_window:?}");
        // Every named action has a label, and "none" says nothing.
        assert!(NAMES.iter().all(|(name, a)| *name == "none" || !a.label().is_empty()));
    }

    /// On a desktop: `cargo test -p jarvis-core --lib the_window_under_the_pointer -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn the_window_under_the_pointer() {
        println!("{:?}", pointed("info"));
    }

    #[test]
    fn the_monitor_beside() {
        let both = [LAPTOP, SCREEN];
        assert_eq!(neighbour(&both, (500.0, 500.0), false), Some((LAPTOP, SCREEN)));
        assert_eq!(neighbour(&both, (2500.0, 500.0), true), Some((SCREEN, LAPTOP)));
        assert_eq!(neighbour(&both, (500.0, 500.0), true), None, "nothing left of the laptop");
        assert_eq!(neighbour(&[LAPTOP], (500.0, 500.0), false), None);
    }

    #[test]
    fn carried_to_the_same_place_and_kept_on_screen() {
        let window = Rect { x: 100.0, y: 135.0, w: 800.0, h: 600.0 };
        assert_eq!(carry(window, LAPTOP, SCREEN), Rect { x: 2020.0, ..window });
        let wide = Rect { x: 1500.0, y: 35.0, w: 2500.0, h: 600.0 };
        let moved = carry(wide, LAPTOP, SCREEN);
        assert_eq!((moved.x, moved.w), (1920.0, 1920.0), "shrunk to fit and kept inside");
    }

    #[test]
    fn stretched_about_its_middle_and_kept_on_screen() {
        let from = Rect { x: 400.0, y: 300.0, w: 800.0, h: 600.0 };
        let desktop = (3840.0, 2160.0);
        // Twice the size, the middle where it was.
        assert_eq!(stretched(from, 2.0, (0.0, 0.0), desktop), Rect { x: 0.0, y: 0.0, w: 1600.0, h: 1200.0 });
        // Moved right 100 px at the same size.
        assert_eq!(stretched(from, 1.0, (100.0, 0.0), desktop), Rect { x: 500.0, ..from });
        // Squeezed small: no smaller than the least size.
        let small = stretched(from, 0.1, (0.0, 0.0), desktop);
        assert_eq!((small.w, small.h), MIN_SIZE);
        // Pulled huge and up: the desktop's size, the title bar still on screen.
        let huge = stretched(from, 10.0, (0.0, -2000.0), desktop);
        assert_eq!((huge.w, huge.h, huge.y), (3840.0, 2160.0, 0.0));
    }

    #[test]
    fn snapping_halves() {
        assert_eq!(snapped(SCREEN, Edge::Left), Rect { w: 960.0, ..SCREEN });
        assert_eq!(snapped(SCREEN, Edge::Right), Rect { x: 2880.0, w: 960.0, ..SCREEN });
        assert_eq!(snapped(SCREEN, Edge::Top), SCREEN);
        let whole = Rect { x: 0.0, y: 0.0, w: 1920.0, h: 1080.0 };
        assert_eq!(whole.within(Rect { x: 0.0, y: 35.0, w: 3840.0, h: 1045.0 }), LAPTOP);
    }

    #[test]
    fn negative_positions_survive_the_message() {
        // X11 messages carry 32-bit words: -50 must arrive as the same bits.
        let n = |v: f32| v.round() as i32 as u32;
        assert_eq!(n(-50.0) as i32, -50);
        assert_eq!(MOVE_FLAGS, 0x2f0a);
    }
}
