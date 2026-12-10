//! Memory layers on top of the facts table.
//!
//! working   today's context; gone from recall within a day unless it keeps being used
//! episodic  what happened lately; fades over weeks
//! core      who the user is and what they decided; practically permanent
//! archive   faded or put away: kept, never recalled on its own, can be restored
//!
//! Nothing is deleted here. Fading only moves a fact to the archive. Facts that keep being
//! used move up a layer; similar facts are linked, and the dashboard draws the links.

use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value};

use super::{fact_json, now, parse_time, strength, MemoryStore};
use crate::textsim::semantic_similarity;

/// Below this strength a working or episodic fact goes to the archive.
pub const FADED: f64 = 0.12;
/// Uses after which a fact moves up a layer.
const PROMOTE_USES: &[(&str, i64)] = &[("working", 3), ("episodic", 6)];
/// Similarity from which a new fact is linked to an older one, and how many links at most.
const LINK_AT: f64 = 0.45;
const MAX_LINKS: usize = 4;

fn next_tier(tier: &str) -> &str {
    match tier {
        "working" => "episodic",
        "episodic" => "core",
        other => other,
    }
}

impl MemoryStore {
    /// One layer up (working → episodic → core); an archived fact is restored.
    pub fn promote(&self, id: i64) -> anyhow::Result<String> {
        let tier: Option<String> = self.with(|c| c.query_row("SELECT tier FROM facts WHERE id = ?", [id], |r| r.get(0)).optional())?;
        let tier = tier.ok_or_else(|| anyhow::anyhow!("no memory #{id}"))?;
        if tier == "archive" {
            return self.restore(id);
        }
        let target = next_tier(&tier).to_string();
        self.set_tier(id, &target)?;
        Ok(target)
    }

    /// Count a use; facts that keep being used move up a layer and stop expiring.
    pub fn touch(&self, ids: &[i64]) -> anyhow::Result<()> {
        let stamp = now();
        self.with(|c| {
            for id in ids {
                c.execute("UPDATE facts SET uses = uses + 1, last_used = ? WHERE id = ?", params![stamp, id])?;
                for (tier, needed) in PROMOTE_USES {
                    c.execute(
                        "UPDATE facts SET tier = ?, uses = 0, expires_at = '' WHERE id = ? AND tier = ? AND uses >= ?",
                        params![next_tier(tier), id, tier, needed],
                    )?;
                }
            }
            Ok(())
        })
    }

    /// Link two facts (both must exist); a link already there takes the new weight.
    pub fn link(&self, a: i64, b: i64, weight: f64, kind: &str) -> anyhow::Result<bool> {
        if a == b {
            return Ok(false);
        }
        let (low, high) = (a.min(b), a.max(b));
        self.with(|c| {
            let found: i64 = c.query_row("SELECT COUNT(*) FROM facts WHERE id IN (?, ?)", [low, high], |r| r.get(0))?;
            if found != 2 {
                return Ok(false);
            }
            c.execute("INSERT OR REPLACE INTO fact_links (a, b, weight, kind) VALUES (?, ?, ?, ?)", params![low, high, weight, kind])?;
            Ok(true)
        })
    }

    /// Link a new fact to the (at most four) recent facts most like it.
    pub(super) fn auto_link(&self, id: i64) -> anyhow::Result<()> {
        self.with(|c| {
            let mine: Option<String> = c
                .query_row("SELECT text || ' ' || tags FROM facts WHERE id = ?", [id], |r| r.get(0))
                .optional()?;
            let Some(mine) = mine else { return Ok(()) };
            let others: Vec<(i64, String)> = c
                .prepare("SELECT id, text || ' ' || tags FROM facts WHERE id <> ? AND tier <> 'archive' ORDER BY updated_at DESC LIMIT 300")?
                .query_map([id], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<_>>()?;
            let mut scored: Vec<(f64, i64)> = others.iter().map(|(other, text)| (semantic_similarity(&mine, text), *other)).collect();
            scored.sort_by(|a, b| b.0.total_cmp(&a.0).then(b.1.cmp(&a.1)));
            for (score, other) in scored.into_iter().take(MAX_LINKS).take_while(|(score, _)| *score >= LINK_AT) {
                c.execute(
                    "INSERT OR IGNORE INTO fact_links (a, b, weight, kind) VALUES (?, ?, ?, 'similar')",
                    params![id.min(other), id.max(other), (score * 1000.0).round() / 1000.0],
                )?;
            }
            Ok(())
        })
    }

    /// Archive what expired or faded: (expired, faded). Run at start and once a day.
    pub fn maintain(&self) -> anyhow::Result<(usize, usize)> {
        let moment = parse_time(&now());
        self.with(|c| {
            let rows: Vec<(i64, String, f64, i64, String, String, String)> = c
                .prepare("SELECT id, tier, importance, uses, updated_at, last_used, expires_at FROM facts WHERE tier <> 'archive'")?
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?)))?
                .collect::<rusqlite::Result<_>>()?;
            let (mut expired, mut faded) = (0, 0);
            for (id, tier, importance, uses, updated, last_used, expires) in rows {
                if !expires.is_empty() && parse_time(&expires) <= moment {
                    expired += 1;
                } else if tier != "core" && strength(&tier, importance, uses, &updated, &last_used) < FADED {
                    faded += 1;
                } else {
                    continue;
                }
                c.execute("UPDATE facts SET archived_from = tier, tier = 'archive' WHERE id = ?", [id])?;
            }
            Ok((expired, faded))
        })
    }

    /// The newest `limit` facts and the links between them (the dashboard's memory map).
    pub fn graph(&self, limit: usize) -> anyhow::Result<Value> {
        self.with(|c| {
            let nodes: Vec<Value> = c
                .prepare("SELECT * FROM facts ORDER BY updated_at DESC LIMIT ?")?
                .query_map([limit.max(1) as i64], fact_json)?
                .collect::<rusqlite::Result<_>>()?;
            let ids: std::collections::HashSet<i64> = nodes.iter().filter_map(|n| n["id"].as_i64()).collect();
            let links: Vec<Value> = c
                .prepare("SELECT a, b, weight, kind FROM fact_links")?
                .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, f64>(2)?, r.get::<_, String>(3)?)))?
                .filter_map(Result::ok)
                .filter(|(a, b, _, _)| ids.contains(a) && ids.contains(b))
                .map(|(a, b, weight, kind)| json!({"a": a, "b": b, "weight": weight, "kind": kind}))
                .collect();
            Ok(json!({"nodes": nodes, "links": links}))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> (tempfile::TempDir, MemoryStore) {
        let folder = tempfile::tempdir().unwrap();
        let store = MemoryStore::open(&folder.path().join("memory.db"), 5).unwrap();
        (folder, store)
    }

    fn tier(store: &MemoryStore, id: i64) -> String {
        store.with(|c| c.query_row("SELECT tier FROM facts WHERE id = ?", [id], |r| r.get(0))).unwrap()
    }

    #[test]
    fn promote_goes_one_layer_up_and_restores_the_archive() {
        let (_f, store) = store();
        let (id, _) = store.add_fact("meeting at nine", "", "user", "working").unwrap();
        assert_eq!(store.promote(id).unwrap(), "episodic");
        let expires: String = store.with(|c| c.query_row("SELECT expires_at FROM facts WHERE id = ?", [id], |r| r.get(0))).unwrap();
        assert_eq!(expires, "", "a promoted fact stops expiring");
        assert_eq!(store.promote(id).unwrap(), "core");
        store.set_tier(id, "archive").unwrap();
        assert_eq!(store.promote(id).unwrap(), "core");
        assert!(store.promote(999).is_err());
    }

    #[test]
    fn use_moves_a_fact_up() {
        let (_f, store) = store();
        let (id, _) = store.add_fact("parking spot B4", "", "user", "working").unwrap();
        for _ in 0..3 {
            store.touch(&[id]).unwrap();
        }
        assert_eq!(tier(&store, id), "episodic");
    }

    #[test]
    fn expired_and_faded_facts_go_to_the_archive() {
        let (_f, store) = store();
        let (old, _) = store.add_fact("today only", "", "user", "working").unwrap();
        let (faint, _) = store.add_fact("something from last year", "", "user", "episodic").unwrap();
        let (kept, _) = store.add_fact("my name is Sam", "", "user", "core").unwrap();
        store.with(|c| {
            c.execute("UPDATE facts SET expires_at = '2020-01-01T00:00:00+00:00' WHERE id = ?", [old])?;
            c.execute("UPDATE facts SET updated_at = '2020-01-01T00:00:00+00:00' WHERE id IN (?, ?)", [faint, kept])
        })
        .unwrap();
        assert_eq!(store.maintain().unwrap(), (1, 1));
        assert_eq!((tier(&store, old), tier(&store, faint), tier(&store, kept)), ("archive".into(), "archive".into(), "core".into()));
        assert_eq!(store.restore(old).unwrap(), "episodic");
    }

    #[test]
    fn similar_facts_are_linked_and_drawn() {
        let (_f, store) = store();
        let (a, _) = store.add_fact("my sister Lina lives in Berlin", "family", "user", "core").unwrap();
        let (b, _) = store.add_fact("my sister Lina lives in Berlin with her kids", "family", "user", "core").unwrap();
        let (c, _) = store.add_fact("the car needs new tyres", "", "user", "core").unwrap();
        assert!(store.link(a, c, 1.0, "user").unwrap());
        assert!(!store.link(a, a, 1.0, "user").unwrap() && !store.link(a, 999, 1.0, "user").unwrap());
        let graph = store.graph(10).unwrap();
        assert_eq!(graph["nodes"].as_array().unwrap().len(), 3);
        let links = graph["links"].as_array().unwrap();
        assert!(links.iter().any(|l| l["a"] == a && l["b"] == b && l["kind"] == "similar"), "{links:?}");
        assert!(links.iter().any(|l| l["a"] == a && l["b"] == c && l["kind"] == "user"));
        store.forget(c).unwrap();
        assert_eq!(store.graph(10).unwrap()["links"].as_array().unwrap().len(), 1);
    }
}
