//! What memory gives one turn, and how the memory tools show it. A turn gets the facts
//! that match the message, the nodes it names with their nearest neighbours, the links
//! between them and the summaries of past conversations about them, within a budget: the
//! model reads what relates to the message, never the whole memory. When it needs more
//! it asks (memory_explore, memory_explain, memory_path, conversation_read).

use std::collections::HashSet;

use serde_json::Value;

use super::graph::{ConversationRef, Explained, Subgraph};
use super::MemoryStore;

/// Characters one turn may get from memory (about 700 tokens).
const BUDGET: usize = 2400;
/// Nodes a message may start from, and how many a turn reads around them.
const SEEDS: usize = 3;
const AROUND: usize = 6;
const FACTS_PER_NODE: usize = 3;
const CONVERSATIONS: usize = 3;
const SUMMARY_CHARS: usize = 240;

/// Lines up to a character budget; what does not fit is left out.
struct Budget {
    left: usize,
    sections: Vec<(String, Vec<String>)>,
}

impl Budget {
    fn new(chars: usize) -> Self {
        Self { left: chars, sections: vec![] }
    }

    fn section(&mut self, title: &str) {
        self.sections.push((title.to_string(), vec![]));
    }

    fn line(&mut self, line: String) -> bool {
        let size = line.chars().count() + 1;
        if size > self.left {
            return false;
        }
        self.left -= size;
        if let Some((_, lines)) = self.sections.last_mut() {
            lines.push(line);
        }
        true
    }

    fn render(self) -> String {
        self.sections
            .into_iter()
            .filter(|(_, lines)| !lines.is_empty())
            .map(|(title, lines)| format!("### {title}\n{}", lines.join("\n")))
            .collect::<Vec<_>>()
            .join("\n\n")
    }
}

fn short(text: &str, max: usize) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= max {
        return flat;
    }
    format!("{}…", flat.chars().take(max).collect::<String>())
}

fn fact_text(fact: &Value) -> &str {
    fact["text"].as_str().unwrap_or("")
}

fn conversation_line(c: &ConversationRef) -> String {
    let day: String = c.created_at.chars().take(10).collect();
    format!("- {day} «{}» ({}): {}", c.title, c.id, short(&c.summary, SUMMARY_CHARS))
}

/// Nodes, their facts and the links between them, as lines for the model.
fn write_subgraph(store: &MemoryStore, graph: &Subgraph, budget: &mut Budget, shown: &mut HashSet<i64>, per_node: usize) {
    budget.section("What you know");
    for node in &graph.nodes {
        let about = if node.summary.is_empty() { String::new() } else { format!(": {}", node.summary) };
        let also = if node.aliases.is_empty() { String::new() } else { format!(" (also {})", node.aliases.join(", ")) };
        if !budget.line(format!("- {}{also} [{}]{about}", node.label, node.kind)) {
            break;
        }
        for fact in store.facts_of(node.id, per_node).unwrap_or_default() {
            let id = fact["id"].as_i64().unwrap_or(0);
            if shown.insert(id) {
                budget.line(format!("  - {} (#{id})", fact_text(&fact)));
            }
        }
    }
    budget.section("Links");
    for edge in &graph.edges {
        budget.line(format!("- {} → {} → {}", graph.label(edge.from), edge.relation, graph.label(edge.to)));
    }
}

impl MemoryStore {
    /// The part of memory that relates to `query`, as a block for the turn; empty when
    /// nothing does. `current` is the conversation going on, left out of past ones.
    pub fn recall_block(&self, query: &str, current: &str, limit: usize) -> String {
        let facts = self.search_facts(query, limit.max(1), false).unwrap_or_default();
        let mut seeds: Vec<i64> = self.find_nodes(query, SEEDS).unwrap_or_default().into_iter().map(|(id, _)| id).collect();
        // A fact that matches brings the nodes it is about.
        for fact in &facts {
            for node in self.nodes_of_fact(fact["id"].as_i64().unwrap_or(0)).unwrap_or_default() {
                if seeds.len() < SEEDS + 2 && !seeds.contains(&node) {
                    seeds.push(node);
                }
            }
        }
        let graph = if seeds.is_empty() { Subgraph::default() } else { self.neighbourhood(&seeds, 1, AROUND.max(seeds.len())).unwrap_or_default() };

        let mut budget = Budget::new(BUDGET);
        let mut shown: HashSet<i64> = HashSet::new();
        budget.section("Saved facts");
        for fact in &facts {
            let id = fact["id"].as_i64().unwrap_or(0);
            if budget.line(format!("- {} (#{id})", fact_text(fact))) {
                shown.insert(id);
            }
        }
        write_subgraph(self, &graph, &mut budget, &mut shown, FACTS_PER_NODE);

        let mut past: Vec<ConversationRef> = vec![];
        for seed in seeds.iter().take(SEEDS) {
            past.extend(self.conversations_of(*seed, CONVERSATIONS).unwrap_or_default());
        }
        past.extend(self.find_conversations(query, CONVERSATIONS).unwrap_or_default());
        let mut seen: HashSet<String> = HashSet::from([current.to_string()]);
        past.retain(|c| seen.insert(c.id.clone()));
        budget.section("Past conversations");
        for conversation in past.iter().take(CONVERSATIONS) {
            budget.line(conversation_line(conversation));
        }

        let body = budget.render();
        if body.is_empty() {
            return String::new();
        }
        let _ = self.touch(&shown.iter().copied().collect::<Vec<_>>());
        let _ = self.touch_nodes(&graph.nodes.iter().map(|n| n.id).collect::<Vec<_>>());
        format!(
            "## Memory\nOnly what relates to this message, from long-term memory and past conversations. \
             Use it only when relevant; never invent a memory or mention this block. For more, use \
             memory_explore or conversation_read.\n\n{body}"
        )
    }

    /// The summary of what was said earlier in `conversation`, when the turns shown
    /// (`shown_user_turns`) do not reach back to its start.
    pub fn earlier_summary(&self, conversation: &str, shown_user_turns: usize) -> Option<String> {
        let (summary, said): (String, i64) = self
            .with(|c| {
                c.query_row(
                    "SELECT summary, (SELECT COUNT(*) FROM turns WHERE conversation_id = ?1 AND role = 'user')
                     FROM conversations WHERE id = ?1",
                    [conversation],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
            })
            .ok()?;
        (!summary.is_empty() && said as usize > shown_user_turns).then_some(summary)
    }

    /// memory_explore: the nodes `query` names and what lies up to `depth` links around them.
    pub fn explore_text(&self, query: &str, depth: usize) -> anyhow::Result<String> {
        let seeds: Vec<i64> = self.find_nodes(query, SEEDS)?.into_iter().map(|(id, _)| id).collect();
        if seeds.is_empty() {
            let facts = self.search_facts(query, 8, false)?;
            if facts.is_empty() {
                return Ok("nothing in memory relates to that".into());
            }
            return Ok(facts.iter().map(|f| format!("- {} (#{})", fact_text(f), f["id"])).collect::<Vec<_>>().join("\n"));
        }
        let graph = self.neighbourhood(&seeds, depth.clamp(1, 3), 16)?;
        let mut budget = Budget::new(BUDGET * 2);
        let mut shown = HashSet::new();
        write_subgraph(self, &graph, &mut budget, &mut shown, 5);
        budget.section("Past conversations");
        let mut seen = HashSet::new();
        for seed in &seeds {
            for conversation in self.conversations_of(*seed, 4)? {
                if seen.insert(conversation.id.clone()) {
                    budget.line(conversation_line(&conversation));
                }
            }
        }
        Ok(budget.render())
    }

    /// memory_explain: one node by name, with everything tied to it.
    pub fn explain_text(&self, name: &str) -> anyhow::Result<String> {
        let id = match self.node_named(name)? {
            Some(id) => id,
            None => match self.find_nodes(name, 1)?.first() {
                Some((id, _)) => *id,
                None => return Ok(format!("memory has nothing called {name:?}")),
            },
        };
        let Some(Explained { node, links, facts, conversations }) = self.explain(id)? else {
            return Ok(format!("memory has nothing called {name:?}"));
        };
        let mut out = vec![format!("{} [{}]", node.label, node.kind)];
        if !node.aliases.is_empty() {
            out.push(format!("Also called: {}", node.aliases.join(", ")));
        }
        if !node.summary.is_empty() {
            out.push(node.summary.clone());
        }
        if !facts.is_empty() {
            out.push("Facts:".into());
            out.extend(facts.iter().map(|f| format!("- {} (#{})", fact_text(f), f["id"])));
        }
        if !links.is_empty() {
            out.push("Links:".into());
            out.extend(links.iter().map(|(edge, other)| {
                if edge.from == node.id {
                    format!("- {} → {}", edge.relation, other.label)
                } else {
                    format!("- {} → {} → this", other.label, edge.relation)
                }
            }));
        }
        if !conversations.is_empty() {
            out.push("Conversations:".into());
            out.extend(conversations.iter().map(conversation_line));
        }
        Ok(out.join("\n"))
    }

    /// memory_path: how two things in memory are connected.
    pub fn path_text(&self, from: &str, to: &str) -> anyhow::Result<String> {
        let find = |name: &str| -> anyhow::Result<Option<i64>> {
            Ok(match self.node_named(name)? {
                Some(id) => Some(id),
                None => self.find_nodes(name, 1)?.first().map(|(id, _)| *id),
            })
        };
        let (Some(a), Some(b)) = (find(from)?, find(to)?) else {
            return Ok("one of them is not in memory".into());
        };
        let Some(path) = self.path(a, b)? else {
            return Ok("memory holds no chain of links between them".into());
        };
        let mut steps = vec![path.label(a).to_string()];
        for (edge, node) in path.edges.iter().zip(path.nodes.iter().skip(1)) {
            let arrow = if edge.to == node.id { format!("—{}→", edge.relation) } else { format!("←{}—", edge.relation) };
            steps.push(format!("{arrow} {}", node.label));
        }
        Ok(steps.join(" "))
    }

    /// conversation_read: a past conversation's summary and turns, or only the turns that
    /// match `query` (with the one before and after each).
    pub fn conversation_text(&self, id: &str, query: &str, limit: usize) -> anyhow::Result<String> {
        let Some(info) = self.get_conversation(id)? else { return Ok(format!("no conversation {id}")) };
        let summary: String = self.with(|c| c.query_row("SELECT summary FROM conversations WHERE id = ?", [id], |r| r.get(0)))?;
        let turns: Vec<&Value> = info["messages"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|m| matches!(m["role"].as_str(), Some("user" | "assistant")) && !m["content"].as_str().unwrap_or("").trim().is_empty())
            .collect();
        let keep: Vec<usize> = if query.trim().is_empty() {
            (turns.len().saturating_sub(limit)..turns.len()).collect()
        } else {
            let hits: Vec<usize> = turns
                .iter()
                .enumerate()
                .filter(|(_, t)| crate::textsim::semantic_similarity(query, t["content"].as_str().unwrap_or("")) > 0.3)
                .map(|(i, _)| i)
                .collect();
            let mut around: Vec<usize> = hits.iter().flat_map(|i| i.saturating_sub(1)..=(i + 1).min(turns.len().saturating_sub(1))).collect();
            around.sort_unstable();
            around.dedup();
            around.into_iter().take(limit).collect()
        };
        let mut out = vec![format!("«{}» {}", info["title"].as_str().unwrap_or(""), info["created_at"].as_str().unwrap_or("").chars().take(10).collect::<String>())];
        if !summary.is_empty() {
            out.push(format!("Summary: {summary}"));
        }
        if keep.is_empty() && !query.trim().is_empty() {
            out.push("no turn in it matches that".into());
        }
        for i in keep {
            let turn = turns[i];
            out.push(format!("[{}] {}", turn["role"].as_str().unwrap_or(""), short(turn["content"].as_str().unwrap_or(""), 600)));
        }
        Ok(out.join("\n"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn store() -> (tempfile::TempDir, MemoryStore) {
        let folder = tempfile::tempdir().unwrap();
        let store = MemoryStore::open(&folder.path().join("memory.db"), 5).unwrap();
        (folder, store)
    }

    /// A small life: family in one corner, work in another, and an unrelated crowd.
    fn life(m: &MemoryStore) -> (i64, i64) {
        let lina = m.upsert_node("لينا", "person", "أخت المستخدم", &[]).unwrap().unwrap();
        let berlin = m.upsert_node("برلين", "place", "", &[]).unwrap().unwrap();
        m.link_nodes(lina, berlin, "تعيش في", "t").unwrap();
        let (fact, _) = m.add_fact("لينا تعمل طبيبة أطفال", "", "user", "core").unwrap();
        m.mention(lina, "fact", &fact.to_string()).unwrap();
        let jarvis = m.upsert_node("Jarvis", "project", "مساعد المستخدم بلغة Rust", &[]).unwrap().unwrap();
        for i in 0..40 {
            let other = m.upsert_node(&format!("module{i}"), "topic", "part of Jarvis", &[]).unwrap().unwrap();
            m.link_nodes(jarvis, other, "has", "t").unwrap();
            let (f, _) = m.add_fact(&format!("module{i} handles feature number {i}"), "", "user", "core").unwrap();
            m.mention(other, "fact", &f.to_string()).unwrap();
        }
        m.add_turn("user", "خطة لزيارة لينا", "web", "x", "conv_trip", &json!([]), "", "", &[]).unwrap();
        m.set_conversation_summary("conv_trip", "خطط المستخدم لزيارة لينا في برلين").unwrap();
        m.mention(lina, "conversation", "conv_trip").unwrap();
        (lina, jarvis)
    }

    #[test]
    fn a_turn_reads_only_what_relates_to_it() {
        let (_f, m) = store();
        life(&m);
        let block = m.recall_block("متى سأزور لينا؟", "conv_now", 5);
        assert!(block.contains("لينا [person]: أخت المستخدم"), "{block}");
        assert!(block.contains("طبيبة أطفال"));
        assert!(block.contains("لينا → تعيش في → برلين"));
        assert!(block.contains("conv_trip"));
        assert!(!block.contains("module"), "the other corner of memory is not read: {block}");
        assert!(m.recall_block("متى سأزور لينا؟", "conv_trip", 5).matches("conv_trip").count() == 0, "the current conversation is not a past one");
        assert_eq!(m.recall_block("ما هو الطقس", "", 5), "");
    }

    #[test]
    fn a_big_neighbourhood_stays_within_budget() {
        let (_f, m) = store();
        life(&m);
        let block = m.recall_block("كيف أحسّن Jarvis", "", 5);
        assert!(block.contains("Jarvis [project]"));
        assert!(block.chars().count() <= BUDGET + 400, "{}", block.chars().count());
        assert!(block.matches("module").count() < 20, "only the strongest neighbours: {block}");
    }

    #[test]
    fn the_tools_go_deeper_on_request() {
        let (_f, m) = store();
        let (lina, _) = life(&m);
        let explored = m.explore_text("لينا", 2).unwrap();
        assert!(explored.contains("برلين") && explored.contains("conv_trip"), "{explored}");
        let explained = m.explain_text("لينا").unwrap();
        assert!(explained.contains("Facts:") && explained.contains("تعيش في → برلين"), "{explained}");
        assert!(m.explain_text("نيويورك").unwrap().contains("nothing"));
        assert_eq!(m.path_text("برلين", "لينا").unwrap(), "برلين ←تعيش في— لينا");
        assert!(m.path_text("لينا", "Jarvis").unwrap().contains("no chain"));
        let read = m.conversation_text("conv_trip", "", 10).unwrap();
        assert!(read.contains("Summary: خطط") && read.contains("[user] خطة لزيارة لينا"), "{read}");
        assert!(m.conversation_text("conv_trip", "طقس", 10).unwrap().contains("no turn"));
        assert_eq!(m.earlier_summary("conv_trip", 0).as_deref(), Some("خطط المستخدم لزيارة لينا في برلين"));
        assert_eq!(m.earlier_summary("conv_trip", 1), None, "every turn is shown: no summary needed");
        assert!(m.nodes(&[lina]).unwrap()[0].id == lina);
    }
}
