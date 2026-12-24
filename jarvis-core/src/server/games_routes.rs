//! The dashboard's games: make them, see them tried, play them and take them along.

use axum::extract::{Path, Request, State};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};
use tower_http::services::ServeFile;

use super::{error, AppState, Shared};
use crate::games::engine::Target;
use crate::games::{Game, Kind};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/games", get(overview).post(create))
        .route("/api/games/{id}", post(act).delete(remove))
        .route("/api/games/{id}/pictures/{moment}", get(picture))
}

async fn overview(State(s): Shared) -> Json<Value> {
    Json(s.runtime.games.overview())
}

fn told(result: Result<Game, String>) -> Response {
    match result {
        Ok(game) => Json(json!({"game": game})).into_response(),
        Err(problem) => error(StatusCode::BAD_REQUEST, problem),
    }
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct NewGame {
    title: String,
    wish: String,
    kind: Kind,
    writer: String,
}

/// A new game; with a wish it is begun at once.
async fn create(State(s): Shared, Json(new): Json<NewGame>) -> Response {
    let games = &s.runtime.games;
    let title = if new.title.trim().is_empty() { new.wish.chars().take(40).collect() } else { new.title };
    told(match games.create(&title, new.kind).await {
        Ok(game) if !new.wish.trim().is_empty() => games.make(&game.id, &new.wish, &new.writer),
        created => created,
    })
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Act {
    action: String,
    wish: String,
    writer: String,
    /// A studio picture or sound.
    thing: String,
    target: Option<Target>,
}

async fn act(State(s): Shared, Path(id): Path<String>, Json(act): Json<Act>) -> Response {
    let games = &s.runtime.games;
    told(match act.action.as_str() {
        "make" => games.make(&id, &act.wish, &act.writer),
        "stop" => games.stop(&id),
        "play" => games.show(&id, false),
        "editor" => games.show(&id, true),
        "check" => games.check(&id).await.and_then(|_| games.get(&id)),
        "undo" => games.undo(&id).await,
        "give" => games.give(&id, &act.thing).await,
        "export" => games.export(&id, act.target.unwrap_or(Target::Linux)).await.and_then(|_| games.get(&id)),
        other => Err(format!("unknown action {other:?}")),
    })
}

async fn remove(State(s): Shared, Path(id): Path<String>) -> Response {
    match s.runtime.games.remove(&id) {
        Ok(()) => Json(json!({"ok": true})).into_response(),
        Err(problem) => error(StatusCode::BAD_REQUEST, problem),
    }
}

async fn picture(State(s): Shared, Path((id, moment)): Path<(String, usize)>, request: Request) -> Response {
    let Some(file) = s.runtime.games.picture(&id, moment) else {
        return error(StatusCode::NOT_FOUND, "there is no such picture");
    };
    let mut response = match ServeFile::new(file).try_call(request).await {
        Ok(response) => response.into_response(),
        Err(e) => return error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    };
    response.headers_mut().insert(header::CACHE_CONTROL, header::HeaderValue::from_static("no-cache"));
    response
}
