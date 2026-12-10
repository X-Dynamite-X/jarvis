//! The installed apps and what each agent may do with them.

use std::collections::HashMap;
use std::sync::Arc;

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::json;

use super::{error, AppState, Shared};
use crate::permissions::{Ask, Risk};
use crate::tools::apps::{self, AppCatalog};

const NO_APP: &str = "لا يوجد تطبيق بهذا الاسم";

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/apps", get(list))
        .route("/api/apps/search", get(search))
        .route("/api/apps/rescan", post(rescan))
        .route("/api/apps/levels", post(set_levels))
        .route("/api/apps/{id}/aliases", post(set_aliases))
        .route("/api/apps/{id}/open", post(open))
}

fn catalog(s: &AppState) -> Result<Arc<AppCatalog>, Response> {
    s.runtime.tools.apps().ok_or_else(|| error(StatusCode::NOT_FOUND, "the tools are switched off"))
}

/// Reading the .desktop folders touches the disk: off the async threads.
async fn blocking<T: Send + 'static>(catalog: Arc<AppCatalog>, f: impl FnOnce(&AppCatalog) -> T + Send + 'static) -> T {
    let task = tokio::task::spawn_blocking(move || f(&catalog));
    task.await.expect("the app catalog task panicked")
}

async fn list(State(s): Shared) -> Response {
    match catalog(&s) {
        Ok(apps) => Json(blocking(apps, AppCatalog::overview).await).into_response(),
        Err(e) => e,
    }
}

async fn search(State(s): Shared, Query(q): Query<HashMap<String, String>>) -> Response {
    let apps = match catalog(&s) {
        Ok(apps) => apps,
        Err(e) => return e,
    };
    let query: String = q.get("q").map_or("", String::as_str).chars().take(80).collect();
    let found = blocking(apps, move |c| c.search(&query, 60)).await;
    let ids: Vec<String> = found.into_iter().filter(|(score, _)| *score >= 40.0).map(|(_, app)| app.id).collect();
    Json(json!({"ids": ids})).into_response()
}

async fn rescan(State(s): Shared) -> Response {
    match catalog(&s) {
        Ok(apps) => Json(blocking(apps, |c| {
            c.refresh(true);
            c.overview()
        }).await)
        .into_response(),
        Err(e) => e,
    }
}

#[derive(Deserialize)]
struct Levels {
    ids: Vec<String>,
    agent: String,
    level: String,
}

async fn set_levels(State(s): Shared, Json(req): Json<Levels>) -> Response {
    let apps = match catalog(&s) {
        Ok(apps) => apps,
        Err(e) => return e,
    };
    if !apps::AGENTS.contains(&req.agent.as_str()) || !["off", "ask", "open", "control"].contains(&req.level.as_str()) {
        return error(StatusCode::UNPROCESSABLE_ENTITY, "unknown agent or level");
    }
    let mut chosen = vec![];
    for id in &req.ids {
        if let Some(app) = apps.get(id).filter(|a| !chosen.iter().any(|c: &apps::App| c.id == a.id)) {
            chosen.push(app);
        }
    }
    if chosen.is_empty() {
        return error(StatusCode::NOT_FOUND, NO_APP);
    }
    if !apps::levels(&req.agent).contains(&req.level.as_str()) {
        return error(StatusCode::BAD_REQUEST, "هذا المستوى غير متاح لهذا الوكيل");
    }
    // Less for an agent never asks. More asks once, here: after it, no more questions.
    // Hermes is another agent: its every widening is asked about.
    let wider = req.level == "control" || (req.agent == "hermes" && req.level == "open");
    let plain_one = req.agent == "jarvis" && chosen.len() == 1 && chosen[0].kind == "app";
    if wider && !plain_one {
        let mut names = chosen.iter().take(12).map(|a| a.name.as_str()).collect::<Vec<_>>().join("، ");
        if chosen.len() > 12 {
            names.push_str(&format!(" و{} غيرها", chosen.len() - 12));
        }
        let what = if req.level == "control" { "يفتحها ويتحكم بها دون سؤالك" } else { "يطلب فتحها عند انتهاء مهامه" };
        let agent = format!("{}{}", req.agent[..1].to_uppercase(), &req.agent[1..]);
        let approved = s.runtime.tools.permissions.require_with(
            "app_permissions",
            &json!({"agent": req.agent, "level": req.level, "count": chosen.len()}),
            Risk::Dangerous,
            &format!("السماح لـ {agent} بأن {what}: {names}"),
            Ask { on_screen: true, ..Ask::default() },
        )
        .await;
        if !approved {
            return error(StatusCode::FORBIDDEN, "لم يُؤكَّد التغيير");
        }
    }
    let ids: Vec<String> = chosen.into_iter().map(|a| a.id).collect();
    let (agent, level) = (req.agent, req.level);
    let (done, mut overview) = blocking(apps, move |c| (c.set_level(&ids, &agent, &level), c.overview())).await;
    overview["changed"] = json!(done.len());
    Json(overview).into_response()
}

#[derive(Deserialize)]
struct Aliases {
    aliases: Vec<String>,
}

async fn set_aliases(State(s): Shared, Path(id): Path<String>, Json(req): Json<Aliases>) -> Response {
    let apps = match catalog(&s) {
        Ok(apps) => apps,
        Err(e) => return e,
    };
    match blocking(apps, move |c| c.set_aliases(&id, &req.aliases).map(|_| c.overview())).await {
        Some(overview) => Json(overview).into_response(),
        None => error(StatusCode::NOT_FOUND, NO_APP),
    }
}

async fn open(State(s): Shared, Path(id): Path<String>) -> Response {
    let apps = match catalog(&s) {
        Ok(apps) => apps,
        Err(e) => return e,
    };
    let Some(app) = apps.get(&id) else { return error(StatusCode::NOT_FOUND, NO_APP) };
    let result = apps::open_app(&apps, &app, false).await.unwrap_or_else(|e| format!("error: {e}"));
    Json(json!({"result": result})).into_response()
}

