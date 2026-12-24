//! Phase 1 routes: live events, models, chat, permissions, tools, conversations, memory.

use std::collections::HashMap;

use axum::extract::ws::{Message as WsMessage, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};

use super::{error, AppState, Shared};
use crate::permissions::{mode_label, Risk, MODES};

type Q = Query<HashMap<String, String>>;

pub fn api() -> Router<AppState> {
    Router::new()
        .route("/ws", get(websocket))
        .route("/api/health", get(health))
        .route("/api/system/resources", get(resources))
        .route("/api/security/status", get(security_status))
        .route("/api/audit", get(audit_rows))
        .route("/api/models", get(models))
        .route("/api/config", get(config))
        .route("/api/model", post(set_model))
        .route("/api/ai-settings", get(ai_settings))
        .route("/api/ai-settings/reset", post(ai_reset))
        .route("/api/ai-settings/fallbacks", post(set_fallbacks))
        .route("/api/incognito", get(get_incognito).post(set_incognito))
        .route("/api/permissions", post(set_permissions))
        .route("/api/tools", get(tools))
        .route("/api/confirm", post(confirm))
        .route("/api/chat", post(chat).layer(axum::extract::DefaultBodyLimit::max(CHAT_BODY_LIMIT)))
        .route("/api/attachments/{conversation}/{name}", get(attachment))
        .route("/api/clear", post(clear))
        .route("/api/conversations", get(conversations).post(conversation_new))
        .route("/api/conversations/{id}", get(conversation_get).patch(conversation_update).delete(conversation_delete))
        .route("/api/conversations/{id}/activate", post(conversation_activate))
        .route("/api/conversations/{id}/export", get(conversation_export))
        .route("/api/memory", get(memory_list).post(memory_add))
        .route("/api/memory/clear", post(memory_clear))
        .route("/api/memory/graph", get(memory_graph))
        .route("/api/memory/{id}", axum::routing::delete(memory_forget))
        .route("/api/memory/{id}/{action}", post(memory_layer))
        .route("/api/usage", get(usage))
}

// ------------------------------------------------------------------------ live events

async fn websocket(State(state): Shared, upgrade: WebSocketUpgrade) -> Response {
    upgrade.on_upgrade(move |socket| events(socket, state))
}

async fn events(mut socket: WebSocket, state: AppState) {
    let runtime = state.runtime.clone();
    let mut rx = runtime.bus.subscribe();
    let mut hello = runtime.snapshot(true).await;
    hello["type"] = json!("hello");
    hello["activity"] = json!(runtime.bus.recent_activity(40));
    hello["cwd"] = json!(std::env::current_dir().unwrap_or_default());
    if socket.send(WsMessage::Text(hello.to_string().into())).await.is_err() {
        return;
    }
    loop {
        tokio::select! {
            event = rx.recv() => match event {
                Ok(event) => {
                    if socket.send(WsMessage::Text(event.to_string().into())).await.is_err() {
                        break;
                    }
                }
                // A slow tab lost some events: it goes on with the newest.
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(_) => break,
            },
            incoming = socket.recv() => match incoming {
                Some(Ok(WsMessage::Close(_))) | None | Some(Err(_)) => break,
                _ => {}
            },
        }
    }
}

// ------------------------------------------------------------------------ status

async fn health(State(s): Shared) -> Json<Value> {
    let mut snap = s.runtime.snapshot(false).await;
    snap["ok"] = json!(true);
    Json(snap)
}

async fn resources(State(s): Shared) -> Json<Value> {
    Json(s.runtime.system_resources())
}

async fn security_status(State(s): Shared, Query(q): Q) -> Json<Value> {
    let refresh = q.get("refresh").is_some_and(|v| matches!(v.as_str(), "1" | "true" | "yes" | "on"));
    Json(s.runtime.security.status(refresh).await)
}

async fn audit_rows(State(s): Shared, Query(q): Q) -> Response {
    let Some(log) = s.runtime.tools.permissions.audit().cloned() else {
        return Json(json!({"rows": [], "intact": true, "checked": 0})).into_response();
    };
    let text = |key: &str| q.get(key).cloned().unwrap_or_default();
    let (tool, query, decision) = (text("tool"), text("q"), text("decision"));
    let limit = q.get("limit").and_then(|l| l.parse().ok()).unwrap_or(100);
    let read = tokio::task::spawn_blocking(move || -> rusqlite::Result<Value> {
        let rows = log.rows(&tool, &query, &decision, limit)?;
        let (intact, checked, broken) = log.verify()?;
        Ok(json!({"rows": rows, "intact": intact, "checked": checked, "broken": broken}))
    })
    .await;
    match read {
        Ok(Ok(data)) => Json(data).into_response(),
        Ok(Err(e)) => error(StatusCode::INTERNAL_SERVER_ERROR, format!("audit: {e}")),
        Err(e) => error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

async fn models(State(s): Shared) -> Json<Value> {
    let listing = s.runtime.catalog.list_models().await;
    Json(json!({
        "default": s.runtime.settings.models.default,
        "current": s.runtime.assistant.model().await,
        "providers": listing,
    }))
}

async fn config(State(s): Shared) -> Json<Value> {
    let st = &s.runtime.settings;
    let voice = st.raw.get("voice").cloned().map(|v| serde_json::to_value(v).unwrap_or_default()).unwrap_or_default();
    Json(json!({
        "app": {"name": st.app.name, "language": st.app.language},
        "voice": {"wake_word": voice["wake_word"], "stt_model": voice["stt_model"], "tts_engine": voice["tts_engine"],
                  "tts_voice_ar": voice["tts_voice_ar"], "tts_voice_en": voice["tts_voice_en"]},
        "permissions": s.runtime.tools.permissions.mode(),
        "server": {"host": st.server.host, "port": st.server.port},
        "default_model": st.models.default,
    }))
}

#[derive(Deserialize)]
struct ModelRequest {
    model: String,
    #[serde(default)]
    submodel: String,
    #[serde(default = "yes")]
    remember: bool,
}

fn yes() -> bool {
    true
}

async fn set_model(State(s): Shared, Json(req): Json<ModelRequest>) -> Response {
    let mut reference = req.model.trim().to_string();
    if !req.submodel.trim().is_empty() && !reference.contains('/') {
        reference = format!("{reference}/{}", req.submodel.trim());
    }
    if let Err(e) = s.runtime.assistant.set_model(&reference).await {
        return error(StatusCode::BAD_REQUEST, e.message);
    }
    if req.remember {
        let _ = s.runtime.profile.update(&[("ai.model", json!(reference))]);
    }
    Json(json!({"ok": true, "model": reference, "ai": s.runtime.ai_settings().await})).into_response()
}

async fn ai_settings(State(s): Shared) -> Json<Value> {
    Json(s.runtime.ai_settings().await)
}

/// How many fallback models one list keeps.
const MAX_FALLBACKS: usize = 12;

#[derive(Deserialize)]
struct Fallback {
    model: String,
    #[serde(default = "yes")]
    enabled: bool,
}

#[derive(Deserialize)]
struct Fallbacks {
    fallbacks: Vec<Fallback>,
    allow_cloud: Option<bool>,
}

/// The models the assistant may move to when its own cannot answer, best first.
async fn set_fallbacks(State(s): Shared, Json(req): Json<Fallbacks>) -> Response {
    let mut kept: Vec<Value> = Vec::new();
    for item in &req.fallbacks {
        let model = item.model.trim();
        let known = model.split_once('/').is_some_and(|(p, m)| s.runtime.catalog.providers.contains_key(p) && !m.is_empty());
        if !known {
            return error(StatusCode::BAD_REQUEST, format!("نموذج غير معروف: {}", model.chars().take(120).collect::<String>()));
        }
        if kept.len() < MAX_FALLBACKS && !kept.iter().any(|k| k["model"] == model) {
            kept.push(json!({"model": model, "enabled": item.enabled}));
        }
    }
    let mut changes = vec![("ai.fallbacks", json!(kept))];
    if let Some(allow) = req.allow_cloud {
        changes.push(("ai.allow_cloud_fallback", json!(allow)));
    }
    if let Err(e) = s.runtime.profile.update(&changes) {
        return internal(e);
    }
    Json(s.runtime.ai_settings().await).into_response()
}

async fn ai_reset(State(s): Shared) -> Json<Value> {
    let rt = &s.runtime;
    let _ = rt.profile.update(&[("ai.model", json!("")), ("ai.permission_mode", json!(""))]);
    let warning = rt.assistant.set_model(&rt.config_model).await.err().map(|e| e.message).unwrap_or_default();
    if rt.config_permission_mode != "full" {
        let _ = rt.tools.permissions.set_mode(&rt.config_permission_mode);
    }
    Json(json!({"ok": true, "model": rt.assistant.model().await, "warning": warning, "ai": rt.ai_settings().await}))
}

#[derive(Deserialize)]
struct Active {
    active: bool,
}

async fn get_incognito(State(s): Shared) -> Json<Value> {
    Json(json!({"active": s.runtime.incognito()}))
}

async fn set_incognito(State(s): Shared, Json(req): Json<Active>) -> Json<Value> {
    s.runtime.set_incognito(req.active);
    Json(json!({"active": s.runtime.incognito()}))
}

#[derive(Deserialize)]
struct Mode {
    mode: String,
}

async fn set_permissions(State(s): Shared, Json(req): Json<Mode>) -> Response {
    let mode = req.mode.trim();
    if !MODES.contains(&mode) {
        return error(StatusCode::BAD_REQUEST, format!("invalid mode {mode:?}"));
    }
    let permissions = &s.runtime.tools.permissions;
    if mode == "full" && permissions.mode() != "full" {
        let approved = permissions
            .require("set_permission_mode", &json!({"mode": mode}), Risk::Dangerous,
                     "تفعيل وضع الصلاحيات الكامل — كل الأوامر ستعمل تلقائياً")
            .await;
        if !approved {
            return error(StatusCode::FORBIDDEN, "switching to full mode requires confirmation");
        }
    }
    let _ = permissions.set_mode(mode);
    let _ = s.runtime.profile.update(&[("ai.permission_mode", json!(mode))]);
    Json(json!({"ok": true, "mode": mode, "label": mode_label(mode), "ai": s.runtime.ai_settings().await})).into_response()
}

async fn tools(State(s): Shared) -> Json<Value> {
    Json(json!({"count": s.runtime.tools.len(), "tools": s.runtime.tools.describe(),
                "permissions": s.runtime.tools.permissions.mode()}))
}

#[derive(Deserialize)]
struct Confirm {
    id: String,
    approved: bool,
}

async fn confirm(State(s): Shared, Json(req): Json<Confirm>) -> Response {
    if !s.runtime.tools.permissions.resolve(&req.id, req.approved) {
        return error(StatusCode::NOT_FOUND, "confirmation not found or expired");
    }
    Json(json!({"ok": true, "id": req.id, "approved": req.approved})).into_response()
}

// ------------------------------------------------------------------------ chat

/// Room for a few pictures or one large file, base64 grown by a third.
const CHAT_BODY_LIMIT: usize = crate::attachments::MAX_BYTES * 3 / 2 + 1024 * 1024;

#[derive(Deserialize)]
struct Chat {
    #[serde(default)]
    text: String,
    #[serde(default)]
    attach_screen: bool,
    /// Pictures the user added (base64 or `data:` URLs).
    #[serde(default)]
    images: Vec<String>,
    /// Other files the user added.
    #[serde(default)]
    files: Vec<ChatFile>,
}

#[derive(Deserialize)]
struct ChatFile {
    name: String,
    /// Base64 (a `data:` URL is accepted too).
    data: String,
}

async fn chat(State(s): Shared, Json(req): Json<Chat>) -> Response {
    let text = req.text.trim().to_string();
    if text.is_empty() && req.images.is_empty() && req.files.is_empty() {
        return error(StatusCode::BAD_REQUEST, "empty message");
    }
    if req.attach_screen && s.runtime.incognito() {
        return error(
            StatusCode::FORBIDDEN,
            "screen capture is disabled in incognito mode (رؤية الشاشة معطّلة في وضع التخفي)",
        );
    }
    let mut images: Vec<String> = req.images.iter().map(|i| strip_data_url(i).to_string()).collect();
    if req.attach_screen {
        match crate::tools::screen::capture_png_base64(&crate::tools::screen::CaptureTarget::Full).await {
            Ok(b64) => images.push(b64),
            Err(e) => {
                return error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    format!("screen capture failed: {e}"),
                );
            }
        }
    }
    let mut files = Vec::new();
    for file in &req.files {
        use base64::Engine;
        let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(strip_data_url(&file.data)) else {
            return error(StatusCode::BAD_REQUEST, format!("{}: not base64", file.name));
        };
        match s.runtime.assistant.keep_file(&file.name, &bytes).await {
            Ok(path) => files.push(path),
            Err(e) => return error(StatusCode::BAD_REQUEST, e.to_string()),
        }
    }
    let text = if text.is_empty() { "(see the attachments)".to_string() } else { text };
    let runtime = s.runtime.clone();
    tokio::spawn(async move {
        // "Stop" does not wait for the turn it stops.
        if images.is_empty() && files.is_empty() && crate::instant::is_stop(&text) && runtime.assistant.stop(&text, false).await {
            runtime.voice().interrupt_speech();
            return;
        }
        let _turn = runtime.chat_lock.lock().await;
        runtime.bus.set_state("thinking");
        // Errors were already published by the assistant.
        if images.is_empty() && files.is_empty() {
            let _ = runtime.assistant.ask(&text).await;
        } else {
            let turn = crate::assistant::UserTurn { text, images, files, ..Default::default() };
            let _ = runtime.assistant.ask_turn(turn, None, false).await;
        }
        if runtime.bus.state() != "speaking" {
            runtime.bus.set_state("idle");
        }
    });
    Json(json!({"ok": true})).into_response()
}

fn strip_data_url(data: &str) -> &str {
    data.split_once("base64,").map_or(data, |(_, rest)| rest).trim()
}

/// A picture or file kept with a conversation. Pictures are shown in place; anything
/// else is only downloaded, so a kept page can never run inside the dashboard.
async fn attachment(State(s): Shared, Path((conversation, name)): Path<(String, String)>) -> Response {
    let store = crate::attachments::Attachments::new(&s.runtime.settings.app.data_path());
    let Some(path) = store.find(&conversation, &name) else {
        return error(StatusCode::NOT_FOUND, "attachment not found");
    };
    let Ok(bytes) = tokio::fs::read(&path).await else {
        return error(StatusCode::NOT_FOUND, "attachment not found");
    };
    let picture = match name.rsplit('.').next().unwrap_or("").to_ascii_lowercase().as_str() {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "gif" => Some("image/gif"),
        "webp" => Some("image/webp"),
        "bmp" => Some("image/bmp"),
        _ => None,
    };
    let disposition = match picture {
        Some(_) => "inline".to_string(),
        None => format!("attachment; filename=\"{}\"", name.replace(['"', '\\'], "_")),
    };
    (
        [
            (axum::http::header::CONTENT_TYPE, picture.unwrap_or("application/octet-stream").to_string()),
            (axum::http::header::CONTENT_DISPOSITION, disposition),
            (axum::http::header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_string()),
            (axum::http::header::CACHE_CONTROL, "private, max-age=3600".to_string()),
        ],
        bytes,
    )
        .into_response()
}

async fn clear(State(s): Shared, Query(q): Q) -> Json<Value> {
    if q.get("delete_stored").is_some_and(|v| v == "true" || v == "1") {
        s.runtime.assistant.reset().await;
    } else {
        s.runtime.assistant.new_conversation("").await;
    }
    Json(json!({"ok": true, "conversation_id": s.runtime.assistant.conversation_id().await}))
}

// ------------------------------------------------------------------------ conversations

fn memory(s: &AppState) -> Result<&crate::memory::MemoryStore, Response> {
    s.runtime.memory.as_ref().ok_or_else(|| error(StatusCode::NOT_FOUND, "memory is disabled"))
}

fn internal(e: impl std::fmt::Display) -> Response {
    error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string())
}

async fn conversations(State(s): Shared, Query(q): Q) -> Response {
    let m = match memory(&s) { Ok(m) => m, Err(r) => return r };
    let surface = q.get("surface").map(|v| v.trim()).filter(|v| !v.is_empty());
    let limit = q.get("limit").and_then(|v| v.parse().ok()).unwrap_or(50);
    let list = match m.list_conversations(surface, limit, false) { Ok(l) => l, Err(e) => return internal(e) };
    let query = q.get("q").map(|v| v.trim().to_string()).unwrap_or_default();
    let matches = if query.is_empty() { vec![] } else { m.search_turns(&query, 20).unwrap_or_default() };
    Json(json!({"current": s.runtime.assistant.conversation_id().await, "conversations": list, "matches": matches})).into_response()
}

#[derive(Deserialize, Default)]
struct NewConversation {
    #[serde(default)]
    title: String,
}

async fn conversation_new(State(s): Shared, body: Option<Json<NewConversation>>) -> Response {
    if let Err(r) = memory(&s) {
        return r;
    }
    let title = body.map(|b| b.0.title).unwrap_or_default();
    let cid = s.runtime.assistant.new_conversation(title.trim()).await;
    Json(json!({"ok": true, "conversation_id": cid})).into_response()
}

async fn conversation_get(State(s): Shared, Path(id): Path<String>) -> Response {
    let m = match memory(&s) { Ok(m) => m, Err(r) => return r };
    match m.get_conversation(&id) {
        Ok(Some(conv)) => Json(conv).into_response(),
        Ok(None) => error(StatusCode::NOT_FOUND, "conversation not found"),
        Err(e) => internal(e),
    }
}

#[derive(Deserialize)]
struct UpdateConversation {
    title: Option<String>,
    archived: Option<bool>,
}

async fn conversation_update(State(s): Shared, Path(id): Path<String>, Json(req): Json<UpdateConversation>) -> Response {
    let m = match memory(&s) { Ok(m) => m, Err(r) => return r };
    let mut ok = false;
    if let Some(title) = req.title {
        ok |= m.rename_conversation(&id, &title).unwrap_or(false);
    }
    if let Some(archived) = req.archived {
        ok |= m.archive_conversation(&id, archived).unwrap_or(false);
    }
    if !ok {
        return error(StatusCode::NOT_FOUND, "conversation not found or unchanged");
    }
    Json(json!({"ok": true, "id": id})).into_response()
}

async fn conversation_delete(State(s): Shared, Path(id): Path<String>) -> Response {
    let m = match memory(&s) { Ok(m) => m, Err(r) => return r };
    if !m.delete_conversation(&id).unwrap_or(false) {
        return error(StatusCode::NOT_FOUND, "conversation not found");
    }
    crate::attachments::Attachments::new(&s.runtime.settings.app.data_path()).remove_conversation(&id);
    if s.runtime.assistant.conversation_id().await == id {
        s.runtime.assistant.new_conversation("").await;
    }
    Json(json!({"ok": true, "deleted": id, "current": s.runtime.assistant.conversation_id().await})).into_response()
}

async fn conversation_activate(State(s): Shared, Path(id): Path<String>) -> Response {
    match s.runtime.assistant.switch_conversation(&id).await {
        Ok(count) => Json(json!({"ok": true, "conversation_id": id, "messages_count": count,
                                 "messages": s.runtime.assistant.history_payload().await})).into_response(),
        Err(e) => error(StatusCode::NOT_FOUND, e.to_string()),
    }
}

async fn conversation_export(State(s): Shared, Path(id): Path<String>) -> Response {
    let m = match memory(&s) { Ok(m) => m, Err(r) => return r };
    match m.export_markdown(&id) {
        Ok(Some(md)) => Json(json!({"id": id, "markdown": md})).into_response(),
        Ok(None) => error(StatusCode::NOT_FOUND, "conversation not found"),
        Err(e) => internal(e),
    }
}

// ------------------------------------------------------------------------ memory

async fn memory_list(State(s): Shared, Query(q): Q) -> Response {
    let m = match memory(&s) { Ok(m) => m, Err(r) => return r };
    let limit = q.get("limit").and_then(|v| v.parse().ok()).unwrap_or(50usize).clamp(1, 200);
    let query = q.get("query").map(|v| v.trim().to_string()).unwrap_or_default();
    let facts = if query.is_empty() { m.list_facts(limit, 0) } else { m.search_facts(&query, limit, false) };
    match facts {
        Ok(facts) => Json(json!({"enabled": true, "facts": facts, "stats": m.stats().unwrap_or_default()})).into_response(),
        Err(e) => internal(e),
    }
}

#[derive(Deserialize)]
struct Fact {
    text: String,
    #[serde(default)]
    tags: String,
}

async fn memory_add(State(s): Shared, Json(req): Json<Fact>) -> Response {
    let m = match memory(&s) { Ok(m) => m, Err(r) => return r };
    if req.text.trim().is_empty() {
        return error(StatusCode::BAD_REQUEST, "empty fact");
    }
    match m.add_fact(req.text.trim(), req.tags.trim(), "user", "core") {
        Ok((id, created)) => Json(json!({"ok": true, "id": id, "created": created})).into_response(),
        Err(e) => internal(e),
    }
}

async fn memory_clear(State(s): Shared) -> Response {
    let m = match memory(&s) { Ok(m) => m, Err(r) => return r };
    match m.clear_facts() {
        Ok(n) => Json(json!({"ok": true, "removed": n})).into_response(),
        Err(e) => internal(e),
    }
}

async fn memory_forget(State(s): Shared, Path(id): Path<i64>) -> Response {
    let m = match memory(&s) { Ok(m) => m, Err(r) => return r };
    if !m.forget(id).unwrap_or(false) {
        return error(StatusCode::NOT_FOUND, "fact not found");
    }
    Json(json!({"ok": true, "id": id})).into_response()
}

async fn memory_layer(State(s): Shared, Path((id, action)): Path<(i64, String)>) -> Response {
    let m = match memory(&s) { Ok(m) => m, Err(r) => return r };
    let result = match action.as_str() {
        "restore" => m.restore(id),
        "archive" => match m.set_tier(id, "archive") {
            Ok(true) => Ok("archive".to_string()),
            Ok(false) => return error(StatusCode::NOT_FOUND, "fact not found"),
            Err(e) => Err(e),
        },
        "promote" => m.promote(id),
        _ => return error(StatusCode::NOT_FOUND, "unknown action"),
    };
    match result {
        Ok(tier) => Json(json!({"ok": true, "tier": tier})).into_response(),
        Err(e) => error(StatusCode::NOT_FOUND, e.to_string()),
    }
}

/// The memory map: the newest facts (`limit`, at most 500) and the links between them.
async fn memory_graph(State(s): Shared, Query(q): Q) -> Response {
    let m = match memory(&s) { Ok(m) => m.clone(), Err(r) => return r };
    let limit = q.get("limit").and_then(|l| l.parse::<usize>().ok()).unwrap_or(250).clamp(1, 500);
    match tokio::task::spawn_blocking(move || m.graph(limit)).await {
        Ok(Ok(graph)) => Json(graph).into_response(),
        Ok(Err(e)) => internal(e),
        Err(e) => internal(e),
    }
}

/// Tokens, cost and latency per model: period = day | week | month.
async fn usage(State(s): Shared, Query(q): Q) -> Json<Value> {
    let period = q.get("period").cloned().unwrap_or_else(|| "day".into());
    let Some(log) = crate::usage::current() else {
        return Json(json!({"period": period, "calls": 0, "models": [], "cost_usd": null}));
    };
    let budget = s.runtime.settings.budget.clone();
    let since = crate::usage::period_start(&period);
    let found = tokio::task::spawn_blocking(move || {
        let (as_of, prices) = log.prices();
        (as_of, prices.len(), log.summary(since, None), crate::budget::status(&budget))
    })
    .await;
    let Ok((as_of, priced, Ok(data), spend)) = found else {
        return Json(json!({"period": period, "calls": 0, "models": [], "cost_usd": null}));
    };
    let mut out = json!({"period": period, "prices_as_of": as_of, "priced_models": priced, "budget": spend.as_json()});
    for (key, value) in data.as_object().into_iter().flatten() {
        out[key] = value.clone();
    }
    Json(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Settings;
    use crate::runtime::Runtime;

    #[test]
    fn chat_deserializes_attach_screen_default() {
        let plain: Chat = serde_json::from_str(r#"{"text":"hi"}"#).unwrap();
        assert!(!plain.attach_screen);
        let with_screen: Chat = serde_json::from_str(r#"{"text":"hi","attach_screen":true}"#).unwrap();
        assert!(with_screen.attach_screen);
    }

    #[tokio::test]
    async fn chat_attach_screen_blocked_in_incognito() {
        let dir = tempfile::tempdir().unwrap();
        let mut settings = Settings::default();
        settings.app.data_dir = dir.path().to_string_lossy().to_string();
        settings.memory.enabled = false;
        let runtime = Runtime::new(settings).await.unwrap();
        runtime.set_incognito(true);
        let state = AppState {
            devices: std::sync::Arc::new(crate::devices::DeviceKeys::new(dir.path())),
            runtime,
            token: "test".into(),
            allowed_hosts: vec!["127.0.0.1".into()],
            local: true,
        };
        let resp = chat(
            State(state),
            Json(Chat { text: "look".into(), attach_screen: true, images: vec![], files: vec![] }),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    }
}
