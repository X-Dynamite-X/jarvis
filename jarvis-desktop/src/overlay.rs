//! `jarvis-desktop --overlay`: the drawing layer of point and ask (and of the card that
//! explains the word under the mouse, the captions of what Jarvis says, and the ring where
//! the hand is in gesture mode). One transparent,
//! click-through window over each monitor shows `/static/overlay.html` of the running
//! Jarvis. The windows are hidden until the talk key is held, so nothing sits over the
//! desktop otherwise. Started (and restarted) by Jarvis itself; it ends with that Jarvis.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::Context;
use gtk::prelude::GtkWindowExt;
use jarvis::{config, server};
use tauri::{AppHandle, Manager, PhysicalPosition, PhysicalSize, WebviewUrl, WebviewWindowBuilder};

/// A tap of the key (or Ctrl+C) ends before the windows are shown: no flicker.
const SHOW_AFTER: Duration = Duration::from_millis(150);
/// Hidden once the page has faded out.
const HIDE_AFTER: Duration = Duration::from_millis(700);
/// A refused turn (incognito, too many shots) flashes the pill this long.
const FLASH_FOR: Duration = Duration::from_millis(900);
/// The hand's ring stays this long after the last news of the hand.
const HAND_FOR: Duration = Duration::from_millis(1_500);

/// The overlay windows and the monitor each one covers.
struct Layer {
    app: AppHandle,
    places: Vec<(String, PhysicalPosition<i32>, PhysicalSize<u32>)>,
    /// Whether the windows are on screen: the hand's news comes ten times a second.
    shown: std::sync::atomic::AtomicBool,
    /// Marks Jarvis drew stay until then, whatever else ends meanwhile (a caption, a card).
    drawn_until: Mutex<Instant>,
}

impl Layer {
    fn set_visible(&self, visible: bool) {
        self.shown.store(visible, Ordering::SeqCst);
        for (label, at, size) in &self.places {
            let Some(window) = self.app.get_webview_window(label) else { continue };
            if visible {
                let _ = window.show();
                // The window manager places a window as it maps it, wherever it likes:
                // put it back over its monitor. Click-through also needs it on screen.
                let _ = window.set_position(*at);
                let _ = window.set_size(*size);
                let _ = window.set_ignore_cursor_events(true);
            } else {
                let _ = window.hide();
            }
        }
    }

    /// Show or hide the windows `after` a delay, unless a newer phase came in meanwhile.
    fn later(self: &Arc<Self>, core: &tokio::runtime::Handle, turn: &Arc<AtomicU64>, after: Duration, visible: bool) {
        let mine = turn.fetch_add(1, Ordering::SeqCst) + 1;
        let (layer, turn) = (self.clone(), turn.clone());
        core.spawn(async move {
            tokio::time::sleep(after).await;
            while !visible && turn.load(Ordering::SeqCst) == mine {
                let left = layer.drawn_until.lock().unwrap().saturating_duration_since(Instant::now());
                if left.is_zero() {
                    break;
                }
                tokio::time::sleep(left).await;
            }
            if turn.load(Ordering::SeqCst) == mine {
                layer.set_visible(visible);
            }
        });
    }
}

pub fn run() -> anyhow::Result<()> {
    let settings = config::load(None)?;
    let jarvis = server::running(&settings.app.data_path()).context("Jarvis is not running")?;
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(1).enable_all().build()?;
    let core = rt.handle().clone();

    tauri::Builder::default()
        .setup(move |app| {
            let mut places = vec![];
            for (i, monitor) in app.available_monitors()?.iter().enumerate() {
                let (at, size, scale) = (*monitor.position(), *monitor.size(), monitor.scale_factor());
                let page = format!(
                    "{}/static/overlay.html?token={}&x={}&y={}&scale={scale}",
                    jarvis.url, jarvis.token, at.x, at.y
                );
                let label = format!("overlay-{i}");
                // Click-through is set each time it is shown: on Linux a window that was
                // never on screen has no surface to set it on (tao panics).
                let window = WebviewWindowBuilder::new(app, &label, WebviewUrl::External(page.parse()?))
                    .title("Jarvis pointer")
                    .position(f64::from(at.x) / scale, f64::from(at.y) / scale)
                    .inner_size(f64::from(size.width) / scale, f64::from(size.height) / scale)
                    .decorations(false)
                    .transparent(true)
                    .shadow(false)
                    .resizable(false)
                    .always_on_top(true)
                    .skip_taskbar(true)
                    .focusable(false)
                    .focused(false)
                    .visible(false)
                    .build()?;
                // A dock is placed where it asks to be: an ordinary window is pushed below
                // the desktop's panels when it is shown.
                window.gtk_window()?.set_type_hint(gtk::gdk::WindowTypeHint::Dock);
                places.push((label, at, size));
            }
            let layer = Arc::new(Layer { app: app.handle().clone(), places, shown: false.into(), drawn_until: Mutex::new(Instant::now()) });
            let turn = Arc::new(AtomicU64::new(0));
            let handle = core.clone();
            core.spawn(async move {
                use jarvis::point::Shown;
                let followed = jarvis::point::follow(&jarvis.url, &jarvis.token, |shown| match shown {
                    Shown::Point(phase) => match phase.as_str() {
                        "start" => layer.later(&handle, &turn, SHOW_AFTER, true),
                        "end" | "cancel" => layer.later(&handle, &turn, HIDE_AFTER, false),
                        "blocked" => {
                            layer.set_visible(true);
                            layer.later(&handle, &turn, FLASH_FOR, false);
                        }
                        _ => {}
                    },
                    // A card stays its time, then the page fades it and the windows go.
                    Shown::Card { seconds } => {
                        layer.set_visible(true);
                        layer.later(&handle, &turn, Duration::from_secs(seconds) + HIDE_AFTER, false);
                    }
                    Shown::NoCard => layer.later(&handle, &turn, HIDE_AFTER, false),
                    Shown::Drawing { seconds } => {
                        let until = Instant::now() + Duration::from_secs(seconds) + HIDE_AFTER;
                        *layer.drawn_until.lock().unwrap() = until;
                        if seconds > 0 {
                            layer.set_visible(true);
                            layer.later(&handle, &turn, Duration::ZERO, false);
                        }
                    }
                    Shown::Hand(true) => {
                        if !layer.shown.load(Ordering::SeqCst) {
                            layer.set_visible(true);
                        }
                        layer.later(&handle, &turn, HAND_FOR, false);
                    }
                    Shown::Hand(false) => layer.later(&handle, &turn, HIDE_AFTER, false),
                })
                .await;
                if let Err(e) = followed {
                    tracing::warn!("overlay: {e}");
                }
                // That Jarvis stopped: a new one starts its own overlay.
                layer.app.exit(0);
            });
            Ok(())
        })
        .run(tauri::generate_context!())?;
    drop(rt);
    Ok(())
}
