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
}

#[derive(Deserialize)]
struct AskRequest {
    #[serde(default)]
    mode: AskMode,
    #[serde(default)]
    text: String,
}

/// One silent question: no speech, nothing added to the main conversation.
async fn quick_ask(State(s): Shared, Json(request): Json<AskRequest>) -> Response {
    let text = request.text.trim();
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
