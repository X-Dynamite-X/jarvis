//! The talk key, the mouse buttons and the cursor, from X11 (XInput2 raw events).
//!
//! Raw events reach Jarvis whichever window has the focus, and Jarvis only listens: the
//! key still does what it does elsewhere. While the talk key is held, the cursor is read
//! about 60 times a second.

use std::time::Duration;

use tokio::sync::mpsc::UnboundedSender;
use x11rb::connection::Connection;
use x11rb::protocol::randr::ConnectionExt as _;
use x11rb::protocol::xinput::{self, ConnectionExt as _};
use x11rb::protocol::xproto::{ConnectionExt as _, Window};
use x11rb::protocol::Event;
use x11rb::rust_connection::RustConnection;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Input {
    /// The talk key went down, with the cursor there.
    KeyDown { x: i32, y: i32 },
    KeyUp,
    /// Another key, or the scroll wheel, while the talk key is held: it was a shortcut
    /// such as Ctrl+C.
    OtherKey,
    /// The left, middle or right mouse button: a drag is not pointing.
    Button { down: bool },
    Cursor { x: i32, y: i32 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Monitor {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

impl Monitor {
    pub fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.x && y >= self.y && x < self.x + self.width as i32 && y < self.y + self.height as i32
    }
}

/// The keysym of a key name from `[point] key`.
pub fn keysym(name: &str) -> Option<u32> {
    let fixed = match name {
        "Control_R" => 0xffe4,
        "Control_L" => 0xffe3,
        "Alt_R" => 0xffea,
        "Alt_L" => 0xffe9,
        "Super_R" => 0xffec,
        "Super_L" => 0xffeb,
        "Shift_R" => 0xffe2,
        "Menu" => 0xff67,
        "Caps_Lock" => 0xffe5,
        _ => 0,
    };
    if fixed != 0 {
        return Some(fixed);
    }
    let number: u32 = name.strip_prefix('F')?.parse().ok()?;
    (1..=12).contains(&number).then(|| 0xffbe + number - 1)
}

/// The monitors and where they sit on the desktop.
pub fn monitors() -> anyhow::Result<Vec<Monitor>> {
    let (conn, screen) = x11rb::connect(None)?;
    let root = conn.setup().roots[screen].root;
    let reply = conn.randr_get_monitors(root, true)?.reply()?;
    Ok(reply
        .monitors
        .iter()
        .map(|m| Monitor { x: m.x.into(), y: m.y.into(), width: m.width.into(), height: m.height.into() })
        .collect())
}

/// The keycodes that type `sym` on this keyboard.
pub(crate) fn keycodes(conn: &RustConnection, sym: u32) -> anyhow::Result<Vec<u32>> {
    let setup = conn.setup();
    let (first, count) = (setup.min_keycode, setup.max_keycode - setup.min_keycode + 1);
    let map = conn.get_keyboard_mapping(first, count)?.reply()?;
    let per = map.keysyms_per_keycode.max(1) as usize;
    Ok(map
        .keysyms
        .chunks(per)
        .enumerate()
        .filter(|(_, syms)| syms.contains(&sym))
        .map(|(i, _)| u32::from(first) + i as u32)
        .collect())
}

const DISPLAY_RETRY: Duration = Duration::from_secs(3);

/// Wait until the X11 display (None = `DISPLAY`) takes connections: started at boot, Jarvis
/// is up before the desktop is.
pub async fn wait_for_display(display: Option<&'static str>) {
    let ready = move || x11rb::connect(display).is_ok();
    while !tokio::task::spawn_blocking(ready).await.unwrap_or(false) {
        tokio::time::sleep(DISPLAY_RETRY).await;
    }
}

/// Listen on its own thread until `tx` is closed or the display goes (then `tx` is
/// dropped). Fails at once when there is no X11 display or no XInput2.
pub fn listen(display: Option<&str>, key: u32, tx: UnboundedSender<Input>) -> anyhow::Result<()> {
    let (conn, screen) = x11rb::connect(display)?;
    let root = conn.setup().roots[screen].root;
    conn.xinput_xi_query_version(2, 2)?.reply()?;
    let codes = keycodes(&conn, key)?;
    if codes.is_empty() {
        anyhow::bail!("this keyboard has no such key");
    }
    let mask = xinput::XIEventMask::RAW_KEY_PRESS
        | xinput::XIEventMask::RAW_KEY_RELEASE
        | xinput::XIEventMask::RAW_BUTTON_PRESS
        | xinput::XIEventMask::RAW_BUTTON_RELEASE;
    conn.xinput_xi_select_events(root, &[xinput::EventMask { deviceid: xinput::Device::ALL_MASTER.into(), mask: vec![mask] }])?;
    conn.flush()?;
    std::thread::Builder::new().name("point-x11".into()).spawn(move || {
        if let Err(e) = run(&conn, root, &codes, &tx) {
            tracing::warn!("point and ask stopped listening: {e}");
        }
    })?;
    Ok(())
}

fn run(conn: &RustConnection, root: Window, codes: &[u32], tx: &UnboundedSender<Input>) -> anyhow::Result<()> {
    let mut held = false;
    let mut last = (i32::MIN, i32::MIN);
    loop {
        if tx.is_closed() {
            return Ok(());
        }
        let event = if held { conn.poll_for_event()? } else { Some(conn.wait_for_event()?) };
        let Some(event) = event else {
            let pointer = conn.query_pointer(root)?.reply()?;
            let at = (i32::from(pointer.root_x), i32::from(pointer.root_y));
            if at != last {
                last = at;
                let _ = tx.send(Input::Cursor { x: at.0, y: at.1 });
            }
            std::thread::sleep(Duration::from_millis(16));
            continue;
        };
        let input = match event {
            Event::XinputRawKeyPress(e) if codes.contains(&e.detail) => {
                if held {
                    continue; // auto-repeat
                }
                held = true;
                let pointer = conn.query_pointer(root)?.reply()?;
                last = (i32::from(pointer.root_x), i32::from(pointer.root_y));
                Input::KeyDown { x: last.0, y: last.1 }
            }
            Event::XinputRawKeyRelease(e) if codes.contains(&e.detail) && held => {
                held = false;
                Input::KeyUp
            }
            Event::XinputRawKeyPress(_) if held => Input::OtherKey,
            // Buttons 4 to 7 are the scroll wheel: Ctrl+scroll zooms, it is a shortcut too.
            Event::XinputRawButtonPress(e) if held && (4..=7).contains(&e.detail) => Input::OtherKey,
            Event::XinputRawButtonPress(e) if held && (1..=3).contains(&e.detail) => Input::Button { down: true },
            Event::XinputRawButtonRelease(e) if held && (1..=3).contains(&e.detail) => Input::Button { down: false },
            _ => continue,
        };
        let _ = tx.send(input);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_names() {
        assert_eq!(keysym("Control_R"), Some(0xffe4));
        assert_eq!(keysym("F9"), Some(0xffc6));
        assert_eq!(keysym("F13"), None);
        assert_eq!(keysym("Hyper"), None);
    }

    /// Like a boot: Jarvis first, the display later; then a logout.
    #[tokio::test]
    async fn a_late_display_is_waited_for_and_its_end_is_noticed() {
        const DISPLAY: &str = ":187";
        if crate::tools::exec::which("Xvfb").is_none() {
            return;
        }
        let waiting = tokio::spawn(wait_for_display(Some(DISPLAY)));
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(!waiting.is_finished());
        let mut server = tokio::process::Command::new("Xvfb").args([DISPLAY, "-nolisten", "tcp"])
            .stderr(std::process::Stdio::null()).kill_on_drop(true).spawn().unwrap();
        tokio::time::timeout(Duration::from_secs(20), waiting).await.expect("the display is seen").unwrap();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        listen(Some(DISPLAY), keysym("Control_R").unwrap(), tx).unwrap();
        // Ended politely, so that it takes its lock file with it.
        // SAFETY: only sends a signal, to the child started above.
        unsafe { libc::kill(server.id().unwrap() as i32, libc::SIGTERM) };
        server.wait().await.unwrap();
        let ended = tokio::time::timeout(Duration::from_secs(5), rx.recv()).await.expect("the end is noticed");
        assert!(ended.is_none());
    }

    #[test]
    fn monitor_bounds() {
        let right = Monitor { x: 1920, y: 0, width: 1920, height: 1080 };
        assert!(right.contains(1920, 0) && right.contains(3839, 1079));
        assert!(!right.contains(1919, 10) && !right.contains(3840, 10));
    }
}
