//! Phase 3 routes: notes, reminders and modes (the same shapes as the Python server).

use std::collections::HashMap;

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::json;

use super::{error, AppState, Shared};
use crate::life::reminders::Repeat;
use crate::life::when::parse_when;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/notes", get(list_notes).post(save_note))
        .route("/api/notes/{title}", get(read_note).delete(trash_note))
        .route("/api/reminders", get(list_reminders).post(add_reminder))
        .route("/api/reminders/{id}", axum::routing::delete(remove_reminder))
        .route("/api/reminders/{id}/snooze", post(snooze_reminder))
        .route("/api/modes", get(list_modes))
        .route("/api/modes/{name}", axum::routing::delete(delete_mode))
        .route("/api/modes/{name}/run", post(run_mode))
        .route("/api/modes/{name}/teach", post(teach_mode))
        .route("/api/modes/teach/done", post(teach_done))
}

// ------------------------------------------------------------------------ notes

async fn list_notes(State(s): Shared, Query(query): Query<HashMap<String, String>>) -> Json<serde_json::Value> {
    let needle = query.get("query").cloned().unwrap_or_default();
    let notes = s.runtime.life.notes.clone();
    let found = tokio::task::spawn_blocking(move || notes.list(&needle)).await.unwrap_or_default();
    Json(json!({"notes": found}))
}

async fn read_note(State(s): Shared, Path(title): Path<String>) -> Response {
    match s.runtime.life.notes.read(&title) {
        Ok(text) => Json(json!({"title": title, "text": text})).into_response(),
        Err(e) => error(StatusCode::NOT_FOUND, e),
    }
}

#[derive(Deserialize)]
struct NoteRequest {
    title: String,
    #[serde(default)]
    text: String,
}

async fn save_note(State(s): Shared, Json(request): Json<NoteRequest>) -> Response {
    match s.runtime.life.notes.save(&request.title, &request.text) {
        Ok((title, created)) => Json(json!({"ok": true, "title": title, "created": created})).into_response(),
        Err(e) => error(StatusCode::BAD_REQUEST, e),
    }
}

async fn trash_note(State(s): Shared, Path(title): Path<String>) -> Response {
    match s.runtime.life.notes.delete(&title) {
        Ok(_) => Json(json!({"ok": true})).into_response(),
        Err(e) => error(StatusCode::NOT_FOUND, e),
    }
}

// -------------------------------------------------------------------- reminders

async fn list_reminders(State(s): Shared) -> Json<serde_json::Value> {
    Json(json!({"reminders": s.runtime.life.reminders.list(false)}))
}

#[derive(Deserialize)]
struct ReminderRequest {
    sentence: String,
    #[serde(default)]
    repeat: String,
}

async fn add_reminder(State(s): Shared, Json(request): Json<ReminderRequest>) -> Response {
    let (due, text) = parse_when(&request.sentence, chrono::Local::now().naive_local());
    let Some(due) = due else {
        return error(StatusCode::BAD_REQUEST, "لم أجد وقتًا في الجملة / No time found in the sentence");
    };
    let added = Repeat::parse(&request.repeat).and_then(|repeat| s.runtime.life.reminders.add(&text, due, repeat));
    match added {
        Ok(reminder) => Json(json!({"ok": true, "reminder": reminder})).into_response(),
        Err(e) => error(StatusCode::BAD_REQUEST, e),
    }
}

async fn snooze_reminder(State(s): Shared, Path(id): Path<i64>, Query(query): Query<HashMap<String, String>>) -> Response {
    let minutes = query.get("minutes").and_then(|m| m.parse().ok()).unwrap_or(10);
    match s.runtime.life.reminders.snooze(id, minutes) {
        Some(reminder) => Json(json!({"ok": true, "reminder": reminder})).into_response(),
        None => error(StatusCode::NOT_FOUND, "no such reminder"),
    }
}

async fn remove_reminder(State(s): Shared, Path(id): Path<i64>) -> Response {
    if !s.runtime.life.reminders.remove(id) {
        return error(StatusCode::NOT_FOUND, "no such reminder");
    }
    Json(json!({"ok": true})).into_response()
}

// ------------------------------------------------------------------------ modes

async fn list_modes(State(s): Shared) -> Json<serde_json::Value> {
    let modes = &s.runtime.life.modes;
    Json(json!({"modes": modes.all(), "recording": modes.recording()}))
}

async fn run_mode(State(s): Shared, Path(name): Path<String>) -> Json<serde_json::Value> {
    Json(json!({"output": s.runtime.life.modes.run(&name).await}))
}

async fn teach_mode(State(s): Shared, Path(name): Path<String>) -> Response {
    match s.runtime.life.modes.start_recording(&name) {
        Ok(recording) => Json(json!({"recording": recording})).into_response(),
        Err(e) => error(StatusCode::BAD_REQUEST, e),
    }
}

async fn teach_done(State(s): Shared) -> Response {
    match s.runtime.life.modes.stop_recording() {
        Ok(steps) => Json(json!({"steps": steps})).into_response(),
        Err(e) => error(StatusCode::BAD_REQUEST, e),
    }
}

async fn delete_mode(State(s): Shared, Path(name): Path<String>) -> Response {
    if !s.runtime.life.modes.delete(&name) {
        return error(StatusCode::NOT_FOUND, "no such mode");
    }
    Json(json!({"ok": true})).into_response()
}
