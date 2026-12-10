//! Phase 4 routes: task runs, schedules, parallel agents, research and the council.

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};

use super::{error, AppState, Shared};
use crate::agents::council::CouncilRequest;
use crate::agents::pool::SendError;
use crate::agents::runs::TaskRun;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/runs", get(list_runs).post(start_run))
        .route("/api/runs/{id}/answer", post(answer_run))
        .route("/api/runs/{id}/{action}", post(control_run))
        .route("/api/schedules", get(list_schedules).post(add_schedule))
        .route("/api/schedules/{id}", axum::routing::delete(remove_schedule))
        .route("/api/schedules/{id}/enabled", post(toggle_schedule))
        .route("/api/schedules/{id}/run", post(run_schedule))
        .route("/api/agents", get(list_agents).post(spawn_agent))
        .route("/api/agents/{id}/message", post(message_agent))
        .route("/api/agents/{id}/stop", post(stop_agent))
        .route("/api/research", get(list_research).post(start_research))
        .route("/api/research/{id}", get(get_research))
        .route("/api/research/saved/{name}", get(saved_research))
        .route("/api/research/{id}/cancel", post(cancel_research))
        .route("/api/council", post(start_council))
        .route("/api/council/runs", get(council_runs))
        .route("/api/council/runs/{id}", get(council_run))
        .route("/api/council/runs/{id}/apply", post(apply_council_patch))
}

fn run_reply(result: Result<TaskRun, String>) -> Response {
    match result {
        Ok(run) => Json(json!({"run": run})).into_response(),
        Err(e) => error(StatusCode::CONFLICT, e),
    }
}

async fn list_runs(State(s): Shared) -> Json<Value> {
    Json(json!({"runs": s.runtime.runs.list()}))
}

#[derive(Deserialize)]
struct RunRequest {
    goal: String,
    #[serde(default)]
    model: String,
}

async fn start_run(State(s): Shared, Json(request): Json<RunRequest>) -> Response {
    let model = match request.model.trim() {
        "" => s.runtime.assistant.model().await,
        chosen => chosen.to_string(),
    };
    // An unknown or unconfigured model is a bad request; a busy runner is a conflict.
    if let Err(e) = s.runtime.catalog.resolve(&model) {
        return error(StatusCode::BAD_REQUEST, e.to_string());
    }
    run_reply(s.runtime.runs.start(&request.goal, &model))
}

#[derive(Deserialize)]
struct AnswerRequest {
    answer: String,
}

async fn answer_run(State(s): Shared, Path(id): Path<String>, Json(request): Json<AnswerRequest>) -> Response {
    run_reply(s.runtime.runs.answer(&id, &request.answer))
}

async fn control_run(State(s): Shared, Path((id, action)): Path<(String, String)>) -> Response {
    let runs = &s.runtime.runs;
    run_reply(match action.as_str() {
        "pause" => runs.pause(&id),
        "resume" => runs.resume(&id),
        "cancel" => runs.cancel(&id),
        "continue" => runs.carry_on(&id),
        _ => return error(StatusCode::NOT_FOUND, "unknown action"),
    })
}

// ------------------------------------------------------------------------ schedules

const NO_SCHEDULE: &str = "no such schedule";

async fn list_schedules(State(s): Shared) -> Json<Value> {
    let shown: Vec<Value> = s.runtime.scheduler.list().iter().map(|item| item.shown()).collect();
    Json(json!({"schedules": shown}))
}

#[derive(Deserialize)]
struct ScheduleRequest {
    goal: String,
    when: String,
    #[serde(default)]
    missed: String,
}

async fn add_schedule(State(s): Shared, Json(request): Json<ScheduleRequest>) -> Response {
    match s.runtime.scheduler.add(&request.goal, &request.when, &request.missed) {
        Ok(item) => Json(item.shown()).into_response(),
        Err(e) => error(StatusCode::BAD_REQUEST, e),
    }
}

#[derive(Deserialize)]
struct ToggleRequest {
    enabled: bool,
}

async fn toggle_schedule(State(s): Shared, Path(id): Path<String>, Json(request): Json<ToggleRequest>) -> Response {
    match s.runtime.scheduler.set_enabled(&id, request.enabled) {
        Some(item) => Json(item.shown()).into_response(),
        None => error(StatusCode::NOT_FOUND, NO_SCHEDULE),
    }
}

/// Run now, with you present: the actions it was refused will be asked about.
async fn run_schedule(State(s): Shared, Path(id): Path<String>) -> Response {
    if s.runtime.scheduler.get(&id).is_none() {
        return error(StatusCode::NOT_FOUND, NO_SCHEDULE);
    }
    let scheduler = s.runtime.scheduler.clone();
    tokio::spawn(async move { scheduler.run_now(&id, true).await });
    Json(json!({"ok": true})).into_response()
}

async fn remove_schedule(State(s): Shared, Path(id): Path<String>) -> Response {
    if s.runtime.scheduler.remove(&id) {
        Json(json!({"ok": true})).into_response()
    } else {
        error(StatusCode::NOT_FOUND, NO_SCHEDULE)
    }
}

// ------------------------------------------------------------------------ parallel agents

async fn list_agents(State(s): Shared) -> Json<Value> {
    Json(json!({"agents": s.runtime.pool.list()}))
}

#[derive(Deserialize)]
struct SpawnRequest {
    task: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    wait: bool,
}

async fn spawn_agent(State(s): Shared, Json(request): Json<SpawnRequest>) -> Response {
    let task = request.task.trim();
    if task.is_empty() {
        return error(StatusCode::BAD_REQUEST, "empty task");
    }
    let (name, model) = (request.name.unwrap_or_default(), request.model.unwrap_or_default());
    match s.runtime.pool.spawn(task, &name, &model, request.wait).await {
        Ok(agent) => Json(json!({"ok": true, "agent": agent})).into_response(),
        Err(e) => error(StatusCode::BAD_REQUEST, e),
    }
}

#[derive(Deserialize)]
struct MessageRequest {
    message: String,
}

async fn message_agent(State(s): Shared, Path(id): Path<String>, Json(request): Json<MessageRequest>) -> Response {
    match s.runtime.pool.send(&id, request.message.trim()).await {
        Ok(reply) => Json(json!({"ok": true, "reply": reply})).into_response(),
        Err(e @ SendError::Unknown(_)) => error(StatusCode::NOT_FOUND, e.to_string()),
        Err(e) => error(StatusCode::BAD_REQUEST, e.to_string()),
    }
}

async fn stop_agent(State(s): Shared, Path(id): Path<String>) -> Response {
    if s.runtime.pool.stop(&id) {
        Json(json!({"ok": true, "id": id})).into_response()
    } else {
        error(StatusCode::NOT_FOUND, "agent not found")
    }
}

// ------------------------------------------------------------------------ research

async fn list_research(State(s): Shared) -> Json<Value> {
    let research = &s.runtime.research;
    let jobs: Vec<Value> = research
        .jobs()
        .iter()
        .map(|job| {
            let mut shown = json!(job);
            shown.as_object_mut().map(|o| o.remove("report"));
            shown
        })
        .collect();
    let mut saved: Vec<String> = std::fs::read_dir(&research.folder)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|name| name.ends_with(".md"))
        .collect();
    saved.sort_by(|a, b| b.cmp(a));
    let saved: Vec<Value> = saved
        .iter()
        .take(20)
        .map(|name| json!({"name": name, "path": research.folder.join(name).display().to_string()}))
        .collect();
    Json(json!({"jobs": jobs, "saved": saved}))
}

#[derive(Deserialize)]
struct ResearchRequest {
    question: String,
}

async fn start_research(State(s): Shared, Json(request): Json<ResearchRequest>) -> Response {
    match s.runtime.research.start(&request.question) {
        Ok(job) => Json(job).into_response(),
        Err(e) => error(StatusCode::BAD_REQUEST, e),
    }
}

async fn get_research(State(s): Shared, Path(id): Path<String>) -> Response {
    match s.runtime.research.job(&id) {
        Some(job) => Json(job).into_response(),
        None => error(StatusCode::NOT_FOUND, "no such research"),
    }
}

async fn saved_research(State(s): Shared, Path(name): Path<String>) -> Response {
    let folder = &s.runtime.research.folder;
    // Only a report directly inside the research folder.
    let plain = !name.contains('/') && !name.contains("..") && name.ends_with(".md");
    if !plain {
        return error(StatusCode::BAD_REQUEST, "bad name");
    }
    match std::fs::read_to_string(folder.join(&name)) {
        Ok(text) => Json(json!({"name": name, "text": text})).into_response(),
        Err(_) => error(StatusCode::NOT_FOUND, "not found"),
    }
}

async fn cancel_research(State(s): Shared, Path(id): Path<String>) -> Json<Value> {
    Json(json!({"ok": s.runtime.research.cancel(&id)}))
}

// -- the council ----------------------------------------------------------------------

async fn start_council(State(s): Shared, Json(mut request): Json<CouncilRequest>) -> Response {
    request.text = request.text.trim().to_string();
    if request.text.is_empty() {
        return error(StatusCode::BAD_REQUEST, "empty task");
    }
    let (workers, critics, judge) = s.runtime.council.plan(&request);
    let reply = json!({
        "ok": true, "mode": request.mode, "cwd": request.cwd,
        "workers": workers.iter().map(|w| &w.model).collect::<Vec<_>>(),
        "critics": critics.iter().map(|c| &c.model).collect::<Vec<_>>(),
        "judge": judge.model,
        "rounds": request.rounds.unwrap_or(s.runtime.settings.council.rounds),
    });
    match s.runtime.start_council(request) {
        Ok(()) => Json(reply).into_response(),
        Err(_) => error(StatusCode::CONFLICT, "the council is already debating"),
    }
}

#[derive(Deserialize)]
struct Limit {
    #[serde(default = "thirty")]
    limit: usize,
}

fn thirty() -> usize {
    30
}

async fn council_runs(State(s): Shared, axum::extract::Query(query): axum::extract::Query<Limit>) -> Response {
    let Some(memory) = &s.runtime.memory else { return Json(json!({"runs": []})).into_response() };
    match memory.list_council_runs(query.limit) {
        Ok(runs) => Json(json!({"runs": runs})).into_response(),
        Err(e) => error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

async fn council_run(State(s): Shared, Path(id): Path<String>) -> Response {
    let found = s.runtime.memory.as_ref().map(|m| m.get_council_run(&id));
    match found {
        Some(Ok(Some(run))) => Json(run).into_response(),
        Some(Err(e)) => error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
        _ => error(StatusCode::NOT_FOUND, "council run not found"),
    }
}

#[derive(Deserialize, Default)]
struct PatchRequest {
    #[serde(default)]
    member: String,
    #[serde(default)]
    cwd: String,
    #[serde(default)]
    check_only: bool,
}

/// Through the tool, so applying a patch asks for permission like any other change.
async fn apply_council_patch(State(s): Shared, Path(id): Path<String>, request: Option<Json<PatchRequest>>) -> Response {
    let request = request.map(|Json(r)| r).unwrap_or_default();
    let args = json!({"run_id": id, "member": request.member.trim(), "cwd": request.cwd.trim(), "check_only": request.check_only});
    let result = s.runtime.tools.execute("apply_council_patch", args).await;
    if !result.ok || result.output.starts_with("error:") {
        return error(StatusCode::BAD_REQUEST, result.output);
    }
    Json(json!({"ok": true, "run_id": id, "output": result.output})).into_response()
}
