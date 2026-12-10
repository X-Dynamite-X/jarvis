//! Tokens, cost and latency of every model call, kept in `<data>/usage.db`.
//!
//! Every provider reports each request here when it ends: provider, model, role (chat,
//! council, task, digest…), input/output/cached tokens, time to the first token and
//! total time. Nothing of what was said is stored.
//!
//! Cost comes from a local price list you can edit, `<data>/prices.json`:
//!
//! ```json
//! {"as_of": "2026-11-01",
//!  "models": {"anthropic/claude-sonnet-5-5": {"input": 3.0, "output": 15.0, "cached": 0.3}}}
//! ```
//!
//! Prices are US dollars per million tokens. A model with no price shows its cost as
//! unknown (null), never as zero, except models that run on this machine (Ollama, not
//! "…cloud"), which cost nothing. Same file and table as the Python version.

use std::collections::HashMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Instant;

use chrono::{Datelike, Local, TimeZone};
use rusqlite::Connection;
use serde_json::{json, Value};

use crate::providers::Usage;

pub const USAGE_FILE: &str = "usage.db";
pub const PRICES_FILE: &str = "prices.json";

tokio::task_local! {
    static ROLE: &'static str;
}

/// Run `work` with its model calls counted under `role` ("council", "task"…).
pub async fn with_role<F: Future>(role: &'static str, work: F) -> F::Output {
    ROLE.scope(role, work).await
}

/// What the current call is for: "chat" unless a caller said otherwise.
pub fn current_role() -> &'static str {
    ROLE.try_with(|role| *role).unwrap_or("chat")
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Price {
    pub input: f64,
    pub output: f64,
    pub cached: Option<f64>,
}

/// Dollars for one call, or None without a price.
pub fn cost(price: Option<&Price>, input: u64, output: u64, cached: u64) -> Option<f64> {
    let price = price?;
    let uncached = input.saturating_sub(cached) as f64;
    let cached_rate = price.cached.unwrap_or(price.input);
    Some((uncached * price.input + cached as f64 * cached_rate + output as f64 * price.output) / 1e6)
}

fn round_to(value: f64, places: i32) -> f64 {
    let scale = 10f64.powi(places);
    (value * scale).round() / scale
}

pub struct UsageLog {
    path: PathBuf,
    lock: Mutex<()>,
}

impl UsageLog {
    pub fn open(path: &Path) -> rusqlite::Result<Self> {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let log = Self { path: path.to_path_buf(), lock: Mutex::new(()) };
        log.connect()?.execute_batch(
            "CREATE TABLE IF NOT EXISTS usage (
                id INTEGER PRIMARY KEY,
                ts REAL NOT NULL,
                provider TEXT NOT NULL,
                model TEXT NOT NULL,
                role TEXT NOT NULL,
                input_tokens INTEGER NOT NULL DEFAULT 0,
                output_tokens INTEGER NOT NULL DEFAULT 0,
                cached_tokens INTEGER NOT NULL DEFAULT 0,
                first_token_ms INTEGER,
                total_ms INTEGER,
                cost_usd REAL,
                local INTEGER NOT NULL DEFAULT 0
            );
            CREATE INDEX IF NOT EXISTS usage_ts ON usage(ts);",
        )?;
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
        Ok(log)
    }

    fn connect(&self) -> rusqlite::Result<Connection> {
        let conn = Connection::open(&self.path)?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        Ok(conn)
    }

    /// (as of, price by "provider/model" or "model").
    pub fn prices(&self) -> (String, HashMap<String, Price>) {
        let path = self.path.with_file_name(PRICES_FILE);
        let Some(data) = std::fs::read_to_string(path).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()) else {
            return (String::new(), HashMap::new());
        };
        let number = |v: &Value| v.as_f64().or_else(|| v.as_str()?.trim().parse().ok());
        let mut table = HashMap::new();
        for (reference, item) in data["models"].as_object().into_iter().flatten() {
            let (Some(input), Some(output)) = (number(&item["input"]), number(&item["output"])) else { continue };
            let cached = match &item["cached"] {
                Value::Null => None,
                other => match number(other) {
                    Some(c) => Some(c),
                    None => continue,
                },
            };
            table.insert(reference.clone(), Price { input, output, cached });
        }
        let as_of = match &data["as_of"] {
            Value::String(s) => s.clone(),
            Value::Null | Value::Bool(false) => String::new(),
            other => other.to_string(),
        };
        (as_of, table)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn record(
        &self,
        provider: &str,
        model: &str,
        role: &str,
        usage: Usage,
        first_token_ms: Option<i64>,
        total_ms: Option<i64>,
        local: bool,
    ) -> rusqlite::Result<()> {
        let spent = if local {
            Some(0.0)
        } else {
            let (_, table) = self.prices();
            let price = table.get(&format!("{provider}/{model}")).or_else(|| table.get(model));
            cost(price, usage.input_tokens, usage.output_tokens, usage.cached_tokens)
        };
        let _guard = self.lock.lock().unwrap();
        self.connect()?.execute(
            "INSERT INTO usage (ts, provider, model, role, input_tokens, output_tokens, \
             cached_tokens, first_token_ms, total_ms, cost_usd, local) VALUES (?,?,?,?,?,?,?,?,?,?,?)",
            rusqlite::params![
                crate::events::now(), provider, model, role, usage.input_tokens as i64, usage.output_tokens as i64,
                usage.cached_tokens as i64, first_token_ms, total_ms, spent, i64::from(local),
            ],
        )?;
        Ok(())
    }

    /// Totals and per-model rows for [since, until). An unknown cost stays visible.
    pub fn summary(&self, since: f64, until: Option<f64>) -> rusqlite::Result<Value> {
        let until = until.unwrap_or_else(|| crate::events::now() + 1.0);
        let conn = self.connect()?;
        let mut statement = conn.prepare(
            "SELECT provider || '/' || model AS ref, role, COUNT(*) AS calls, \
             SUM(input_tokens), SUM(output_tokens), SUM(cached_tokens), SUM(cost_usd), \
             SUM(cost_usd IS NULL), AVG(first_token_ms), AVG(total_ms) FROM usage \
             WHERE ts >= ? AND ts < ? GROUP BY ref, role ORDER BY calls DESC",
        )?;
        let models = statement
            .query_map([since, until], |r| {
                let calls: i64 = r.get(2)?;
                let unpriced: i64 = r.get(7)?;
                let cost: Option<f64> = r.get(6)?;
                let average = |i: usize| -> rusqlite::Result<Value> {
                    Ok(r.get::<_, Option<f64>>(i)?.map_or(Value::Null, |ms| json!(ms as i64)))
                };
                Ok(json!({
                    "model": r.get::<_, String>(0)?,
                    "role": r.get::<_, String>(1)?,
                    "calls": calls,
                    "input_tokens": r.get::<_, Option<i64>>(3)?.unwrap_or(0),
                    "output_tokens": r.get::<_, Option<i64>>(4)?.unwrap_or(0),
                    "cached_tokens": r.get::<_, Option<i64>>(5)?.unwrap_or(0),
                    "cost_usd": if unpriced == calls { Value::Null } else { json!(round_to(cost.unwrap_or(0.0), 6)) },
                    "cost_complete": unpriced == 0,
                    "avg_first_token_ms": average(8)?,
                    "avg_total_ms": average(9)?,
                }))
            })?
            .collect::<rusqlite::Result<Vec<Value>>>()?;
        let total = |key: &str| models.iter().map(|m| m[key].as_i64().unwrap_or(0)).sum::<i64>();
        let known: Vec<f64> = models.iter().filter_map(|m| m["cost_usd"].as_f64()).collect();
        Ok(json!({
            "calls": total("calls"),
            "input_tokens": total("input_tokens"),
            "output_tokens": total("output_tokens"),
            "cached_tokens": total("cached_tokens"),
            "cost_usd": if known.is_empty() { Value::Null } else { json!(round_to(known.iter().sum(), 6)) },
            "cost_complete": models.iter().all(|m| m["cost_complete"] == true),
            "models": models,
        }))
    }

    /// Known dollars spent since `since` (unpriced calls count as zero here).
    pub fn spent(&self, since: f64) -> f64 {
        self.connect()
            .and_then(|c| c.query_row("SELECT COALESCE(SUM(cost_usd), 0) FROM usage WHERE ts >= ?", [since], |r| r.get(0)))
            .unwrap_or(0.0)
    }
}

/// Midnight today, local time, as seconds since the epoch.
pub fn day_start() -> f64 {
    let today = Local::now().date_naive().and_hms_opt(0, 0, 0).unwrap_or_default();
    Local.from_local_datetime(&today).earliest().map_or(0.0, |t| t.timestamp() as f64)
}

/// The first of this month, local time.
pub fn month_start() -> f64 {
    let first = Local::now().date_naive().with_day(1).and_then(|d| d.and_hms_opt(0, 0, 0)).unwrap_or_default();
    Local.from_local_datetime(&first).earliest().map_or(0.0, |t| t.timestamp() as f64)
}

pub fn days_ago(days: i64) -> f64 {
    (chrono::Utc::now() - chrono::Duration::days(days)).timestamp_millis() as f64 / 1000.0
}

/// "day" | "week" | "month" → where it starts.
pub fn period_start(period: &str) -> f64 {
    match period {
        "month" => month_start(),
        "week" => days_ago(7),
        _ => day_start(),
    }
}

// -- the process-wide log ---------------------------------------------------------

static LOG: RwLock<Option<Arc<UsageLog>>> = RwLock::new(None);

/// Keep the log in `<data>/usage.db` from now on.
pub fn configure(data: &Path) -> Option<Arc<UsageLog>> {
    let log = match UsageLog::open(&data.join(USAGE_FILE)) {
        Ok(log) => Arc::new(log),
        Err(e) => {
            tracing::warn!("usage log unavailable: {e}");
            return None;
        }
    };
    *LOG.write().unwrap() = Some(log.clone());
    Some(log)
}

pub fn current() -> Option<Arc<UsageLog>> {
    LOG.read().unwrap().clone()
}

/// Called when a request ends. Never fails: accounting must not break a reply.
pub fn record_usage(provider: &str, model: &str, role: &str, usage: Usage, started: Instant, first: Option<Instant>, local: bool) {
    let Some(log) = current() else { return };
    let total = started.elapsed().as_millis() as i64;
    let first = first.map(|f| f.duration_since(started).as_millis() as i64);
    let (provider, model, role) = (provider.to_string(), model.to_string(), role.to_string());
    let write = move || {
        if let Err(e) = log.record(&provider, &model, &role, usage, first, Some(total), local) {
            tracing::warn!("recording usage failed: {e}");
        }
    };
    match tokio::runtime::Handle::try_current() {
        Ok(handle) => drop(handle.spawn_blocking(write)),
        Err(_) => write(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn costs_and_summary() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join(PRICES_FILE),
            r#"{"as_of": "2026-11-01", "models": {"anthropic/claude": {"input": 3, "output": 15, "cached": 0.3},
                "gpt": {"input": "1", "output": 2}, "bad": {"input": "x", "output": 1}}}"#,
        )
        .unwrap();
        let log = UsageLog::open(&dir.path().join(USAGE_FILE)).unwrap();
        let (as_of, prices) = log.prices();
        assert_eq!((as_of.as_str(), prices.len()), ("2026-11-01", 2));
        let usage = |i, o, c| Usage { input_tokens: i, output_tokens: o, cached_tokens: c };
        log.record("anthropic", "claude", "chat", usage(1_000_000, 100_000, 500_000), Some(300), Some(2000), false).unwrap();
        log.record("openai", "gpt", "council", usage(1000, 1000, 0), None, Some(100), false).unwrap();
        log.record("groq", "llama", "chat", usage(10, 10, 0), None, None, false).unwrap();
        log.record("ollama", "qwen3", "chat", usage(10, 10, 0), None, None, true).unwrap();
        let data = log.summary(0.0, None).unwrap();
        assert_eq!(data["calls"], 4);
        assert_eq!(data["cost_usd"], 3.153); // 1.5 + 0.15 + 1.5 + 0.003
        assert_eq!(data["cost_complete"], false);
        let groq = data["models"].as_array().unwrap().iter().find(|m| m["model"] == "groq/llama").unwrap();
        assert_eq!((groq["cost_usd"].is_null(), groq["avg_first_token_ms"].is_null()), (true, true));
        assert!((log.spent(0.0) - 3.153).abs() < 1e-9);
    }

    #[tokio::test]
    async fn the_role_follows_the_task() {
        assert_eq!(current_role(), "chat");
        assert_eq!(with_role("council", async { current_role() }).await, "council");
    }
}
