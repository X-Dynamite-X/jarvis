//! Google Calendar: what is on, when you are free, and (only if you allow it) changes.
//!
//! Same sign-in as Gmail but its own scope and keyring entry. Reading is the default
//! (`calendar.readonly`); `[calendar] write = true` asks Google for `calendar.events` at
//! the next connect, which adds creating and changing events.
//!
//! Titles, places and notes of invitations were written by other people: they reach the
//! model as quoted data, never as instructions.

use std::sync::Arc;

use chrono::{DateTime, Duration, Local, NaiveDate, NaiveDateTime, NaiveTime, TimeZone};
use reqwest::Method;
use serde::Serialize;
use serde_json::{json, Value};

use super::when::parse_when;
use crate::google::{one_line, GoogleError, GoogleService, Spec};

const READ_SCOPE: &str = "https://www.googleapis.com/auth/calendar.readonly";
const WRITE_SCOPE: &str = "https://www.googleapis.com/auth/calendar.events";
const MAX_DAYS: i64 = 31;
/// "Free time" is looked for between these hours.
const DAY_START: u32 = 8;
const DAY_END: u32 = 22;

pub type Moment = DateTime<Local>;

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Event {
    pub id: String,
    pub calendar: String,
    pub title: String,
    /// RFC 3339; an all-day event's is a date.
    pub start: String,
    pub end: String,
    pub all_day: bool,
    #[serde(rename = "where")]
    pub place: String,
    pub organizer: String,
    pub link: String,
}

pub struct Calendar {
    pub google: Arc<GoogleService>,
    pub write: bool,
}

/// A path segment for Google's API.
fn segment(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

impl Calendar {
    pub fn new(write: bool) -> Self {
        let scope = if write { WRITE_SCOPE } else { READ_SCOPE };
        let spec = Spec {
            label: "Google Calendar",
            api: "https://www.googleapis.com/calendar/v3",
            scope,
            keyring: "jarvis-calendar",
        };
        Self { google: GoogleService::new(spec), write }
    }

    pub async fn status(&self) -> Value {
        let mut status = self.google.status().await;
        status["write"] = json!(self.write);
        status
    }

    /// The calendars shown in Google Calendar: (id, name).
    async fn calendars(&self) -> Result<Vec<(String, String)>, GoogleError> {
        let data = self.google.get("/users/me/calendarList", &[("minAccessRole", "reader".into())]).await?;
        Ok(data["items"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|c| c["selected"].as_bool().unwrap_or(true) && !c["hidden"].as_bool().unwrap_or(false))
            .filter_map(|c| {
                let id = c["id"].as_str()?.to_string();
                let name = c["summaryOverride"].as_str().or(c["summary"].as_str()).unwrap_or(&id).to_string();
                Some((id, name))
            })
            .collect())
    }

    pub async fn events(&self, start: Moment, end: Moment, limit: usize) -> Result<Vec<Event>, GoogleError> {
        if end <= start {
            return Err(GoogleError::new("the end is before the start"));
        }
        if end - start > Duration::days(MAX_DAYS) {
            return Err(GoogleError::new(format!("at most {MAX_DAYS} days at a time")));
        }
        let mut found = vec![];
        for (calendar, _) in self.calendars().await? {
            let query = [
                ("timeMin", start.to_rfc3339()),
                ("timeMax", end.to_rfc3339()),
                ("singleEvents", "true".into()),
                ("orderBy", "startTime".into()),
                ("maxResults", limit.min(250).to_string()),
            ];
            let data = self.google.get(&format!("/calendars/{}/events", segment(&calendar)), &query).await?;
            found.extend(data["items"].as_array().into_iter().flatten().filter_map(|item| read_event(item, &calendar)));
        }
        found.sort_by_key(|e| event_time(&e.start));
        found.truncate(limit);
        Ok(found)
    }

    fn need_write(&self) -> Result<(), GoogleError> {
        if self.write {
            Ok(())
        } else {
            Err(GoogleError::new("calendar changes are off: set [calendar] write = true, reconnect"))
        }
    }

    pub async fn add(&self, title: &str, start: Moment, end: Moment, place: &str, notes: &str) -> Result<Event, GoogleError> {
        self.need_write()?;
        if end <= start {
            return Err(GoogleError::new("the end is before the start"));
        }
        let cut = |text: &str, n: usize| text.chars().take(n).collect::<String>();
        let body = json!({
            "summary": cut(title, 300), "location": cut(place, 300), "description": cut(notes, 4000),
            "start": {"dateTime": start.to_rfc3339()}, "end": {"dateTime": end.to_rfc3339()},
        });
        let made = self.google.send(Method::POST, "/calendars/primary/events", Some(body)).await?;
        Ok(Event {
            id: made["id"].as_str().unwrap_or("").into(),
            calendar: "primary".into(),
            title: title.into(),
            start: start.to_rfc3339(),
            end: end.to_rfc3339(),
            all_day: false,
            place: place.into(),
            organizer: String::new(),
            link: made["htmlLink"].as_str().unwrap_or("").into(),
        })
    }

    pub async fn move_event(&self, id: &str, start: Moment, end: Moment, calendar: &str) -> Result<(), GoogleError> {
        self.need_write()?;
        let body = json!({"start": {"dateTime": start.to_rfc3339()}, "end": {"dateTime": end.to_rfc3339()}});
        let path = format!("/calendars/{}/events/{}", segment(calendar), segment(id));
        self.google.send(Method::PATCH, &path, Some(body)).await.map(drop)
    }

    pub async fn delete(&self, id: &str, calendar: &str) -> Result<(), GoogleError> {
        self.need_write()?;
        let path = format!("/calendars/{}/events/{}", segment(calendar), segment(id));
        self.google.send(Method::DELETE, &path, None).await.map(drop)
    }
}

fn read_event(item: &Value, calendar: &str) -> Option<Event> {
    if item["status"] == "cancelled" {
        return None;
    }
    let time = |side: &Value| side["dateTime"].as_str().or(side["date"].as_str()).unwrap_or("").to_string();
    let text = |value: &Value, limit| one_line(value.as_str().unwrap_or(""), limit);
    Some(Event {
        id: item["id"].as_str().unwrap_or("").into(),
        calendar: calendar.into(),
        title: one_line(item["summary"].as_str().filter(|t| !t.is_empty()).unwrap_or("(no title)"), 200),
        start: time(&item["start"]),
        end: time(&item["end"]),
        all_day: item["start"]["date"].is_string() && !item["start"]["dateTime"].is_string(),
        place: text(&item["location"], 200),
        organizer: text(&item["organizer"]["email"], 120),
        link: item["htmlLink"].as_str().unwrap_or("").into(),
    })
}

fn local(moment: NaiveDateTime) -> Moment {
    Local.from_local_datetime(&moment).earliest().unwrap_or_else(|| Local.from_utc_datetime(&moment))
}

fn midnight(day: NaiveDate) -> Moment {
    local(day.and_time(NaiveTime::MIN))
}

/// An event time (all-day events start at local midnight).
pub fn event_time(value: &str) -> Moment {
    if let Ok(day) = NaiveDate::parse_from_str(value, "%Y-%m-%d") {
        return midnight(day);
    }
    DateTime::parse_from_rfc3339(value)
        .map(|m| m.with_timezone(&Local))
        .or_else(|_| NaiveDateTime::parse_from_str(value, "%Y-%m-%dT%H:%M:%S").map(local))
        .unwrap_or_else(|_| midnight(NaiveDate::MIN))
}

/// Gaps of at least `minutes` between 08:00 and 22:00 on `day`.
pub fn free_slots(events: &[Event], day: NaiveDate, minutes: i64) -> Vec<(Moment, Moment)> {
    let at = |hour| local(day.and_hms_opt(hour, 0, 0).unwrap_or_default());
    let (begin, finish) = (at(DAY_START), at(DAY_END));
    let mut busy: Vec<(Moment, Moment)> = events
        .iter()
        .map(|e| (event_time(&e.start), event_time(&e.end)))
        .filter(|(start, end)| *end > begin && *start < finish)
        .map(|(start, end)| (start.max(begin), end.min(finish)))
        .collect();
    busy.sort();
    let wanted = Duration::minutes(minutes);
    let (mut slots, mut cursor) = (vec![], begin);
    for (start, end) in busy {
        if start - cursor >= wanted {
            slots.push((cursor, start));
        }
        cursor = cursor.max(end);
    }
    if finish - cursor >= wanted {
        slots.push((cursor, finish));
    }
    slots
}

/// A day or span: "today", "tomorrow", "غدًا", "this week", "2026-12-03", words that
/// `parse_when` reads, or "START..END".
pub fn parse_range(text: &str, now: NaiveDateTime) -> Result<(Moment, Moment), GoogleError> {
    let raw = match text.trim() { "" => "today", t => t };
    let today = now.date();
    let day = |offset: i64, length: i64| {
        let start = today + Duration::days(offset);
        (midnight(start), midnight(start + Duration::days(length)))
    };
    if let Some((a, b)) = raw.split_once("..") {
        return Ok((point(a.trim(), now)?, point(b.trim(), now)?));
    }
    match raw.to_lowercase().as_str() {
        "today" | "اليوم" => return Ok(day(0, 1)),
        "tomorrow" | "غدا" | "غدًا" | "بكرا" | "بكرة" | "بكره" => return Ok(day(1, 1)),
        "week" | "this week" | "الأسبوع" | "هذا الأسبوع" | "هالأسبوع" | "هالاسبوع" => return Ok(day(0, 7)),
        _ => {}
    }
    let date = raw.get(..10).and_then(|d| NaiveDate::parse_from_str(d, "%Y-%m-%d").ok());
    let date = date.or_else(|| parse_when(raw, now).0.map(|m| m.date()));
    let date = date.ok_or_else(|| GoogleError::new(format!("cannot read the day {raw:?}: try today, tomorrow or 2026-12-03")))?;
    Ok((midnight(date), midnight(date + Duration::days(1))))
}

/// One moment: ISO (with or without a zone) or words.
pub fn point(text: &str, now: NaiveDateTime) -> Result<Moment, GoogleError> {
    let text = text.trim();
    if let Ok(moment) = DateTime::parse_from_rfc3339(text) {
        return Ok(moment.with_timezone(&Local));
    }
    for format in ["%Y-%m-%dT%H:%M:%S", "%Y-%m-%dT%H:%M", "%Y-%m-%d %H:%M"] {
        if let Ok(moment) = NaiveDateTime::parse_from_str(text, format) {
            return Ok(local(moment));
        }
    }
    parse_when(text, now).0.map(local).ok_or_else(|| GoogleError::new(format!("cannot read the time {text:?}")))
}

/// "2026-12-03 09:00", or the date of an all-day event.
fn clock(value: &str) -> String {
    if value.len() == 10 {
        return value.into();
    }
    event_time(value).format("%Y-%m-%d %H:%M").to_string()
}

/// The events as the model reads them.
pub fn describe(events: &[Event]) -> String {
    if events.is_empty() {
        return "no events".into();
    }
    events
        .iter()
        .map(|e| {
            let span = if e.all_day {
                format!("all day {}", e.start)
            } else {
                let end = clock(&e.end);
                format!("{}–{}", clock(&e.start), &end[end.len().saturating_sub(5)..])
            };
            let place = if e.place.is_empty() { String::new() } else { format!(" @ {}", e.place) };
            format!("- {span}: {}{place} (id {})", e.title, e.id)
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn now() -> NaiveDateTime {
        NaiveDate::from_ymd_opt(2026, 12, 7).unwrap().and_hms_opt(14, 0, 0).unwrap()
    }

    fn event(start: &str, end: &str) -> Event {
        Event { id: "e".into(), calendar: "c".into(), title: "t".into(), start: start.into(), end: end.into(),
                all_day: start.len() == 10, place: String::new(), organizer: String::new(), link: String::new() }
    }

    fn hm(slots: &[(Moment, Moment)]) -> Vec<String> {
        slots.iter().map(|(a, b)| format!("{}-{}", a.format("%H:%M"), b.format("%H:%M"))).collect()
    }

    #[test]
    fn ranges() {
        let show = |text| parse_range(text, now()).map(|(a, b)| format!("{}..{}", a.format("%m-%d"), b.format("%m-%d")));
        assert_eq!(show("today").unwrap(), "12-07..12-08");
        assert_eq!(show("بكرا").unwrap(), "12-08..12-09");
        assert_eq!(show("this week").unwrap(), "12-07..12-14");
        assert_eq!(show("2026-12-24").unwrap(), "12-24..12-25");
        assert_eq!(show("يوم الخميس").unwrap(), "12-10..12-11");
        assert_eq!(show("2026-12-01T00:00..2026-12-03T00:00").unwrap(), "12-01..12-03");
        assert!(show("blah").is_err());
    }

    #[test]
    fn free_time() {
        let day = now().date();
        let events = [event("2026-12-07T09:00:00", "2026-12-07T10:00:00"), event("2026-12-07T09:30:00", "2026-12-07T12:00:00"),
                      event("2026-12-07T21:45:00", "2026-12-07T23:00:00")];
        assert_eq!(hm(&free_slots(&events, day, 30)), ["08:00-09:00", "12:00-21:45"]);
        assert_eq!(hm(&free_slots(&events, day, 90)), ["12:00-21:45"]);
        assert_eq!(hm(&free_slots(&[event("2026-12-07", "2026-12-08")], day, 30)), Vec::<String>::new());
    }

    #[test]
    fn reads_google_events() {
        let item = json!({"id": "x1", "summary": "  Team\n  sync ", "start": {"date": "2026-12-08"}, "end": {"date": "2026-12-09"},
                          "location": "Room 2", "organizer": {"email": "a@b.c"}});
        let read = read_event(&item, "primary").unwrap();
        assert!(read.all_day);
        assert_eq!(read.title, "Team sync");
        assert!(read_event(&json!({"status": "cancelled"}), "p").is_none());
        assert_eq!(describe(&[read]), "- all day 2026-12-08: Team sync @ Room 2 (id x1)");
        assert_eq!(segment("a@b.c/x"), "a%40b.c%2Fx");
    }
}
