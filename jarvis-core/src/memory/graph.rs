//! A graph of what Jarvis knows, built from conversations (see `organize`): people,
//! projects, places and topics are nodes, what ties them together are edges, and every
//! node keeps where it was mentioned (a fact or a conversation). Recall starts from the
//! few nodes a message names and walks only to their nearest neighbours, so a turn reads
//! what relates to it, never the whole memory.
//!
//! Areas are groups of nodes that hang together (label propagation over the edges). Each
//! is named after its best-connected node, and a conversation joins the area it talks
//! about most.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

use anyhow::Result;
use rusqlite::{params, params_from_iter, Connection, OptionalExtension};
use serde::Serialize;
use serde_json::Value;

use super::{fact_json, fts_match, now, MemoryStore};
use crate::textsim::{fts_index_text, semantic_similarity, stem_variants, tokens};

pub const KINDS: &[&str] = &["person", "project", "place", "organization", "topic", "thing", "event"];
/// How many of a node's strongest links a walk follows, so a hub stays cheap.
const FOLLOW: usize = 5;
/// The longest chain `path` looks for.
const MAX_PATH: usize = 6;
/// Below this score a node is not what a message is about.
const FOUND_AT: f64 = 0.6;

pub(super) const SCHEMA: &str = "
    CREATE TABLE IF NOT EXISTS graph_nodes (
        id INTEGER PRIMARY KEY AUTOINCREMENT, label TEXT NOT NULL,
        kind TEXT NOT NULL DEFAULT 'topic', summary TEXT NOT NULL DEFAULT '',
        area INTEGER NOT NULL DEFAULT 0, pinned INTEGER NOT NULL DEFAULT 0,
        uses INTEGER NOT NULL DEFAULT 0, last_used TEXT NOT NULL DEFAULT '',
        created_at TEXT NOT NULL, updated_at TEXT NOT NULL);
    CREATE TABLE IF NOT EXISTS graph_names (
        key TEXT PRIMARY KEY, node INTEGER NOT NULL, name TEXT NOT NULL);
    CREATE INDEX IF NOT EXISTS idx_graph_names_node ON graph_names(node);
    CREATE TABLE IF NOT EXISTS graph_edges (
        a INTEGER NOT NULL, b INTEGER NOT NULL, relation TEXT NOT NULL,
        weight REAL NOT NULL DEFAULT 1.0, source TEXT NOT NULL DEFAULT '',
        updated_at TEXT NOT NULL, PRIMARY KEY (a, b, relation));
    CREATE INDEX IF NOT EXISTS idx_graph_edges_b ON graph_edges(b);
    CREATE TABLE IF NOT EXISTS graph_mentions (
        node INTEGER NOT NULL, kind TEXT NOT NULL, ref TEXT NOT NULL, at TEXT NOT NULL,
        PRIMARY KEY (node, kind, ref));
    CREATE INDEX IF NOT EXISTS idx_graph_mentions_ref ON graph_mentions(kind, ref);
    CREATE VIRTUAL TABLE IF NOT EXISTS graph_fts USING fts5(body, tokenize='unicode61 remove_diacritics 2');
    CREATE VIRTUAL TABLE IF NOT EXISTS conversations_fts USING fts5(conv UNINDEXED, body, tokenize='unicode61 remove_diacritics 2');";

#[derive(Debug, Clone, Serialize)]
pub struct Node {
    pub id: i64,
    pub label: String,
    pub kind: String,
    pub summary: String,
    pub aliases: Vec<String>,
    pub area: i64,
    /// The user wrote the summary (in Obsidian): the organizer leaves it alone.
    pub pinned: bool,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Edge {
    pub from: i64,
    pub to: i64,
    pub relation: String,
    pub weight: f64,
}

/// Part of the graph: nodes in the order they were reached and the edges between them.
#[derive(Debug, Default, Serialize)]
pub struct Subgraph {
    pub nodes: Vec<Node>,
    pub edges: Vec<Edge>,
}

impl Subgraph {
    pub fn label(&self, id: i64) -> &str {
        self.nodes.iter().find(|n| n.id == id).map_or("?", |n| n.label.as_str())
    }
}

/// A past conversation as memory knows it.
#[derive(Debug, Clone, Serialize)]
pub struct ConversationRef {
    pub id: String,
    pub title: String,
    pub summary: String,
    pub created_at: String,
    pub updated_at: String,
    pub area: i64,
}

/// Everything about one node.
#[derive(Debug, Serialize)]
pub struct Explained {
    pub node: Node,
    /// Each link with the node at its other end.
    pub links: Vec<(Edge, Node)>,
    pub facts: Vec<Value>,
    pub conversations: Vec<ConversationRef>,
}

/// The key a name is found by: normalised and single-spaced.
pub fn name_key(name: &str) -> String {
    crate::textsim::normalize_ar(name).split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(super) fn clean(text: &str, max: usize) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(max).collect()
}

/// Words that find a node by its kind ("my project", "مشروعي").
fn kind_words(kind: &str) -> &'static str {
    match kind {
        "person" => "person شخص",
        "project" => "project مشروع",
        "place" => "place مكان",
        "organization" => "organization company جهة شركة",
        "event" => "event حدث مناسبة",
        "thing" => "thing شيء",
        _ => "topic موضوع",
    }
}

fn placeholders(n: usize) -> String {
    vec!["?"; n].join(",")
}

fn load_nodes(c: &Connection, ids: &[i64]) -> rusqlite::Result<Vec<Node>> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    let marks = placeholders(ids.len());
    let mut names: HashMap<i64, Vec<String>> = HashMap::new();
    let mut stmt = c.prepare(&format!("SELECT node, name FROM graph_names WHERE node IN ({marks}) ORDER BY rowid"))?;
    for row in stmt.query_map(params_from_iter(ids), |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))? {
        let (node, name) = row?;
        names.entry(node).or_default().push(name);
    }
    let mut stmt = c.prepare(&format!(
        "SELECT id, label, kind, summary, area, pinned, updated_at FROM graph_nodes WHERE id IN ({marks})"
    ))?;
    let mut found: HashMap<i64, Node> = stmt
        .query_map(params_from_iter(ids), |r| {
            let id: i64 = r.get(0)?;
            let label: String = r.get(1)?;
            let key = name_key(&label);
            let aliases = names.get(&id).into_iter().flatten().filter(|n| name_key(n) != key).cloned().collect();
            Ok(Node {
                id, label, kind: r.get(2)?, summary: r.get(3)?, aliases, area: r.get(4)?,
                pinned: r.get::<_, i64>(5)? != 0, updated_at: r.get(6)?,
            })
        })?
        .map(|n| n.map(|n| (n.id, n)))
        .collect::<rusqlite::Result<_>>()?;
    Ok(ids.iter().filter_map(|id| found.remove(id)).collect())
}

fn reindex(c: &Connection, id: i64) -> rusqlite::Result<()> {
    let (label, kind, summary): (String, String, String) =
        c.query_row("SELECT label, kind, summary FROM graph_nodes WHERE id = ?", [id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
    let names: Vec<String> = c
        .prepare("SELECT name FROM graph_names WHERE node = ?")?
        .query_map([id], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let body = fts_index_text(&format!("{label} {} {} {summary}", names.join(" "), kind_words(&kind)));
    c.execute("DELETE FROM graph_fts WHERE rowid = ?", [id])?;
    c.execute("INSERT INTO graph_fts (rowid, body) VALUES (?, ?)", params![id, body])?;
    Ok(())
}

/// Links of `id`, strongest first: (other end, the edge).
fn links_of(c: &Connection, id: i64, limit: usize) -> rusqlite::Result<Vec<(i64, Edge)>> {
    c.prepare(
        "SELECT a, b, relation, weight FROM graph_edges WHERE a = ?1 OR b = ?1
         ORDER BY weight DESC, updated_at DESC LIMIT ?2",
    )?
    .query_map(params![id, limit as i64], |r| {
        let edge = Edge { from: r.get(0)?, to: r.get(1)?, relation: r.get(2)?, weight: r.get(3)? };
        Ok((if edge.from == id { edge.to } else { edge.from }, edge))
    })?
    .collect()
}

fn edges_among(c: &Connection, ids: &[i64]) -> rusqlite::Result<Vec<Edge>> {
    if ids.len() < 2 {
        return Ok(vec![]);
    }
    let marks = placeholders(ids.len());
    let both: Vec<i64> = ids.iter().chain(ids).copied().collect();
    c.prepare(&format!(
        "SELECT a, b, relation, weight FROM graph_edges WHERE a IN ({marks}) AND b IN ({marks}) ORDER BY weight DESC"
    ))?
    .query_map(params_from_iter(both), |r| Ok(Edge { from: r.get(0)?, to: r.get(1)?, relation: r.get(2)?, weight: r.get(3)? }))?
    .collect()
}

fn conversation_ref(r: &rusqlite::Row) -> rusqlite::Result<ConversationRef> {
    Ok(ConversationRef {
        id: r.get("id")?, title: r.get("title")?, summary: r.get("summary")?,
        created_at: r.get("created_at")?, updated_at: r.get("updated_at")?, area: r.get("area")?,
    })
}

/// `name` stands in `query` as whole words (a one-word name may carry a prefix or suffix).
fn names_in(query: &str, name: &str) -> bool {
    let key = name_key(name);
    if key.is_empty() {
        return false;
    }
    if format!(" {} ", name_key(query)).contains(&format!(" {key} ")) {
        return true;
    }
    !key.contains(' ') && tokens(query).iter().any(|t| stem_variants(t).iter().any(|v| name_key(v) == key))
}

impl MemoryStore {
    /// Add a node, or update the one any of the names already belongs to. Returns its id
    /// (None for an empty name). A pinned summary is kept; a vague kind gives way to a
    /// precise one.
    pub fn upsert_node(&self, label: &str, kind: &str, summary: &str, aliases: &[String]) -> Result<Option<i64>> {
        let label = clean(label, 80);
        if name_key(&label).is_empty() {
            return Ok(None);
        }
        let kind = if KINDS.contains(&kind) { kind } else { "topic" };
        let summary = clean(summary, 300);
        let names: Vec<String> = std::iter::once(label.clone())
            .chain(aliases.iter().map(|a| clean(a, 80)))
            .filter(|n| !name_key(n).is_empty())
            .collect();
        let stamp = now();
        self.with(|c| {
            let mut found = None;
            for name in &names {
                found = c.query_row("SELECT node FROM graph_names WHERE key = ?", [name_key(name)], |r| r.get::<_, i64>(0)).optional()?;
                if found.is_some() {
                    break;
                }
            }
            let id = match found {
                Some(id) => {
                    c.execute(
                        "UPDATE graph_nodes SET updated_at = ?1,
                            kind = CASE WHEN kind IN ('topic', 'thing') AND ?2 NOT IN ('topic', 'thing') THEN ?2 ELSE kind END,
                            summary = CASE WHEN pinned = 0 AND ?3 <> '' THEN ?3 ELSE summary END
                         WHERE id = ?4",
                        params![stamp, kind, summary, id],
                    )?;
                    id
                }
                None => {
                    c.execute(
                        "INSERT INTO graph_nodes (label, kind, summary, created_at, updated_at) VALUES (?, ?, ?, ?, ?)",
                        params![label, kind, summary, stamp, stamp],
                    )?;
                    c.last_insert_rowid()
                }
            };
            for name in &names {
                c.execute("INSERT OR IGNORE INTO graph_names (key, node, name) VALUES (?, ?, ?)", params![name_key(name), id, name])?;
            }
            reindex(c, id)?;
            Ok(Some(id))
        })
    }

    /// The node one of whose names is exactly `name` (after normalising).
    pub fn node_named(&self, name: &str) -> Result<Option<i64>> {
        self.with(|c| c.query_row("SELECT node FROM graph_names WHERE key = ?", [name_key(name)], |r| r.get(0)).optional())
    }

    pub fn nodes(&self, ids: &[i64]) -> Result<Vec<Node>> {
        self.with(|c| load_nodes(c, ids))
    }

    pub fn all_nodes(&self) -> Result<Vec<Node>> {
        self.with(|c| {
            let ids: Vec<i64> = c.prepare("SELECT id FROM graph_nodes ORDER BY id")?.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
            load_nodes(c, &ids)
        })
    }

    pub fn all_edges(&self) -> Result<Vec<Edge>> {
        self.with(|c| {
            c.prepare("SELECT a, b, relation, weight FROM graph_edges ORDER BY a, b, relation")?
                .query_map([], |r| Ok(Edge { from: r.get(0)?, to: r.get(1)?, relation: r.get(2)?, weight: r.get(3)? }))?
                .collect()
        })
    }

    /// The user's own words for a node (from Obsidian): kept from now on.
    pub fn pin_summary(&self, id: i64, summary: &str) -> Result<bool> {
        self.with(|c| {
            let changed = c.execute(
                "UPDATE graph_nodes SET summary = ?, pinned = 1, updated_at = ? WHERE id = ?",
                params![clean(summary, 1000), now(), id],
            )? > 0;
            if changed {
                reindex(c, id)?;
            }
            Ok(changed)
        })
    }

    /// `a` → `b` with a short relation ("sister of"); saying it again makes it stronger.
    pub fn link_nodes(&self, a: i64, b: i64, relation: &str, source: &str) -> Result<bool> {
        let relation = clean(relation, 48);
        if a == b || relation.is_empty() {
            return Ok(false);
        }
        self.with(|c| {
            c.execute(
                "INSERT INTO graph_edges (a, b, relation, weight, source, updated_at) VALUES (?1, ?2, ?3, 1.0, ?4, ?5)
                 ON CONFLICT(a, b, relation) DO UPDATE SET weight = MIN(weight + 1.0, 10.0), updated_at = ?5",
                params![a, b, relation, source, now()],
            )?;
            Ok(true)
        })
    }

    /// Note that `node` came up in a fact (`kind` "fact", ref its id) or a conversation.
    pub fn mention(&self, node: i64, kind: &str, reference: &str) -> Result<()> {
        self.with(|c| {
            c.execute("INSERT OR IGNORE INTO graph_mentions (node, kind, ref, at) VALUES (?, ?, ?, ?)", params![node, kind, reference, now()])?;
            Ok(())
        })
    }

    /// Nodes a message is about, best first: (id, score). Found through the full-text index,
    /// so only candidates are read.
    pub fn find_nodes(&self, query: &str, limit: usize) -> Result<Vec<(i64, f64)>> {
        let Some(terms) = fts_match(query) else { return Ok(vec![]) };
        let candidates = self.with(|c| {
            let ids: Vec<i64> = c
                .prepare("SELECT rowid FROM graph_fts WHERE graph_fts MATCH ? ORDER BY bm25(graph_fts) LIMIT 60")?
                .query_map([terms], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            load_nodes(c, &ids)
        })?;
        let mut scored: Vec<(i64, f64)> = candidates
            .iter()
            .filter_map(|node| {
                let named = std::iter::once(&node.label)
                    .chain(&node.aliases)
                    .map(|name| if names_in(query, name) { 1.5 } else { semantic_similarity(name, query) })
                    .fold(0.0, f64::max);
                let score = 2.0 * named + semantic_similarity(query, &node.summary);
                (score >= FOUND_AT).then_some((node.id, score))
            })
            .collect();
        scored.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
        scored.truncate(limit.max(1));
        Ok(scored)
    }

    /// Breadth-first from `seeds`: each step follows a node's strongest links only, up to
    /// `depth` steps and `max_nodes` nodes.
    pub fn neighbourhood(&self, seeds: &[i64], depth: usize, max_nodes: usize) -> Result<Subgraph> {
        self.with(|c| {
            let mut order: Vec<i64> = vec![];
            let mut queue: VecDeque<(i64, usize)> = VecDeque::new();
            for seed in seeds {
                if !order.contains(seed) {
                    order.push(*seed);
                    queue.push_back((*seed, 0));
                }
            }
            while let Some((id, steps)) = queue.pop_front() {
                if steps >= depth || order.len() >= max_nodes {
                    continue;
                }
                for (next, _) in links_of(c, id, FOLLOW)? {
                    if order.len() >= max_nodes {
                        break;
                    }
                    if !order.contains(&next) {
                        order.push(next);
                        queue.push_back((next, steps + 1));
                    }
                }
            }
            order.truncate(max_nodes.max(1));
            Ok(Subgraph { nodes: load_nodes(c, &order)?, edges: edges_among(c, &order)? })
        })
    }

    /// The shortest chain of links between two nodes, either way round.
    pub fn path(&self, from: i64, to: i64) -> Result<Option<Subgraph>> {
        self.with(|c| {
            let mut came: HashMap<i64, Option<(i64, Edge)>> = HashMap::from([(from, None)]);
            let mut queue = VecDeque::from([(from, 0usize)]);
            while let Some((id, steps)) = queue.pop_front() {
                if id == to {
                    break;
                }
                if steps >= MAX_PATH {
                    continue;
                }
                for (next, edge) in links_of(c, id, 200)? {
                    if let std::collections::hash_map::Entry::Vacant(slot) = came.entry(next) {
                        slot.insert(Some((id, edge)));
                        queue.push_back((next, steps + 1));
                    }
                }
            }
            if !came.contains_key(&to) {
                return Ok(None);
            }
            let (mut ids, mut edges, mut at) = (vec![to], vec![], to);
            while let Some(Some((prev, edge))) = came.get(&at) {
                edges.push(edge.clone());
                ids.push(*prev);
                at = *prev;
            }
            ids.reverse();
            edges.reverse();
            Ok(Some(Subgraph { nodes: load_nodes(c, &ids)?, edges }))
        })
    }

    /// Saved facts about a node, strongest first (archived ones left out).
    pub fn facts_of(&self, node: i64, limit: usize) -> Result<Vec<Value>> {
        let mut facts: Vec<Value> = self.with(|c| {
            c.prepare(
                "SELECT f.* FROM facts f JOIN graph_mentions m ON m.kind = 'fact' AND m.ref = CAST(f.id AS TEXT)
                 WHERE m.node = ? AND f.tier <> 'archive'",
            )?
            .query_map([node], fact_json)?
            .collect()
        })?;
        facts.sort_by(|a, b| b["strength"].as_f64().unwrap_or(0.0).total_cmp(&a["strength"].as_f64().unwrap_or(0.0)));
        facts.truncate(limit);
        Ok(facts)
    }

    /// Facts not tied to any node (what the user asked to remember outright, say).
    pub fn loose_facts(&self, limit: usize) -> Result<Vec<Value>> {
        self.with(|c| {
            c.prepare(
                "SELECT * FROM facts WHERE tier <> 'archive' AND CAST(id AS TEXT) NOT IN
                    (SELECT ref FROM graph_mentions WHERE kind = 'fact')
                 ORDER BY updated_at DESC LIMIT ?",
            )?
            .query_map([limit as i64], fact_json)?
            .collect()
        })
    }

    /// The nodes a fact is about.
    pub fn nodes_of_fact(&self, fact: i64) -> Result<Vec<i64>> {
        self.with(|c| {
            c.prepare("SELECT node FROM graph_mentions WHERE kind = 'fact' AND ref = ?")?
                .query_map([fact.to_string()], |r| r.get(0))?
                .collect()
        })
    }

    /// Conversations that talked about a node, newest first.
    pub fn conversations_of(&self, node: i64, limit: usize) -> Result<Vec<ConversationRef>> {
        self.with(|c| {
            c.prepare(
                "SELECT c.* FROM conversations c JOIN graph_mentions m ON m.kind = 'conversation' AND m.ref = c.id
                 WHERE m.node = ? ORDER BY c.updated_at DESC LIMIT ?",
            )?
            .query_map(params![node, limit as i64], conversation_ref)?
            .collect()
        })
    }

    /// Nodes a conversation talked about.
    pub fn nodes_of_conversation(&self, id: &str) -> Result<Vec<i64>> {
        self.with(|c| {
            c.prepare("SELECT node FROM graph_mentions WHERE kind = 'conversation' AND ref = ? ORDER BY node")?
                .query_map([id], |r| r.get(0))?
                .collect()
        })
    }

    /// Summarised conversations whose title or summary matches `query`, best first.
    pub fn find_conversations(&self, query: &str, limit: usize) -> Result<Vec<ConversationRef>> {
        let Some(terms) = fts_match(query) else { return Ok(vec![]) };
        self.with(|c| {
            c.prepare(
                "SELECT c.* FROM conversations_fts f JOIN conversations c ON c.id = f.conv
                 WHERE conversations_fts MATCH ? ORDER BY bm25(conversations_fts) LIMIT ?",
            )?
            .query_map(params![terms, limit as i64], conversation_ref)?
            .collect()
        })
    }

    /// Every conversation that has a summary, newest first.
    pub fn summarised_conversations(&self) -> Result<Vec<ConversationRef>> {
        self.with(|c| {
            c.prepare("SELECT * FROM conversations WHERE summary <> '' ORDER BY created_at DESC")?
                .query_map([], conversation_ref)?
                .collect()
        })
    }

    /// The user's own summary of a conversation (from Obsidian).
    pub fn set_conversation_summary(&self, id: &str, summary: &str) -> Result<bool> {
        let summary = clean(summary, 2000);
        self.with(|c| {
            let changed = c.execute("UPDATE conversations SET summary = ? WHERE id = ?", params![summary, id])? > 0;
            if changed {
                index_conversation(c, id)?;
            }
            Ok(changed)
        })
    }

    /// Everything about one node: its links, facts and conversations.
    pub fn explain(&self, id: i64) -> Result<Option<Explained>> {
        let Some(node) = self.nodes(&[id])?.pop() else { return Ok(None) };
        let links = self.with(|c| {
            let links = links_of(c, id, 50)?;
            let others = load_nodes(c, &links.iter().map(|(other, _)| *other).collect::<Vec<_>>())?;
            Ok(links
                .into_iter()
                .filter_map(|(other, edge)| others.iter().find(|n| n.id == other).map(|n| (edge, n.clone())))
                .collect())
        })?;
        Ok(Some(Explained { node, links, facts: self.facts_of(id, 50)?, conversations: self.conversations_of(id, 20)? }))
    }

    /// Count a use of these nodes (recall found them useful).
    pub fn touch_nodes(&self, ids: &[i64]) -> Result<()> {
        let stamp = now();
        self.with(|c| {
            for id in ids {
                c.execute("UPDATE graph_nodes SET uses = uses + 1, last_used = ? WHERE id = ?", params![stamp, id])?;
            }
            Ok(())
        })
    }

    /// Group the nodes into areas and put each conversation in the area it talks about
    /// most. Returns how many areas hold two nodes or more.
    pub fn regroup(&self) -> Result<usize> {
        self.with(|c| {
            let ids: Vec<i64> = c.prepare("SELECT id FROM graph_nodes ORDER BY id")?.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
            let mut links: HashMap<i64, Vec<(i64, f64)>> = HashMap::new();
            let mut degree: HashMap<i64, f64> = HashMap::new();
            for edge in c.prepare("SELECT a, b, weight FROM graph_edges")?.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, f64>(2)?)))? {
                let (a, b, weight) = edge?;
                links.entry(a).or_default().push((b, weight));
                links.entry(b).or_default().push((a, weight));
                *degree.entry(a).or_default() += weight;
                *degree.entry(b).or_default() += weight;
            }
            let groups = propagate(&ids, &links);
            let mut members: BTreeMap<i64, Vec<i64>> = BTreeMap::new();
            for (id, group) in &groups {
                members.entry(*group).or_default().push(*id);
            }
            let weight = |id: &i64| degree.get(id).copied().unwrap_or(0.0);
            let mut area_of: HashMap<i64, i64> = HashMap::new();
            for group in members.values() {
                let anchor = group.iter().copied().max_by(|a, b| weight(a).total_cmp(&weight(b)).then(b.cmp(a))).unwrap_or_default();
                for id in group {
                    area_of.insert(*id, anchor);
                }
            }
            for (id, area) in &area_of {
                c.execute("UPDATE graph_nodes SET area = ? WHERE id = ?", params![area, id])?;
            }
            let counts: Vec<(String, i64, i64)> = c
                .prepare(
                    "SELECT m.ref, n.area, COUNT(*) FROM graph_mentions m JOIN graph_nodes n ON n.id = m.node
                     WHERE m.kind = 'conversation' GROUP BY m.ref, n.area ORDER BY m.ref, COUNT(*) DESC, n.area",
                )?
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                .collect::<rusqlite::Result<_>>()?;
            let mut placed: HashSet<&str> = HashSet::new();
            for (conversation, area, _) in &counts {
                if placed.insert(conversation) {
                    c.execute("UPDATE conversations SET area = ? WHERE id = ?", params![area, conversation])?;
                }
            }
            Ok(members.values().filter(|g| g.len() > 1).count())
        })
    }

    /// Changes whenever something an export shows changes (recall's touches do not count).
    pub fn signature(&self) -> Result<String> {
        self.with(|c| {
            c.query_row(
                "SELECT (SELECT COUNT(*) || ':' || IFNULL(MAX(updated_at), '') || ':' || SUM(tier = 'archive') FROM facts)
                    || '|' || (SELECT COUNT(*) || ':' || IFNULL(MAX(updated_at), '') || ':' || IFNULL(SUM(area), 0) FROM graph_nodes)
                    || '|' || (SELECT COUNT(*) || ':' || IFNULL(MAX(updated_at), '') FROM graph_edges)
                    || '|' || (SELECT COUNT(*) FROM graph_mentions)
                    || '|' || (SELECT COUNT(*) || ':' || IFNULL(SUM(organized_turns), 0) || ':' || IFNULL(SUM(LENGTH(summary)), 0)
                               || ':' || IFNULL(SUM(LENGTH(title)), 0) FROM conversations WHERE summary <> '')",
                [],
                |r| r.get(0),
            )
        })
    }
}

/// Put a conversation's title and summary in its search index.
pub(super) fn index_conversation(c: &Connection, id: &str) -> rusqlite::Result<()> {
    c.execute("DELETE FROM conversations_fts WHERE conv = ?", [id])?;
    let found: Option<(String, String)> =
        c.query_row("SELECT title, summary FROM conversations WHERE id = ?", [id], |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
    if let Some((title, summary)) = found.filter(|(_, summary)| !summary.is_empty()) {
        c.execute("INSERT INTO conversations_fts (conv, body) VALUES (?, ?)", params![id, fts_index_text(&format!("{title} {summary}"))])?;
    }
    Ok(())
}

/// Label propagation: every node takes the group most of its link weight points to,
/// until nothing moves. Ties go to the smaller group id, so the result is stable.
fn propagate(ids: &[i64], links: &HashMap<i64, Vec<(i64, f64)>>) -> HashMap<i64, i64> {
    let mut group: HashMap<i64, i64> = ids.iter().map(|id| (*id, *id)).collect();
    for _ in 0..30 {
        let mut moved = false;
        for id in ids {
            let Some(around) = links.get(id) else { continue };
            let mut votes: BTreeMap<i64, f64> = BTreeMap::new();
            for (other, weight) in around {
                *votes.entry(group.get(other).copied().unwrap_or(*other)).or_default() += weight;
            }
            let best = votes.iter().fold(None, |best: Option<(i64, f64)>, (g, w)| match best {
                Some((_, top)) if top >= *w => best,
                _ => Some((*g, *w)),
            });
            if let Some((g, top)) = best {
                let mine = votes.get(&group[id]).copied().unwrap_or(0.0);
                if g != group[id] && top > mine {
                    group.insert(*id, g);
                    moved = true;
                }
            }
        }
        if !moved {
            break;
        }
    }
    group
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> (tempfile::TempDir, MemoryStore) {
        let folder = tempfile::tempdir().unwrap();
        let store = MemoryStore::open(&folder.path().join("memory.db"), 5).unwrap();
        (folder, store)
    }

    fn node(store: &MemoryStore, label: &str, kind: &str, summary: &str) -> i64 {
        store.upsert_node(label, kind, summary, &[]).unwrap().unwrap()
    }

    #[test]
    fn names_merge_into_one_node() {
        let (_f, m) = store();
        let lina = m.upsert_node("لينا", "topic", "", &["Lina".into()]).unwrap().unwrap();
        assert_eq!(m.upsert_node("Lina", "person", "أخت المستخدم", &[]).unwrap(), Some(lina));
        assert_eq!(m.upsert_node("  ", "person", "", &[]).unwrap(), None);
        let found = m.nodes(&[lina]).unwrap().pop().unwrap();
        assert_eq!((found.label.as_str(), found.kind.as_str(), found.summary.as_str()), ("لينا", "person", "أخت المستخدم"));
        assert_eq!(found.aliases, vec!["Lina".to_string()]);
        assert!(m.pin_summary(lina, "أختي الكبرى").unwrap());
        m.upsert_node("لينا", "person", "something else", &[]).unwrap();
        assert_eq!(m.nodes(&[lina]).unwrap()[0].summary, "أختي الكبرى", "a pinned summary stays");
        assert_eq!(m.node_named("LINA").unwrap(), Some(lina));
    }

    #[test]
    fn a_message_finds_the_nodes_it_names() {
        let (_f, m) = store();
        let jarvis = node(&m, "Jarvis", "project", "مساعد شخصي مكتوب بلغة Rust");
        let lina = node(&m, "لينا", "person", "أخت المستخدم تعيش في برلين");
        node(&m, "Berlin", "place", "");
        let hits = m.find_nodes("كيف حال لينا؟", 3).unwrap();
        assert_eq!(hits.first().map(|h| h.0), Some(lina), "{hits:?}");
        let hits = m.find_nodes("أضف ميزة جديدة إلى jarvis", 3).unwrap();
        assert_eq!(hits.first().map(|h| h.0), Some(jarvis), "{hits:?}");
        assert!(m.find_nodes("ما الطقس اليوم", 3).unwrap().is_empty());
        let hits = m.find_nodes("هدية للينا", 3).unwrap();
        assert_eq!(hits.first().map(|h| h.0), Some(lina), "a prefixed name is still found: {hits:?}");
    }

    #[test]
    fn walks_follow_the_strongest_links_only() {
        let (_f, m) = store();
        let hub = node(&m, "hub", "topic", "");
        let spokes: Vec<i64> = (0..8).map(|i| node(&m, &format!("spoke{i}"), "topic", "")).collect();
        for (i, spoke) in spokes.iter().enumerate() {
            m.link_nodes(hub, *spoke, "has", "test").unwrap();
            for _ in 0..i {
                m.link_nodes(hub, *spoke, "has", "test").unwrap();
            }
        }
        let far = node(&m, "far", "topic", "");
        m.link_nodes(spokes[7], far, "near", "test").unwrap();
        let near = m.neighbourhood(&[hub], 1, 20).unwrap();
        assert_eq!(near.nodes.len(), 1 + FOLLOW, "a hub gives its strongest links only");
        assert_eq!(near.nodes[1].id, spokes[7]);
        assert!(near.edges.iter().all(|e| e.from == hub));
        let deeper = m.neighbourhood(&[hub], 2, 20).unwrap();
        assert!(deeper.nodes.iter().any(|n| n.id == far));
        assert_eq!(m.neighbourhood(&[hub], 2, 3).unwrap().nodes.len(), 3);
    }

    #[test]
    fn path_finds_the_chain_between_two_nodes() {
        let (_f, m) = store();
        let (a, b, c, d) = (node(&m, "a1", "topic", ""), node(&m, "b1", "topic", ""), node(&m, "c1", "topic", ""), node(&m, "d1", "topic", ""));
        m.link_nodes(a, b, "knows", "t").unwrap();
        m.link_nodes(c, b, "works with", "t").unwrap();
        let path = m.path(a, c).unwrap().unwrap();
        assert_eq!(path.nodes.iter().map(|n| n.id).collect::<Vec<_>>(), vec![a, b, c]);
        assert_eq!(path.edges.iter().map(|e| e.relation.as_str()).collect::<Vec<_>>(), vec!["knows", "works with"]);
        assert!(m.path(a, d).unwrap().is_none());
    }

    #[test]
    fn areas_group_what_hangs_together() {
        let (_f, m) = store();
        let family: Vec<i64> = ["mum", "dad", "sister"].iter().map(|n| node(&m, n, "person", "")).collect();
        let work: Vec<i64> = ["jarvis", "rust", "ollama"].iter().map(|n| node(&m, n, "project", "")).collect();
        let alone = node(&m, "alone", "topic", "");
        for group in [&family, &work] {
            m.link_nodes(group[0], group[1], "with", "t").unwrap();
            m.link_nodes(group[1], group[2], "with", "t").unwrap();
            m.link_nodes(group[0], group[2], "with", "t").unwrap();
            m.link_nodes(group[0], group[2], "with", "t").unwrap();
        }
        m.with(|c| c.execute("INSERT INTO conversations (id, created_at, updated_at) VALUES ('conv_1', 'x', 'x')", [])).unwrap();
        for id in [work[0], work[1], family[0]] {
            m.mention(id, "conversation", "conv_1").unwrap();
        }
        assert_eq!(m.regroup().unwrap(), 2);
        let nodes = m.all_nodes().unwrap();
        let area = |id: i64| nodes.iter().find(|n| n.id == id).unwrap().area;
        assert!(family.iter().all(|id| area(*id) == area(family[0])));
        assert!(work.iter().all(|id| area(*id) == area(work[0])));
        assert_ne!(area(family[0]), area(work[0]));
        assert_eq!(area(alone), alone);
        let conv_area: i64 = m.with(|c| c.query_row("SELECT area FROM conversations WHERE id = 'conv_1'", [], |r| r.get(0))).unwrap();
        assert_eq!(conv_area, area(work[0]));
    }

    #[test]
    fn facts_and_conversations_hang_on_nodes() {
        let (_f, m) = store();
        let lina = node(&m, "لينا", "person", "");
        let (fact, _) = m.add_fact("لينا تعيش في برلين", "", "user", "core").unwrap();
        m.mention(lina, "fact", &fact.to_string()).unwrap();
        let (loose, _) = m.add_fact("أحب القهوة", "", "user", "core").unwrap();
        m.with(|c| c.execute("INSERT INTO conversations (id, created_at, updated_at, title, summary) VALUES ('conv_9', 'a', 'b', 'سفر', 'خطة زيارة لينا في برلين')", [])).unwrap();
        m.with(|c| index_conversation(c, "conv_9")).unwrap();
        m.mention(lina, "conversation", "conv_9").unwrap();
        let explained = m.explain(lina).unwrap().unwrap();
        assert_eq!(explained.facts.len(), 1);
        assert_eq!(explained.conversations[0].id, "conv_9");
        assert_eq!(m.loose_facts(10).unwrap().iter().map(|f| f["id"].as_i64().unwrap()).collect::<Vec<_>>(), vec![loose]);
        assert_eq!(m.find_conversations("زيارة برلين", 3).unwrap()[0].id, "conv_9");
        assert_eq!(m.nodes_of_fact(fact).unwrap(), vec![lina]);
        let before = m.signature().unwrap();
        m.forget(fact).unwrap();
        assert!(m.explain(lina).unwrap().unwrap().facts.is_empty());
        assert_ne!(m.signature().unwrap(), before);
        m.delete_conversation("conv_9").unwrap();
        assert!(m.find_conversations("زيارة برلين", 3).unwrap().is_empty());
        assert!(m.nodes_of_conversation("conv_9").unwrap().is_empty());
    }
}
