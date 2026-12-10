//! The desktop panels: activity, files, commands, web and tasks.
//!
//! Anything that changes something goes through the tools, so the permission engine
//! sees it exactly as it would a request from the model.

use std::collections::HashMap;
use std::path::Path as FsPath;

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};

use super::{error, AppState, Shared};
use crate::permissions::Risk;
use crate::tools::files::MAX_READ;
use crate::tools::paths::{is_sensitive_path, resolve_path};

const MAX_ENTRIES: usize = 300;
const MAX_ACTIVITY: usize = 80;

type Q = Query<HashMap<String, String>>;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/desktop/activity", get(activity))
        .route("/api/desktop/files", get(list_files))
        .route("/api/desktop/file", get(read_file).post(write_file))
        .route("/api/desktop/search", get(search))
        .route("/api/desktop/exec", post(exec))
        .route("/api/desktop/web", post(web))
        .route("/api/desktop/tasks", get(list_tasks).post(add_task))
        .route("/api/desktop/tasks/{id}/complete", post(complete_task))
        .route("/api/desktop/pick", post(pick).layer(axum::extract::DefaultBodyLimit::disable()))
}

/// Pictures the chat can show as such, by extension.
fn picture_type(name: &str) -> Option<&'static str> {
    match name.rsplit('.').next().unwrap_or("").to_ascii_lowercase().as_str() {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "webp" => Some("image/webp"),
        "bmp" => Some("image/bmp"),
        "gif" => Some("image/gif"),
        _ => None,
    }
}

/// Choose files to attach, in a picker of its own (zenity) on this computer's screen:
/// a picker inside the desktop window can take the whole window down with it.
async fn pick(State(s): Shared) -> Response {
    if !s.local {
        return error(StatusCode::FORBIDDEN, "the file picker opens on this computer only");
    }
    let run = tokio::process::Command::new("zenity")
        .args(["--file-selection", "--multiple", "--separator=\n", "--title=Jarvis — attach files"])
        .kill_on_drop(true)
        .output()
        .await;
    let output = match run {
        Ok(output) => output,
        Err(e) => return error(StatusCode::NOT_IMPLEMENTED, format!("no file picker (zenity): {e}")),
    };
    match output.status.code() {
        Some(0) => {}
        Some(1) => return Json(json!({"files": [], "skipped": []})).into_response(), // cancelled
        _ => return error(StatusCode::INTERNAL_SERVER_ERROR, "the file picker closed unexpectedly"),
    }
    use base64::Engine;
    let (mut files, mut skipped) = (vec![], vec![]);
    for line in String::from_utf8_lossy(&output.stdout).lines().filter(|l| !l.trim().is_empty()) {
        let path = FsPath::new(line.trim());
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        match tokio::fs::read(path).await {
            Ok(bytes) if bytes.len() <= crate::attachments::MAX_BYTES => {
                let picture = picture_type(&name);
                let data = base64::engine::general_purpose::STANDARD.encode(&bytes);
                files.push(json!({
                    "name": name,
                    "image": picture.is_some(),
                    "data": format!("data:{};base64,{data}", picture.unwrap_or("application/octet-stream")),
                }));
            }
            Ok(_) => skipped.push(json!({"name": name, "reason": "too_large"})),
            Err(e) => skipped.push(json!({"name": name, "reason": e.to_string()})),
        }
    }
    Json(json!({"files": files, "skipped": skipped})).into_response()
}

fn param<'q>(query: &'q HashMap<String, String>, key: &str) -> &'q str {
    query.get(key).map_or("", |v| v.trim())
}

fn cwd() -> String {
    std::env::current_dir().unwrap_or_default().display().to_string()
}

async fn activity(State(s): Shared, Query(query): Q) -> Json<Value> {
    let limit = param(&query, "limit").parse().unwrap_or(50).clamp(1, MAX_ACTIVITY);
    Json(json!({"events": s.runtime.bus.recent_activity(limit), "cwd": cwd()}))
}

fn entry(path: &FsPath) -> Value {
    let meta = std::fs::metadata(path).ok();
    let is_dir = path.is_dir();
    let size = meta.as_ref().filter(|m| m.is_file()).map_or(0, |m| m.len());
    let mtime = meta
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs());
    let ext = if is_dir { String::new() } else { extension(path) };
    json!({"name": path.file_name().map(|n| n.to_string_lossy()).unwrap_or_default(),
           "path": path, "is_dir": is_dir, "size": size, "mtime": mtime, "ext": ext})
}

fn extension(path: &FsPath) -> String {
    path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default()
}

async fn list_files(Query(query): Q) -> Response {
    let raw = match param(&query, "path") { "" => cwd(), p => p.to_string() };
    let show_hidden = param(&query, "hidden") == "true";
    let target = match resolve_path(&raw, true) {
        Ok(t) => t,
        Err(e) => return error(StatusCode::BAD_REQUEST, e),
    };
    if !target.is_dir() {
        return error(StatusCode::BAD_REQUEST, format!("{} is not a directory", target.display()));
    }
    let mut items: Vec<_> = match std::fs::read_dir(&target) {
        Ok(read) => read.flatten().map(|e| e.path()).collect(),
        Err(e) => return error(StatusCode::FORBIDDEN, e.to_string()),
    };
    // Folders first, then by name.
    items.sort_by_key(|p| (p.is_file(), p.file_name().map(|n| n.to_string_lossy().to_lowercase())));
    let entries: Vec<Value> = items
        .iter()
        .filter(|p| show_hidden || !p.file_name().is_some_and(|n| n.to_string_lossy().starts_with('.')))
        .take(MAX_ENTRIES)
        .map(|p| entry(p))
        .collect();
    // The parent only when it is inside the folders Jarvis may use.
    let parent = target
        .parent()
        .filter(|p| resolve_path(&p.display().to_string(), true).is_ok())
        .map(|p| p.display().to_string())
        .unwrap_or_default();
    Json(json!({"path": target, "parent": parent, "cwd": cwd(),
                "home": dirs::home_dir().unwrap_or_default(), "entries": entries}))
    .into_response()
}

async fn read_file(State(s): Shared, Query(query): Q) -> Response {
    let raw = param(&query, "path");
    let target = match resolve_path(raw, true) {
        Ok(t) => t,
        Err(e) => return error(StatusCode::BAD_REQUEST, e),
    };
    if !target.is_file() {
        return error(StatusCode::BAD_REQUEST, format!("{} is not a file", target.display()));
    }
    // The path as given is checked too: a symlink can point at (or be) a secret.
    if is_sensitive_path(&target) || is_sensitive_path(&crate::tools::paths::expand(raw)) {
        let summary = format!("فتح ملف حساس قد يحوي مفاتيح أو كلمات مرور: {}", target.display());
        let approved = s.runtime.tools.permissions
            .require("read_file", &json!({"path": target}), Risk::Dangerous, &summary).await;
        if !approved {
            return error(StatusCode::FORBIDDEN, "ملف حساس: لم تتم الموافقة على فتحه / Sensitive file: opening it was not approved");
        }
    }
    let bytes = match std::fs::read(&target) {
        Ok(b) => b,
        Err(e) => return error(StatusCode::FORBIDDEN, e.to_string()),
    };
    let binary = bytes.iter().take(4096).any(|b| *b == 0);
    let text = if binary { String::new() } else { String::from_utf8_lossy(&bytes).into_owned() };
    let truncated = text.chars().count() > MAX_READ;
    Json(json!({
        "path": target, "name": target.file_name().map(|n| n.to_string_lossy()).unwrap_or_default(),
        "ext": extension(&target), "size": bytes.len(), "binary": binary, "truncated": truncated,
        "content": text.chars().take(MAX_READ).collect::<String>(),
    }))
    .into_response()
}

#[derive(Deserialize)]
struct WriteRequest {
    path: String,
    content: String,
    #[serde(default = "overwrite")]
    mode: String,
}

fn overwrite() -> String {
    "overwrite".into()
}

async fn write_file(State(s): Shared, Json(request): Json<WriteRequest>) -> Response {
    let arguments = json!({"path": request.path, "content": request.content, "mode": request.mode});
    let result = s.runtime.tools.execute("write_file", arguments).await;
    if !result.ok {
        return error(StatusCode::BAD_REQUEST, result.output);
    }
    Json(json!({"ok": true, "path": request.path, "output": result.output})).into_response()
}

async fn search(State(s): Shared, Query(query): Q) -> Response {
    let tool = if param(&query, "mode") == "text" { "search_text" } else { "find_files" };
    let mut arguments = json!({"pattern": param(&query, "pattern")});
    if !param(&query, "path").is_empty() {
        arguments["path"] = json!(param(&query, "path"));
    }
    let result = s.runtime.tools.execute(tool, arguments).await;
    if !result.ok {
        return error(StatusCode::BAD_REQUEST, result.output);
    }
    Json(json!({"ok": true, "tool": tool, "output": result.output})).into_response()
}

#[derive(Deserialize)]
struct ExecRequest {
    command: String,
    #[serde(default)]
    cwd: String,
    #[serde(default = "sixty")]
    timeout: f64,
}

fn sixty() -> f64 {
    60.0
}

async fn exec(State(s): Shared, Json(request): Json<ExecRequest>) -> Response {
    let command = request.command.trim();
    if command.is_empty() {
        return error(StatusCode::BAD_REQUEST, "empty command");
    }
    let mut arguments = json!({"command": command, "purpose": "أمر كتبته أنت في الطرفية", "timeout": request.timeout});
    if !request.cwd.trim().is_empty() {
        arguments["cwd"] = json!(request.cwd.trim());
    }
    let result = s.runtime.tools.execute("run_shell", arguments).await;
    Json(json!({"ok": result.ok, "command": command, "output": result.output})).into_response()
}

#[derive(Deserialize)]
struct WebRequest {
    query: String,
}

async fn web(State(s): Shared, Json(request): Json<WebRequest>) -> Response {
    let query = request.query.trim();
    if query.is_empty() {
        return error(StatusCode::BAD_REQUEST, "empty query or url");
    }
    let (mode, tool, arguments) = if query.starts_with("http://") || query.starts_with("https://") {
        ("fetch", "web_fetch", json!({"url": query}))
    } else {
        ("search", "web_search", json!({"query": query}))
    };
    let result = s.runtime.tools.execute(tool, arguments).await;
    Json(json!({"ok": result.ok, "mode": mode, "target": query, "output": result.output})).into_response()
}

async fn list_tasks(State(s): Shared, Query(query): Q) -> Json<Value> {
    let include_done = param(&query, "include_done") != "false";
    Json(json!({"tasks": s.runtime.life.tasks.list(include_done)}))
}

/// After a change: the tool's answer and the whole list, as the panel redraws it.
async fn task_change(s: &AppState, tool: &str, arguments: Value) -> Response {
    let result = s.runtime.tools.execute(tool, arguments).await;
    if !result.ok {
        return error(StatusCode::BAD_REQUEST, result.output);
    }
    Json(json!({"ok": true, "output": result.output, "tasks": s.runtime.life.tasks.list(true)})).into_response()
}

#[derive(Deserialize)]
struct TaskRequest {
    text: String,
    #[serde(default)]
    due: String,
}

async fn add_task(State(s): Shared, Json(request): Json<TaskRequest>) -> Response {
    if request.text.trim().is_empty() {
        return error(StatusCode::BAD_REQUEST, "empty task text");
    }
    task_change(&s, "add_task", json!({"text": request.text.trim(), "due": request.due.trim()})).await
}

#[derive(Deserialize, Default)]
struct CompleteRequest {
    #[serde(default)]
    remove: bool,
}

/// The body is optional: an empty one means "mark done".
async fn complete_task(State(s): Shared, Path(id): Path<i64>, body: axum::body::Bytes) -> Response {
    let remove = serde_json::from_slice::<CompleteRequest>(&body).unwrap_or_default().remove;
    task_change(&s, "complete_task", json!({"id": id, "remove": remove})).await
}
