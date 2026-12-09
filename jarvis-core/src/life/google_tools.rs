//! The tools for Google Calendar and Gmail.

use std::sync::Arc;

use chrono::{Duration, Local};
use serde_json::{json, Value};

use super::calendar::{describe, free_slots, parse_range, point, Calendar};
use super::inbox::Inbox;
use crate::google::GoogleError;
use crate::permissions::Risk;
use crate::tools::{arg_bool, arg_i64, arg_str, schema, Assessment, Registry, Tool};

fn text() -> Value {
    json!({"type": "string"})
}

fn failed(error: GoogleError) -> String {
    error.message
}

pub fn register_calendar(calendar: &Arc<Calendar>, registry: &mut Registry) {
    let cal = calendar.clone();
    registry.add(
        Tool::new("calendar_events",
            "The user's Google Calendar events. range: today, tomorrow, week, a date (2026-12-03), \
             Arabic words (غدًا), or 'START..END' in ISO. Titles and places of invitations are written by others.",
            schema(json!({"range": text()}), &[]), Risk::Read,
            move |a| {
                let cal = cal.clone();
                async move {
                    let range = match arg_str(&a, "range") { r if r.trim().is_empty() => "today".to_string(), r => r };
                    let (start, end) = parse_range(&range, Local::now().naive_local()).map_err(failed)?;
                    let events = cal.events(start, end, 100).await.map_err(failed)?;
                    Ok(format!("{} → {} ({})\n{}", start.format("%Y-%m-%d %a"), end.format("%Y-%m-%d %a"),
                        start.format("%:z"), describe(&events)))
                }
            })
            .tags(&["calendar"]).untrusted().private(),
    );
    let cal = calendar.clone();
    registry.add(
        Tool::new("calendar_free", "Free time on one day (08:00–22:00) of at least `minutes` (default 30).",
            schema(json!({"day": text(), "minutes": {"type": "integer"}}), &[]), Risk::Read,
            move |a| {
                let cal = cal.clone();
                async move {
                    let (start, end) = parse_range(&arg_str(&a, "day"), Local::now().naive_local()).map_err(failed)?;
                    let minutes = arg_i64(&a, "minutes", 30).clamp(15, 480);
                    let events = cal.events(start, start + Duration::days(1).min(end - start), 100).await.map_err(failed)?;
                    let slots = free_slots(&events, start.date_naive(), minutes);
                    let day = start.format("%Y-%m-%d");
                    if slots.is_empty() {
                        return Ok(format!("no free {minutes} minutes on {day} between 08:00 and 22:00"));
                    }
                    let lines: Vec<String> = slots.iter().map(|(a, b)| format!("- {}–{}", a.format("%H:%M"), b.format("%H:%M"))).collect();
                    Ok(format!("free on {day}:\n{}", lines.join("\n")))
                }
            })
            .tags(&["calendar"]).private(),
    );
    if !calendar.write {
        return;
    }
    let cal = calendar.clone();
    registry.add(
        Tool::new("calendar_add", "Add an event to the user's primary Google Calendar (asks first).",
            schema(json!({
                "title": text(), "start": {"type": "string", "description": "ISO time or words"}, "end": text(),
                "minutes": {"type": "integer", "description": "length when no end"}, "where": text(), "notes": text(),
            }), &["title", "start"]), Risk::Write,
            move |a| {
                let cal = cal.clone();
                async move {
                    let now = Local::now().naive_local();
                    let start = point(&arg_str(&a, "start"), now).map_err(failed)?;
                    let end = match arg_str(&a, "end") {
                        e if e.trim().is_empty() => start + Duration::minutes(arg_i64(&a, "minutes", 60)),
                        e => point(&e, now).map_err(failed)?,
                    };
                    let title = match arg_str(&a, "title").trim() { "" => "Event".to_string(), t => t.to_string() };
                    let made = cal.add(&title, start, end, &arg_str(&a, "where"), &arg_str(&a, "notes")).await.map_err(failed)?;
                    Ok(format!("added {} {}–{} (id {})", made.title, start.format("%Y-%m-%d %H:%M"), end.format("%H:%M"), made.id))
                }
            })
            .with_summary(|a| format!("add to calendar: {} at {}", arg_str(a, "title"), arg_str(a, "start")).chars().take(300).collect())
            .tags(&["calendar"]).private(),
    );
    let cal = calendar.clone();
    registry.add(
        Tool::new("calendar_change", "Move (start/end) or delete (delete=true) one event by its id.",
            schema(json!({"id": text(), "calendar": text(), "start": text(), "end": text(), "delete": {"type": "boolean"}}), &["id"]),
            Risk::Dangerous,
            move |a| {
                let cal = cal.clone();
                async move {
                    let id = arg_str(&a, "id").trim().to_string();
                    if id.is_empty() {
                        return Err("id is required (from calendar_events)".into());
                    }
                    let calendar = match arg_str(&a, "calendar").trim() { "" => "primary".to_string(), c => c.to_string() };
                    if arg_bool(&a, "delete", false) {
                        cal.delete(&id, &calendar).await.map_err(failed)?;
                        return Ok(format!("deleted event {id}"));
                    }
                    let now = Local::now().naive_local();
                    let start = point(&arg_str(&a, "start"), now).map_err(failed)?;
                    let end = match arg_str(&a, "end") {
                        e if e.trim().is_empty() => start + Duration::hours(1),
                        e => point(&e, now).map_err(failed)?,
                    };
                    cal.move_event(&id, start, end, &calendar).await.map_err(failed)?;
                    Ok(format!("moved event {id} to {}–{}", start.format("%Y-%m-%d %H:%M"), end.format("%H:%M")))
                }
            })
            .with_summary(|a| {
                let what = if arg_bool(a, "delete", false) { "delete".to_string() } else { format!("move to {}", arg_str(a, "start")) };
                format!("calendar event {}: {what}", arg_str(a, "id")).chars().take(300).collect()
            })
            .tags(&["calendar"]).private(),
    );
}

/// Mail goes to the active model: a read for a local one, asked about for a cloud one.
fn mail_risk(inbox: &Arc<Inbox>) -> impl Fn(&Value) -> Assessment + Send + Sync + 'static {
    let inbox = inbox.clone();
    move |_| {
        match inbox.privacy_note() {
            None => Assessment::of(Risk::Read),
            Some(reason) => Assessment { risk: Risk::Write, reason, blocked: false },
        }
    }
}

pub fn register_inbox(inbox: &Arc<Inbox>, registry: &mut Registry) {
    let days = schema(json!({"days": {"type": "integer"}}), &[]);
    let mail = inbox.clone();
    registry.add(
        Tool::new("inbox_check", "Read recent Gmail subjects and snippets.", days.clone(), Risk::Write,
            move |a| {
                let mail = mail.clone();
                async move {
                    let mails = mail.gmail.recent(arg_i64(&a, "days", 3), 20).await.map_err(failed)?;
                    let lines: Vec<String> = mails.iter().map(|m| format!("{} | {} | {} | {}", m.date, m.sender, m.subject, m.snippet)).collect();
                    Ok(if lines.is_empty() { "no new mail".into() } else { lines.join("\n") })
                }
            })
            .with_assess(mail_risk(inbox))
            .with_summary(|_| "قراءة عناوين البريد الأخير".into())
            .tags(&["inbox"]).untrusted().private(),
    );
    let mail = inbox.clone();
    registry.add(
        Tool::new("inbox_sort", "Find important mail and suggest tasks, reminders and notes from it.", days, Risk::Write,
            move |a| {
                let mail = mail.clone();
                async move {
                    let found = mail.sort(arg_i64(&a, "days", 3)).await.map_err(failed)?;
                    if found.is_empty() {
                        return Ok("nothing important in the inbox".into());
                    }
                    let lines: Vec<String> = found.iter()
                        .map(|p| format!("{}: {} {}", p.kind.as_str(), p.text, p.when).trim().to_string())
                        .collect();
                    Ok(format!("{}\nThe user accepts or dismisses each one on the mail card.", lines.join("\n")))
                }
            })
            .with_assess(mail_risk(inbox))
            .with_summary(|_| "تصنيف البريد المهم".into())
            .tags(&["inbox"]).untrusted().private(),
    );
}
