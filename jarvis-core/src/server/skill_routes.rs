//! Your own skills: list, read, write, switch, remove; install one from GitHub; and the
//! drafts Jarvis learned from finished tasks, waiting for your yes.

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};

use super::{error, AppState, Shared};
use crate::skills::def::{parse_skill, SkillDef, SKILL_FILE};
use crate::skills::github::{fetch_github_skill, install_github_skill};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/skills", get(list).post(save))
        .route("/api/skills/drafts", get(drafts))
        .route("/api/skills/drafts/{name}", delete(reject))
        .route("/api/skills/drafts/{name}/accept", post(accept))
        .route("/api/skills/install", post(install))
        .route("/api/skills/{name}", delete(remove))
        .route("/api/skills/{name}/file", get(file))
        .route("/api/skills/{name}/enabled", post(enable))
}

fn bad(detail: impl Into<String>) -> Response {
    error(StatusCode::BAD_REQUEST, detail)
}

fn not_found(detail: impl Into<String>) -> Response {
    error(StatusCode::NOT_FOUND, detail)
}

/// Read the folders again, then answer with the new list (and `extra`).
fn changed(s: &AppState, extra: Value) -> Response {
    s.runtime.skills.reload();
    let mut answer = s.runtime.skills.manager.status();
    answer["ok"] = json!(true);
    for (key, value) in extra.as_object().into_iter().flatten() {
        answer[key] = value.clone();
    }
    Json(answer).into_response()
}

async fn list(State(s): Shared) -> Json<Value> {
    Json(s.runtime.skills.manager.status())
}

async fn file(State(s): Shared, Path(name): Path<String>) -> Response {
    let Some((_, folder)) = s.runtime.skills.manager.store.get(&name) else { return not_found("no such skill") };
    match std::fs::read_to_string(folder.join(SKILL_FILE)) {
        Ok(text) => Json(json!({"name": name, "text": text})).into_response(),
        Err(e) => bad(e.to_string()),
    }
}

#[derive(Deserialize)]
struct SaveRequest {
    /// A whole SKILL.md …
    #[serde(default)]
    text: String,
    /// … or the form's fields.
    skill: Option<Value>,
    /// Editing: the name it had.
    #[serde(default)]
    original: String,
}

fn save_skill(s: &AppState, request: SaveRequest) -> Result<String, String> {
    if request.text.len() > 60_000 {
        return Err("the skill is too long".into());
    }
    let store = &s.runtime.skills.manager.store;
    let skill = if request.text.trim().is_empty() {
        SkillDef::from_value(&request.skill.unwrap_or_else(|| json!({})))?
    } else {
        parse_skill(&request.text)?
    };
    let editing = !request.original.is_empty();
    if editing && request.original != skill.name {
        if store.get(&skill.name).is_some() {
            return Err(format!("a skill named {} already exists", skill.name));
        }
        store.delete(&request.original)?;
    }
    store.save(&skill, editing)?;
    Ok(skill.name)
}

async fn save(State(s): Shared, Json(request): Json<SaveRequest>) -> Response {
    match save_skill(&s, request) {
        Ok(name) => changed(&s, json!({"name": name})),
        Err(e) => bad(e),
    }
}

async fn drafts(State(s): Shared) -> Json<Value> {
    let learner = &s.runtime.learner;
    Json(json!({"drafts": learner.drafts(), "learned": learner.report()}))
}

#[derive(Deserialize)]
struct AcceptRequest {
    /// The draft as you edited it; empty keeps it as written.
    #[serde(default)]
    text: String,
}

async fn accept(State(s): Shared, Path(name): Path<String>, Json(request): Json<AcceptRequest>) -> Response {
    match s.runtime.learner.accept(&name, &request.text) {
        Ok(_) => changed(&s, json!({})),
        Err(e) => bad(e),
    }
}

async fn reject(State(s): Shared, Path(name): Path<String>) -> Response {
    if s.runtime.learner.reject(&name) {
        Json(json!({"ok": true})).into_response()
    } else {
        not_found("no such draft")
    }
}

#[derive(Deserialize)]
struct InstallRequest {
    url: String,
    #[serde(default)]
    commit: String,
    #[serde(default)]
    digest: String,
}

/// Step 1 (no commit): show everything. Step 2 (commit + digest): save exactly that.
async fn install(State(s): Shared, Json(request): Json<InstallRequest>) -> Response {
    if request.url.len() > 500 || request.commit.len() > 40 || request.digest.len() > 64 {
        return bad("the link, commit or digest is too long");
    }
    let fetched = match fetch_github_skill(&request.url, &request.commit).await {
        Ok(fetched) => fetched,
        // The connection failed, not the request.
        Err(e) if e.starts_with("GitHub: ") => return error(StatusCode::BAD_GATEWAY, e),
        Err(e) => return bad(e),
    };
    if request.commit.is_empty() {
        return Json(fetched.preview()).into_response();
    }
    if fetched.digest != request.digest {
        return bad("the files changed since you looked: preview again");
    }
    match install_github_skill(&s.runtime.skills.manager.store, &fetched) {
        Ok(_) => changed(&s, json!({"name": fetched.name})),
        Err(e) => bad(e),
    }
}

#[derive(Deserialize)]
struct EnabledRequest {
    enabled: bool,
}

async fn enable(State(s): Shared, Path(name): Path<String>, Json(request): Json<EnabledRequest>) -> Response {
    match s.runtime.skills.manager.set_enabled(&name, request.enabled) {
        Ok(()) => changed(&s, json!({})),
        Err(e) => not_found(e),
    }
}

async fn remove(State(s): Shared, Path(name): Path<String>) -> Response {
    match s.runtime.skills.manager.store.delete(&name) {
        Ok(true) => changed(&s, json!({})),
        Ok(false) => not_found("no such skill"),
        Err(e) => bad(e),
    }
}
