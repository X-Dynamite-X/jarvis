//! Jarvis desktop: the Jarvis dashboard in a native window.
//!
//! The core (models, tools, memory, permissions) runs inside this process; its API
//! listens on 127.0.0.1 on a free port with a fresh token for this run only, and the
//! window opens that page. Closing the window hides it to the tray; "Quit" ends it.
//!
//! When Jarvis already runs (`jarvis serve`, e.g. the login service), the window opens
//! that one instead: two copies would both answer Telegram and ring the phone twice.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod island;
mod overlay;

use std::sync::Arc;

use jarvis::{config, runtime::Runtime, server};
use tauri::menu::{Menu, MenuItem};
use tauri::tray::TrayIconBuilder;
use tauri::{Manager, WebviewUrl, WebviewWindowBuilder, WindowEvent};

struct Backend {
    url: String,
    /// The core in this process; `None` when the window shows a Jarvis already running.
    runtime: Option<Arc<Runtime>>,
}

fn start_backend(rt: &tokio::runtime::Runtime, settings: config::Settings) -> anyhow::Result<Backend> {
    if let Some(other) = server::running(&settings.app.data_path()) {
        tracing::info!("Jarvis already runs (pid {}): opening it", other.pid);
        return Ok(Backend { url: other.page(), runtime: None });
    }
    rt.block_on(async {
        let runtime = Runtime::new(settings).await?;
        // Port 0: a free port each run, so it never collides with Jarvis or another copy.
        let (addr, token, _task) = server::serve(runtime.clone(), "127.0.0.1", 0, None).await?;
        Ok(Backend { url: format!("http://{addr}/?token={token}"), runtime: Some(runtime) })
    })
}

fn show(app: &tauri::AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

fn main() -> anyhow::Result<()> {
    // A file picker GTK draws in this window can abort the whole app when one of its
    // icons fails to load: the chat's paperclip uses zenity (`/api/desktop/pick`), and any
    // other picker goes through the desktop portal, in a process of its own.
    if std::env::var_os("GTK_USE_PORTAL").is_none() {
        std::env::set_var("GTK_USE_PORTAL", "1");
    }
    if std::env::args().any(|arg| arg == "--overlay") {
        return overlay::run();
    }
    if std::env::args().any(|arg| arg == "--island") {
        return island::run();
    }
    let settings = config::load(None)?;
    jarvis::logs::init(Some(&settings.app.data_path()));
    // The core gets its own multi-threaded runtime; Tauri keeps the main thread for GTK.
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build()?;
    let backend = start_backend(&rt, settings)?;
    let url: tauri::Url = backend.url.parse()?;
    let (core, runtime) = (rt.handle().clone(), backend.runtime.clone());

    tauri::Builder::default()
        .setup(move |app| {
            WebviewWindowBuilder::new(app, "main", WebviewUrl::External(url))
                .title("Jarvis")
                .inner_size(1360.0, 860.0)
                .min_inner_size(900.0, 600.0)
                // Tells the page it runs in this window (see the chat's paperclip).
                .initialization_script("window.JARVIS_DESKTOP = true;")
                .build()?;

            let open = MenuItem::with_id(app, "open", "Open Jarvis", true, None::<&str>)?;
            let quit = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&open, &quit])?;
            let mut tray = TrayIconBuilder::new()
                .tooltip("Jarvis")
                .menu(&menu)
                .on_menu_event(move |app, event| match event.id.as_ref() {
                    "open" => show(app),
                    "quit" => {
                        // Running tasks stop so that they can be continued next time; a
                        // Jarvis this window only shows keeps running.
                        if let Some(runtime) = &runtime {
                            core.block_on(runtime.close());
                        }
                        app.exit(0);
                    }
                    _ => {}
                });
            if let Some(icon) = app.default_window_icon() {
                tray = tray.icon(icon.clone());
            }
            tray.build(app)?;
            Ok(())
        })
        .on_window_event(|window, event| {
            // Closing hides to the tray: reminders, timers and voice keep running.
            if let WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                let _ = window.hide();
            }
        })
        .run(tauri::generate_context!())?;
    drop(backend);
    drop(rt);
    Ok(())
}
