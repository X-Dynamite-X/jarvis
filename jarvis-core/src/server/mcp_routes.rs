//! The MCP servers Jarvis uses (list, add, switch, remove, reconnect), and `/mcp`: Jarvis's
//! own MCP server over Streamable HTTP.
//!
//! `/mcp` takes, as `Authorization: Bearer …`, a client token (`jarvis mcp token add`) or
//! the dashboard's token; with no token at all it answers only while Jarvis listens on this
//! computer alone. It answers each request in its own response (no session, no stream).

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Map, Value};

use super::{error, same, AppState, Shared};
use crate::config::McpRisk;
use crate::mcp::clients::{depth_of, Caller, DEPTH_HEADER};
use crate::mcp::server::config_snippets;
use crate::mcp::user::PRESETS;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/mcp", get(status))
        .route("/api/mcp/reload", post(reload))
        .route("/api/mcp/presets", get(presets))
        .route("/api/mcp/servers", post(add))
        .route("/api/mcp/servers/{name}", delete(remove))
        .route("/api/mcp/servers/{name}/enabled", post(enable))
        .route("/mcp", post(serve).get(no_stream).delete(no_stream))
        .route("/mcp/", post(serve).get(no_stream).delete(no_stream))
}

fn servers(s: &AppState) -> Value {
    json!(s.runtime.mcp.status())
}

async fn status(State(s): Shared) -> Json<Value> {
    let mcp = &s.runtime.mcp;
    Json(json!({"enabled": mcp.enabled(), "servers": servers(&s), "snippets": config_snippets(&s.runtime.settings)}))
}

async fn reload(State(s): Shared) -> Json<Value> {
    s.runtime.mcp.reload().await;
    let tools: Vec<Value> = servers(&s).as_array().into_iter().flatten().flat_map(|v| v["tools"].as_array().cloned().unwrap_or_default()).collect();
    Json(json!({"ok": true, "tools": tools, "servers": servers(&s)}))
}

async fn presets(State(s): Shared) -> Json<Value> {
    let listed: Vec<Value> = PRESETS
        .iter()
        .map(|preset| {
            let names = |key: &str| preset[key].as_array().cloned().unwrap_or_default();
            let missing: Vec<Value> = names("needs").into_iter().filter(|n| crate::tools::exec::which(n.as_str().unwrap_or("")).is_none()).collect();
            let unset: Vec<Value> = names("env").into_iter().filter(|n| std::env::var(n.as_str().unwrap_or("")).is_err()).collect();
            let mut out = preset.clone();
            out["missing"] = json!(missing);
            out["unset"] = json!(unset);
            out
        })
        .collect();
    Json(json!({"presets": listed, "file": s.runtime.mcp.user.path}))
}

#[derive(Deserialize)]
struct AddRequest {
    #[serde(default)]
    name: String,
    #[serde(default)]
    preset: String,
    #[serde(default)]
    values: Map<String, Value>,
    risk: Option<McpRisk>,
    #[serde(default)]
    json_text: String,
}

async fn add(State(s): Shared, Json(request): Json<AddRequest>) -> Response {
    if request.json_text.len() > 50_000 {
        return error(StatusCode::BAD_REQUEST, "the pasted text is too long");
    }
    let mcp = &s.runtime.mcp;
    let mut added = match mcp.add(request.name.trim(), &request.preset, &request.values, &request.json_text) {
        Ok(added) => added,
        Err(e) => return error(StatusCode::BAD_REQUEST, e),
    };
    if let Some(risk) = request.risk {
        added.values_mut().for_each(|server| server.risk = risk);
        if let Err(e) = mcp.user.put(added.clone(), &mcp.reserved()) {
            return error(StatusCode::BAD_REQUEST, e);
        }
    }
    mcp.reload().await;
    Json(json!({"ok": true, "added": added.keys().collect::<Vec<_>>(), "servers": servers(&s)})).into_response()
}

/// The refusal when a change to `mcp.json` did not happen.
fn refused(done: Result<bool, String>) -> Option<Response> {
    match done {
        Ok(true) => None,
        Ok(false) => Some(error(StatusCode::NOT_FOUND, "not a server added here")),
        Err(e) => Some(error(StatusCode::INTERNAL_SERVER_ERROR, e)),
    }
}

#[derive(Deserialize)]
struct EnabledRequest {
    enabled: bool,
}

async fn enable(State(s): Shared, Path(name): Path<String>, Json(request): Json<EnabledRequest>) -> Response {
    if let Some(refusal) = refused(s.runtime.mcp.user.set_enabled(&name, request.enabled)) {
        return refusal;
    }
    s.runtime.mcp.reload().await;
    Json(json!({"ok": true, "servers": servers(&s)})).into_response()
}

async fn remove(State(s): Shared, Path(name): Path<String>) -> Response {
    if let Some(refusal) = refused(s.runtime.mcp.user.remove(&name)) {
        return refusal;
    }
    s.runtime.mcp.reload().await;
    Json(json!({"ok": true, "servers": servers(&s)})).into_response()
}

/// Who this request comes from, or the refusal.
fn caller(s: &AppState, headers: &HeaderMap) -> Result<Caller, Response> {
    // A page of another site must not drive Jarvis through your browser.
    if let Some(origin) = headers.get(header::ORIGIN).and_then(|o| o.to_str().ok()) {
        let host = origin.split("://").nth(1).unwrap_or("").split(':').next().unwrap_or("");
        if !s.allowed_hosts.iter().any(|h| h == host) {
            return Err(error(StatusCode::FORBIDDEN, "cross-site request refused"));
        }
    }
    let token = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split_once(' ').filter(|(kind, _)| kind.eq_ignore_ascii_case("bearer")))
        .map(|(_, token)| token.trim())
        .unwrap_or_default();
    let depth = depth_of(headers.get(DEPTH_HEADER).and_then(|v| v.to_str().ok()));
    let defaults = &s.runtime.settings.mcp.default_scopes;
    if token.is_empty() && !s.local {
        return Err(error(StatusCode::UNAUTHORIZED, "Jarvis is reachable from other devices: give a token"));
    }
    if !token.is_empty() && same(token, &s.token) {
        return Caller::from_token(&s.runtime.mcp_server.clients, "", defaults, depth).map_err(|e| error(StatusCode::UNAUTHORIZED, e));
    }
    Caller::from_token(&s.runtime.mcp_server.clients, token, defaults, depth).map_err(|e| error(StatusCode::UNAUTHORIZED, e))
}

async fn serve(State(s): Shared, headers: HeaderMap, body: Bytes) -> Response {
    let caller = match caller(&s, &headers) {
        Ok(caller) => caller,
        Err(refused) => return refused,
    };
    let Ok(message) = serde_json::from_slice::<Value>(&body) else {
        let parse_error = json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32700, "message": "parse error"}});
        return (StatusCode::BAD_REQUEST, Json(parse_error)).into_response();
    };
    match s.runtime.mcp_server.handle(&s.runtime, &caller, message).await {
        Some(answer) => Json(answer).into_response(),
        None => StatusCode::ACCEPTED.into_response(), // notifications: nothing to answer
    }
}

/// No server-sent stream here: every answer comes in the response to its request.
async fn no_stream() -> Response {
    (StatusCode::METHOD_NOT_ALLOWED, [(header::ALLOW, "POST")]).into_response()
}

#[cfg(test)]
mod tests {
    use crate::config::{McpServerConfig, McpTransport, Settings};
    use crate::mcp::link::Session;
    use crate::runtime::Runtime;
    use serde_json::json;

    #[tokio::test]
    async fn agents_reach_jarvis_with_their_own_scopes() {
        let dir = tempfile::tempdir().unwrap();
        let mut settings = Settings::default();
        settings.app.data_dir = dir.path().to_string_lossy().to_string();
        settings.memory.enabled = false;
        let runtime = Runtime::new(settings).await.unwrap();
        let (address, _, _task) = super::super::serve(runtime.clone(), "127.0.0.1", 0, Some("dash".into())).await.unwrap();
        let url = format!("http://{address}/mcp");
        let with = |token: &str| McpServerConfig {
            transport: McpTransport::Http,
            url: url.clone(),
            headers: [("Authorization".to_string(), format!("Bearer {token}"))].into(),
            ..Default::default()
        };

        // With the dashboard's token (or none, on this computer): the default scopes.
        let owner = Session::connect(&with("dash")).await.unwrap();
        assert_eq!(owner.list_tools().await.unwrap().len(), crate::mcp::server::tools().len());
        let memory = owner.call_tool("jarvis_memory_search", json!({"query": "x"})).await;
        assert_eq!(memory.unwrap_err(), "error: memory is disabled");
        let local = McpServerConfig { headers: Default::default(), ..with("") };
        assert!(Session::connect(&local).await.is_ok());

        // A client token: only its scopes.
        let token = runtime.mcp_server.clients.add("notifier", &["models".into()]).unwrap();
        let agent = Session::connect(&with(&token)).await.unwrap();
        let refused = agent.call_tool("jarvis_memory_search", json!({"query": "x"})).await.unwrap_err();
        assert_eq!(refused, "error: the MCP client 'notifier' has no 'memory:read' scope");
        assert!(Session::connect(&with("jmcp_revoked")).await.err().unwrap().contains("401"));

        // A web page in your browser cannot call it.
        let page = reqwest::Client::new()
            .post(&url)
            .header("Origin", "https://evil.example")
            .json(&json!({"jsonrpc": "2.0", "id": 1, "method": "ping"}))
            .send()
            .await
            .unwrap();
        assert_eq!(page.status(), 403);
    }
}
