//! remember / recall / forget_memory / organize_memory / search_conversations.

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
    let m = memory.clone();
    registry.add(
        Tool::new("organize_memory", "Promote, archive, restore or link one saved memory by its #id.",
            schema(json!({"id": {"type": "integer"},
                "action": {"type": "string", "enum": ["promote", "archive", "restore", "link"]},
                "other": {"type": "integer", "description": "second id, for link"}}), &["id", "action"]),
            Risk::Safe,
            move |a: Value| {
                let m = m.clone();
                async move { organize(&m, arg_i64(&a, "id", 0), &arg_str(&a, "action"), arg_i64(&a, "other", 0)) }
            },
        )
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

fn organize(m: &MemoryStore, id: i64, action: &str, other: i64) -> Result<String, String> {
    match action {
        "promote" => m.promote(id).map(|tier| format!("memory #{id} is now {tier}")).map_err(|e| e.to_string()),
        "archive" => match m.set_tier(id, "archive").map_err(|e| e.to_string())? {
            true => Ok(format!("archived memory #{id}")),
            false => Err(format!("no memory #{id}")),
        },
        "restore" => m.restore(id).map(|tier| format!("restored memory #{id} to {tier}")).map_err(|e| e.to_string()),
        "link" => match m.link(id, other, 1.0, "user").map_err(|e| e.to_string())? {
            true => Ok("linked".into()),
            false => Err("both memories must exist".into()),
        },
        _ => Err("action must be promote, archive, restore or link".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn organize_moves_and_links_memories() {
        let folder = tempfile::tempdir().unwrap();
        let m = MemoryStore::open(&folder.path().join("memory.db"), 5).unwrap();
        let (a, _) = m.add_fact("dentist on Monday", "", "user", "working").unwrap();
        let (b, _) = m.add_fact("the cat is called Miso", "", "user", "core").unwrap();
        assert_eq!(organize(&m, a, "promote", 0).unwrap(), format!("memory #{a} is now episodic"));
        assert_eq!(organize(&m, a, "archive", 0).unwrap(), format!("archived memory #{a}"));
        assert_eq!(organize(&m, a, "restore", 0).unwrap(), format!("restored memory #{a} to episodic"));
        assert_eq!(organize(&m, a, "link", b).unwrap(), "linked");
        assert!(organize(&m, a, "link", 999).is_err() && organize(&m, 999, "archive", 0).is_err());
        assert!(organize(&m, a, "shred", 0).is_err());
    }
}
