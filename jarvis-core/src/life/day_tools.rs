//! The morning digest's sources and tool, and the proactive-offer tools.

use std::sync::Arc;

use chrono::Local;
use serde_json::json;

use super::calendar::{parse_range, Calendar};
use super::digest::{Digest, Source};
use super::inbox::Inbox;
use super::proactive::{active_window, Proactive, INTERVALS};
use super::reminders::Reminders;
use super::tasks::Tasks;
use crate::permissions::Risk;
use crate::tools::{arg_bool, arg_str, schema, Registry, Tool};

/// A source from an async function of something shared.
fn source<T, F, Fut>(shared: Arc<T>, read: F) -> Source
where
    T: Send + Sync + 'static,
    F: Fn(Arc<T>) -> Fut + Send + Sync + Copy + 'static,
    Fut: std::future::Future<Output = Option<String>> + Send + 'static,
{
    Arc::new(move || Box::pin(read(shared.clone())))
}

fn lines(items: Vec<String>) -> Option<String> {
    (!items.is_empty()).then(|| items.join("\n"))
}

/// What the briefing reads: calendar and mail only once connected.
pub fn digest_sources(
    calendar: Option<Arc<Calendar>>,
    reminders: Arc<Reminders>,
    tasks: Arc<Tasks>,
    inbox: Arc<Inbox>,
    city: &str,
) -> Vec<(&'static str, Source)> {
    let mut sources = vec![];
    if let Some(calendar) = calendar {
        sources.push(("calendar", source(calendar, |cal| async move {
            if cal.google.status().await["connected"] != true {
                return None;
            }
            let (start, end) = parse_range("today", Local::now().naive_local()).ok()?;
            let events = cal.events(start, end, 12).await.ok()?;
            lines(events.iter().map(|e| {
                let at = if e.all_day { "all day".to_string() } else { e.start.chars().skip(11).take(5).collect() };
                let place = if e.place.is_empty() { String::new() } else { format!(" @ {}", e.place) };
                format!("- {at} {}{place}", e.title)
            }).collect())
        })));
    }
    sources.push(("reminders", source(reminders, |reminders| async move {
        let today = Local::now().format("%Y-%m-%d").to_string();
        lines(reminders.list(false).iter().filter(|r| r.due.starts_with(&today))
            .map(|r| format!("- {} {}", r.due.chars().skip(11).take(5).collect::<String>(), r.text)).collect())
    })));
    sources.push(("tasks", source(tasks, |tasks| async move {
        lines(tasks.list(false).iter().take(8)
            .map(|t| format!("- {}{}", t.text, if t.due.is_empty() { String::new() } else { format!(" (due {})", t.due) })).collect())
    })));
    sources.push(("mail", source(inbox, |inbox| async move {
        if inbox.gmail.google.status().await["connected"] != true {
            return None;
        }
        let mails = inbox.gmail.recent(1, 8).await.ok()?;
        lines(mails.iter().map(|m| format!("- {}: {}", m.sender, m.subject)).collect())
    })));
    if !city.trim().is_empty() {
        let city = Arc::new(city.trim().to_string());
        sources.push(("weather", source(city, |city| async move {
            crate::tools::web::get_weather(json!({"city": *city})).await.ok()
        })));
    }
    sources
}

pub fn register_digest(digest: &Arc<Digest>, registry: &mut Registry) {
    let digest = digest.clone();
    registry.add(
        Tool::new("morning_digest",
            "Today's briefing: reminders, open tasks, new mail, weather and calendar (الموجز الصباحي). \
             refresh=true builds it again now.",
            schema(json!({"refresh": {"type": "boolean"}}), &[]), Risk::Read,
            move |a| {
                let digest = digest.clone();
                async move {
                    let today = match digest.today() {
                        Some(today) if !arg_bool(&a, "refresh", false) => today,
                        _ => digest.build().await.map_err(|e| e.to_string())?,
                    };
                    Ok(if today.written.is_empty() { "nothing to report today".into() } else { today.written })
                }
            })
            .tags(&["utility"]).private(),
    );
}

pub fn register_proactive(proactive: &Arc<Proactive>, registry: &mut Registry) {
    let offers = proactive.clone();
    registry.add(
        Tool::new("set_proactive", "Turn proactive offers on/off, set how often, or toggle gaming mode.",
            schema(json!({"on": {"type": "boolean"}, "interval": {"type": "integer", "enum": INTERVALS}, "gaming": {"type": "boolean"}}), &[]),
            Risk::Safe,
            move |a| {
                let offers = offers.clone();
                async move {
                    let state = offers.configure(a["on"].as_bool(), a["interval"].as_u64(), a["gaming"].as_bool())?;
                    let gaming = if state["gaming"] == true { ", gaming mode on" } else { "" };
                    Ok(format!("offers {}, every {}s{gaming}", if state["enabled"] == true { "on" } else { "off" }, state["interval"]))
                }
            })
            .tags(&["proactive"]),
    );
    let focus = proactive.clone();
    registry.add(
        Tool::new("focus_mode",
            "Focus mode: hold desktop notifications and Jarvis's offers for some minutes, or end it now.",
            schema(json!({"on": {"type": "boolean", "default": true}, "minutes": {"type": "integer", "default": 50}}), &[]),
            Risk::Safe,
            move |a| {
                let focus = focus.clone();
                async move {
                    let on = a["on"].as_bool().unwrap_or(true);
                    let minutes = a["minutes"].as_u64().unwrap_or(50).clamp(1, 480);
                    let desktop = focus.focus(on, minutes).await;
                    Ok(if on { format!("focus mode on for {minutes} minutes; {desktop}") } else { format!("focus mode off; {desktop}") })
                }
            })
            .with_summary(|a| if a["on"].as_bool() == Some(false) { "إنهاء وضع التركيز".into() } else { "تشغيل وضع التركيز".into() })
            .tags(&["proactive"]),
    );
    registry.add(
        Tool::new("game_wiki", "Answer a question about the game being played from its wiki.",
            schema(json!({"question": {"type": "string"}, "game": {"type": "string"}}), &["question"]), Risk::Read,
            |a| async move {
                let mut game = arg_str(&a, "game").trim().to_string();
                if game.is_empty() {
                    game = active_window().await.title.chars().take(60).collect();
                }
                let query = format!("{game} wiki {} (site:fandom.com OR site:wiki.gg)", arg_str(&a, "question").trim());
                crate::tools::web::web_search(json!({"query": query})).await
            })
            .tags(&["proactive"]).untrusted(),
    );
}
