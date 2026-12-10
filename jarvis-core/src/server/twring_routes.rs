//! Twring phone calls: one spoken (or typed) turn in, Jarvis's answer streamed out as text.
//!
//! `scripts/twring_turn.py` is the command the Twring connector runs per turn; it posts
//! here. When the caller talks over Jarvis, Twring stops that script, the request closes
//! and the answer is cancelled with it.

use std::convert::Infallible;
use std::sync::Arc;

use axum::body::{Body, Bytes};
use axum::extract::State;
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::task::JoinHandle;

use super::{error, AppState, Shared};
use crate::assistant::Assistant;
use crate::connectors::twring::{CALL_NOTE, TEXT_TURN_TAG};
use crate::events::EventBus;
use crate::runtime::Runtime;

/// Twring's own cap on a user turn, with some room.
const MAX_TURN_CHARS: usize = 8000 + 200;

pub fn routes() -> Router<AppState> {
    Router::new().route("/api/twring", get(status)).route("/api/twring/turn", post(turn))
}

async fn status(State(s): Shared) -> Json<Value> {
    let link = s.runtime.twring.as_ref();
    Json(json!({
        "enabled": link.is_some(),
        "connector": link.map(|l| l.connector.to_string_lossy().into_owned()).unwrap_or_default(),
        "paired": link.is_some_and(|l| l.ready()),
    }))
}

/// The call conversation, on the model Twring is set to (else the dashboard's).
async fn call_chat(runtime: &Runtime) -> Arc<Assistant> {
    let chat = runtime
        .twring_chat
        .get_or_init(|| async {
            let chat = Assistant::new(
                runtime.settings.clone(), runtime.catalog.clone(), EventBus::new(), runtime.tools.clone(),
                runtime.memory.clone(), "twring", None,
            )
            .with_note(CALL_NOTE);
            chat.load_history(None).await;
            Arc::new(chat)
        })
        .await
        .clone();
    let configured = runtime.settings.twring.model.clone();
    let model = if configured.is_empty() { runtime.assistant.model().await } else { configured };
    if chat.model().await != model {
        if let Err(e) = chat.set_model(&model).await {
            tracing::warn!("twring model {model}: {e}");
        }
    }
    chat
}

#[derive(Deserialize)]
struct Turn {
    text: String,
}

/// Ends the answer when the caller hangs up (the response body is dropped).
struct AbortOnDrop(JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

async fn turn(State(s): Shared, Json(turn): Json<Turn>) -> Response {
    if !s.runtime.settings.twring.enabled {
        return error(StatusCode::FORBIDDEN, "Twring is off (twring.enabled)");
    }
    if turn.text.chars().count() > MAX_TURN_CHARS {
        return error(StatusCode::UNPROCESSABLE_ENTITY, "the turn is too long");
    }
    let text = turn.text.trim().to_string();
    if text.is_empty() {
        return error(StatusCode::BAD_REQUEST, "empty turn");
    }
    let chat = call_chat(&s.runtime).await;
    let typed = text.starts_with(TEXT_TURN_TAG);
    let said = format!("Twring: {} من هاتفك", if typed { "رسالة" } else { "مكالمة" });
    s.runtime.bus.publish("log", json!({"message": said}));

    let body = spoken_answer(chat, text, s.runtime.twring_lock.clone().lock_owned());
    (
        [
            (header::CONTENT_TYPE, "text/plain; charset=utf-8"),
            (header::CACHE_CONTROL, "no-store"),
            (header::HeaderName::from_static("x-accel-buffering"), "no"),
        ],
        body,
    )
        .into_response()
}

/// The answer as it is written. `turn` waits for the previous call turn to stop and holds
/// the call until this one ends; the answer stops when the body is dropped.
fn spoken_answer<G: Send + 'static>(
    chat: Arc<Assistant>,
    text: String,
    turn: impl std::future::Future<Output = G> + Send + 'static,
) -> Body {
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel::<String>();
    let answering = tokio::spawn(async move {
        let _turn = turn.await;
        let sink = tx.clone();
        let on_delta = move |delta: &str| {
            if !delta.is_empty() {
                let _ = sink.send(delta.to_string());
            }
        };
        if let Err(e) = chat.ask_with(&text, Some(&on_delta)).await {
            let _ = tx.send(format!("\nI couldn't reach my model: {e}"));
        }
    });
    let chunks = futures::stream::unfold((rx, AbortOnDrop(answering)), |(mut rx, guard)| async move {
        let chunk = rx.recv().await?;
        Some((Ok::<_, Infallible>(Bytes::from(chunk)), (rx, guard)))
    });
    Body::from_stream(chunks)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Settings;
    use crate::permissions::PermissionManager;
    use crate::providers::testing::{says, Scripted};
    use crate::tools::Registry;

    #[tokio::test]
    async fn a_call_turn_streams_the_answer() {
        let provider = Scripted::new(vec![says("أهلاً، معك جارفيس.")]);
        let mut settings = Settings::default();
        settings.providers.insert("fake".into(), Default::default());
        let registry = Registry::new(PermissionManager::new("balanced", None, 1.0).unwrap(), None);
        let chat = Assistant::new(
            settings, Arc::new(provider.catalog()), EventBus::new(), Arc::new(registry), None, "twring",
            Some("fake/m".into()),
        )
        .with_note(CALL_NOTE);
        let body = spoken_answer(Arc::new(chat), "مرحبا".into(), async {});
        let said = axum::body::to_bytes(body, 1 << 20).await.unwrap();
        assert_eq!(String::from_utf8(said.to_vec()).unwrap(), "أهلاً، معك جارفيس.");
        let seen = provider.seen.lock().unwrap();
        assert!(seen[0].messages[0].content.contains("## Twring phone calls"));
        assert!(seen[0].messages.last().unwrap().content.contains("مرحبا"));
    }
}
