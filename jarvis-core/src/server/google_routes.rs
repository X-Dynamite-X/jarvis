//! Gmail (mail list, reader, sorting) and Google Calendar, in the Python server's shapes.

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::SecondsFormat;
use serde::Deserialize;
use serde_json::{json, Value};

use super::{error, AppState, Shared};
use crate::google::{GoogleError, GoogleService};
use crate::life::calendar::parse_range;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/inbox", get(inbox_status))
        .route("/api/inbox/mail", get(inbox_mail))
        .route("/api/inbox/mail/{id}", get(inbox_message))
        .route("/api/inbox/connect", post(inbox_connect))
        .route("/api/inbox/disconnect", post(inbox_disconnect))
        .route("/api/inbox/sort", post(inbox_sort))
        .route("/api/inbox/{id}/{action}", post(inbox_decide))
        .route("/api/calendar", get(calendar_status))
        .route("/api/calendar/events", get(calendar_events))
        .route("/api/calendar/connect", post(calendar_connect))
        .route("/api/calendar/disconnect", post(calendar_disconnect))
}

/// A Google failure as a response: 502 when Google itself failed, otherwise 409.
fn google_failure(err: GoogleError) -> Response {
    let status = if err.upstream { StatusCode::BAD_GATEWAY } else { StatusCode::CONFLICT };
    error(status, err.message)
}

fn short(err: GoogleError) -> Response {
    error(StatusCode::BAD_REQUEST, err.message.chars().take(300).collect::<String>())
}

async fn connect(service: &std::sync::Arc<GoogleService>) -> Response {
    match service.connect().await {
        Ok(url) => Json(json!({"url": url})).into_response(),
        Err(e) => short(e),
    }
}

async fn disconnect(service: &GoogleService) -> Response {
    match service.disconnect().await {
        Ok(()) => Json(json!({"ok": true})).into_response(),
        Err(e) => short(e),
    }
}

/// `{...status, extra...}`: the service's status object with more keys.
fn merged(mut status: Value, extra: Value) -> Value {
    if let (Some(into), Value::Object(more)) = (status.as_object_mut(), extra) {
        into.extend(more);
    }
    status
}

// ------------------------------------------------------------------------ Gmail

async fn inbox_status(State(s): Shared) -> Json<Value> {
    let inbox = &s.runtime.life.inbox;
    Json(merged(inbox.gmail.google.status().await, json!({"proposals": inbox.proposals()})))
}

#[derive(Deserialize)]
struct MailQuery {
    #[serde(default)]
    q: String,
    #[serde(default = "default_days")]
    days: i64,
    #[serde(default = "default_folder")]
    folder: String,
    #[serde(default = "default_limit")]
    limit: usize,
    #[serde(default)]
    page: String,
}

fn default_days() -> i64 {
    7
}

fn default_folder() -> String {
    "inbox".into()
}

fn default_limit() -> usize {
    25
}

/// The Gmail search a mail-list request stands for.
fn mail_search(request: &MailQuery) -> String {
    let mut query = match request.folder.as_str() {
        "all" => "in:anywhere",
        "unread" => "in:inbox is:unread",
        "important" => "is:important",
        "sent" => "in:sent",
        _ => "in:inbox",
    }
    .to_string();
    if request.days > 0 {
        query.push_str(&format!(" newer_than:{}d", request.days.min(3650)));
    }
    if !request.q.trim().is_empty() {
        query.push_str(&format!(" {}", request.q.trim()));
    }
    query
}

/// The mail Jarvis can read, as it reads it: sender, subject, date and snippet.
async fn inbox_mail(State(s): Shared, Query(request): Query<MailQuery>) -> Response {
    let query = mail_search(&request);
    match s.runtime.life.inbox.gmail.search(&query, request.limit, &request.page).await {
        Ok((mail, next)) => Json(json!({"mail": mail, "next": next, "query": query})).into_response(),
        Err(e) => google_failure(e),
    }
}

/// A whole message for you to read here. It is not given to any model.
async fn inbox_message(State(s): Shared, Path(id): Path<String>) -> Response {
    match s.runtime.life.inbox.gmail.message(&id).await {
        Ok(message) => Json(message).into_response(),
        Err(e) if e.message.contains("bad message id") => error(StatusCode::BAD_REQUEST, e.message),
        Err(e) => google_failure(e),
    }
}

async fn inbox_connect(State(s): Shared) -> Response {
    connect(&s.runtime.life.inbox.gmail.google).await
}

async fn inbox_disconnect(State(s): Shared) -> Response {
    disconnect(&s.runtime.life.inbox.gmail.google).await
}

#[derive(Deserialize)]
struct SortQuery {
    #[serde(default = "default_sort_days")]
    days: i64,
}

fn default_sort_days() -> i64 {
    3
}

async fn inbox_sort(State(s): Shared, Query(request): Query<SortQuery>) -> Response {
    let days = request.days.clamp(1, 30);
    let result = s.runtime.tools.execute("inbox_sort", json!({"days": days})).await;
    if !result.ok {
        return error(StatusCode::BAD_REQUEST, result.output);
    }
    let inbox = &s.runtime.life.inbox;
    Json(json!({"proposals": inbox.proposals(), "checked": inbox.last_checked(), "days": days})).into_response()
}

async fn inbox_decide(State(s): Shared, Path((id, action)): Path<(String, String)>) -> Response {
    let inbox = &s.runtime.life.inbox;
    match action.as_str() {
        "dismiss" => Json(json!({"ok": inbox.dismiss(&id)})).into_response(),
        "accept" => match inbox.accept(&id) {
            Ok(kind) => Json(json!({"ok": true, "kind": kind.as_str()})).into_response(),
            Err(e) => error(StatusCode::CONFLICT, e.message),
        },
        _ => error(StatusCode::NOT_FOUND, "unknown action"),
    }
}

// ------------------------------------------------------------------------ Calendar

const CALENDAR_OFF: &str = "Google Calendar is turned off ([calendar] enabled = false)";

async fn calendar_status(State(s): Shared) -> Json<Value> {
    let status = match &s.runtime.life.calendar {
        Some(calendar) => calendar.status().await,
        None => json!({"configured": false, "connected": false, "connecting": false, "error": ""}),
    };
    Json(merged(json!({"enabled": s.runtime.settings.calendar.enabled}), status))
}

#[derive(Deserialize)]
struct RangeQuery {
    #[serde(default = "default_range")]
    range: String,
}

fn default_range() -> String {
    "week".into()
}

async fn calendar_events(State(s): Shared, Query(request): Query<RangeQuery>) -> Response {
    let Some(calendar) = &s.runtime.life.calendar else {
        return error(StatusCode::CONFLICT, CALENDAR_OFF);
    };
    let text: String = request.range.chars().take(80).collect();
    let (start, end) = match parse_range(&text, chrono::Local::now().naive_local()) {
        Ok(range) => range,
        Err(e) => return google_failure(e),
    };
    match calendar.events(start, end, 100).await {
        Ok(events) => Json(json!({
            "start": start.to_rfc3339_opts(SecondsFormat::AutoSi, false),
            "end": end.to_rfc3339_opts(SecondsFormat::AutoSi, false),
            "events": events,
        }))
        .into_response(),
        Err(e) => google_failure(e),
    }
}

async fn calendar_connect(State(s): Shared) -> Response {
    match &s.runtime.life.calendar {
        Some(calendar) => connect(&calendar.google).await,
        None => error(StatusCode::BAD_REQUEST, CALENDAR_OFF),
    }
}

async fn calendar_disconnect(State(s): Shared) -> Response {
    match &s.runtime.life.calendar {
        Some(calendar) => disconnect(&calendar.google).await,
        None => error(StatusCode::BAD_REQUEST, CALENDAR_OFF),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn query(q: &str, days: i64, folder: &str) -> MailQuery {
        MailQuery { q: q.into(), days, folder: folder.into(), limit: 25, page: String::new() }
    }

    #[test]
    fn mail_searches_like_python() {
        assert_eq!(mail_search(&query("", 7, "inbox")), "in:inbox newer_than:7d");
        assert_eq!(mail_search(&query(" bills ", 0, "unread")), "in:inbox is:unread bills");
        assert_eq!(mail_search(&query("", 9999, "nope")), "in:inbox newer_than:3650d");
        assert_eq!(mail_search(&query("x", 1, "sent")), "in:sent newer_than:1d x");
    }
}
