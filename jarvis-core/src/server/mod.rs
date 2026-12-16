//! The dashboard API: the same routes, JSON shapes and WebSocket events as Jarvis's
//! Python server, so the existing dashboard (in `ui/`, built into the program) works
//! unchanged inside the desktop window or a browser.
//!
//! Every `/api` and `/ws` request needs the session token (header, `?token=` or cookie);
//! the page carries it. A request by an unknown Host name is refused (DNS rebinding).
//! Routes of later phases answer 501 with a short reason, which the dashboard shows.

mod agent_routes;
mod app_routes;
mod hermes_routes;
mod mcp_routes;
mod skill_routes;
mod studio_routes;
mod games_routes;
mod twring_routes;
mod day_routes;
mod desk_routes;
mod desktop_routes;
mod google_routes;
mod life_routes;
mod routes;
mod voice_routes;

use std::net::SocketAddr;
use std::sync::Arc;

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::Router;
use include_dir::{include_dir, Dir};
use serde_json::json;

use crate::runtime::Runtime;

pub static UI: Dir<'_> = include_dir!("$CARGO_MANIFEST_DIR/../ui");

#[derive(Clone)]
pub struct AppState {
    pub runtime: Arc<Runtime>,
    pub token: String,
    /// Keys for your phone or tablet (`jarvis device add`), accepted like the token.
    pub devices: Arc<crate::devices::DeviceKeys>,
    pub allowed_hosts: Vec<String>,
    /// Listening on this computer only (a loopback address).
    pub local: bool,
}

pub type Shared = State<AppState>;

pub fn error(status: StatusCode, detail: impl Into<String>) -> Response {
    (status, axum::Json(json!({"detail": detail.into()}))).into_response()
}

fn presented_token(headers: &HeaderMap, query: Option<&str>) -> String {
    if let Some(value) = headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()) {
        if let Some(token) = value.strip_prefix("Bearer ") {
            return token.trim().to_string();
        }
    }
    if let Some(value) = headers.get("x-jarvis-token").and_then(|v| v.to_str().ok()) {
        return value.trim().to_string();
    }
    if let Some(query) = query {
        for pair in query.split('&') {
            if let Some(value) = pair.strip_prefix("token=") {
                return percent_decode(value);
            }
        }
    }
    if let Some(cookies) = headers.get(header::COOKIE).and_then(|v| v.to_str().ok()) {
        for cookie in cookies.split(';') {
            if let Some(value) = cookie.trim().strip_prefix("jarvis_token=") {
                return percent_decode(value);
            }
        }
    }
    String::new()
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(b) = u8::from_str_radix(&text[i + 1..i + 3], 16) {
                out.push(b);
                i += 3;
                continue;
            }
        }
        out.push(if bytes[i] == b'+' { b' ' } else { bytes[i] });
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

/// Constant-time comparison: the time taken never tells how much of a guess was right.
pub(crate) fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

async fn guard(State(state): Shared, request: Request, next: Next) -> Response {
    let host = request
        .headers()
        .get(header::HOST)
        .and_then(|h| h.to_str().ok())
        .unwrap_or("")
        .rsplit_once(':')
        .map(|(h, _)| h.to_string())
        .unwrap_or_default();
    let host = host.trim_start_matches('[').trim_end_matches(']').to_string();
    if !state.allowed_hosts.contains(&host) {
        return error(StatusCode::BAD_REQUEST, "unknown host name");
    }
    let path = request.uri().path().to_string();
    // `/ask` carries the token in its page, so it needs the token too (`/ask?token=…`).
    let protected = path.starts_with("/api/") || path == "/ws" || path.starts_with("/ws/") || path == "/ask";
    if protected {
        let presented = presented_token(request.headers(), request.uri().query());
        if !same(&presented, &state.token) && state.devices.check(&presented).is_none() {
            return error(StatusCode::UNAUTHORIZED, "missing or wrong token");
        }
        // A page of another site must not drive the API through your browser.
        if let Some(origin) = request.headers().get(header::ORIGIN).and_then(|o| o.to_str().ok()) {
            let origin_host = origin.split("://").nth(1).unwrap_or("").split(':').next().unwrap_or("");
            if origin != "null" && !origin.starts_with("tauri://") && !state.allowed_hosts.iter().any(|h| h == origin_host) {
                return error(StatusCode::FORBIDDEN, "cross-site request refused");
            }
        }
    }
    next.run(request).await
}

async fn static_file(axum::extract::Path(path): axum::extract::Path<String>) -> Response {
    let Some(file) = UI.get_file(&path) else {
        return error(StatusCode::NOT_FOUND, "not found");
    };
    let mime = match path.rsplit('.').next().unwrap_or("") {
        "js" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "html" => "text/html; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "json" => "application/json",
        _ => "application/octet-stream",
    };
    Response::builder()
        .header(header::CONTENT_TYPE, mime)
        .header(header::CACHE_CONTROL, "no-cache")
        .body(Body::from(file.contents()))
        .unwrap()
}

async fn index(State(state): Shared) -> Response {
    let page = UI.get_file("index.html").and_then(|f| f.contents_utf8()).unwrap_or("");
    let version = env!("CARGO_PKG_VERSION");
    let mut page = page.replace("__JARVIS_TOKEN__", &html_escape::encode_double_quoted_attribute(&state.token));
    for asset in ["styles.css", "i18n.js", "ui.js", "views.js", "voice-model.js", "sections.js",
                  "extras.js", "skills.js", "calendar.js", "research.js", "desk.js", "studio.js", "studio_video.js", "studio_sound.js", "studio_director.js", "games.js", "voice-web.js", "app.js"] {
        page = page.replace(&format!("/static/{asset}\""), &format!("/static/{asset}?v={version}\""));
    }
    let cookie = format!("jarvis_token={}; SameSite=Strict; Path=/; HttpOnly", state.token);
    Response::builder()
        .header(header::CONTENT_TYPE, "text/html; charset=utf-8")
        .header(header::CACHE_CONTROL, "no-store")
        .header(header::SET_COOKIE, cookie)
        .body(Body::from(page))
        .unwrap()
}

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/", axum::routing::get(index))
        .route("/static/{*path}", axum::routing::get(static_file))
        .merge(routes::api())
        .merge(voice_routes::routes())
        .merge(life_routes::routes())
        .merge(desktop_routes::routes())
        .merge(google_routes::routes())
        .merge(day_routes::routes())
        .merge(desk_routes::routes())
        .merge(studio_routes::routes())
        .merge(games_routes::routes())
        .merge(agent_routes::routes())
        .merge(hermes_routes::routes())
        .merge(skill_routes::routes())
        .merge(mcp_routes::routes())
        .merge(app_routes::routes())
        .merge(twring_routes::routes())
        .fallback(|| async { error(StatusCode::NOT_IMPLEMENTED, "Jarvis: this part of Jarvis comes in a later phase") })
        .layer(middleware::from_fn_with_state(state.clone(), guard))
        .with_state(state)
}

pub fn new_token() -> String {
    use rand::Rng;
    let bytes: [u8; 24] = rand::rng().random();
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Bind and serve; returns the bound address (port 0 = any free port) and the task.
/// Where the running server says how to reach it (for scripts/twring_turn.py).
pub const SERVER_FILE: &str = "server.json";

/// `<data>/server.json`: the address and token of this server, readable by you only. The
/// desktop app takes a new port and token each run, so a script cannot guess them.
fn write_address(data: &std::path::Path, addr: SocketAddr, token: &str) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::create_dir_all(data)?;
    let part = data.join(format!("{SERVER_FILE}.part"));
    let _ = std::fs::remove_file(&part);
    let mut file = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&part)?;
    file.write_all(json!({"url": format!("http://{addr}"), "token": token, "pid": std::process::id()}).to_string().as_bytes())?;
    std::fs::rename(&part, data.join(SERVER_FILE))
}

/// Another Jarvis that is running now, as its `server.json` says.
#[derive(Debug, Clone, PartialEq)]
pub struct Running {
    pub url: String,
    pub token: String,
    pub pid: u32,
}

impl Running {
    /// The dashboard, signed in.
    pub fn page(&self) -> String {
        format!("{}/?token={}", self.url, self.token)
    }
}

/// The Jarvis whose `server.json` is in `data`, if that process still runs (and is not
/// this one). A file left by a Jarvis that crashed, or whose number now belongs to another
/// program, does not count.
pub fn running(data: &std::path::Path) -> Option<Running> {
    let text = std::fs::read_to_string(data.join(SERVER_FILE)).ok()?;
    let info: serde_json::Value = serde_json::from_str(&text).ok()?;
    let pid = u32::try_from(info.get("pid")?.as_u64()?).ok()?;
    if pid == std::process::id() {
        return None;
    }
    let name = std::fs::read_to_string(format!("/proc/{pid}/comm")).ok()?;
    if !name.trim().starts_with("jarvis") {
        return None;
    }
    Some(Running {
        url: info.get("url")?.as_str()?.to_string(),
        token: info.get("token")?.as_str()?.to_string(),
        pid,
    })
}

pub async fn serve(
    runtime: Arc<Runtime>,
    host: &str,
    port: u16,
    token: Option<String>,
) -> anyhow::Result<(SocketAddr, String, tokio::task::JoinHandle<()>)> {
    let configured = runtime.settings.server.auth_token.trim().to_string();
    let token = token
        .or_else(|| std::env::var("JARVIS_RS_SERVER_TOKEN").ok().filter(|t| !t.trim().is_empty()))
        .or_else(|| (!configured.is_empty()).then_some(configured))
        .unwrap_or_else(new_token);
    let listener = tokio::net::TcpListener::bind((host, port)).await?;
    let addr = listener.local_addr()?;
    let mut allowed_hosts: Vec<String> = vec!["127.0.0.1".into(), "localhost".into(), "::1".into(), host.to_string()];
    allowed_hosts.extend(runtime.settings.server.allowed_hosts.iter().cloned());
    crate::tools::web::FORBIDDEN_PORTS.write().unwrap().push(addr.port());
    if let Err(e) = write_address(&runtime.settings.app.data_path(), addr, &token) {
        tracing::warn!("writing {SERVER_FILE}: {e}");
    }
    runtime.start_services();
    crate::point::start(runtime.clone());
    let devices = Arc::new(crate::devices::DeviceKeys::new(&runtime.settings.app.data_path()));
    let state = AppState { runtime, token: token.clone(), devices, allowed_hosts, local: addr.ip().is_loopback() };
    let app = router(state);
    let task = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    Ok((addr, token, task))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Settings;

    #[test]
    fn running_ignores_this_process_and_missing_files() {
        let folder = tempfile::tempdir().unwrap();
        assert_eq!(running(folder.path()), None);
        let addr: SocketAddr = "127.0.0.1:9".parse().unwrap();
        write_address(folder.path(), addr, "t").unwrap();
        assert_eq!(running(folder.path()), None, "its own server.json");
        let other = json!({"url": "http://127.0.0.1:9", "token": "t", "pid": 1}).to_string();
        std::fs::write(folder.path().join(SERVER_FILE), other).unwrap();
        assert_eq!(running(folder.path()), None, "pid 1 is not a Jarvis");
    }

    #[tokio::test]
    async fn a_device_key_opens_the_api_until_it_is_removed() {
        let folder = tempfile::tempdir().unwrap();
        let mut settings = Settings::default();
        settings.app.data_dir = folder.path().to_string_lossy().to_string();
        settings.memory.enabled = false;
        let runtime = Runtime::new(settings).await.unwrap();
        let devices = Arc::new(crate::devices::DeviceKeys::new(folder.path()));
        let key = devices.add("phone").unwrap();
        let state = AppState {
            runtime,
            token: "main-token".into(),
            devices: devices.clone(),
            allowed_hosts: vec!["127.0.0.1".into()],
            local: true,
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/api/health", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, router(state)).await });
        let client = reqwest::Client::new();
        let status = |token: String| {
            let request = client.get(&url).bearer_auth(token);
            async move { request.send().await.unwrap().status().as_u16() }
        };
        assert_ne!(status("main-token".into()).await, 401);
        assert_ne!(status(key.clone()).await, 401);
        assert_eq!(status("jd_guess".into()).await, 401);
        devices.remove("phone").unwrap();
        assert_eq!(status(key).await, 401);
    }
}
