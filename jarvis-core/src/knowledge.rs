//! A lasting index of the folders you choose, searched by words and by meaning.
//!
//! - Only folders you name (`[knowledge] folders` or `jarvis index add`) — never your whole
//!   home. `.git`, `node_modules`, caches, hidden folders and secret files are skipped.
//! - Each file is split with the same readers as "ask about a file" (PDF pages, Word,
//!   Excel sheets, PowerPoint slides, text) and stored with where each passage is.
//! - Re-indexing is incremental: a file is read again only when its size or time changed
//!   *and* its content hash differs; files that disappeared leave the index.
//! - Search = full-text (bm25, Arabic normalized with word stems) fused with embedding
//!   similarity when an embedding model is set (Reciprocal Rank Fusion). Every hit names
//!   its file and page; weak results give "not found" instead of a guess.
//! - Files are read one at a time off the async threads, so voice and chat stay responsive.

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use futures::future::BoxFuture;
use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::config::Settings;
use crate::permissions::Risk;
use crate::textsim::{fts_index_text, normalize_ar, tokens, variants};
use crate::tools::{arg_i64, arg_str, paths, Registry, Tool};

pub const DB_FILE: &str = "knowledge.db";
pub const FOLDERS_FILE: &str = "knowledge_folders.json";
const MAX_FILE: u64 = 40_000_000;
const SKIP_DIRS: [&str; 13] = [
    ".git", "node_modules", "__pycache__", ".venv", "venv", ".cache", "dist", "build", ".tox",
    ".mypy_cache", ".pytest_cache", ".ruff_cache", ".idea",
];
const TEXT_SUFFIXES: [&str; 28] = [
    "txt", "md", "markdown", "rst", "csv", "tsv", "json", "yaml", "yml", "toml", "ini", "html", "htm",
    "xml", "py", "js", "ts", "java", "c", "cpp", "h", "go", "rs", "sh", "sql", "tex", "org", "log",
];
const DOC_SUFFIXES: [&str; 5] = ["pdf", "docx", "xlsx", "xlsm", "pptx"];
const RRF_K: f64 = 60.0;
/// Below this a meaning-only match is not trusted.
const MIN_SIMILARITY: f32 = 0.35;
/// On battery: one update at most every ten minutes.
const BATTERY_GAP: Duration = Duration::from_secs(600);

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS files (
    path TEXT PRIMARY KEY, sha TEXT NOT NULL, mtime REAL NOT NULL, size INTEGER NOT NULL,
    indexed_at REAL NOT NULL, chunks INTEGER NOT NULL DEFAULT 0, error TEXT NOT NULL DEFAULT ''
);
CREATE TABLE IF NOT EXISTS chunks (
    id INTEGER PRIMARY KEY, path TEXT NOT NULL, place TEXT NOT NULL, text TEXT NOT NULL,
    vector BLOB
);
CREATE INDEX IF NOT EXISTS chunks_path ON chunks(path);
CREATE VIRTUAL TABLE IF NOT EXISTS chunks_fts
    USING fts5(body, tokenize='unicode61 remove_diacritics 2');
";

/// Vectors for texts, in order; None when the model cannot give them.
pub type EmbedFn = Arc<dyn Fn(Vec<String>) -> BoxFuture<'static, Option<Vec<Vec<f32>>>> + Send + Sync>;

#[derive(Debug, Clone, PartialEq)]
pub struct Hit {
    pub path: String,
    pub place: String,
    pub text: String,
    pub score: f64,
}

impl Hit {
    pub fn cite(&self) -> String {
        format!("{} · {}", self.path, self.place)
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Serialize)]
pub struct Counts {
    pub indexed: usize,
    pub unchanged: usize,
    pub removed: usize,
    pub failed: usize,
}

/// A text or document file that holds no secrets.
pub fn indexable(path: &Path) -> bool {
    let suffix = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase();
    (TEXT_SUFFIXES.contains(&suffix.as_str()) || DOC_SUFFIXES.contains(&suffix.as_str()))
        && !paths::is_sensitive_path(path)
}

fn sha_of(path: &Path) -> std::io::Result<String> {
    use std::io::Read;
    let mut file = std::fs::File::open(path)?;
    let mut digest = Sha256::new();
    let mut block = vec![0u8; 1 << 16];
    loop {
        match file.read(&mut block)? {
            0 => break,
            n => digest.update(&block[..n]),
        }
    }
    Ok(digest.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// Seconds since the epoch, as Python's `st_mtime`.
fn mtime_of(meta: &std::fs::Metadata) -> f64 {
    meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0.0, |d| d.as_secs_f64())
}

fn to_blob(vector: &[f32]) -> Vec<u8> {
    vector.iter().flat_map(|v| v.to_le_bytes()).collect()
}

fn from_blob(blob: &[u8]) -> Vec<f32> {
    blob.chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect()
}

/// What is known of one indexed file.
struct Known {
    sha: String,
    mtime: f64,
    size: u64,
}

/// The database file; each use opens its own connection (calls come from many threads).
#[derive(Clone)]
struct Db(PathBuf);

impl Db {
    fn open(&self) -> rusqlite::Result<Connection> {
        let conn = Connection::open(&self.0)?;
        conn.busy_timeout(Duration::from_secs(10))?;
        Ok(conn)
    }

    fn known(&self) -> rusqlite::Result<HashMap<String, Known>> {
        let conn = self.open()?;
        let mut stmt = conn.prepare("SELECT path, sha, mtime, size FROM files")?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, Known { sha: r.get(1)?, mtime: r.get(2)?, size: r.get::<_, i64>(3)? as u64 })))?;
        rows.collect()
    }

    fn drop_rows(conn: &Connection, path: &str) -> rusqlite::Result<()> {
        conn.execute("DELETE FROM chunks_fts WHERE rowid IN (SELECT id FROM chunks WHERE path = ?)", [path])?;
        conn.execute("DELETE FROM chunks WHERE path = ?", [path])?;
        Ok(())
    }

    fn store(&self, path: &str, meta: (f64, u64), sha: &str, passages: &[(String, String)], vectors: Option<&[Vec<f32>]>) -> rusqlite::Result<()> {
        let mut conn = self.open()?;
        let tx = conn.transaction()?;
        Self::drop_rows(&tx, path)?;
        let name = Path::new(path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        for (index, (place, text)) in passages.iter().enumerate() {
            let blob = vectors.and_then(|v| v.get(index)).map(|v| to_blob(v));
            tx.execute("INSERT INTO chunks (path, place, text, vector) VALUES (?,?,?,?)", params![path, place, text, blob])?;
            let id = tx.last_insert_rowid();
            tx.execute("INSERT INTO chunks_fts(rowid, body) VALUES (?, ?)", params![id, fts_index_text(&format!("{name} {text}"))])?;
        }
        tx.execute(
            "INSERT OR REPLACE INTO files VALUES (?,?,?,?,?,?,'')",
            params![path, sha, meta.0, meta.1 as i64, crate::events::now(), passages.len() as i64],
        )?;
        tx.commit()
    }

    fn touch(&self, path: &str, meta: (f64, u64)) -> rusqlite::Result<()> {
        self.open()?.execute("UPDATE files SET mtime = ?, size = ? WHERE path = ?", params![meta.0, meta.1 as i64, path])?;
        Ok(())
    }

    fn mark_failed(&self, path: &str, meta: (f64, u64), error: &str) -> rusqlite::Result<()> {
        let conn = self.open()?;
        Self::drop_rows(&conn, path)?;
        conn.execute(
            "INSERT OR REPLACE INTO files VALUES (?,?,?,?,?,0,?)",
            params![path, "", meta.0, meta.1 as i64, crate::events::now(), error],
        )?;
        Ok(())
    }

    fn forget(&self, path: &str) -> rusqlite::Result<()> {
        let conn = self.open()?;
        Self::drop_rows(&conn, path)?;
        conn.execute("DELETE FROM files WHERE path = ?", [path])?;
        Ok(())
    }

    /// (chunk id, bm25 score, higher is better) for the words of `query`.
    fn keyword(&self, query: &str, limit: usize) -> Vec<(i64, f64)> {
        let terms: BTreeSet<String> = tokens(query).iter().flat_map(|t| variants(t)).map(|v| normalize_ar(&v)).filter(|v| !v.is_empty()).collect();
        if terms.is_empty() {
            return vec![];
        }
        let matching = terms.iter().map(|t| format!("\"{}\"*", t.replace('"', ""))).collect::<Vec<_>>().join(" OR ");
        let found = || -> rusqlite::Result<Vec<(i64, f64)>> {
            let conn = self.open()?;
            let mut stmt = conn.prepare(
                "SELECT rowid, bm25(chunks_fts) AS rank FROM chunks_fts WHERE chunks_fts MATCH ? ORDER BY rank LIMIT ?",
            )?;
            let rows = stmt.query_map(params![matching, limit as i64], |r| Ok((r.get::<_, i64>(0)?, -r.get::<_, f64>(1)?)))?;
            rows.collect()
        };
        found().unwrap_or_default()
    }

    /// (chunk id, cosine similarity) nearest to `vector`. Vectors of another model are passed over.
    fn meaning(&self, vector: &[f32], limit: usize) -> rusqlite::Result<Vec<(i64, f32)>> {
        let norm = |v: &[f32]| v.iter().map(|x| x * x).sum::<f32>().sqrt();
        let query_norm = Some(norm(vector)).filter(|n| *n > 0.0).unwrap_or(1.0);
        let conn = self.open()?;
        let mut stmt = conn.prepare("SELECT id, vector FROM chunks WHERE vector IS NOT NULL")?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, from_blob(&r.get::<_, Vec<u8>>(1)?))))?;
        let mut scored: Vec<(i64, f32)> = rows
            .filter_map(Result::ok)
            .filter(|(_, v)| v.len() == vector.len())
            .map(|(id, v)| {
                let dot: f32 = v.iter().zip(vector).map(|(a, b)| a * b).sum();
                (id, dot / (norm(&v) * query_norm + 1e-9))
            })
            .collect();
        scored.sort_by(|a, b| b.1.total_cmp(&a.1));
        scored.truncate(limit);
        Ok(scored)
    }

    fn chunks(&self, ids: &[i64]) -> rusqlite::Result<HashMap<i64, (String, String, String)>> {
        let conn = self.open()?;
        let mut stmt = conn.prepare("SELECT path, place, text FROM chunks WHERE id = ?")?;
        let mut out = HashMap::new();
        for id in ids {
            if let Some(row) = stmt.query_row([id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).optional()? {
                out.insert(*id, row);
            }
        }
        Ok(out)
    }
}

/// Run blocking work off the async threads.
async fn blocking<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Result<T, String> {
    tokio::task::spawn_blocking(work).await.map_err(|e| e.to_string())
}

pub struct KnowledgeIndex {
    data: PathBuf,
    db: Db,
    config_folders: Vec<String>,
    embed: Option<EmbedFn>,
    progress: Mutex<Value>,
    /// One update at a time.
    turn: tokio::sync::Mutex<()>,
    watcher: Mutex<Option<tokio::task::JoinHandle<()>>>,
}

impl KnowledgeIndex {
    pub fn new(data: &Path, folders: &[String], embed: Option<EmbedFn>) -> Result<Self, String> {
        std::fs::create_dir_all(data).map_err(|e| e.to_string())?;
        let db = Db(data.join(DB_FILE));
        db.open().and_then(|c| c.execute_batch(SCHEMA)).map_err(|e| e.to_string())?;
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&db.0, std::fs::Permissions::from_mode(0o600));
        Ok(Self {
            data: data.to_path_buf(),
            db,
            config_folders: folders.iter().map(|f| paths::expand(f).to_string_lossy().into_owned()).collect(),
            embed,
            progress: Mutex::new(json!({"state": "idle", "done": 0, "total": 0, "file": ""})),
            turn: tokio::sync::Mutex::new(()),
            watcher: Mutex::new(None),
        })
    }

    // -- folders -----------------------------------------------------------------------

    fn extra_path(&self) -> PathBuf {
        self.data.join(FOLDERS_FILE)
    }

    fn added(&self) -> Vec<String> {
        let all = self.folders();
        all.into_iter().filter(|f| !self.config_folders.contains(f)).collect()
    }

    fn save_added(&self, mut added: Vec<String>) -> Result<(), String> {
        added.sort();
        std::fs::write(self.extra_path(), json!(added).to_string()).map_err(|e| e.to_string())
    }

    pub fn folders(&self) -> Vec<String> {
        let extra: Vec<String> =
            std::fs::read_to_string(self.extra_path()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        let all: BTreeSet<String> = self.config_folders.iter().cloned().chain(extra).collect();
        all.into_iter().collect()
    }

    pub fn add_folder(&self, folder: &str) -> Result<String, String> {
        let asked = paths::expand(folder.trim());
        let path = asked.canonicalize().ok().filter(|p| p.is_dir()).ok_or(format!("{} is not a folder", asked.display()))?;
        let home = dirs::home_dir().and_then(|h| h.canonicalize().ok());
        if path == Path::new("/") || Some(&path) == home.as_ref() {
            return Err("choose a specific folder, not your whole home or the disk".into());
        }
        if paths::is_sensitive_path(&path) {
            return Err("that folder holds secrets".into());
        }
        let shown = path.to_string_lossy().into_owned();
        let mut added = self.added();
        if !added.contains(&shown) {
            added.push(shown.clone());
        }
        self.save_added(added)?;
        Ok(shown)
    }

    /// Stop indexing a folder you added (folders in jarvis.toml stay).
    pub fn remove_folder(&self, folder: &str) -> Result<bool, String> {
        let asked = paths::expand(folder.trim());
        let path = asked.canonicalize().unwrap_or(asked).to_string_lossy().into_owned();
        let mut added = self.added();
        let before = added.len();
        added.retain(|f| *f != path);
        if added.len() == before {
            return Ok(false);
        }
        self.save_added(added).map(|()| true)
    }

    // -- indexing ----------------------------------------------------------------------

    fn walk(folders: &[String]) -> Vec<PathBuf> {
        let mut found = vec![];
        let mut stack: Vec<PathBuf> = folders.iter().map(PathBuf::from).collect();
        while let Some(folder) = stack.pop() {
            let Ok(entries) = std::fs::read_dir(&folder) else { continue };
            for entry in entries.flatten() {
                let Ok(kind) = entry.file_type() else { continue };
                let name = entry.file_name().to_string_lossy().into_owned();
                if kind.is_dir() {
                    if !SKIP_DIRS.contains(&name.as_str()) && !name.starts_with('.') {
                        stack.push(entry.path());
                    }
                } else if kind.is_file() && indexable(&entry.path()) {
                    found.push(entry.path());
                }
            }
        }
        found.sort();
        found
    }

    fn set_progress(&self, state: &str, done: usize, total: usize, file: &str) {
        *self.progress.lock().unwrap() = json!({"state": state, "done": done, "total": total, "file": file});
    }

    /// Bring the index in line with the folders (`rebuild`: read every file again).
    pub async fn update(&self, rebuild: bool) -> Result<Counts, String> {
        let _turn = self.turn.lock().await;
        let folders = self.folders();
        let files = blocking(move || Self::walk(&folders)).await?;
        let db = self.db.clone();
        let mut known = blocking(move || db.known()).await?.map_err(|e| e.to_string())?;
        let mut counts = Counts::default();
        let total = files.len();
        for (number, path) in files.into_iter().enumerate() {
            let shown = path.to_string_lossy().into_owned();
            self.set_progress("indexing", number + 1, total, &shown);
            let row = known.remove(&shown);
            let Ok(meta) = std::fs::metadata(&path) else { continue };
            let meta = (mtime_of(&meta), meta.len());
            if !rebuild && row.as_ref().is_some_and(|r| r.size == meta.1 && (r.mtime - meta.0).abs() < 1e-6) {
                counts.unchanged += 1;
                continue;
            }
            match self.index_file(&path, meta, row, rebuild).await? {
                Outcome::Indexed => counts.indexed += 1,
                Outcome::Unchanged => counts.unchanged += 1,
                Outcome::Failed => counts.failed += 1,
            }
            tokio::task::yield_now().await; // let voice and chat run between files
        }
        for gone in known.into_keys() {
            // Gone from disk or from the folders.
            let db = self.db.clone();
            blocking(move || db.forget(&gone)).await?.map_err(|e| e.to_string())?;
            counts.removed += 1;
        }
        self.set_progress("idle", total, total, "");
        Ok(counts)
    }

    async fn index_file(&self, path: &Path, meta: (f64, u64), row: Option<Known>, rebuild: bool) -> Result<Outcome, String> {
        let shown = path.to_string_lossy().into_owned();
        let read = async {
            if meta.1 > MAX_FILE {
                return Err("too large".to_string());
            }
            let file = path.to_path_buf();
            let sha = blocking(move || sha_of(&file)).await?.map_err(|e| e.to_string())?;
            if !rebuild && row.as_ref().is_some_and(|r| r.sha == sha) {
                return Ok((sha, None));
            }
            let passages = crate::tools::documents::read_passages(path).await?;
            Ok((sha, Some(passages.into_iter().map(|p| (p.place, p.text)).collect::<Vec<_>>())))
        };
        let db = self.db.clone();
        match read.await {
            Ok((_, None)) => {
                blocking(move || db.touch(&shown, meta)).await?.map_err(|e| e.to_string())?;
                Ok(Outcome::Unchanged)
            }
            Ok((sha, Some(passages))) => {
                let mut vectors = None;
                if let (Some(embed), false) = (&self.embed, passages.is_empty()) {
                    vectors = embed(passages.iter().map(|(_, text)| text.clone()).collect()).await;
                }
                blocking(move || db.store(&shown, meta, &sha, &passages, vectors.as_deref())).await?.map_err(|e| e.to_string())?;
                Ok(Outcome::Indexed)
            }
            Err(error) => {
                let error: String = error.chars().take(200).collect();
                blocking(move || db.mark_failed(&shown, meta, &error)).await?.map_err(|e| e.to_string())?;
                Ok(Outcome::Failed)
            }
        }
    }

    pub fn status(&self) -> Value {
        let counted = || -> rusqlite::Result<(i64, i64, i64, i64)> {
            let conn = self.db.open()?;
            let (files, passages) = conn.query_row("SELECT COUNT(*), COALESCE(SUM(chunks), 0) FROM files", [], |r| Ok((r.get(0)?, r.get(1)?)))?;
            let failed = conn.query_row("SELECT COUNT(*) FROM files WHERE error != ''", [], |r| r.get(0))?;
            let meaning = conn.query_row("SELECT COUNT(*) FROM chunks WHERE vector IS NOT NULL", [], |r| r.get(0))?;
            Ok((files, passages, failed, meaning))
        };
        let (files, passages, failed, meaning) = counted().unwrap_or_default();
        let mut status = json!({
            "folders": self.folders(), "files": files, "passages": passages, "failed": failed, "with_meaning": meaning,
        });
        for (key, value) in self.progress.lock().unwrap().as_object().into_iter().flatten() {
            status[key] = value.clone();
        }
        status
    }

    // -- search ------------------------------------------------------------------------

    /// The best passages for `query`: words and meaning, fused by rank.
    pub async fn search(&self, query: &str, top: usize) -> Vec<Hit> {
        let (db, asked) = (self.db.clone(), query.to_string());
        let keyword = blocking(move || db.keyword(&asked, 40)).await.unwrap_or_default();
        let mut meaning: Vec<(i64, f32)> = vec![];
        if let Some(embed) = &self.embed {
            if let Some(vector) = embed(vec![query.to_string()]).await.and_then(|v| v.into_iter().next()) {
                let db = self.db.clone();
                meaning = blocking(move || db.meaning(&vector, 40)).await.ok().and_then(Result::ok).unwrap_or_default();
            }
        }
        meaning.retain(|(_, similarity)| *similarity >= MIN_SIMILARITY);
        // Reciprocal Rank Fusion; on a tie the word match (seen first) stays ahead.
        let mut fused: Vec<(i64, f64)> = vec![];
        let ranked = keyword.iter().map(|(id, _)| *id).enumerate().chain(meaning.iter().map(|(id, _)| *id).enumerate());
        for (rank, id) in ranked {
            let gain = 1.0 / (RRF_K + rank as f64 + 1.0);
            match fused.iter_mut().find(|(seen, _)| *seen == id) {
                Some((_, score)) => *score += gain,
                None => fused.push((id, gain)),
            }
        }
        fused.sort_by(|a, b| b.1.total_cmp(&a.1));
        fused.truncate(top);
        let ids: Vec<i64> = fused.iter().map(|(id, _)| *id).collect();
        let db = self.db.clone();
        let rows = blocking(move || db.chunks(&ids)).await.ok().and_then(Result::ok).unwrap_or_default();
        fused
            .into_iter()
            .filter_map(|(id, score)| {
                let (path, place, text) = rows.get(&id)?.clone();
                Some(Hit { path, place, text, score: (score * 10_000.0).round() / 10_000.0 })
            })
            .collect()
    }

    // -- keeping it fresh ------------------------------------------------------------------

    /// Check the folders every `every` (on battery, at most every ten minutes): a saved
    /// file is searchable by the next check.
    pub fn start_watch(self: &Arc<Self>, every: Duration) {
        let me = self.clone();
        let task = tokio::spawn(async move {
            let mut last: Option<Instant> = None;
            loop {
                let present = me.folders().iter().any(|f| Path::new(f).is_dir());
                let rested = last.is_none_or(|t| t.elapsed() >= BATTERY_GAP);
                if present && (rested || !on_battery()) {
                    match me.update(false).await {
                        Ok(counts) if counts.indexed > 0 || counts.removed > 0 => tracing::info!("knowledge index: {counts:?}"),
                        Ok(_) => {}
                        Err(e) => tracing::warn!("knowledge index update failed: {e}"),
                    }
                    last = Some(Instant::now());
                }
                tokio::time::sleep(every).await;
            }
        });
        if let Some(old) = self.watcher.lock().unwrap().replace(task) {
            old.abort();
        }
    }

    pub fn stop(&self) {
        if let Some(task) = self.watcher.lock().unwrap().take() {
            task.abort();
        }
    }
}

enum Outcome {
    Indexed,
    Unchanged,
    Failed,
}

/// Batch embeddings from Ollama (e.g. "bge-m3" or "nomic-embed-text").
pub fn ollama_embedder(model: &str, base_url: &str) -> EmbedFn {
    let name = model.strip_prefix("ollama/").unwrap_or(model).to_string();
    let url = format!("{}/api/embed", base_url.trim_end_matches('/'));
    let http = reqwest::Client::builder().timeout(Duration::from_secs(60)).build().unwrap_or_default();
    Arc::new(move |texts: Vec<String>| {
        let (http, url, name) = (http.clone(), url.clone(), name.clone());
        Box::pin(async move {
            let response = http.post(&url).json(&json!({"model": name, "input": texts})).send().await.ok()?;
            if !response.status().is_success() {
                return None;
            }
            let body: Value = response.json().await.ok()?;
            serde_json::from_value(body.get("embeddings")?.clone()).ok()
        })
    })
}

/// True when the laptop runs on its battery (Linux power_supply).
pub fn on_battery() -> bool {
    let Ok(supplies) = std::fs::read_dir("/sys/class/power_supply") else { return false };
    supplies.flatten().any(|supply| {
        let read = |name: &str| std::fs::read_to_string(supply.path().join(name)).unwrap_or_default();
        read("type").trim() == "Battery" && read("status").trim() == "Discharging"
    })
}

/// The address of the configured Ollama, else the usual local one.
pub fn ollama_base(settings: &Settings) -> String {
    settings
        .providers
        .values()
        .find(|p| p.kind == "ollama" && p.base_url.as_deref().is_some_and(|b| !b.is_empty()))
        .and_then(|p| p.base_url.clone())
        .unwrap_or_else(|| "http://localhost:11434".into())
}

/// The index for these settings: words only, or with meaning from Ollama.
pub fn build(settings: &Settings) -> Result<Arc<KnowledgeIndex>, String> {
    let model = settings.knowledge.embedding_model.trim();
    let embed = (!model.is_empty()).then(|| ollama_embedder(model, &ollama_base(settings)));
    KnowledgeIndex::new(&settings.app.data_path(), &settings.knowledge.folders, embed).map(Arc::new)
}

pub fn register(index: &Arc<KnowledgeIndex>, registry: &mut Registry) {
    let searching = index.clone();
    registry.add(
        Tool::new(
            "search_knowledge",
            "Search the user's own indexed documents (PDF, Word, Excel, slides, notes) by words and meaning; \
             every passage names its file and page (ابحث في ملفاتي). Cite the file in your answer; say so if nothing was found.",
            json!({"type": "object", "properties": {"query": {"type": "string"}, "top": {"type": "integer"}}, "required": ["query"]}),
            Risk::Read,
            move |args| {
                let index = searching.clone();
                async move {
                    let query = arg_str(&args, "query").trim().to_string();
                    if query.is_empty() {
                        return Err("query is required".into());
                    }
                    if index.folders().is_empty() {
                        return Ok("no folders are indexed yet: add one with knowledge_add_folder".into());
                    }
                    let hits = index.search(&query, arg_i64(&args, "top", 5).clamp(1, 8) as usize).await;
                    if hits.is_empty() {
                        return Ok("not found in your indexed files (لم أجد)".into());
                    }
                    Ok(hits.iter().map(|h| format!("[{}]\n{}", h.cite(), h.text)).collect::<Vec<_>>().join("\n\n"))
                }
            },
        )
        .untrusted()
        .private()
        .tags(&["file"]),
    );
    let adding = index.clone();
    registry.add(
        Tool::new(
            "knowledge_add_folder",
            "Add a folder to the user's searchable document index (أضف مجلدًا للفهرس). Only folders the user names.",
            json!({"type": "object", "properties": {"folder": {"type": "string"}}, "required": ["folder"]}),
            Risk::Write,
            move |args| {
                let index = adding.clone();
                async move {
                    let folder = index.add_folder(&arg_str(&args, "folder"))?;
                    let counts = index.update(false).await?;
                    Ok(format!("indexing {folder}: {} files read, {} failed", counts.indexed, counts.failed))
                }
            },
        )
        .private()
        .tags(&["file"])
        .timeout(None), // a large folder takes a while the first time
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    /// A pretend embedding model: one axis per known word, so "milk" and "حليب" meet.
    fn embedder() -> EmbedFn {
        Arc::new(|texts: Vec<String>| {
            Box::pin(async move {
                let axis = |text: &str, words: &[&str]| if words.iter().any(|w| text.contains(w)) { 1.0 } else { 0.0 };
                Some(texts.iter().map(|t| vec![axis(t, &["milk", "حليب"]), axis(t, &["train", "قطار"]), 0.1]).collect())
            })
        })
    }

    #[tokio::test]
    async fn folders_are_read_once_and_found_by_words_and_meaning() {
        let dir = tempfile::tempdir().unwrap();
        let docs = dir.path().join("docs");
        write(&docs.join("shopping.md"), "اشتريت وحليبًا من السوق\n\nand bread");
        write(&docs.join("travel.txt"), "The train leaves at nine.");
        write(&docs.join("node_modules/x.md"), "حليب");
        write(&docs.join(".hidden/y.md"), "حليب");
        write(&docs.join("photo.png"), "حليب");
        let index = Arc::new(KnowledgeIndex::new(&dir.path().join("data"), &[], Some(embedder())).unwrap());

        assert!(index.add_folder("/").is_err());
        assert!(index.add_folder(&dir.path().join("nothing").to_string_lossy()).unwrap_err().ends_with("is not a folder"));
        index.add_folder(&docs.to_string_lossy()).unwrap();
        let first = index.update(false).await.unwrap();
        assert_eq!(first, Counts { indexed: 2, ..Counts::default() });
        assert_eq!(index.update(false).await.unwrap(), Counts { unchanged: 2, ..Counts::default() });
        let status = index.status();
        assert_eq!((status["files"].as_i64(), status["state"].as_str()), (Some(2), Some("idle")));
        assert_eq!(status["with_meaning"], status["passages"]);

        // Words: «وحليبًا» is found by «حليب».
        let hits = index.search("حليب", 5).await;
        assert!(hits[0].path.ends_with("shopping.md"), "{hits:?}");
        assert!(hits[0].cite().contains(" · "));
        // Meaning only: "milk" is not written anywhere, its axis is.
        let hits = index.search("milk", 5).await;
        assert_eq!(hits.len(), 1);
        assert!(hits[0].path.ends_with("shopping.md"));
        assert!(index.search("nothing like this", 5).await.is_empty());

        // A changed file is read again; a removed one leaves.
        write(&docs.join("travel.txt"), "The plane leaves at ten.");
        std::fs::remove_file(docs.join("shopping.md")).unwrap();
        assert_eq!(index.update(false).await.unwrap(), Counts { indexed: 1, removed: 1, ..Counts::default() });
        assert!(index.search("حليب", 5).await.is_empty());
        assert!(index.remove_folder(&docs.to_string_lossy()).unwrap());
        assert_eq!(index.update(false).await.unwrap().removed, 1);
        assert_eq!(index.status()["files"], 0);
    }

    #[test]
    fn only_documents_without_secrets() {
        assert!(indexable(Path::new("/home/u/notes/a.md")));
        assert!(indexable(Path::new("/home/u/notes/Report.PDF")));
        assert!(!indexable(Path::new("/home/u/notes/a.png")));
        assert!(!indexable(Path::new("/home/u/.ssh/config.txt")));
        assert_eq!(from_blob(&to_blob(&[1.5, -2.0])), [1.5, -2.0]);
    }
}
