//! Hermes (settings, the container, its tasks) and the task board: every agent's work in
//! one list.

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Map, Value};

use super::{error, AppState, Shared};
use crate::connectors::hermes::profile::HermesProfile;
use crate::connectors::hermes::runs::HermesRun;
use crate::permissions::{Ask, Risk};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/hermes", get(get_hermes).post(set_hermes))
        .route("/api/hermes/models/test", post(test_models))
        .route("/api/hermes/tasks/start", post(start_task))
        .route("/api/hermes/tasks/{id}", delete(delete_task))
        .route("/api/hermes/tasks/{id}/{action}", post(task_action))
        .route("/api/hermes/{action}", post(hermes_action))
        .route("/api/board", get(board))
        .route("/api/board/start", post(board_start))
        .route("/api/board/{kind}/{id}", delete(board_forget))
}

fn conflict(e: String) -> Response {
    error(StatusCode::CONFLICT, e)
}

async fn hermes_view(s: &AppState) -> Value {
    let hermes = &s.runtime.hermes;
    json!({"status": hermes.service.status().await, "runs": hermes.list(), "usage": hermes.usage()})
}

async fn get_hermes(State(s): Shared) -> Json<Value> {
    Json(hermes_view(&s).await)
}

#[derive(Deserialize)]
struct ModelEntry {
    provider: String,
    model: String,
    #[serde(default)]
    base_url: String,
    #[serde(default = "yes")]
    enabled: bool,
}

fn yes() -> bool {
    true
}

#[derive(Deserialize)]
struct OptionsRequest {
    enabled: Option<bool>,
    models: Option<Vec<ModelEntry>>,
    access: Option<String>,
    place: Option<String>,
    remote: Option<String>,
    memory_gb: Option<i64>,
    cpus: Option<i64>,
    idle_minutes: Option<i64>,
    max_turns: Option<i64>,
    daily_runs: Option<i64>,
}

impl OptionsRequest {
    fn given(self) -> Map<String, Value> {
        let models = self.models.map(|list| {
            list.into_iter()
                .map(|m| json!({"provider": m.provider, "model": m.model, "base_url": m.base_url, "enabled": m.enabled}))
                .collect::<Vec<_>>()
        });
        let fields = [
            ("enabled", self.enabled.map(Value::from)),
            ("models", models.map(Value::from)),
            ("access", self.access.map(Value::from)),
            ("place", self.place.map(Value::from)),
            ("remote", self.remote.map(Value::from)),
            ("memory_gb", self.memory_gb.map(Value::from)),
            ("cpus", self.cpus.map(Value::from)),
            ("idle_minutes", self.idle_minutes.map(Value::from)),
            ("max_turns", self.max_turns.map(Value::from)),
            ("daily_runs", self.daily_runs.map(Value::from)),
        ];
        fields.into_iter().filter_map(|(name, value)| value.map(|v| (name.to_string(), v))).collect()
    }
}

/// What in `changes` gives the agent more (power, network, another server): those need a
/// confirmation; turning it off and every limit that only gets tighter do not.
fn widening(old: &HermesProfile, changes: &Map<String, Value>) -> Result<Vec<&'static str>, String> {
    let mut widens: Vec<&'static str> =
        ["access", "enabled", "place", "remote"].into_iter().filter(|name| changes.contains_key(*name)).collect();
    if let Some(Value::Array(asked)) = changes.get("models") {
        // Another order is nothing new; a server that did not see the tasks before is.
        let known: Vec<(&str, &str)> =
            old.models.iter().filter(|m| m.enabled).map(|m| (m.provider.as_str(), m.base_url.as_str())).collect();
        let listed = HermesProfile::from_value(&json!({"models": asked})).models;
        if listed.len() != asked.len() {
            return Err("في القائمة نموذج مكرر أو ناقص، أو تجاوزت الحد.".into());
        }
        if listed.iter().any(|m| m.enabled && !known.contains(&(m.provider.as_str(), m.base_url.as_str()))) {
            widens.push("models");
        }
    }
    if changes.get("enabled") == Some(&json!(false)) {
        widens.retain(|name| *name != "enabled");
    }
    if changes.get("access") == Some(&json!("research")) {
        widens.retain(|name| *name != "access");
    }
    widens.sort_unstable();
    Ok(widens)
}

fn shown(name: &str, value: &Value) -> String {
    if name != "models" {
        return value.as_str().map_or_else(|| value.to_string(), String::from);
    }
    let enabled = value.as_array().into_iter().flatten().filter(|m| m["enabled"] == true);
    enabled
        .map(|m| {
            let text = |k: &str| m[k].as_str().unwrap_or("").to_string();
            format!("{}/{} {}", text("provider"), text("model"), text("base_url")).trim().to_string()
        })
        .collect::<Vec<_>>()
        .join(" ← ")
}

async fn set_hermes(State(s): Shared, Json(request): Json<OptionsRequest>) -> Response {
    let hermes = &s.runtime.hermes;
    let old = hermes.service.options();
    let before = old.to_value();
    let changes: Map<String, Value> = request.given().into_iter().filter(|(name, value)| before[name] != *value).collect();
    if !changes.is_empty() && changes.get("enabled") != Some(&json!(false)) && hermes.active().is_some() {
        return conflict("أوقف مهمة Hermes الحالية أولًا".into());
    }
    let widens = match widening(&old, &changes) {
        Ok(widens) => widens,
        Err(e) => return error(StatusCode::BAD_REQUEST, e),
    };
    if !widens.is_empty() {
        let wanted: Vec<String> = widens.iter().map(|name| format!("{name} = {}", shown(name, &changes[*name]))).collect();
        let summary = format!("تغيير إعدادات Hermes: {}", wanted.join("، "));
        let ask = Ask { always: true, on_screen: true };
        let arguments = Value::Object(changes.clone());
        if !s.runtime.tools.permissions.require_with("hermes_settings", &arguments, Risk::Dangerous, &summary, ask).await {
            return error(StatusCode::FORBIDDEN, "لم يُؤكَّد تغيير إعدادات Hermes");
        }
    }
    if !changes.is_empty() {
        // The choices are fixed when the container is created, and the container is where
        // the old choices say it is: stop it there before changing them.
        hermes.shut_down().await;
        if let Err(e) = hermes.service.update_options(&changes) {
            return error(StatusCode::INTERNAL_SERVER_ERROR, e);
        }
    }
    Json(hermes_view(&s).await).into_response()
}

async fn test_models(State(s): Shared) -> Response {
    match s.runtime.hermes.test_models().await {
        Ok(results) => Json(json!({"results": results})).into_response(),
        Err(e) => conflict(e),
    }
}

async fn hermes_action(State(s): Shared, Path(action): Path<String>) -> Response {
    let hermes = &s.runtime.hermes;
    let done = match action.as_str() {
        "install" => {
            hermes.service.install_in_background();
            Ok(())
        }
        "start" => hermes.service.ensure().await.map(|()| hermes.service.sleep_when_idle()),
        "stop" => {
            hermes.shut_down().await;
            Ok(())
        }
        _ => return error(StatusCode::NOT_FOUND, "unknown action"),
    };
    match done {
        Ok(()) => Json(hermes_view(&s).await).into_response(),
        Err(e) => conflict(e),
    }
}

#[derive(Deserialize, Default)]
struct TaskRequest {
    #[serde(default)]
    text: String,
}

async fn start_task(State(s): Shared, Json(request): Json<TaskRequest>) -> Response {
    match s.runtime.hermes.start(&request.text) {
        Ok(run) => Json(run).into_response(),
        Err(e) => conflict(e),
    }
}

async fn task_action(State(s): Shared, Path((id, action)): Path<(String, String)>, body: Option<Json<TaskRequest>>) -> Response {
    let text = body.map(|Json(b)| b.text).unwrap_or_default();
    let done = match action.as_str() {
        "stop" => s.runtime.hermes.stop(&id).await.map(|_| ()),
        "steer" => s.runtime.hermes.steer(&id, &text).await,
        _ => return error(StatusCode::NOT_FOUND, "unknown action"),
    };
    match done {
        Ok(()) => Json(json!({"ok": true})).into_response(),
        Err(e) => conflict(e),
    }
}

async fn delete_task(State(s): Shared, Path(id): Path<String>) -> Response {
    match s.runtime.hermes.delete(&id) {
        Ok(()) => Json(json!({"ok": true})).into_response(),
        Err(e) => conflict(e),
    }
}

// -- the task board ----------------------------------------------------------------------

/// Every agent's own words → running | waiting | done | failed | stopped.
pub const BOARD_STATES: &[(&str, &str)] = &[
    ("starting", "running"), ("planning", "running"), ("running", "running"), ("paused", "waiting"),
    ("waiting", "waiting"), ("idle", "done"), ("done", "done"), ("done_unverified", "done"),
    ("failed", "failed"), ("error", "failed"), ("cancelled", "stopped"), ("stopped", "stopped"),
    ("interrupted", "stopped"),
];

fn text(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

fn epoch(value: &Value) -> f64 {
    if let Some(number) = value.as_f64() {
        return number;
    }
    let raw = text(value);
    chrono::DateTime::parse_from_rfc3339(&raw)
        .map(|t| t.timestamp() as f64)
        .or_else(|_| chrono::NaiveDateTime::parse_from_str(&raw, "%Y-%m-%dT%H:%M:%S%.f").map(|t| t.and_utc().timestamp() as f64))
        .unwrap_or(0.0)
}

fn clip(text: &str, limit: usize) -> String {
    text.chars().take(limit).collect()
}

/// One shape for a Hermes task, a task run, a parallel agent and a council session.
pub fn board_item(kind: &str, raw: &Value) -> Value {
    let (title, state, model, mut detail, output, error, created, mut finished);
    match kind {
        "hermes" => {
            (title, state, model) = (&raw["prompt"], text(&raw["state"]), text(&raw["model"]));
            (output, error) = (text(&raw["output"]), text(&raw["error"]));
            (created, finished) = (epoch(&raw["created"]), epoch(&raw["finished"]));
            detail = text(&raw["activity"]);
            let opened: Vec<String> = raw["opened"].as_array().into_iter().flatten().map(text).collect();
            if !opened.is_empty() {
                detail = format!("فتح: {}", opened.join("، "));
            }
        }
        "task" => {
            (title, state, model) = (&raw["goal"], text(&raw["state"]), text(&raw["model"]));
            let steps = raw["steps"].as_array().into_iter().flatten();
            detail = steps
                .map(|s| format!("{} {}", if s["state"] == "done" { "✓" } else { "…" }, text(&s["text"])))
                .collect::<Vec<_>>()
                .join(" · ");
            (output, error) = (text(&raw["summary"]), text(&raw["question"]));
            (created, finished) = (epoch(&raw["created"]), epoch(&raw["finished"]));
        }
        "agent" => {
            (title, state, model) = (&raw["task"], text(&raw["status"]), text(&raw["model"]));
            (detail, output, error) = (text(&raw["name"]), text(&raw["output"]), text(&raw["error"]));
            (created, finished) = (epoch(&raw["created_at"]), epoch(&raw["updated_at"]));
        }
        _ => {
            (title, state, model) = (&raw["task"], "done".to_string(), String::new());
            detail = format!("{} جولات", text(&raw["rounds"]));
            (output, error) = (text(&raw["final"]), String::new());
            created = epoch(&raw["created_at"]);
            finished = created + raw["seconds"].as_f64().unwrap_or(0.0);
        }
    }
    let shown = BOARD_STATES.iter().find(|(own, _)| *own == state).map_or("running", |(_, board)| board);
    if shown == "running" {
        finished = 0.0;
    }
    json!({
        "kind": kind, "id": raw["id"], "title": clip(&text(title), 300), "state": shown, "raw_state": state,
        "detail": clip(&detail, 400), "output": clip(&output, 12_000), "error": clip(&error, 400),
        "model": model, "created": created, "finished": finished, "fell_back": raw["fell_back"] == true,
    })
}

async fn board_view(s: &AppState) -> Value {
    let runtime = &s.runtime;
    let hermes: Vec<Value> = runtime.hermes.list().iter().map(|r: &HermesRun| serde_json::to_value(r).unwrap_or_default()).collect();
    let mut items: Vec<Value> = hermes.iter().map(|r| board_item("hermes", r)).collect();
    items.extend(runtime.runs.list().iter().map(|r| board_item("task", &serde_json::to_value(r).unwrap_or_default())));
    items.extend(runtime.pool.list().iter().map(|a| board_item("agent", a)));
    if let Some(Ok(runs)) = runtime.memory.as_ref().map(|m| m.list_council_runs(20)) {
        items.extend(runs.iter().map(|r| board_item("council", r)));
    }
    items.sort_by(|a, b| b["created"].as_f64().unwrap_or(0.0).total_cmp(&a["created"].as_f64().unwrap_or(0.0)));
    json!({
        "items": items,
        "hermes": {"enabled": runtime.hermes.service.options().enabled, "usage": runtime.hermes.usage()},
        "model": runtime.assistant.model().await,
    })
}

async fn board(State(s): Shared) -> Json<Value> {
    Json(board_view(&s).await)
}

#[derive(Deserialize)]
struct BoardStart {
    kind: String,
    text: String,
}

async fn board_start(State(s): Shared, Json(request): Json<BoardStart>) -> Response {
    let text = request.text.trim();
    if text.is_empty() {
        return error(StatusCode::BAD_REQUEST, "اكتب المهمة أولًا");
    }
    let runtime = &s.runtime;
    let started = match request.kind.as_str() {
        "hermes" => runtime.hermes.start(text).map(|_| ()),
        "task" => {
            let model = runtime.assistant.model().await;
            if let Err(e) = runtime.catalog.resolve(&model) {
                return error(StatusCode::BAD_REQUEST, e.to_string());
            }
            runtime.runs.start(text, &model).map(|_| ())
        }
        "agent" => match runtime.pool.spawn(text, "", "", false).await {
            Ok(_) => Ok(()),
            Err(e) => return error(StatusCode::BAD_REQUEST, e),
        },
        _ => return error(StatusCode::UNPROCESSABLE_ENTITY, "kind must be hermes, task or agent"),
    };
    match started {
        Ok(()) => Json(board_view(&s).await).into_response(),
        Err(e) => conflict(e),
    }
}

async fn board_forget(State(s): Shared, Path((kind, id)): Path<(String, String)>) -> Response {
    let forgotten = match kind.as_str() {
        "hermes" => s.runtime.hermes.delete(&id),
        "agent" if s.runtime.pool.forget(&id) => Ok(()),
        "agent" => Err("أوقف الوكيل قبل حذفه".to_string()),
        _ => return error(StatusCode::UNPROCESSABLE_ENTITY, "kind must be hermes or agent"),
    };
    match forgotten {
        Ok(()) => Json(board_view(&s).await).into_response(),
        Err(e) => conflict(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn board_items_share_one_shape() {
        let hermes = board_item("hermes", &json!({
            "id": "hr_1", "prompt": "p", "state": "waiting", "activity": "a", "created": 5.0, "finished": 9.0,
            "opened": ["Firefox"], "fell_back": true,
        }));
        assert_eq!(hermes["state"], "waiting");
        assert_eq!(hermes["detail"], "فتح: Firefox");
        assert_eq!(hermes["finished"], 9.0);
        let task = board_item("task", &json!({
            "id": "r1", "goal": "g", "state": "running", "created": 1.0, "finished": 3.0,
            "steps": [{"state": "done", "text": "a"}, {"state": "todo", "text": "b"}],
        }));
        assert_eq!(task["detail"], "✓ a · … b");
        assert_eq!(task["finished"], 0.0);
        let council = board_item("council", &json!({"id": "c", "task": "t", "rounds": 2, "seconds": 4.0, "created_at": "2026-01-01T00:00:00"}));
        assert_eq!(council["detail"], "2 جولات");
        assert_eq!(council["finished"].as_f64().unwrap() - council["created"].as_f64().unwrap(), 4.0);
    }

    #[test]
    fn only_wider_settings_are_confirmed() {
        let old = HermesProfile::from_value(&json!({"enabled": true, "models": [{"provider": "openrouter", "model": "a"}]}));
        let change = |v: Value| v.as_object().unwrap().clone();
        assert!(widening(&old, &change(json!({"enabled": false, "memory_gb": 1}))).unwrap().is_empty());
        assert!(widening(&old, &change(json!({"access": "research"}))).unwrap().is_empty());
        assert_eq!(widening(&old, &change(json!({"access": "work", "place": "remote"}))).unwrap(), ["access", "place"]);
        let same_server = json!({"models": [{"provider": "openrouter", "model": "b", "base_url": "", "enabled": true}]});
        assert!(widening(&old, &change(same_server)).unwrap().is_empty());
        let new_server = json!({"models": [{"provider": "deepseek", "model": "c", "base_url": "", "enabled": true}]});
        assert_eq!(widening(&old, &change(new_server)).unwrap(), ["models"]);
    }
}
