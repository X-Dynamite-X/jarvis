//! The drawing layer: `jarvis-desktop --overlay`, transparent windows over each monitor
//! that draw the cursor's trail and the numbered circled areas, and the ring where a hand
//! is in gesture mode. It follows the `point` and `hand` events of the running Jarvis;
//! without it, point and ask and the gestures still work, unseen.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use crate::tools::exec::which;

/// The desktop app next to this program (the build folder, /usr/bin), else on the PATH.
fn desktop_app() -> Option<PathBuf> {
    let sibling = std::env::current_exe().ok()?.parent()?.join("jarvis-desktop");
    if sibling.is_file() {
        return Some(sibling);
    }
    which("jarvis-desktop")
}

/// Start `jarvis-desktop <flag>` (`--overlay`, `--island`) once the desktop is up, and start it again if it ends
/// (at most once every 30 s).
pub fn keep_running(flag: &'static str) {
    let Some(app) = desktop_app() else {
        tracing::info!("jarvis-desktop not found: nothing of {flag} is shown on the screen");
        return;
    };
    tokio::spawn(async move {
        loop {
            super::x11::wait_for_display(None).await;
            let started = Instant::now();
            let child = tokio::process::Command::new(&app)
                .arg(flag)
                .stdin(std::process::Stdio::null())
                .kill_on_drop(true)
                .spawn();
            match child {
                Ok(mut child) => match child.wait().await {
                    Ok(status) => tracing::warn!("jarvis-desktop {flag} ended ({status})"),
                    Err(e) => tracing::warn!("jarvis-desktop {flag}: {e}"),
                },
                Err(e) => {
                    tracing::warn!("cannot start jarvis-desktop {flag}: {e}");
                    return;
                }
            }
            let wait = Duration::from_secs(30).saturating_sub(started.elapsed());
            tokio::time::sleep(wait).await;
        }
    });
}

/// What the overlay is told: a point-and-ask phase, or a card to show for some seconds
/// (the word under the mouse, the caption of what is being said) or to take away.
pub enum Shown {
    Point(String),
    Card { seconds: u64 },
    NoCard,
    /// Marks Jarvis drew, to show for some seconds (0: taken away).
    Drawing { seconds: u64 },
    /// A hand in view in gesture mode (false: it went).
    Hand(bool),
}

/// Follow the `point` phases, `card`s and `caption`s of the Jarvis listening at `url`
/// (`http://host:port`), until the connection ends (that Jarvis stopped).
pub async fn follow(url: &str, token: &str, mut on_event: impl FnMut(Shown)) -> anyhow::Result<()> {
    use futures::StreamExt;
    use tokio_tungstenite::tungstenite::Message;

    let address = format!("{}/ws?token={token}", url.replacen("http", "ws", 1));
    let (mut socket, _) = tokio_tungstenite::connect_async(address).await?;
    while let Some(message) = socket.next().await {
        let Message::Text(text) = message? else { continue };
        let Ok(event) = serde_json::from_str::<serde_json::Value>(&text) else { continue };
        match event["type"].as_str() {
            Some("point") => on_event(Shown::Point(event["phase"].as_str().unwrap_or("").to_string())),
            Some("card" | "caption") if event["phase"] == "show" => {
                on_event(Shown::Card { seconds: event["seconds"].as_u64().unwrap_or(10) })
            }
            Some("card" | "caption") => on_event(Shown::NoCard),
            Some("draw") => on_event(Shown::Drawing {
                seconds: if event["phase"] == "show" { event["seconds"].as_u64().unwrap_or(15) } else { 0 },
            }),
            Some("hand") => on_event(Shown::Hand(event["hidden"] != true)),
            _ => {}
        }
    }
    Ok(())
}
