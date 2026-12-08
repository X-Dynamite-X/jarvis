//! remember / recall / forget_memory / search_conversations.

use serde_json::{json, Value};

use super::{arg_i64, arg_str, schema, Registry, Tool};
use crate::memory::MemoryStore;
use crate::permissions::Risk;

pub fn register(registry: &mut Registry, memory: MemoryStore) {
    let m = memory.clone();
    registry.add(
        Tool::new("remember", "Save a fact to long-term memory (what the user asks you to remember, \
            their preferences, people, projects). tier: core (lasting, default), episodic (lately), \
            working (today only).",
            schema(json!({"text": {"type": "string"}, "tags": {"type": "string"},
                "tier": {"type": "string", "enum": ["core", "episodic", "working"]}}), &["text"]),
            Risk::Safe,
            move |a: Value| {
                let m = m.clone();
                async move {
                    let text = arg_str(&a, "text");
                    if text.trim().is_empty() {
                        return Ok("nothing to remember".into());
                    }
                    let tier = match arg_str(&a, "tier").as_str() { "" => "core".to_string(), t => t.to_string() };
                    let (id, created) = m.add_fact(&text, &arg_str(&a, "tags"), "user", &tier).map_err(|e| e.to_string())?;
                    Ok(if created { format!("remembered #{id}") } else { format!("already known as #{id}") })
                }
            },
        )
        .with_summary(|a| format!("حفظ في الذاكرة: {}", arg_str(a, "text")))
        .private(),
    );
    let m = memory.clone();
    registry.add(
        Tool::new("recall", "Search long-term memory before answering questions about the user.",
            schema(json!({"query": {"type": "string"}, "limit": {"type": "integer", "default": 5}}), &["query"]),
            Risk::Read,
            move |a: Value| {
                let m = m.clone();
                async move {
                    let facts = m.search_facts(&arg_str(&a, "query"), arg_i64(&a, "limit", 5).clamp(1, 20) as usize, false)
                        .map_err(|e| e.to_string())?;
                    if facts.is_empty() {
                        return Ok("no matching memories".into());
                    }
                    Ok(facts.iter().map(|f| format!("#{} {}", f["id"], f["text"].as_str().unwrap_or(""))).collect::<Vec<_>>().join("\n"))
                }
            },
        )
        .private(),
    );
    let m = memory.clone();
    registry.add(
        Tool::new("forget_memory", "Delete one fact from long-term memory by its #id.",
            schema(json!({"id": {"type": "integer"}}), &["id"]),
            Risk::Write,
            move |a: Value| {
                let m = m.clone();
                async move {
                    let id = arg_i64(&a, "id", 0);
                    Ok(if m.forget(id).map_err(|e| e.to_string())? { format!("forgot #{id}") } else { format!("no memory #{id}") })
                }
            },
        )
        .with_summary(|a| format!("حذف الذكرى رقم {}", arg_i64(a, "id", 0)))
        .private(),
    );
    let m = memory;
    registry.add(
        Tool::new("search_conversations", "Search what was said in past conversations.",
            schema(json!({"query": {"type": "string"}, "limit": {"type": "integer", "default": 8}}), &["query"]),
            Risk::Read,
            move |a: Value| {
                let m = m.clone();
                async move {
                    let turns = m.search_turns(&arg_str(&a, "query"), arg_i64(&a, "limit", 8).clamp(1, 25) as usize)
                        .map_err(|e| e.to_string())?;
                    if turns.is_empty() {
                        return Ok("no matching conversation turns".into());
                    }
                    Ok(turns.iter().map(|t| {
                        let when = t["created_at"].as_str().unwrap_or("");
                        format!("[{} · {} · {}] {}", &when[..when.len().min(16)], t["conversation_id"].as_str().unwrap_or(""),
                            t["role"].as_str().unwrap_or(""), t["content"].as_str().unwrap_or("").chars().take(220).collect::<String>())
                    }).collect::<Vec<_>>().join("\n"))
                }
            },
        )
        .untrusted()
        .private(),
    );
}
