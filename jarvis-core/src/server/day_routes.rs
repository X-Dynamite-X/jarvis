//! The morning digest, proactive offers and the quick-ask popup, in the Python server's shapes.

use std::time::Instant;

use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};

use super::{error, AppState, Shared, UI};
use crate::life::digest::Briefing;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/digest", get(digest_today))
        .route("/api/digest/audio", get(digest_audio))
        .route("/api/digest/build", post(digest_build))
        .route("/api/proactive", get(proactive_state).post(proactive_configure))
        .route("/api/proactive/offers/{id}", post(proactive_answer))
        .route("/api/focus", post(focus))
        .route("/api/gestures", get(gestures_state).post(gestures_set))
        .route("/ask", get(ask_page))
        .route("/api/ask", post(quick_ask))
}

// ------------------------------------------------------------------------ digest

fn briefing(s: &AppState, today: Option<Briefing>) -> Value {
    let today = today.unwrap_or_default();
    json!({"day": today.day, "written": today.written, "built": today.built,
           "audio": s.runtime.life.digest.audio_path().is_some()})
}

async fn digest_today(State(s): Shared) -> Json<Value> {
    let config = s.runtime.life.digest.config();
    let mut answer = json!({"enabled": config.enabled, "time": config.time});
    if let (Some(into), Value::Object(more)) = (answer.as_object_mut(), briefing(&s, s.runtime.life.digest.today())) {
        into.extend(more);
    }
    Json(answer)
}

async fn digest_audio(State(s): Shared) -> Response {
    let Some(path) = s.runtime.life.digest.audio_path() else {
        return error(StatusCode::NOT_FOUND, "no audio for today");
    };
    match tokio::fs::read(&path).await {
        Ok(bytes) => ([(header::CONTENT_TYPE, "audio/wav")], bytes).into_response(),
        Err(_) => error(StatusCode::NOT_FOUND, "no audio for today"),
    }
}

async fn digest_build(State(s): Shared) -> Response {
    match s.runtime.life.digest.build().await {
        Ok(today) => Json(briefing(&s, Some(today))).into_response(),
        Err(e) => error(StatusCode::CONFLICT, e.to_string()),
    }
}

// ------------------------------------------------------------------------ proactive

async fn proactive_state(State(s): Shared) -> Json<Value> {
    Json(s.runtime.life.proactive.state())
}

#[derive(Deserialize)]
struct ProactiveRequest {
    enabled: Option<bool>,
    interval: Option<u64>,
    gaming: Option<bool>,
}

async fn proactive_configure(State(s): Shared, Json(request): Json<ProactiveRequest>) -> Response {
    match s.runtime.life.proactive.configure(request.enabled, request.interval, request.gaming) {
        Ok(state) => Json(state).into_response(),
        Err(e) => error(StatusCode::BAD_REQUEST, e),
    }
}

#[derive(Deserialize)]
struct FocusRequest {
    on: bool,
    #[serde(default = "focus_minutes")]
    minutes: u64,
}

fn focus_minutes() -> u64 {
    50
}

/// Focus mode from a button (the island): the same as the `focus_mode` tool.
async fn focus(State(s): Shared, Json(request): Json<FocusRequest>) -> Json<serde_json::Value> {
    let said = s.runtime.life.proactive.focus(request.on, request.minutes.clamp(1, 480)).await;
    Json(json!({"ok": true, "text": said, "state": s.runtime.life.proactive.state()}))
}

#[derive(Deserialize, Default)]
struct GesturesRequest {
    /// Absent: flip it.
    on: Option<bool>,
}

async fn gestures_state(State(s): Shared) -> Json<Value> {
    Json(s.runtime.gestures.status())
}

/// Gesture mode from the island's button or `jarvis gestures`: the same as the
/// `gesture_control` tool.
async fn gestures_set(State(s): Shared, request: Option<Json<GesturesRequest>>) -> Response {
    let on = request.map(|Json(r)| r.on).unwrap_or_default();
    match s.runtime.gestures.set(on) {
        Ok(text) => {
            let mut state = s.runtime.gestures.status();
            state["text"] = json!(text);
            Json(state).into_response()
        }
        Err(e) => error(StatusCode::CONFLICT, e),
    }
}

#[derive(Deserialize)]
struct OfferRequest {
    accept: bool,
}

async fn proactive_answer(State(s): Shared, Path(id): Path<String>, Json(request): Json<OfferRequest>) -> Response {
    match s.runtime.life.proactive.respond(&id, request.accept, Instant::now()) {
        Ok(action) => Json(json!({"action": action})).into_response(),
        Err(e) => error(StatusCode::CONFLICT, e),
    }
}

// ------------------------------------------------------------------------ quick ask

async fn ask_page(State(s): Shared) -> Response {
    let page = UI.get_file("ask.html").and_then(|f| f.contents_utf8()).unwrap_or("");
    let page = page.replace("__JARVIS_TOKEN__", &html_escape::encode_double_quoted_attribute(&s.token));
    Response::builder()
        .header(header::CONTENT_TYPE, "text/html; charset=utf-8")
        .header(header::CACHE_CONTROL, "no-store")
        .body(Body::from(page))
        .unwrap()
}

#[derive(Deserialize, Default, PartialEq)]
#[serde(rename_all = "lowercase")]
enum AskMode {
    #[default]
    General,
    Screen,
    Agent,
    Crop,
    /// Translate the text of a dragged area (the question, when given, names the language).
    Translate,
    /// Copy a dragged area to the clipboard as a picture.
    Copy,
    /// The word under the mouse, explained in a card beside it.
    Word,
}

#[derive(Deserialize)]
struct AskRequest {
    #[serde(default)]
    mode: AskMode,
    #[serde(default)]
    text: String,
}

/// A card beside the word under the mouse: "…" at once, then the answer. You asked by
/// pressing the shortcut, so nothing more is confirmed; incognito takes no pictures.
async fn word(s: &AppState) -> Response {
    let runtime = &s.runtime;
    if runtime.incognito() {
        return error(StatusCode::FORBIDDEN, "screen capture is disabled in incognito mode (رؤية الشاشة معطّلة في وضع التخفي)");
    }
    let mouse = match crate::tools::screen::mouse_location().await {
        Ok(mouse) => mouse,
        Err(e) => return error(StatusCode::INTERNAL_SERVER_ERROR, e),
    };
    let card = |text: &str, seconds: u64| {
        runtime.bus.publish("card", json!({"phase": "show", "x": mouse.x, "y": mouse.y, "text": text, "seconds": seconds}));
    };
    card("…", 30);
    let identity = crate::voice::identity::resolve(&runtime.settings, &crate::assistant::load_profile(&runtime.settings));
    let language = if identity.reply_language == "en" { "en" } else { "ar" };
    let assistant = runtime.assistant.clone();
    let answer = crate::tools::screen::word_under_cursor(&runtime.catalog, || async move { assistant.model().await }, &mouse, language).await;
    match answer {
        Ok(answer) => {
            // Long enough to read: about a second per 15 characters.
            card(&answer, (answer.chars().count() as u64 / 15).clamp(6, 25));
            Json(json!({"answer": answer})).into_response()
        }
        Err(e) => {
            card(&e, 6);
            error(StatusCode::BAD_GATEWAY, e)
        }
    }
}

/// One silent question: no speech, nothing added to the main conversation.
async fn quick_ask(State(s): Shared, Json(request): Json<AskRequest>) -> Response {
    let text = request.text.trim();
    if request.mode == AskMode::Word {
        return word(&s).await;
    }
    let area = match request.mode {
        AskMode::Translate => Some(("screen_translate", json!({"to": text}))),
        AskMode::Copy => Some(("screen_copy_region", json!({}))),
        _ => None,
    };
    if let Some((tool, args)) = area {
        let result = s.runtime.tools.execute(tool, args).await;
        if !result.ok {
            return error(StatusCode::BAD_REQUEST, result.output);
        }
        return Json(json!({"answer": result.output})).into_response();
    }
    if matches!(request.mode, AskMode::Screen | AskMode::Crop) {
        let tool = if request.mode == AskMode::Crop { "screen_region" } else { "screen_look" };
        let result = s.runtime.tools.execute(tool, json!({"question": text})).await;
        if !result.ok {
            return error(StatusCode::BAD_REQUEST, result.output);
        }
        return Json(json!({"answer": result.output})).into_response();
    }
    if text.is_empty() {
        return error(StatusCode::BAD_REQUEST, "empty question");
    }
    if request.mode == AskMode::Agent {
        let model = s.runtime.assistant.model().await;
        return match s.runtime.runs.start(text, &model) {
            Ok(run) => Json(json!({"answer": "", "run": run})).into_response(),
            Err(e) => error(StatusCode::CONFLICT, e),
        };
    }
    let silent = &s.runtime.silent;
    if let Err(e) = silent.set_model(&s.runtime.assistant.model().await).await {
        return error(StatusCode::BAD_GATEWAY, e.to_string());
    }
    match silent.ask(text).await {
        Ok(answer) => Json(json!({"answer": answer})).into_response(),
        Err(e) => error(StatusCode::BAD_GATEWAY, e.to_string().chars().take(300).collect::<String>()),
    }
}
