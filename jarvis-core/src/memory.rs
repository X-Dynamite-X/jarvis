//! Long-term memory in SQLite: conversations, what was said in them, and facts.
//!
//! The schema is Jarvis's own (`memory.db`), so a copy of Jarvis's file opens here as it
//! is. The full-text index of turns uses the same `jarvis_norm` function, registered on
//! every connection. Facts live in layers (working, episodic, core, archive); archived
//! facts are kept but never recalled by themselves. On top of them sits a graph of the
//! people, projects, places and topics they mention (`graph`), filled in the background
//! from conversations (`organize`); a turn recalls only the part of it that relates to
//! the message (`recall`).

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use anyhow::Result;
use chrono::{DateTime, Local};
use rusqlite::{functions::FunctionFlags, params, Connection, OptionalExtension, Row};
use serde_json::{json, Value};

use crate::textsim::{fts_index_text, normalize_ar, semantic_similarity, tokens, variants};

mod graph;
pub mod organize;
mod recall;
mod tiers;

pub use graph::{name_key, ConversationRef, Edge, Explained, Node, Subgraph, KINDS};

pub const TIERS: &[&str] = &["working", "episodic", "core", "archive"];

fn half_life_days(tier: &str) -> f64 {
    match tier {
        "working" => 1.0,
        "episodic" => 30.0,
        "archive" => 365.0,
        _ => 730.0,
    }
}

fn default_importance(tier: &str) -> f64 {
    match tier {
        "working" => 0.4,
        "episodic" => 0.5,
        "archive" => 0.2,
        _ => 0.8,
    }
}

/// A full-text query for `query`: its words, stems and synonyms, each as a prefix.
pub(crate) fn fts_match(query: &str) -> Option<String> {
    let mut terms: Vec<String> = tokens(query).iter().flat_map(|t| variants(t)).map(|v| normalize_ar(&v)).collect();
    terms.sort();
    terms.dedup();
    terms.retain(|v| v.chars().all(|c| c.is_alphanumeric()));
    (!terms.is_empty()).then(|| terms.iter().map(|v| format!("\"{v}\"*")).collect::<Vec<_>>().join(" OR "))
}

pub fn now() -> String {
    Local::now().to_rfc3339_opts(chrono::SecondsFormat::Micros, false)
}

fn parse_time(text: &str) -> DateTime<chrono::FixedOffset> {
    DateTime::parse_from_rfc3339(text).unwrap_or_else(|_| Local::now().fixed_offset())
}

/// 0…1: importance that halves with time and recovers a little with every use.
pub fn strength(tier: &str, importance: f64, uses: i64, updated: &str, last_used: &str) -> f64 {
    let last = parse_time(updated).max(parse_time(if last_used.is_empty() { updated } else { last_used }));
    let age = ((Local::now().fixed_offset() - last).num_seconds().max(0) as f64) / 86_400.0;
    let base = (importance + (0.04 * uses as f64).min(0.2)).min(1.0);
    (base * 0.5f64.powf(age / half_life_days(tier)) * 10_000.0).round() / 10_000.0
}

#[derive(Clone)]
pub struct MemoryStore {
    pub path: PathBuf,
    conn: Arc<Mutex<Connection>>,
    pub recall_limit: usize,
}

fn fact_json(row: &Row) -> rusqlite::Result<Value> {
    let tier: String = row.get("tier")?;
    let importance: f64 = row.get("importance")?;
    let uses: i64 = row.get("uses")?;
    let updated: String = row.get("updated_at")?;
    let last_used: String = row.get("last_used")?;
    Ok(json!({
        "id": row.get::<_, i64>("id")?, "text": row.get::<_, String>("text")?,
        "tags": row.get::<_, String>("tags")?, "source": row.get::<_, String>("source")?,
        "created_at": row.get::<_, String>("created_at")?, "updated_at": updated,
        "tier": tier, "strength": strength(&tier, importance, uses, &updated, &last_used),
        "uses": uses, "expires_at": row.get::<_, String>("expires_at")?,
    }))
}

fn turn_json(row: &Row) -> rusqlite::Result<Value> {
    let calls: String = row.get("tool_calls_json")?;
    let kept: String = row.get("attachments_json")?;
    Ok(json!({
        "id": row.get::<_, i64>("id")?, "created_at": row.get::<_, String>("created_at")?,
        "surface": row.get::<_, String>("surface")?, "role": row.get::<_, String>("role")?,
        "content": row.get::<_, String>("content")?, "model": row.get::<_, String>("model")?,
        "conversation_id": row.get::<_, String>("conversation_id")?,
        "tool_calls": serde_json::from_str::<Value>(&calls).unwrap_or(json!([])),
        "tool_call_id": row.get::<_, String>("tool_call_id")?, "name": row.get::<_, String>("name")?,
        "attachments": serde_json::from_str::<Value>(&kept).unwrap_or(json!([])),
    }))
}

impl MemoryStore {
    pub fn open(path: &Path, recall_limit: usize) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let fresh = !path.exists();
        let conn = Connection::open(path)?;
        use std::os::unix::fs::PermissionsExt;
        if fresh || std::fs::metadata(path)?.permissions().mode() & 0o077 != 0 {
            // Your conversations and facts: readable by you only.
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
        }
        conn.create_scalar_function(
            "jarvis_norm",
            1,
            FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC,
            |ctx| Ok(fts_index_text(&ctx.get::<String>(0).unwrap_or_default())),
        )?;
        conn.busy_timeout(std::time::Duration::from_secs(10))?;
        let store = Self { path: path.to_path_buf(), conn: Arc::new(Mutex::new(conn)), recall_limit };
        store.init()?;
        Ok(store)
    }

    fn init(&self) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute_batch(
            "PRAGMA journal_mode=WAL;
            CREATE TABLE IF NOT EXISTS conversations (
                id TEXT PRIMARY KEY, created_at TEXT NOT NULL, updated_at TEXT NOT NULL,
                surface TEXT NOT NULL DEFAULT 'cli', title TEXT NOT NULL DEFAULT '',
                model TEXT NOT NULL DEFAULT '', archived INTEGER NOT NULL DEFAULT 0);
            CREATE INDEX IF NOT EXISTS idx_conversations_updated ON conversations(updated_at DESC);
            CREATE TABLE IF NOT EXISTS turns (
                id INTEGER PRIMARY KEY AUTOINCREMENT, created_at TEXT NOT NULL,
                surface TEXT NOT NULL DEFAULT 'cli', role TEXT NOT NULL, content TEXT NOT NULL,
                model TEXT NOT NULL DEFAULT '', conversation_id TEXT NOT NULL DEFAULT '',
                tool_calls_json TEXT NOT NULL DEFAULT '', tool_call_id TEXT NOT NULL DEFAULT '',
                name TEXT NOT NULL DEFAULT '');
            CREATE INDEX IF NOT EXISTS idx_turns_surface ON turns(surface, id);
            CREATE TABLE IF NOT EXISTS facts (
                id INTEGER PRIMARY KEY AUTOINCREMENT, created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL, text TEXT NOT NULL, tags TEXT NOT NULL DEFAULT '',
                source TEXT NOT NULL DEFAULT 'user');
            CREATE INDEX IF NOT EXISTS idx_facts_updated ON facts(updated_at);
            CREATE TABLE IF NOT EXISTS fact_embeddings (
                fact_id INTEGER PRIMARY KEY, model TEXT NOT NULL DEFAULT '',
                vector_json TEXT NOT NULL DEFAULT '[]');
            CREATE TABLE IF NOT EXISTS fact_links (
                a INTEGER NOT NULL, b INTEGER NOT NULL, weight REAL NOT NULL DEFAULT 0.5,
                kind TEXT NOT NULL DEFAULT 'similar', PRIMARY KEY (a, b));
            CREATE TABLE IF NOT EXISTS council_runs (
                id TEXT PRIMARY KEY, created_at TEXT NOT NULL,
                conversation_id TEXT NOT NULL DEFAULT '', task TEXT NOT NULL,
                mode TEXT NOT NULL DEFAULT 'debate', cwd TEXT NOT NULL DEFAULT '',
                rounds INTEGER NOT NULL DEFAULT 1, seconds REAL NOT NULL DEFAULT 0.0,
                final TEXT NOT NULL DEFAULT '', proposals_json TEXT NOT NULL DEFAULT '[]',
                critiques_json TEXT NOT NULL DEFAULT '[]', transcript TEXT NOT NULL DEFAULT '');
            CREATE INDEX IF NOT EXISTS idx_council_runs_created ON council_runs(created_at DESC);",
        )?;
        let columns = |table: &str| -> Result<Vec<String>> {
            let mut stmt = conn.prepare(&format!("PRAGMA table_info({table})"))?;
            let names = stmt.query_map([], |r| r.get::<_, String>(1))?.collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(names)
        };
        let conv = columns("conversations")?;
        // summary: what the organizer read so far; organized_turns: how many turns that was.
        for (name, ddl) in [
            ("summary", "TEXT NOT NULL DEFAULT ''"), ("organized_turns", "INTEGER NOT NULL DEFAULT 0"),
            ("area", "INTEGER NOT NULL DEFAULT 0"),
        ] {
            if !conv.iter().any(|c| c == name) {
                conn.execute(&format!("ALTER TABLE conversations ADD COLUMN {name} {ddl}"), [])?;
            }
        }
        conn.execute_batch(graph::SCHEMA)?;
        // Pictures and files that came with a message (paths, JSON list).
        if !columns("turns")?.iter().any(|c| c == "attachments_json") {
            conn.execute("ALTER TABLE turns ADD COLUMN attachments_json TEXT NOT NULL DEFAULT ''", [])?;
        }
        let facts = columns("facts")?;
        for (name, ddl) in [
            ("tier", "TEXT NOT NULL DEFAULT 'core'"), ("importance", "REAL NOT NULL DEFAULT 0.8"),
            ("last_used", "TEXT NOT NULL DEFAULT ''"), ("uses", "INTEGER NOT NULL DEFAULT 0"),
            ("expires_at", "TEXT NOT NULL DEFAULT ''"), ("archived_from", "TEXT NOT NULL DEFAULT ''"),
        ] {
            if !facts.iter().any(|c| c == name) {
                conn.execute(&format!("ALTER TABLE facts ADD COLUMN {name} {ddl}"), [])?;
            }
        }
        conn.execute_batch(
            "CREATE INDEX IF NOT EXISTS idx_turns_conversation ON turns(conversation_id, id);
            CREATE VIRTUAL TABLE IF NOT EXISTS turns_fts USING fts5(body, tokenize='unicode61 remove_diacritics 2');
            CREATE TRIGGER IF NOT EXISTS turns_fts_ai AFTER INSERT ON turns
                WHEN new.role IN ('user', 'assistant') BEGIN
                INSERT INTO turns_fts(rowid, body) VALUES (new.id, jarvis_norm(new.content));
            END;
            CREATE TRIGGER IF NOT EXISTS turns_fts_ad AFTER DELETE ON turns BEGIN
                DELETE FROM turns_fts WHERE rowid = old.id;
            END;",
        )?;
        let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if version < 1 {
            conn.execute_batch(
                "DELETE FROM turns_fts;
                INSERT INTO turns_fts(rowid, body) SELECT id, jarvis_norm(content) FROM turns
                    WHERE role IN ('user', 'assistant');
                PRAGMA user_version = 1;",
            )?;
        }
        Ok(())
    }

    fn with<T>(&self, f: impl FnOnce(&Connection) -> rusqlite::Result<T>) -> Result<T> {
        let conn = self.conn.lock().unwrap();
        Ok(f(&conn)?)
    }

    // -- conversations ------------------------------------------------------------
    fn conversation_json(conn: &Connection, row: &Row) -> rusqlite::Result<Value> {
        let id: String = row.get("id")?;
        let count: i64 = conn.query_row("SELECT COUNT(*) FROM turns WHERE conversation_id = ?", [&id], |r| r.get(0))?;
        let title: String = row.get("title")?;
        Ok(json!({
            "id": id, "created_at": row.get::<_, String>("created_at")?,
            "updated_at": row.get::<_, String>("updated_at")?, "surface": row.get::<_, String>("surface")?,
            "title": if title.is_empty() { "محادثة بدون عنوان".to_string() } else { title },
            "model": row.get::<_, String>("model")?, "archived": row.get::<_, i64>("archived")? != 0,
            "turns": count,
        }))
    }

    pub fn create_conversation(&self, surface: &str, title: &str, model: &str, id: Option<&str>) -> Result<Value> {
        let cid = id.map(String::from).unwrap_or_else(|| format!("conv_{}", &uuid::Uuid::new_v4().simple().to_string()[..12]));
        let stamp = now();
        let clean: String = title.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(100).collect();
        self.with(|c| c.execute(
            "INSERT OR REPLACE INTO conversations (id, created_at, updated_at, surface, title, model, archived)
             VALUES (?, ?, ?, ?, ?, ?, 0)", params![cid, stamp, stamp, surface, clean, model]))?;
        Ok(json!({"id": cid, "created_at": stamp, "updated_at": stamp, "surface": surface,
                  "title": clean, "model": model, "archived": false, "turns": 0}))
    }

    /// The given conversation (created if missing), else the newest open one of `surface`.
    pub fn ensure_conversation(&self, id: Option<&str>, surface: &str, model: &str) -> Result<Value> {
        let found = self.with(|c| {
            let row = match id {
                Some(id) => c.query_row("SELECT * FROM conversations WHERE id = ?", [id], |r| Self::conversation_json(c, r)).optional()?,
                None => c.query_row(
                    "SELECT * FROM conversations WHERE surface = ? AND archived = 0 ORDER BY updated_at DESC LIMIT 1",
                    [surface], |r| Self::conversation_json(c, r)).optional()?,
            };
            Ok(row)
        })?;
        match found {
            Some(v) => Ok(v),
            None => self.create_conversation(surface, "", model, id),
        }
    }

    pub fn list_conversations(&self, surface: Option<&str>, limit: usize, include_archived: bool) -> Result<Vec<Value>> {
        let mut clauses = vec![];
        if surface.is_some() {
            clauses.push("surface = ?1");
        }
        if !include_archived {
            clauses.push("archived = 0");
        }
        let where_ = if clauses.is_empty() { String::new() } else { format!(" WHERE {}", clauses.join(" AND ")) };
        let sql = format!("SELECT * FROM conversations{where_} ORDER BY updated_at DESC LIMIT {}", limit.clamp(1, 200));
        self.with(|c| {
            let mut stmt = c.prepare(&sql)?;
            let rows = match surface {
                Some(s) => stmt.query_map([s], |r| Self::conversation_json(c, r))?.collect(),
                None => stmt.query_map([], |r| Self::conversation_json(c, r))?.collect(),
            };
            rows
        })
    }

    pub fn get_conversation(&self, id: &str) -> Result<Option<Value>> {
        self.with(|c| {
            let Some(mut info) = c.query_row("SELECT * FROM conversations WHERE id = ?", [id], |r| Self::conversation_json(c, r)).optional()? else {
                return Ok(None);
            };
            let mut stmt = c.prepare("SELECT * FROM turns WHERE conversation_id = ? ORDER BY id ASC")?;
            let turns: Vec<Value> = stmt.query_map([id], turn_json)?.collect::<rusqlite::Result<_>>()?;
            info["messages"] = json!(turns);
            Ok(Some(info))
        })
    }

    pub fn rename_conversation(&self, id: &str, title: &str) -> Result<bool> {
        let clean: String = title.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(100).collect();
        if clean.is_empty() {
            return Ok(false);
        }
        self.with(|c| Ok(c.execute("UPDATE conversations SET title = ?, updated_at = ? WHERE id = ?", params![clean, now(), id])? > 0))
    }

    pub fn archive_conversation(&self, id: &str, archived: bool) -> Result<bool> {
        self.with(|c| Ok(c.execute("UPDATE conversations SET archived = ? WHERE id = ?", params![archived as i64, id])? > 0))
    }

    pub fn delete_conversation(&self, id: &str) -> Result<bool> {
        self.with(|c| {
            c.execute("DELETE FROM turns WHERE conversation_id = ?", [id])?;
            c.execute("DELETE FROM graph_mentions WHERE kind = 'conversation' AND ref = ?", [id])?;
            c.execute("DELETE FROM conversations_fts WHERE conv = ?", [id])?;
            Ok(c.execute("DELETE FROM conversations WHERE id = ?", [id])? > 0)
        })
    }

    pub fn export_markdown(&self, id: &str) -> Result<Option<String>> {
        let Some(info) = self.get_conversation(id)? else { return Ok(None) };
        let mut out = format!("# {}\n\n", info["title"].as_str().unwrap_or(""));
        for m in info["messages"].as_array().into_iter().flatten() {
            let role = m["role"].as_str().unwrap_or("");
            if !matches!(role, "user" | "assistant") || m["content"].as_str().unwrap_or("").trim().is_empty() {
                continue;
            }
            let who = if role == "user" { "**You**" } else { "**Jarvis**" };
            out.push_str(&format!("{who} — {}\n\n{}\n\n", &m["created_at"].as_str().unwrap_or("")[..16.min(m["created_at"].as_str().unwrap_or("").len())], m["content"].as_str().unwrap_or("")));
        }
        Ok(Some(out))
    }

    // -- turns --------------------------------------------------------------------
    #[allow(clippy::too_many_arguments)]
    #[allow(clippy::too_many_arguments)]
    pub fn add_turn(&self, role: &str, content: &str, surface: &str, model: &str, conversation_id: &str,
                    tool_calls: &Value, tool_call_id: &str, name: &str, attachments: &[String]) -> Result<()> {
        let stamp = now();
        let calls = if tool_calls.as_array().is_some_and(|a| !a.is_empty()) { tool_calls.to_string() } else { String::new() };
        let kept = if attachments.is_empty() { String::new() } else { json!(attachments).to_string() };
        self.with(|c| {
            if !conversation_id.is_empty() {
                let existing: Option<String> = c.query_row("SELECT title FROM conversations WHERE id = ?", [conversation_id], |r| r.get(0)).optional()?;
                let auto_title: String = if role == "user" {
                    content.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(72).collect()
                } else { String::new() };
                match existing {
                    None => { c.execute("INSERT INTO conversations (id, created_at, updated_at, surface, title, model, archived)
                        VALUES (?, ?, ?, ?, ?, ?, 0)", params![conversation_id, stamp, stamp, surface, auto_title, model])?; }
                    Some(title) => {
                        let title = if title.is_empty() { auto_title } else { title };
                        c.execute("UPDATE conversations SET updated_at = ?, title = ?, model = CASE WHEN ? <> '' THEN ? ELSE model END WHERE id = ?",
                            params![stamp, title, model, model, conversation_id])?;
                    }
                }
            }
            c.execute("INSERT INTO turns (created_at, surface, role, content, model, conversation_id, tool_calls_json, tool_call_id, name, attachments_json)
                VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)", params![stamp, surface, role, content, model, conversation_id, calls, tool_call_id, name, kept])?;
            Ok(())
        })
    }

    pub fn recent_turns(&self, limit: usize, conversation_id: Option<&str>) -> Result<Vec<Value>> {
        self.with(|c| {
            let mut rows: Vec<Value> = match conversation_id {
                Some(id) => c.prepare("SELECT * FROM turns WHERE conversation_id = ? ORDER BY id DESC LIMIT ?")?
                    .query_map(params![id, limit.max(1) as i64], turn_json)?.collect::<rusqlite::Result<_>>()?,
                None => c.prepare("SELECT * FROM turns ORDER BY id DESC LIMIT ?")?
                    .query_map([limit.max(1) as i64], turn_json)?.collect::<rusqlite::Result<_>>()?,
            };
            rows.reverse();
            Ok(rows)
        })
    }

    /// Best matching things said, over all conversations (full-text index, then similarity).
    pub fn search_turns(&self, query: &str, limit: usize) -> Result<Vec<Value>> {
        let toks = tokens(query);
        let Some(fts_query) = fts_match(query) else { return Ok(vec![]) };
        let rows: Vec<Value> = self.with(|c| {
            let mut stmt = c.prepare(
                "SELECT turns.* FROM turns_fts JOIN turns ON turns.id = turns_fts.rowid
                 WHERE turns_fts MATCH ? ORDER BY bm25(turns_fts) LIMIT 200")?;
            let rows = stmt.query_map([fts_query], turn_json)?.collect();
            rows
        })?;
        let mut scored: Vec<(f64, i64, Value)> = rows
            .into_iter()
            .map(|row| {
                let text = row["content"].as_str().unwrap_or("").to_string();
                let (hay, norm) = (text.to_lowercase(), normalize_ar(&text));
                let lex: f64 = toks.iter().collect::<std::collections::HashSet<_>>().iter()
                    .filter(|t| variants(t).iter().any(|v| hay.contains(v.as_str()) || norm.contains(v.as_str())))
                    .map(|t| if t.chars().count() > 4 { 2.0 } else { 1.0 })
                    .sum();
                (lex + semantic_similarity(query, &text), row["id"].as_i64().unwrap_or(0), row)
            })
            .filter(|(score, _, _)| *score > 0.0)
            .collect();
        scored.sort_by(|a, b| b.0.total_cmp(&a.0).then(b.1.cmp(&a.1)));
        Ok(scored.into_iter().take(limit.max(1)).map(|(_, _, v)| v).collect())
    }

    pub fn clear_turns(&self, conversation_id: &str) -> Result<usize> {
        self.with(|c| c.execute("DELETE FROM turns WHERE conversation_id = ?", [conversation_id]))
    }

    // -- facts --------------------------------------------------------------------
    /// Store a fact; returns (id, created). Repeating a fact only touches it.
    pub fn add_fact(&self, text: &str, tags: &str, source: &str, tier: &str) -> Result<(i64, bool)> {
        if !TIERS.contains(&tier) {
            anyhow::bail!("tier must be one of {}", TIERS.join(", "));
        }
        let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
        let stamp = now();
        self.with(|c| {
            if let Some(id) = c.query_row("SELECT id FROM facts WHERE text = ?", [&text], |r| r.get::<_, i64>(0)).optional()? {
                c.execute("UPDATE facts SET updated_at = ?, tags = CASE WHEN ? <> '' THEN ? ELSE tags END WHERE id = ?",
                    params![stamp, tags, tags, id])?;
                return Ok((id, false));
            }
            let expires = if tier == "working" {
                (Local::now() + chrono::Duration::hours(24)).to_rfc3339_opts(chrono::SecondsFormat::Secs, false)
            } else { String::new() };
            c.execute("INSERT INTO facts (created_at, updated_at, text, tags, source, tier, importance, expires_at)
                VALUES (?, ?, ?, ?, ?, ?, ?, ?)", params![stamp, stamp, text, tags, source, tier, default_importance(tier), expires])?;
            Ok((c.last_insert_rowid(), true))
        })
        .inspect(|(id, created)| {
            if *created {
                if let Err(e) = self.auto_link(*id) {
                    tracing::warn!("linking memory #{id}: {e}");
                }
            }
        })
    }

    pub fn list_facts(&self, limit: usize, offset: usize) -> Result<Vec<Value>> {
        self.with(|c| c.prepare("SELECT * FROM facts ORDER BY updated_at DESC LIMIT ? OFFSET ?")?
            .query_map(params![limit.max(1) as i64, offset as i64], fact_json)?.collect())
    }

    pub fn search_facts(&self, query: &str, limit: usize, include_archive: bool) -> Result<Vec<Value>> {
        let live = if include_archive { "1 = 1" } else { "tier <> 'archive'" };
        let toks = tokens(query);
        let rows: Vec<Value> = self.with(|c| {
            if toks.is_empty() {
                return c.prepare(&format!("SELECT * FROM facts WHERE {live} ORDER BY updated_at DESC LIMIT ?"))?
                    .query_map([limit.max(1) as i64], fact_json)?.collect();
            }
            c.prepare(&format!("SELECT * FROM facts WHERE {live} ORDER BY updated_at DESC LIMIT 400"))?
                .query_map([], fact_json)?.collect()
        })?;
        if toks.is_empty() {
            return Ok(rows);
        }
        let unique: std::collections::HashSet<&String> = toks.iter().collect();
        let mut scored: Vec<(f64, String, Value)> = rows
            .into_iter()
            .filter_map(|row| {
                let combined = format!("{} {}", row["text"].as_str().unwrap_or(""), row["tags"].as_str().unwrap_or(""));
                let (hay, norm) = (combined.to_lowercase(), normalize_ar(&combined));
                let lex: f64 = unique.iter()
                    .filter(|t| variants(t).iter().any(|v| hay.contains(v.as_str()) || norm.contains(v.as_str())))
                    .map(|t| if t.chars().count() > 4 { 2.0 } else { 1.0 })
                    .sum();
                let sem = semantic_similarity(query, &combined);
                // A fading memory needs a better match than a fresh one to be recalled.
                let total = (lex + sem * 2.0) * (0.6 + 0.4 * row["strength"].as_f64().unwrap_or(0.5));
                (lex > 0.0 || sem >= 0.28).then(|| (total, row["updated_at"].as_str().unwrap_or("").to_string(), row))
            })
            .collect();
        scored.sort_by(|a, b| b.0.total_cmp(&a.0).then(b.1.cmp(&a.1)));
        Ok(scored.into_iter().take(limit.max(1)).map(|(_, _, v)| v).collect())
    }

    pub fn fact(&self, id: i64) -> Result<Option<Value>> {
        self.with(|c| c.query_row("SELECT * FROM facts WHERE id = ?", [id], fact_json).optional())
    }

    /// New words for a fact (the user corrected it); an archived fact comes back.
    pub fn update_fact_text(&self, id: i64, text: &str) -> Result<bool> {
        let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
        if text.is_empty() {
            return Ok(false);
        }
        let changed = self.with(|c| c.execute("UPDATE facts SET text = ?, updated_at = ? WHERE id = ?", params![text, now(), id]))? > 0;
        if changed {
            self.restore(id)?;
        }
        Ok(changed)
    }

    pub fn forget(&self, id: i64) -> Result<bool> {
        self.with(|c| {
            c.execute("DELETE FROM fact_embeddings WHERE fact_id = ?", [id])?;
            c.execute("DELETE FROM fact_links WHERE a = ? OR b = ?", [id, id])?;
            c.execute("DELETE FROM graph_mentions WHERE kind = 'fact' AND ref = ?", [id.to_string()])?;
            Ok(c.execute("DELETE FROM facts WHERE id = ?", [id])? > 0)
        })
    }

    pub fn clear_facts(&self) -> Result<usize> {
        self.with(|c| {
            c.execute("DELETE FROM fact_embeddings", [])?;
            c.execute("DELETE FROM fact_links", [])?;
            c.execute("DELETE FROM graph_mentions WHERE kind = 'fact'", [])?;
            c.execute("DELETE FROM facts", [])
        })
    }

    pub fn set_tier(&self, id: i64, tier: &str) -> Result<bool> {
        if !TIERS.contains(&tier) {
            anyhow::bail!("unknown tier {tier}");
        }
        self.with(|c| {
            let current: Option<String> = c.query_row("SELECT tier FROM facts WHERE id = ?", [id], |r| r.get(0)).optional()?;
            let Some(current) = current else { return Ok(false) };
            let from = if tier == "archive" { current } else { String::new() };
            c.execute("UPDATE facts SET tier = ?, importance = ?, archived_from = ?, updated_at = ? WHERE id = ?",
                params![tier, default_importance(tier), from, now(), id])?;
            // Moved up or brought back: it is kept now, not only for today.
            if tier != "working" && tier != "archive" {
                c.execute("UPDATE facts SET expires_at = '' WHERE id = ?", [id])?;
            }
            Ok(true)
        })
    }

    pub fn restore(&self, id: i64) -> Result<String> {
        let row: Option<(String, String)> = self.with(|c| c.query_row(
            "SELECT tier, archived_from FROM facts WHERE id = ?", [id], |r| Ok((r.get(0)?, r.get(1)?))).optional())?;
        let (tier, origin) = row.ok_or_else(|| anyhow::anyhow!("no memory #{id}"))?;
        if tier != "archive" {
            return Ok(tier);
        }
        let target = match origin.as_str() { "" => "core", "working" => "episodic", other => other }.to_string();
        self.set_tier(id, &target)?;
        Ok(target)
    }

    pub fn stats(&self) -> Result<Value> {
        self.with(|c| {
            let count = |sql: &str| c.query_row(sql, [], |r| r.get::<_, i64>(0));
            let mut tiers = serde_json::Map::new();
            for tier in TIERS {
                tiers.insert((*tier).into(), json!(c.query_row("SELECT COUNT(*) FROM facts WHERE tier = ?", [tier], |r| r.get::<_, i64>(0))?));
            }
            Ok(json!({"facts": count("SELECT COUNT(*) FROM facts")?, "turns": count("SELECT COUNT(*) FROM turns")?,
                "conversations": count("SELECT COUNT(*) FROM conversations")?,
                "council_runs": count("SELECT COUNT(*) FROM council_runs")?, "tiers": tiers}))
        })
    }

    // -- council runs -------------------------------------------------------------
    pub fn save_council_run(&self, run: &CouncilRecord) -> Result<()> {
        self.with(|c| {
            c.execute(
                "INSERT OR REPLACE INTO council_runs (id, created_at, conversation_id, task, mode, cwd, \
                 rounds, seconds, final, proposals_json, critiques_json, transcript) \
                 VALUES (?, ?, '', ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                params![run.id, now(), run.task, run.mode, run.cwd, run.rounds, run.seconds, run.final_answer,
                    run.proposals.to_string(), run.critiques.to_string(), run.transcript],
            )
        })?;
        Ok(())
    }

    /// The newest council runs, without their transcripts.
    pub fn list_council_runs(&self, limit: usize) -> Result<Vec<Value>> {
        self.with(|c| {
            let mut stmt = c.prepare("SELECT * FROM council_runs ORDER BY created_at DESC LIMIT ?")?;
            let rows = stmt.query_map([limit.clamp(1, 100) as i64], |row| {
                let mut run = council_json(row)?;
                let object = run.as_object_mut().expect("an object");
                let proposals = object.remove("proposals").unwrap_or_default();
                let critiques = object.remove("critiques").unwrap_or_default();
                object.remove("transcript");
                object.insert("proposals_count".into(), json!(proposals.as_array().map_or(0, Vec::len)));
                object.insert("critiques_count".into(), json!(critiques.as_array().map_or(0, Vec::len)));
                Ok(run)
            })?;
            rows.collect()
        })
    }

    pub fn get_council_run(&self, id: &str) -> Result<Option<Value>> {
        self.with(|c| c.query_row("SELECT * FROM council_runs WHERE id = ?", [id], council_json).optional())
    }
}

/// A finished council debate, as it is archived.
pub struct CouncilRecord {
    pub id: String,
    pub task: String,
    pub mode: String,
    pub cwd: String,
    pub rounds: u32,
    pub seconds: f64,
    pub final_answer: String,
    pub proposals: Value,
    pub critiques: Value,
    pub transcript: String,
}

fn council_json(row: &Row) -> rusqlite::Result<Value> {
    let parse = |column: &str| -> rusqlite::Result<Value> {
        Ok(serde_json::from_str(&row.get::<_, String>(column)?).unwrap_or(json!([])))
    };
    let proposals = parse("proposals_json")?;
    let patch_members: Vec<&str> = proposals
        .as_array()
        .into_iter()
        .flatten()
        .filter(|p| !p["diff"].as_str().unwrap_or("").trim().is_empty())
        .map(|p| p["member"].as_str().unwrap_or(""))
        .collect();
    Ok(json!({
        "id": row.get::<_, String>("id")?, "created_at": row.get::<_, String>("created_at")?,
        "conversation_id": row.get::<_, String>("conversation_id")?, "task": row.get::<_, String>("task")?,
        "mode": row.get::<_, String>("mode")?, "cwd": row.get::<_, String>("cwd")?,
        "rounds": row.get::<_, i64>("rounds")?, "seconds": row.get::<_, f64>("seconds")?,
        "final": row.get::<_, String>("final")?, "critiques": parse("critiques_json")?,
        "transcript": row.get::<_, String>("transcript")?,
        "has_patch": !patch_members.is_empty(), "patch_members": patch_members, "proposals": proposals,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> (tempfile::TempDir, MemoryStore) {
        let dir = tempfile::tempdir().unwrap();
        let store = MemoryStore::open(&dir.path().join("memory.db"), 5).unwrap();
        (dir, store)
    }

    #[test]
    fn facts_and_recall() {
        let (_d, m) = store();
        let (id, created) = m.add_fact("أعمل مهندس برمجيات في عمّان", "work", "user", "core").unwrap();
        assert!(created);
        assert!(!m.add_fact("أعمل  مهندس برمجيات في عمّان", "", "user", "core").unwrap().1);
        m.add_fact("لون سيارتي أزرق", "", "user", "core").unwrap();
        let found = m.search_facts("ما هي وظيفتي", 5, false).unwrap();
        assert_eq!(found[0]["id"], id);
        assert!(m.recall_block("سيارتي", "", 5).contains("أزرق"));
        m.set_tier(id, "archive").unwrap();
        assert!(m.search_facts("مهندس", 5, false).unwrap().is_empty());
        assert_eq!(m.restore(id).unwrap(), "core");
        assert!(m.forget(id).unwrap());
        assert_eq!(m.stats().unwrap()["facts"], 1);
    }

    #[test]
    fn conversations_and_turn_search() {
        let (_d, m) = store();
        let conv = m.ensure_conversation(None, "web", "x/y").unwrap();
        let cid = conv["id"].as_str().unwrap().to_string();
        m.add_turn("user", "اشتريت حليب وخبز", "web", "x/y", &cid, &json!([]), "", "", &["/k/image-1.png".into()]).unwrap();
        m.add_turn("assistant", "تمام", "web", "x/y", &cid, &json!([]), "", "", &[]).unwrap();
        let list = m.list_conversations(None, 10, false).unwrap();
        assert_eq!(list[0]["turns"], 2);
        assert_eq!(list[0]["title"], "اشتريت حليب وخبز");
        let hits = m.search_turns("الحليب", 5).unwrap();
        assert_eq!(hits.len(), 1);
        let turns = m.recent_turns(10, Some(&cid)).unwrap();
        assert_eq!(turns.len(), 2);
        assert_eq!(turns[0]["attachments"], json!(["/k/image-1.png"]));
        assert_eq!(turns[1]["attachments"], json!([]));
        assert!(m.export_markdown(&cid).unwrap().unwrap().contains("حليب"));
        assert!(m.delete_conversation(&cid).unwrap());
    }
}
