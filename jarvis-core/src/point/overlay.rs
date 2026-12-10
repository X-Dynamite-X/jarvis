//! The drawing layer: `jarvis-desktop --overlay`, transparent windows over each monitor
//! that draw the cursor's trail and the numbered circled areas. It follows the `point`
//! events of the running Jarvis; without it, point and ask still works, unseen.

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

/// Start the overlay, and start it again if it ends (at most once every 30 s).
pub fn keep_running() {
    let Some(app) = desktop_app() else {
        tracing::info!("point and ask: jarvis-desktop not found, nothing is drawn on the screen");
        return;
    };
    tokio::spawn(async move {
        loop {
            let started = Instant::now();
            let child = tokio::process::Command::new(&app)
                .arg("--overlay")
                .stdin(std::process::Stdio::null())
                .kill_on_drop(true)
                .spawn();
            match child {
                Ok(mut child) => match child.wait().await {
                    Ok(status) => tracing::warn!("point and ask: the overlay ended ({status})"),
                    Err(e) => tracing::warn!("point and ask: the overlay: {e}"),
                },
                Err(e) => {
                    tracing::warn!("point and ask: cannot start the overlay: {e}");
                    return;
                }
            }
            let wait = Duration::from_secs(30).saturating_sub(started.elapsed());
            tokio::time::sleep(wait).await;
        }
    });
}

/// Follow the `point` phases of the Jarvis listening at `url` (`http://host:port`), until
/// the connection ends (that Jarvis stopped).
pub async fn follow(url: &str, token: &str, mut on_phase: impl FnMut(&str)) -> anyhow::Result<()> {
    use futures::StreamExt;
    use tokio_tungstenite::tungstenite::Message;

    let address = format!("{}/ws?token={token}", url.replacen("http", "ws", 1));
    let (mut socket, _) = tokio_tungstenite::connect_async(address).await?;
    while let Some(message) = socket.next().await {
        let Message::Text(text) = message? else { continue };
        let Ok(event) = serde_json::from_str::<serde_json::Value>(&text) else { continue };
        if event["type"] == "point" {
            on_phase(event["phase"].as_str().unwrap_or(""));
        }
    }
    Ok(())
}
