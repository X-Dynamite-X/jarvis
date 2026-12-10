//! A lasting record of what Jarvis did on this machine, and who allowed it.
//!
//! One row per tool call (and per approval asked outside a tool call, like a Hermes
//! command): when, which tool, its arguments with secrets masked, the risk, the decision,
//! who decided (the permission mode, you on the dashboard or in the terminal, or a timeout),
//! whether it worked, and how long it took.
//!
//! Each row carries the SHA-256 of the row before it, so editing or deleting a row in the
//! middle breaks the chain and `jarvis audit verify` points at it. Rows older than 90 days
//! are dropped. In incognito mode a row keeps only the tool and the decision, never the
//! arguments. The file is the same `audit.db` as the Python version's.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use rusqlite::{params_from_iter, Connection, OptionalExtension};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::pyjson;
use crate::redact::redact;

pub const AUDIT_FILE: &str = "audit.db";
const KEEP_DAYS: i64 = 90;
const MAX_ARGS: usize = 4000;
const MAX_DETAIL: usize = 300;
const FIELDS: [&str; 11] =
    ["at", "kind", "tool", "arguments", "risk", "decision", "decided_by", "ok", "detail", "seconds", "source"];

/// What one row says; `at` and the chain are added when it is written.
#[derive(Debug, Clone, Default)]
pub struct Entry {
    pub kind: &'static str,
    pub tool: String,
    pub arguments: Value,
    pub risk: String,
    pub decision: String,
    pub decided_by: String,
    pub ok: Option<bool>,
    pub detail: String,
    pub seconds: Option<f64>,
    pub source: String,
}

/// The hash of a row, chained to the one before it.
pub fn row_hash(prev: &str, row: &serde_json::Map<String, Value>) -> String {
    let mut items = vec![Value::from(prev)];
    items.extend(FIELDS.iter().map(|f| row.get(*f).cloned().unwrap_or(Value::Null)));
    let body = pyjson::dumps(&Value::Array(items));
    Sha256::digest(body.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

/// Python's `round(x, 3)`, as a JSON number.
fn round3(seconds: f64) -> Value {
    json!((seconds * 1000.0).round() / 1000.0)
}

fn now_iso() -> String {
    chrono::Utc::now().format("%Y-%m-%dT%H:%M:%S%.3f+00:00").to_string()
}

fn cut(text: &str, limit: usize) -> String {
    text.chars().take(limit).collect()
}

#[derive(Clone)]
pub struct AuditLog {
    path: PathBuf,
    incognito: Arc<AtomicBool>,
    lock: Arc<Mutex<()>>,
}

impl AuditLog {
    pub fn new(path: &Path, incognito: Arc<AtomicBool>) -> Self {
        Self { path: path.to_path_buf(), incognito, lock: Arc::default() }
    }

    fn connect(&self) -> rusqlite::Result<Connection> {
        if let Some(parent) = self.path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if !self.path.exists() {
            use std::os::unix::fs::OpenOptionsExt;
            let _ = std::fs::OpenOptions::new().write(true).create(true).truncate(false).mode(0o600).open(&self.path);
        }
        let conn = Connection::open(&self.path)?;
        conn.busy_timeout(std::time::Duration::from_secs(10))?;
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS audit (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                at TEXT NOT NULL, kind TEXT NOT NULL, tool TEXT NOT NULL,
                arguments TEXT NOT NULL, risk TEXT NOT NULL, decision TEXT NOT NULL,
                decided_by TEXT NOT NULL, ok INTEGER, detail TEXT NOT NULL,
                seconds REAL, source TEXT NOT NULL,
                prev TEXT NOT NULL, hash TEXT NOT NULL);
             CREATE INDEX IF NOT EXISTS audit_tool ON audit(tool, id);",
        )?;
        Ok(conn)
    }

    fn arguments(&self, arguments: &Value) -> String {
        if self.incognito.load(Ordering::Relaxed) {
            return "(incognito)".into();
        }
        let arguments = if arguments.is_null() { json!({}) } else { arguments.clone() };
        let text = redact(&pyjson::dumps(&arguments));
        if text.chars().count() <= MAX_ARGS { text } else { cut(&text, MAX_ARGS) + "…" }
    }

    /// Write one row; its id.
    pub fn write(&self, entry: &Entry) -> rusqlite::Result<i64> {
        let detail = if self.incognito.load(Ordering::Relaxed) { String::new() } else { cut(&redact(&entry.detail), MAX_DETAIL) };
        let row: serde_json::Map<String, Value> = [
            ("at", json!(now_iso())),
            ("kind", json!(entry.kind)),
            ("tool", json!(entry.tool)),
            ("arguments", json!(self.arguments(&entry.arguments))),
            ("risk", json!(entry.risk)),
            ("decision", json!(entry.decision)),
            ("decided_by", json!(entry.decided_by)),
            ("ok", entry.ok.map_or(Value::Null, |ok| json!(i64::from(ok)))),
            ("detail", json!(detail)),
            ("seconds", entry.seconds.map_or(Value::Null, round3)),
            ("source", json!(entry.source)),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect();
        let _guard = self.lock.lock().unwrap();
        let conn = self.connect()?;
        let prev: String = conn
            .query_row("SELECT hash FROM audit ORDER BY id DESC LIMIT 1", [], |r| r.get(0))
            .optional()?
            .unwrap_or_default();
        let digest = row_hash(&prev, &row);
        let mut values: Vec<rusqlite::types::Value> = FIELDS.iter().map(|f| sql_value(&row[*f])).collect();
        values.push(prev.into());
        values.push(digest.into());
        let marks = vec!["?"; FIELDS.len() + 2].join(", ");
        conn.execute(&format!("INSERT INTO audit ({}, prev, hash) VALUES ({marks})", FIELDS.join(", ")), params_from_iter(values))?;
        Ok(conn.last_insert_rowid())
    }

    /// Write a row without ever stopping the action it describes.
    pub async fn record(&self, entry: Entry) {
        let log = self.clone();
        let written = tokio::task::spawn_blocking(move || log.write(&entry)).await;
        if let Ok(Err(e)) = written {
            tracing::warn!("audit row not written: {e}");
        }
    }

    pub fn prune(&self, days: i64) -> rusqlite::Result<usize> {
        let cutoff = (chrono::Utc::now() - chrono::Duration::days(days)).format("%Y-%m-%dT%H:%M:%S%.6f+00:00").to_string();
        let _guard = self.lock.lock().unwrap();
        self.connect()?.execute("DELETE FROM audit WHERE at < ?", [cutoff])
    }

    pub fn prune_old(&self) -> rusqlite::Result<usize> {
        self.prune(KEEP_DAYS)
    }

    /// The newest rows first, filtered by tool, decision and a search in the text.
    pub fn rows(&self, tool: &str, query: &str, decision: &str, limit: i64) -> rusqlite::Result<Vec<Value>> {
        let mut clauses = Vec::new();
        let mut values: Vec<String> = Vec::new();
        if !tool.is_empty() {
            clauses.push("tool = ?");
            values.push(tool.into());
        }
        if !decision.is_empty() {
            clauses.push("decision = ?");
            values.push(decision.into());
        }
        if !query.is_empty() {
            clauses.push("(tool LIKE ? OR arguments LIKE ? OR detail LIKE ?)");
            values.extend(std::iter::repeat_n(format!("%{query}%"), 3));
        }
        let filter = if clauses.is_empty() { String::new() } else { format!("WHERE {}", clauses.join(" AND ")) };
        let mut params: Vec<rusqlite::types::Value> = values.into_iter().map(Into::into).collect();
        params.push(limit.clamp(1, 1000).into());
        let conn = self.connect()?;
        let mut statement = conn.prepare(&format!("SELECT * FROM audit {filter} ORDER BY id DESC LIMIT ?"))?;
        let found = statement.query_map(params_from_iter(params), row_json)?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(found
            .into_iter()
            .map(|mut row| {
                row["ok"] = row["ok"].as_i64().map_or(Value::Null, |ok| json!(ok != 0));
                row
            })
            .collect())
    }

    /// (intact, rows checked, id of the first broken row or 0).
    pub fn verify(&self) -> rusqlite::Result<(bool, usize, i64)> {
        let conn = self.connect()?;
        let mut statement = conn.prepare("SELECT * FROM audit ORDER BY id")?;
        let found = statement.query_map([], row_json)?.collect::<rusqlite::Result<Vec<_>>>()?;
        let mut prev: Option<String> = None;
        for row in &found {
            let id = row["id"].as_i64().unwrap_or(0);
            let own_prev = row["prev"].as_str().unwrap_or("");
            // The oldest kept row may follow a pruned one: its own link is taken as given.
            if prev.as_deref().is_some_and(|p| p != own_prev) {
                return Ok((false, found.len(), id));
            }
            let fields = row.as_object().cloned().unwrap_or_default();
            if row_hash(own_prev, &fields) != row["hash"].as_str().unwrap_or("") {
                return Ok((false, found.len(), id));
            }
            prev = row["hash"].as_str().map(str::to_string);
        }
        Ok((true, found.len(), 0))
    }
}

fn sql_value(value: &Value) -> rusqlite::types::Value {
    match value {
        Value::Null => rusqlite::types::Value::Null,
        Value::Number(n) if n.is_f64() => n.as_f64().unwrap_or_default().into(),
        Value::Number(n) => n.as_i64().unwrap_or_default().into(),
        Value::String(s) => s.clone().into(),
        other => other.to_string().into(),
    }
}

fn row_json(row: &rusqlite::Row) -> rusqlite::Result<Value> {
    let mut out = serde_json::Map::new();
    for (i, name) in row.as_ref().column_names().iter().enumerate() {
        let value = match row.get_ref(i)? {
            rusqlite::types::ValueRef::Null => Value::Null,
            rusqlite::types::ValueRef::Integer(n) => json!(n),
            rusqlite::types::ValueRef::Real(f) => json!(f),
            rusqlite::types::ValueRef::Text(t) | rusqlite::types::ValueRef::Blob(t) => json!(String::from_utf8_lossy(t)),
        };
        out.insert(name.to_string(), value);
    }
    Ok(Value::Object(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(tool: &str, ok: bool) -> Entry {
        Entry {
            kind: "call",
            tool: tool.into(),
            arguments: json!({"path": "/tmp/x", "b": 1}),
            risk: "write".into(),
            decision: "allowed".into(),
            decided_by: "auto (balanced)".into(),
            ok: Some(ok),
            detail: if ok { String::new() } else { "error: nope".into() },
            seconds: Some(0.12345),
            source: "dashboard".into(),
        }
    }

    #[test]
    fn rows_chain_and_tampering_is_found() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(AUDIT_FILE);
        let log = AuditLog::new(&path, Arc::default());
        log.write(&entry("write_file", true)).unwrap();
        log.write(&entry("run_shell", false)).unwrap();
        log.write(&entry("read_file", true)).unwrap();
        assert_eq!(log.verify().unwrap(), (true, 3, 0));
        let rows = log.rows("", "shell", "", 10).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["ok"], false);
        assert_eq!(rows[0]["arguments"], r#"{"b": 1, "path": "/tmp/x"}"#);
        assert_eq!(rows[0]["seconds"], 0.123);
        Connection::open(&path).unwrap().execute("UPDATE audit SET tool = 'x' WHERE id = 2", []).unwrap();
        assert_eq!(log.verify().unwrap(), (false, 3, 2));
    }

    #[test]
    fn incognito_keeps_no_arguments() {
        let dir = tempfile::tempdir().unwrap();
        let log = AuditLog::new(&dir.path().join(AUDIT_FILE), Arc::new(AtomicBool::new(true)));
        log.write(&entry("run_shell", false)).unwrap();
        let rows = log.rows("run_shell", "", "", 5).unwrap();
        assert_eq!((rows[0]["arguments"].as_str(), rows[0]["detail"].as_str()), (Some("(incognito)"), Some("")));
    }
}
