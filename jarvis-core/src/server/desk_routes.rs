//! The "Devices & guard" page: the guard, meetings, watches, their settings, and the state
//! of the phone, Telegram and the smart home.
//!
//! What acts goes through the tools, so the permission engine asks as it would for the
//! model. The smart home's key is never sent: only whether there is one.

use axum::extract::{Path, State};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};

use super::{error, AppState, Shared};
use crate::connectors::telegram::NOTICES;
use crate::desk::Changes;
use crate::tools;

/// The tools this page's buttons use.
const BUTTONS: &[&str] = &["guard", "face_id", "meeting_start", "meeting_stop", "meeting_transcribe", "watch_add", "watch_remove"];

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/desk", get(overview))
        .route("/api/desk/devices", get(devices))
        .route("/api/desk/settings", post(change_settings))
        .route("/api/desk/tool", post(press))
        .route("/api/desk/pictures/{name}", get(picture).delete(delete_picture))
}

async fn overview(State(s): Shared) -> Json<Value> {
    Json(state_of(&s).await)
}

async fn state_of(s: &AppState) -> Value {
    let r = &s.runtime;
    // The remembered text of a watch can be a whole page: not sent.
    let watches: Vec<Value> = r.monitor.list().into_iter().map(|w| json!({
        "id": w.id, "kind": w.kind, "target": w.target, "label": w.label, "interval_min": w.interval_min, "enabled": w.enabled,
        "last_check": w.last_check, "last_change": w.last_change, "last_summary": w.last_summary,
    })).collect();
    json!({
        "guard": r.guard.state(),
        "meetings": {"recording": r.meetings.recording(), "list": r.meetings.list().into_iter().take(30).collect::<Vec<_>>()},
        "watches": watches,
        "watch_kinds": crate::agents::watches::KINDS,
        "settings": {
            "break_minutes": r.breaks.limit(),
            "heat_celsius": r.desk.heat_celsius(),
            "game_performance": r.desk.game_performance(),
            "power_profiles": tools::exec::which("powerprofilesctl").is_some(),
            "notify": r.desk.notify(),
            "notices": NOTICES.iter().map(|(name, _)| *name).collect::<Vec<_>>(),
        },
    })
}

/// Slower to find out, so apart: each is either fine or says what is wrong.
async fn devices(State(s): Shared) -> Json<Value> {
    let (phone, home) = tokio::join!(tools::android::summary(), tools::smart_home::reach());
    let said = |result: Result<String, String>| match result {
        Ok(text) => json!({"ok": true, "text": text}),
        Err(problem) => json!({"ok": false, "text": problem}),
    };
    let bot = s.runtime.telegram.read().unwrap().clone();
    let telegram = match bot {
        Some(bot) if bot.online() => json!({"ok": true, "text": format!("@{}", bot.username())}),
        Some(_) => json!({"ok": false, "text": "", "problem": "unreachable"}),
        None => json!({"ok": false, "text": "", "problem": "off"}),
    };
    Json(json!({
        "celsius": tools::hardware::cpu_celsius(),
        "phone": said(phone),
        "telegram": telegram,
        "home": {"configured": tools::smart_home::configured(), "state": said(home)},
    }))
}

#[derive(Deserialize)]
struct SettingsRequest {
    break_minutes: Option<u64>,
    #[serde(flatten)]
    desk: Changes,
}

async fn change_settings(State(s): Shared, Json(request): Json<SettingsRequest>) -> Response {
    let changed = request.break_minutes.map_or(Ok(()), |m| s.runtime.breaks.set(m)).and_then(|()| s.runtime.desk.change(request.desk));
    if let Err(e) = changed {
        return error(StatusCode::BAD_REQUEST, e);
    }
    if let Some(bot) = s.runtime.telegram.read().unwrap().as_ref() {
        bot.set_notify(&s.runtime.desk.notify());
    }
    Json(state_of(&s).await["settings"].clone()).into_response()
}

#[derive(Deserialize)]
struct ButtonRequest {
    name: String,
    #[serde(default)]
    arguments: Value,
}

async fn press(State(s): Shared, Json(request): Json<ButtonRequest>) -> Response {
    if !BUTTONS.contains(&request.name.as_str()) {
        return error(StatusCode::BAD_REQUEST, "not a button of this page");
    }
    let result = s.runtime.tools.execute(&request.name, request.arguments).await;
    // Some tools tell the model of a problem in their answer.
    let ok = result.ok && !result.output.starts_with("error:");
    Json(json!({"ok": ok, "output": result.output.trim_start_matches("error: ")})).into_response()
}

async fn picture(State(s): Shared, Path(name): Path<String>) -> Response {
    let Some(path) = s.runtime.guard.picture(&name) else { return error(StatusCode::NOT_FOUND, "no such picture") };
    match tokio::fs::read(path).await {
        Ok(bytes) => ([(header::CONTENT_TYPE, "image/jpeg"), (header::CACHE_CONTROL, "no-store")], bytes).into_response(),
        Err(_) => error(StatusCode::NOT_FOUND, "no such picture"),
    }
}

async fn delete_picture(State(s): Shared, Path(name): Path<String>) -> Response {
    let Some(path) = s.runtime.guard.picture(&name) else { return error(StatusCode::NOT_FOUND, "no such picture") };
    match tokio::fs::remove_file(path).await {
        Ok(()) => Json(json!({"ok": true})).into_response(),
        Err(e) => error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::config::Settings;
    use crate::runtime::Runtime;

    #[tokio::test]
    async fn the_page_is_read_and_changed() {
        let folder = tempfile::tempdir().unwrap();
        let mut settings = Settings::default();
        settings.app.data_dir = folder.path().to_string_lossy().to_string();
        settings.memory.enabled = false;
        let runtime = Runtime::new(settings).await.unwrap();
        let state = AppState {
            runtime: runtime.clone(),
            token: "key".into(),
            devices: Arc::new(crate::devices::DeviceKeys::new(folder.path())),
            allowed_hosts: vec!["127.0.0.1".into()],
            local: true,
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/api/desk", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, super::super::router(state)).await });
        let client = reqwest::Client::new();
        let send = async |request: reqwest::RequestBuilder| {
            let answer = request.bearer_auth("key").send().await.unwrap();
            (answer.status().as_u16(), answer.json::<Value>().await.unwrap_or_default())
        };

        assert_eq!(client.get(&base).send().await.unwrap().status().as_u16(), 401);
        let (_, page) = send(client.get(&base)).await;
        assert_eq!((&page["guard"]["active"], &page["meetings"]["recording"]), (&json!(false), &Value::Null));

        let change = json!({"break_minutes": 45, "heat_celsius": 85, "notify": ["reminder"]});
        let (code, after) = send(client.post(format!("{base}/settings")).json(&change)).await;
        assert_eq!((code, &after["break_minutes"], &after["heat_celsius"]), (200, &json!(45), &json!(85.0)));
        assert_eq!(runtime.desk.notify(), ["reminder"]);
        assert_eq!(send(client.post(format!("{base}/settings")).json(&json!({"heat_celsius": 10}))).await.0, 400);

        // Only this page's tools.
        assert_eq!(send(client.post(format!("{base}/tool")).json(&json!({"name": "run_shell", "arguments": {"command": "id"}}))).await.0, 400);
        let (_, said) = send(client.post(format!("{base}/tool")).json(&json!({"name": "watch_add", "arguments": {"kind": "page", "target": "http://127.0.0.1/"}}))).await;
        assert_eq!(said["ok"], false, "{said}");

        // Only the guard's own pictures.
        let pictures = folder.path().join("guard");
        std::fs::create_dir_all(&pictures).unwrap();
        std::fs::write(pictures.join("20261215-100000.jpg"), b"jpg").unwrap();
        assert_eq!(send(client.get(format!("{base}/pictures/20261215-100000.jpg"))).await.0, 200);
        assert_eq!(send(client.get(format!("{base}/pictures/..%2Fdesk.json"))).await.0, 404);
        assert_eq!(send(client.delete(format!("{base}/pictures/20261215-100000.jpg"))).await.0, 200);
        assert!(!pictures.join("20261215-100000.jpg").exists());
    }
}
