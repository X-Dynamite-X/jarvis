//! The tools the model uses for notes, reminders, tasks and modes.

use chrono::{DateTime, Local, NaiveDateTime};
use serde_json::{json, Value};

use super::modes::{Step, ALLOWED};
use super::reminders::Repeat;
use super::when::parse_when;
use super::Life;
use crate::permissions::Risk;
use crate::tools::{arg_bool, arg_i64, arg_str, schema, Assessment, Registry, Tool};

const NOTE_READ_LIMIT: usize = 12_000;

pub fn register(life: &Life, registry: &mut Registry) {
    register_notes(life, registry);
    register_reminders(life, registry);
    register_tasks(life, registry);
    register_modes(life, registry);
}

fn text() -> Value {
    json!({"type": "string"})
}

fn register_notes(life: &Life, registry: &mut Registry) {
    let notes = life.notes.clone();
    registry.add(
        Tool::new("note_save", "Save a note (or add to an existing note with the same title).",
            schema(json!({"title": text(), "text": text()}), &["title", "text"]), Risk::Safe,
            move |a| {
                let notes = notes.clone();
                async move {
                    let (title, created) = notes.save(&arg_str(&a, "title"), &arg_str(&a, "text"))?;
                    Ok(format!("{} note {title:?}", if created { "created" } else { "added to" }))
                }
            })
            .with_summary(|a| format!("حفظ ملاحظة: {}", arg_str(a, "title")))
            .tags(&["workspace"])
            .private(),
    );
    let notes = life.notes.clone();
    registry.add(
        Tool::new("note_read", "Read one note by title, or list/search the notes.",
            schema(json!({"title": text(), "query": text()}), &[]), Risk::Read,
            move |a| {
                let notes = notes.clone();
                async move {
                    let title = arg_str(&a, "title");
                    if !title.trim().is_empty() {
                        return Ok(notes.read(&title)?.chars().take(NOTE_READ_LIMIT).collect());
                    }
                    let lines: Vec<String> = notes.list(&arg_str(&a, "query")).iter().take(30)
                        .map(|n| format!("{}: {}", n.title, n.preview)).collect();
                    Ok(if lines.is_empty() { "no notes".into() } else { lines.join("\n") })
                }
            })
            .tags(&["workspace"])
            .untrusted()
            .private(),
    );
    let notes = life.notes.clone();
    registry.add(
        Tool::new("note_delete", "Move a note to the notes trash.",
            schema(json!({"title": text()}), &["title"]), Risk::Write,
            move |a| {
                let notes = notes.clone();
                async move {
                    notes.delete(&arg_str(&a, "title"))?;
                    Ok("note moved to the notes trash".into())
                }
            })
            .with_summary(|a| format!("نقل الملاحظة «{}» إلى المهملات", arg_str(a, "title")))
            .tags(&["workspace"]),
    );
}

/// An ISO time the model already knows (`2026-11-24T17:30`, with or without a zone).
fn parse_at(at: &str) -> Option<NaiveDateTime> {
    let at = at.trim();
    DateTime::parse_from_rfc3339(at)
        .map(|d| d.with_timezone(&Local).naive_local())
        .ok()
        .or_else(|| NaiveDateTime::parse_from_str(at, "%Y-%m-%dT%H:%M:%S").ok())
        .or_else(|| NaiveDateTime::parse_from_str(at, "%Y-%m-%dT%H:%M").ok())
}

fn register_reminders(life: &Life, registry: &mut Registry) {
    let reminders = life.reminders.clone();
    registry.add(
        Tool::new("remind_me",
            "Set a reminder. Pass the user's own sentence; the time is read from it. \
             Example: 'بكرا الساعة خمسة المسا أتصل بأمي'.",
            schema(json!({
                "sentence": text(),
                "text": {"type": "string", "description": "what to remind of, if clearer"},
                "at": {"type": "string", "description": "ISO time, only if already known"},
                "repeat": {"type": "string", "enum": ["", "daily", "weekly"]},
            }), &["sentence"]), Risk::Safe,
            move |a| {
                let reminders = reminders.clone();
                async move {
                    let now = Local::now().naive_local();
                    let (mut due, rest) = parse_when(&arg_str(&a, "sentence"), now);
                    let at = arg_str(&a, "at");
                    if !at.trim().is_empty() {
                        due = Some(parse_at(&at).ok_or("at must look like 2026-11-24T17:30")?);
                    }
                    let due = due.filter(|d| *d > now).ok_or("no future time found; ask the user when")?;
                    let wanted = arg_str(&a, "text");
                    let what = if wanted.trim().is_empty() { rest } else { wanted };
                    let item = reminders.add(&what, due, Repeat::parse(&arg_str(&a, "repeat"))?)?;
                    Ok(format!("reminder #{} on {}: {}", item.id, due.format("%A %Y-%m-%d %H:%M"), item.text))
                }
            })
            .with_summary(|a| format!("ضبط تذكير: {}", arg_str(a, "sentence")))
            .tags(&["workspace"])
            .private(),
    );
    let reminders = life.reminders.clone();
    registry.add(
        Tool::new("list_reminders", "List the upcoming reminders.", schema(json!({}), &[]), Risk::Read,
            move |_| {
                let reminders = reminders.clone();
                async move {
                    let lines: Vec<String> = reminders.list(false).iter().map(|r| r.line()).collect();
                    Ok(if lines.is_empty() { "no reminders".into() } else { lines.join("\n") })
                }
            })
            .tags(&["workspace"]),
    );
    let reminders = life.reminders.clone();
    registry.add(
        Tool::new("remove_reminder", "Remove a reminder by its id.",
            schema(json!({"id": {"type": "integer"}}), &["id"]), Risk::Safe,
            move |a| {
                let reminders = reminders.clone();
                async move {
                    if reminders.remove(arg_i64(&a, "id", 0)) { Ok("removed".into()) } else { Err("no such reminder".into()) }
                }
            })
            .tags(&["workspace"]),
    );
}

fn register_tasks(life: &Life, registry: &mut Registry) {
    let tasks = life.tasks.clone();
    registry.add(
        Tool::new("add_task", "Add an item to the user's persistent to-do list.",
            schema(json!({"text": text(), "due": {"type": "string", "description": "Optional free-form due date/time"}}), &["text"]),
            Risk::Safe,
            move |a| {
                let tasks = tasks.clone();
                async move { Ok(format!("added task {}", tasks.add(&arg_str(&a, "text"), &arg_str(&a, "due"))?.line())) }
            })
            .with_summary(|a| format!("إضافة مهمة: {}", arg_str(a, "text")))
            .tags(&["utility", "tasks"]),
    );
    let tasks = life.tasks.clone();
    registry.add(
        Tool::new("list_tasks", "List the user's to-do items (open ones by default).",
            schema(json!({"include_done": {"type": "boolean"}}), &[]), Risk::Read,
            move |a| {
                let tasks = tasks.clone();
                async move {
                    let lines: Vec<String> = tasks.list(arg_bool(&a, "include_done", false)).iter().map(|t| t.line()).collect();
                    Ok(if lines.is_empty() { "no tasks".into() } else { lines.join("\n") })
                }
            })
            .with_summary(|_| "عرض قائمة المهام".into())
            .tags(&["utility", "tasks"]),
    );
    let tasks = life.tasks.clone();
    registry.add(
        Tool::new("complete_task", "Mark a to-do item done by id, or remove it with remove=true.",
            schema(json!({"id": {"type": "integer"}, "remove": {"type": "boolean"}}), &["id"]), Risk::Safe,
            move |a| {
                let tasks = tasks.clone();
                async move {
                    let (id, remove) = (arg_i64(&a, "id", 0), arg_bool(&a, "remove", false));
                    let task = tasks.complete(id, remove).ok_or(format!("no task with id {id}"))?;
                    Ok(format!("{} task #{id}: {}", if remove { "removed" } else { "completed" }, task.text))
                }
            })
            .with_assess(|a| Assessment::of(if arg_bool(a, "remove", false) { Risk::Write } else { Risk::Safe }))
            .with_summary(|a| {
                let id = arg_i64(a, "id", 0);
                if arg_bool(a, "remove", false) { format!("حذف المهمة #{id}") } else { format!("إنهاء المهمة #{id}") }
            })
            .tags(&["utility", "tasks"]),
    );
}

fn register_modes(life: &Life, registry: &mut Registry) {
    let named = schema(json!({"name": text()}), &["name"]);
    let modes = life.modes.clone();
    registry.add(
        Tool::new("run_mode", "Start a saved mode by name ('work mode', 'وضع الدراسة').", named.clone(), Risk::Safe,
            move |a| {
                let modes = modes.clone();
                async move { Ok(modes.run(&arg_str(&a, "name")).await) }
            })
            .with_summary(|a| format!("تشغيل وضع {}", arg_str(a, "name")))
            .tags(&["modes"]),
    );
    let modes = life.modes.clone();
    let step_schema = json!({"type": "object", "properties": {"tool": {"type": "string", "enum": ALLOWED}, "arguments": {"type": "object"}}});
    registry.add(
        Tool::new("save_mode", "Save a mode: a named list of desktop steps replayed later.",
            schema(json!({"name": text(), "steps": {"type": "array", "items": step_schema}}), &["name", "steps"]), Risk::Safe,
            move |a| {
                let modes = modes.clone();
                async move {
                    let steps: Vec<Step> = serde_json::from_value(a["steps"].clone()).map_err(|_| "steps must be a list of {tool, arguments}")?;
                    Ok(format!("saved mode with {} steps", modes.save(&arg_str(&a, "name"), steps)?.len()))
                }
            })
            .with_summary(|a| format!("حفظ وضع {}", arg_str(a, "name")))
            .tags(&["modes"]),
    );
    let modes = life.modes.clone();
    registry.add(
        Tool::new("teach_mode", "Learn a mode by watching: start with a name, finish with done=true.",
            schema(json!({"name": text(), "done": {"type": "boolean"}}), &[]), Risk::Safe,
            move |a| {
                let modes = modes.clone();
                async move {
                    if arg_bool(&a, "done", false) {
                        return Ok(format!("learned a mode with {} steps", modes.stop_recording()?.len()));
                    }
                    let name = modes.start_recording(&arg_str(&a, "name"))?;
                    Ok(format!("watching: do or ask for each step of {name:?}, then say you are done"))
                }
            })
            .tags(&["modes"]),
    );
    let modes = life.modes.clone();
    registry.add(
        Tool::new("list_modes", "List the saved modes.", schema(json!({}), &[]), Risk::Read,
            move |_| {
                let modes = modes.clone();
                async move {
                    let lines: Vec<String> = modes.all().iter()
                        .map(|(name, steps)| format!("{name}: {}", steps.iter().map(|s| s.tool.as_str()).collect::<Vec<_>>().join(", ")))
                        .collect();
                    Ok(if lines.is_empty() { "no modes saved".into() } else { lines.join("\n") })
                }
            })
            .tags(&["modes"]),
    );
    let modes = life.modes.clone();
    registry.add(
        Tool::new("delete_mode", "Delete a saved mode.", named, Risk::Write,
            move |a| {
                let modes = modes.clone();
                async move { if modes.delete(&arg_str(&a, "name")) { Ok("deleted".into()) } else { Err("no such mode".into()) } }
            })
            .with_summary(|a| format!("حذف وضع {}", arg_str(a, "name")))
            .tags(&["modes"]),
    );
}
