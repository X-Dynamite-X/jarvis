//! `jarvis-desktop --island`: a small bar at the top centre of the main monitor (under its
//! panels), always on
//! top, with Jarvis's state, what he is saying, and a few buttons (listen, stop talking,
//! focus). It shows `/static/island.html` of the running Jarvis, is started (and restarted)
//! by Jarvis itself when `[desktop] island = true`, and ends with that Jarvis.

use anyhow::Context;
use gtk::prelude::GtkWindowExt;
use jarvis::{config, server};
use std::time::Duration;

use tauri::{LogicalPosition, LogicalSize, WebviewUrl, WebviewWindowBuilder};

/// The bar's size, in logical pixels; the page draws a pill inside it.
const WIDTH: f64 = 500.0;
const HEIGHT: f64 = 52.0;
/// Below the top of the free area, clear of a panel's shadow.
const MARGIN: f64 = 4.0;

pub fn run() -> anyhow::Result<()> {
    let settings = config::load(None)?;
    let jarvis = server::running(&settings.app.data_path()).context("Jarvis is not running")?;
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(1).enable_all().build()?;
    let core = rt.handle().clone();

    tauri::Builder::default()
        .setup(move |app| {
            let monitor = app.primary_monitor()?.or(app.available_monitors()?.into_iter().next()).context("no monitor")?;
            let scale = monitor.scale_factor();
            // The work area: the monitor less its panels, so no launcher is covered.
            let area = monitor.work_area();
            let (at, size) = (area.position.to_logical::<f64>(scale), area.size.to_logical::<f64>(scale));
            let page = format!("{}/static/island.html?token={}", jarvis.url, jarvis.token);
            let place = LogicalPosition::new(at.x + (size.width - WIDTH) / 2.0, at.y + MARGIN);
            let window = WebviewWindowBuilder::new(app, "island", WebviewUrl::External(page.parse()?))
                .title("Jarvis island")
                .position(place.x, place.y)
                .inner_size(WIDTH, HEIGHT)
                .decorations(false)
                .transparent(true)
                .shadow(false)
                .resizable(false)
                .always_on_top(true)
                .visible_on_all_workspaces(true)
                .skip_taskbar(true)
                .focused(false)
                .build()?;
            // A dock is placed where it asks to be, and never covered by other windows.
            window.gtk_window()?.set_type_hint(gtk::gdk::WindowTypeHint::Dock);
            // WebKit asks for 200×200 at least, and GTK grows the window to it: the clear part
            // would block clicks under the bar.
            window.with_webview(|webview| {
                use gtk::prelude::WidgetExt;
                webview.inner().set_size_request(WIDTH as i32, HEIGHT as i32);
            })?;
            // The window manager places and sizes a window as it maps it, wherever it likes
            // (a taller window here would block clicks under its clear part): put it back,
            // now and once it has settled.
            let settle = window.clone();
            core.spawn(async move {
                for wait in [0, 300, 1500] {
                    tokio::time::sleep(Duration::from_millis(wait)).await;
                    let _ = settle.set_size(LogicalSize::new(WIDTH, HEIGHT));
                    let _ = settle.set_position(place);
                }
            });
            let handle = app.handle().clone();
            core.spawn(async move {
                // Followed only to know when that Jarvis stops; the page shows the rest.
                if let Err(e) = jarvis::point::follow(&jarvis.url, &jarvis.token, |_| {}).await {
                    tracing::warn!("island: {e}");
                }
                handle.exit(0);
            });
            Ok(())
        })
        .run(tauri::generate_context!())?;
    drop(rt);
    Ok(())
}
