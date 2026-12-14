//! Jarvis's memory as pages of an Obsidian vault, all inside one folder of it
//! (`[obsidian] folder`, "Jarvis" by default); nothing outside that folder is touched.
//!
//! <home>.md       "ذاكرة Jarvis": the areas, recent conversations, facts tied to nothing
//! Areas/           one page per group of things that hang together
//! People/ Projects/ Places/ Organizations/ Topics/   one page per node, with [[links]]
//! Conversations/   one page per summarised conversation: the summary, never the words
//! Notes/           Jarvis's notes, when `[obsidian] notes` is on
//!
//! Pages are written from memory and read back: a fact line changed, removed or added,
//! or a summary rewritten, changes memory too. Text under "My notes" stays as it is, and
//! a page the user changed is copied to `.history` before it is written again.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use anyhow::Result;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::memory::{ConversationRef, Edge, MemoryStore, Node};

pub const NOTES: &str = "Notes";
const HISTORY: &str = ".history";

/// Headings and words of the pages, in the user's language. Pages in either language
/// are read back.
pub struct Words {
    home: &'static str,
    facts: &'static str,
    links: &'static str,
    conversations: &'static str,
    related: &'static str,
    members: &'static str,
    my_notes: &'static str,
    areas: &'static str,
    recent: &'static str,
    loose: &'static str,
    area: &'static str,
    intro: &'static str,
}

const ARABIC: Words = Words {
    home: "ذاكرة Jarvis", facts: "الحقائق", links: "الروابط", conversations: "المحادثات", related: "مرتبطة بـ", members: "ما فيه",
    my_notes: "ملاحظاتي", areas: "المجالات", recent: "آخر المحادثات", loose: "حقائق عامة", area: "مجال",
    intro: "ذاكرة Jarvis: يكتبها ويقرأ تعديلاتك. عدّل سطر حقيقة أو احذفه أو أضف سطرًا، واكتب ما تشاء تحت «ملاحظاتي».",
};

const ENGLISH: Words = Words {
    home: "Jarvis Memory", facts: "Facts", links: "Links", conversations: "Conversations", related: "Related", members: "In it",
    my_notes: "My notes", areas: "Areas", recent: "Recent conversations", loose: "General facts", area: "Area",
    intro: "Jarvis's memory: written by Jarvis, and your edits are read back. Change, remove or add a fact line, and write anything under \"My notes\".",
};

impl Words {
    pub fn for_language(language: &str) -> &'static Words {
        if language.eq_ignore_ascii_case("en") { &ENGLISH } else { &ARABIC }
    }
}

fn folder_of(kind: &str) -> &'static str {
    match kind {
        "person" => "People",
        "project" => "Projects",
        "place" => "Places",
        "organization" => "Organizations",
        _ => "Topics",
    }
}

/// A file name Obsidian and every file system accept, and that links can use.
fn file_name(label: &str) -> String {
    let cleaned: String = label.chars().map(|c| if "/\\:*?\"<>|#^[]".contains(c) || c.is_control() { ' ' } else { c }).collect();
    let name: String = cleaned.split_whitespace().collect::<Vec<_>>().join(" ").trim_matches('.').chars().take(80).collect();
    if name.trim().is_empty() { "untitled".into() } else { name.trim().to_string() }
}

fn hash(text: &str) -> String {
    Sha256::digest(text.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

fn quoted(text: &str) -> String {
    serde_json::to_string(text).unwrap_or_else(|_| "\"\"".into())
}

/// What a page shows, so that edits to it can be read back.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "id", rename_all = "lowercase")]
enum Shows {
    Home,
    Node(i64),
    Conversation(String),
    Area(i64),
}

#[derive(Debug, Clone)]
struct Page {
    path: String,
    shows: Shows,
    body: String,
    facts: Vec<i64>,
}

/// What Jarvis last wrote to each page.
#[derive(Debug, Default, Serialize, Deserialize)]
struct State {
    pages: BTreeMap<String, Written>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Written {
    hash: String,
    shows: Shows,
    #[serde(default)]
    facts: Vec<i64>,
}

/// Memory as the pages need it.
struct View {
    nodes: Vec<Node>,
    edges: Vec<Edge>,
    facts: HashMap<i64, Vec<Value>>,
    conversations: Vec<ConversationRef>,
    talked_about: HashMap<String, Vec<i64>>,
    loose: Vec<Value>,
}

impl View {
    fn read(store: &MemoryStore) -> Result<Self> {
        let nodes = store.all_nodes()?;
        let mut facts = HashMap::new();
        for node in &nodes {
            facts.insert(node.id, store.facts_of(node.id, 200)?);
        }
        let conversations = store.summarised_conversations()?;
        let mut talked_about = HashMap::new();
        for conversation in &conversations {
            talked_about.insert(conversation.id.clone(), store.nodes_of_conversation(&conversation.id)?);
        }
        Ok(Self { nodes, edges: store.all_edges()?, facts, conversations, talked_about, loose: store.loose_facts(500)? })
    }
}

fn fact_lines(facts: &[Value]) -> (Vec<String>, Vec<i64>) {
    facts
        .iter()
        .map(|f| {
            let id = f["id"].as_i64().unwrap_or(0);
            (format!("- {} ^f{id}", f["text"].as_str().unwrap_or("")), id)
        })
        .unzip()
}

fn front(pairs: &[(&str, String)]) -> String {
    let lines: Vec<String> = pairs.iter().filter(|(_, v)| !v.is_empty()).map(|(k, v)| format!("{k}: {v}")).collect();
    format!("---\n{}\n---\n", lines.join("\n"))
}

/// Every page, named so that no two clash (Obsidian links by file name).
fn pages(view: &View, words: &Words) -> Vec<Page> {
    let mut taken: HashSet<String> = HashSet::from([words.home.to_lowercase()]);
    let mut claim = |label: &str, id: &str| -> String {
        let base = file_name(label);
        let name = if taken.insert(base.to_lowercase()) { base } else { format!("{base} ({id})") };
        taken.insert(name.to_lowercase());
        name
    };
    let node_name: HashMap<i64, String> = view.nodes.iter().map(|n| (n.id, claim(&n.label, &n.id.to_string()))).collect();
    let conversation_name: HashMap<&str, String> = view
        .conversations
        .iter()
        .map(|c| (c.id.as_str(), claim(&format!("{} {}", &c.created_at.chars().take(10).collect::<String>(), c.title), &c.id)))
        .collect();
    let mut areas: BTreeMap<i64, Vec<&Node>> = BTreeMap::new();
    for node in &view.nodes {
        areas.entry(node.area).or_default().push(node);
    }
    areas.retain(|_, members| members.len() > 1);
    let label_of = |id: i64| view.nodes.iter().find(|n| n.id == id).map_or(String::new(), |n| n.label.clone());
    let area_name: HashMap<i64, String> = areas.keys().map(|a| (*a, claim(&format!("{} {}", words.area, label_of(*a)), &format!("area {a}")))).collect();
    let link = |name: &str| format!("[[{name}]]");
    let mut out = vec![];

    for node in &view.nodes {
        let name = &node_name[&node.id];
        let (facts, fact_ids) = fact_lines(view.facts.get(&node.id).map_or(&[][..], Vec::as_slice));
        let mut links = vec![];
        for edge in view.edges.iter().filter(|e| e.from == node.id || e.to == node.id) {
            let outgoing = edge.from == node.id;
            let Some(other) = node_name.get(if outgoing { &edge.to } else { &edge.from }) else { continue };
            links.push(if outgoing { format!("- {} {}", edge.relation, link(other)) } else { format!("- {} {}", link(other), edge.relation) });
        }
        let talks: Vec<String> = view
            .conversations
            .iter()
            .filter(|c| view.talked_about.get(&c.id).is_some_and(|ids| ids.contains(&node.id)))
            .map(|c| format!("- {}", link(&conversation_name[c.id.as_str()])))
            .collect();
        let aliases = if node.aliases.is_empty() { String::new() } else { format!("[{}]", node.aliases.iter().map(|a| quoted(a)).collect::<Vec<_>>().join(", ")) };
        let mut body = front(&[
            ("jarvis", format!("node-{}", node.id)), ("kind", node.kind.clone()), ("aliases", aliases),
            ("area", area_name.get(&node.area).map(|a| quoted(&link(a))).unwrap_or_default()),
            ("tags", format!("[jarvis/{}]", node.kind)), ("updated", node.updated_at.chars().take(10).collect()),
        ]);
        body.push_str(&format!("# {}\n\n", node.label));
        if !node.summary.is_empty() {
            body.push_str(&format!("{}\n\n", node.summary));
        }
        body.push_str(&format!("## {}\n{}\n\n", words.facts, facts.join("\n")));
        if !links.is_empty() {
            body.push_str(&format!("## {}\n{}\n\n", words.links, links.join("\n")));
        }
        if !talks.is_empty() {
            body.push_str(&format!("## {}\n{}\n\n", words.conversations, talks.join("\n")));
        }
        out.push(Page { path: format!("{}/{name}.md", folder_of(&node.kind)), shows: Shows::Node(node.id), body, facts: fact_ids });
    }

    for conversation in &view.conversations {
        let name = &conversation_name[conversation.id.as_str()];
        let related: Vec<String> = view.talked_about.get(&conversation.id).into_iter().flatten().filter_map(|id| node_name.get(id)).map(|n| link(n)).collect();
        let mut body = front(&[
            ("jarvis", format!("conversation-{}", conversation.id)), ("date", conversation.created_at.chars().take(10).collect()),
            ("area", area_name.get(&conversation.area).map(|a| quoted(&link(a))).unwrap_or_default()),
            ("tags", "[jarvis/conversation]".into()),
        ]);
        body.push_str(&format!("# {}\n\n{}\n\n", conversation.title, conversation.summary));
        if !related.is_empty() {
            body.push_str(&format!("## {}\n{}\n\n", words.related, related.join(" · ")));
        }
        out.push(Page { path: format!("Conversations/{name}.md"), shows: Shows::Conversation(conversation.id.clone()), body, facts: vec![] });
    }

    for (area, members) in &areas {
        let name = &area_name[area];
        let mut body = front(&[("jarvis", format!("area-{area}")), ("tags", "[jarvis/area]".into())]);
        body.push_str(&format!("# {}\n\n## {}\n", label_of(*area), words.members));
        for member in members {
            let about = if member.summary.is_empty() { String::new() } else { format!(": {}", member.summary) };
            body.push_str(&format!("- {}{about}\n", link(&node_name[&member.id])));
        }
        let talks: Vec<String> = view.conversations.iter().filter(|c| c.area == *area).map(|c| format!("- {}", link(&conversation_name[c.id.as_str()]))).collect();
        if !talks.is_empty() {
            body.push_str(&format!("\n## {}\n{}\n", words.conversations, talks.join("\n")));
        }
        body.push('\n');
        out.push(Page { path: format!("Areas/{name}.md"), shows: Shows::Area(*area), body, facts: vec![] });
    }

    let (loose, loose_ids) = fact_lines(&view.loose);
    let mut body = front(&[("jarvis", "home".into()), ("tags", "[jarvis]".into())]);
    body.push_str(&format!("# Jarvis\n\n{}\n\n", words.intro));
    if !areas.is_empty() {
        let mut listed: Vec<(&i64, &Vec<&Node>)> = areas.iter().collect();
        listed.sort_by(|a, b| b.1.len().cmp(&a.1.len()).then(a.0.cmp(b.0)));
        let lines: Vec<String> = listed.iter().map(|(a, members)| format!("- {} ({})", link(&area_name[a]), members.len())).collect();
        body.push_str(&format!("## {}\n{}\n\n", words.areas, lines.join("\n")));
    }
    if !view.conversations.is_empty() {
        let lines: Vec<String> = view.conversations.iter().take(15).map(|c| format!("- {}", link(&conversation_name[c.id.as_str()]))).collect();
        body.push_str(&format!("## {}\n{}\n\n", words.recent, lines.join("\n")));
    }
    body.push_str(&format!("## {}\n{}\n\n", words.loose, loose.join("\n")));
    out.push(Page { path: format!("{}.md", words.home), shows: Shows::Home, body, facts: loose_ids });
    out
}

/// A page as the user may have changed it.
#[derive(Debug, Default, PartialEq)]
struct Parsed {
    summary: String,
    /// Fact lines: the id Jarvis gave it (none for a line the user added) and its words.
    facts: Vec<(Option<i64>, String)>,
    my_notes: String,
}

fn is_heading(line: &str, any_of: [&str; 2]) -> bool {
    line.strip_prefix("## ").is_some_and(|h| any_of.iter().any(|w| h.trim() == *w))
}

fn parse_page(text: &str) -> Parsed {
    static FACT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s*[-*+]\s+(.*?)\s*(?:\^f(\d+))?\s*$").unwrap());
    let body = match text.strip_prefix("---\n").and_then(|rest| rest.split_once("\n---\n")) {
        Some((_, body)) => body,
        None => text,
    };
    let mut parsed = Parsed::default();
    let (mut section, mut summary, mut notes) = ("", vec![], vec![]);
    for line in body.lines() {
        if section == "notes" {
            notes.push(line);
            continue;
        }
        if line.starts_with("# ") && section.is_empty() {
            section = "summary";
        } else if is_heading(line, [ARABIC.my_notes, ENGLISH.my_notes]) {
            section = "notes";
        } else if is_heading(line, [ARABIC.facts, ENGLISH.facts]) || is_heading(line, [ARABIC.loose, ENGLISH.loose]) {
            section = "facts";
        } else if line.starts_with("## ") {
            section = "other";
        } else if section == "summary" {
            summary.push(line);
        } else if section == "facts" {
            if let Some(found) = FACT.captures(line) {
                let words = found.get(1).map_or("", |m| m.as_str()).trim().to_string();
                if !words.is_empty() {
                    parsed.facts.push((found.get(2).and_then(|m| m.as_str().parse().ok()), words));
                }
            }
        }
    }
    parsed.summary = summary.join("\n").trim().to_string();
    parsed.my_notes = notes.join("\n").trim_end().to_string();
    parsed
}

fn flat(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// What one sync did.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct SyncReport {
    /// Pages written because memory changed.
    pub written: usize,
    /// Pages the user changed, read back into memory.
    pub read_back: usize,
    /// Pages no longer in memory, moved to .history.
    pub retired: usize,
}

pub struct Vault {
    root: PathBuf,
    state: PathBuf,
    words: &'static Words,
}

impl Vault {
    /// `root`: the vault's folder for Jarvis; `state`: where Jarvis keeps what it wrote.
    pub fn new(root: impl Into<PathBuf>, state: impl Into<PathBuf>, language: &str) -> Self {
        Self { root: root.into(), state: state.into(), words: Words::for_language(language) }
    }

    pub fn from_settings(settings: &crate::config::Settings) -> Option<Self> {
        let root = settings.obsidian.root()?;
        Some(Self::new(root, settings.app.data_path().join("obsidian.json"), &settings.app.language))
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn load_state(&self) -> State {
        std::fs::read_to_string(&self.state).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
    }

    fn keep_copy(&self, relative: &str, text: &str) -> Result<()> {
        let folder = self.root.join(HISTORY);
        std::fs::create_dir_all(&folder)?;
        let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
        let name = relative.replace('/', " - ");
        std::fs::write(folder.join(format!("{stamp} {name}")), text)?;
        Ok(())
    }

    /// Read the user's edits back into memory, then write every page that changed.
    pub fn sync(&self, store: &MemoryStore) -> Result<SyncReport> {
        let mut state = self.load_state();
        let mut report = SyncReport::default();
        for (relative, written) in &state.pages {
            let Ok(text) = std::fs::read_to_string(self.root.join(relative)) else { continue };
            if hash(&text) == written.hash {
                continue;
            }
            self.read_back(store, written, &parse_page(&text))?;
            self.keep_copy(relative, &text)?;
            report.read_back += 1;
        }

        let view = View::read(store)?;
        let mut next = State::default();
        for page in pages(&view, self.words) {
            let path = self.root.join(&page.path);
            let old = std::fs::read_to_string(&path).ok();
            let mine = old.as_deref().map(|t| parse_page(t).my_notes).unwrap_or_default();
            let body = format!("{}## {}\n{}{}", page.body, self.words.my_notes, mine, if mine.is_empty() { "" } else { "\n" });
            if old.as_deref() != Some(body.as_str()) {
                if let Some(parent) = path.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                std::fs::write(&path, &body)?;
                report.written += 1;
            }
            next.pages.insert(page.path, Written { hash: hash(&body), shows: page.shows, facts: page.facts });
        }
        for (relative, _) in state.pages.iter().filter(|(p, _)| !next.pages.contains_key(*p)) {
            let path = self.root.join(relative);
            if let Ok(text) = std::fs::read_to_string(&path) {
                self.keep_copy(relative, &text)?;
                std::fs::remove_file(&path)?;
                report.retired += 1;
            }
        }
        state = next;
        if let Some(parent) = self.state.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&self.state, serde_json::to_string_pretty(&state)?)?;
        Ok(report)
    }

    fn read_back(&self, store: &MemoryStore, written: &Written, page: &Parsed) -> Result<()> {
        let node = match &written.shows {
            Shows::Node(id) => {
                let Some(node) = store.nodes(&[*id])?.pop() else { return Ok(()) };
                if !page.summary.is_empty() && flat(&page.summary) != flat(&node.summary) {
                    store.pin_summary(node.id, &page.summary)?;
                }
                Some(node)
            }
            Shows::Conversation(id) => {
                let known = store.summarised_conversations()?.into_iter().find(|c| &c.id == id);
                if let Some(conversation) = known.filter(|c| !page.summary.is_empty() && flat(&page.summary) != flat(&c.summary)) {
                    store.set_conversation_summary(&conversation.id, &page.summary)?;
                }
                return Ok(());
            }
            Shows::Area(_) => return Ok(()),
            Shows::Home => None,
        };
        let listed: HashSet<i64> = page.facts.iter().filter_map(|(id, _)| *id).collect();
        for (id, words) in &page.facts {
            match id {
                Some(id) => {
                    let current = store.fact(*id)?;
                    if current.is_some_and(|f| flat(f["text"].as_str().unwrap_or("")) != flat(words)) {
                        store.update_fact_text(*id, words)?;
                    }
                }
                None => {
                    let tags = node.as_ref().map(|n| n.label.clone()).unwrap_or_default();
                    let (id, _) = store.add_fact(words, &tags, "obsidian", "core")?;
                    if let Some(node) = &node {
                        store.mention(node.id, "fact", &id.to_string())?;
                    }
                }
            }
        }
        for gone in written.facts.iter().filter(|id| !listed.contains(id)) {
            store.set_tier(*gone, "archive")?;
        }
        Ok(())
    }

    /// Changes whenever a file in the folder changes (notes and history left out).
    fn files_stamp(&self) -> String {
        let mut stack = vec![self.root.clone()];
        let (mut count, mut newest) = (0u64, 0u128);
        while let Some(folder) = stack.pop() {
            let Ok(entries) = std::fs::read_dir(&folder) else { continue };
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                let Ok(meta) = entry.metadata() else { continue };
                if meta.is_dir() {
                    if name != HISTORY && !(folder == self.root && name == NOTES) {
                        stack.push(entry.path());
                    }
                } else if name.ends_with(".md") {
                    count += 1;
                    let at = meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos());
                    newest = newest.max(at);
                }
            }
        }
        format!("{count}:{newest}")
    }

    /// Sync now, then whenever memory or the pages change (checked every `every`).
    pub fn start(self: Arc<Self>, store: MemoryStore, every: Duration) {
        tokio::spawn(async move {
            let mut last = String::new();
            loop {
                let (vault, memory) = (self.clone(), store.clone());
                let seen = tokio::task::spawn_blocking(move || {
                    let now = format!("{}|{}", memory.signature().unwrap_or_default(), vault.files_stamp());
                    if now == last {
                        return last;
                    }
                    match vault.sync(&memory) {
                        Ok(report) if report != SyncReport::default() => tracing::info!("obsidian: {report:?}"),
                        Ok(_) => {}
                        Err(e) => tracing::warn!("obsidian sync failed: {e}"),
                    }
                    format!("{}|{}", memory.signature().unwrap_or_default(), vault.files_stamp())
                })
                .await;
                last = seen.unwrap_or_default();
                tokio::time::sleep(every).await;
            }
        });
    }
}

/// Copy notes kept outside the vault into its Notes folder (the old ones stay where they
/// were); returns how many were copied.
pub fn adopt_notes(old: &Path, new: &Path) -> usize {
    let Ok(entries) = std::fs::read_dir(old) else { return 0 };
    let mut copied = 0;
    for path in entries.flatten().map(|e| e.path()).filter(|p| p.is_file() && p.extension().is_some_and(|x| x == "md")) {
        let Some(name) = path.file_name() else { continue };
        let target = new.join(name);
        if !target.exists() && std::fs::create_dir_all(new).is_ok() && std::fs::copy(&path, &target).is_ok() {
            copied += 1;
        }
    }
    copied
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn memory() -> (tempfile::TempDir, MemoryStore, Vault) {
        let folder = tempfile::tempdir().unwrap();
        let store = MemoryStore::open(&folder.path().join("memory.db"), 5).unwrap();
        let vault = Vault::new(folder.path().join("vault/Jarvis"), folder.path().join("obsidian.json"), "ar");
        (folder, store, vault)
    }

    fn read(vault: &Vault, relative: &str) -> String {
        std::fs::read_to_string(vault.root().join(relative)).unwrap_or_else(|_| panic!("no page {relative}"))
    }

    /// Lina lives in Berlin, a fact about her, a trip conversation, one loose fact.
    fn fill(m: &MemoryStore) -> (i64, i64, i64) {
        let lina = m.upsert_node("لينا", "person", "أخت المستخدم", &["Lina".into()]).unwrap().unwrap();
        let berlin = m.upsert_node("برلين", "place", "", &[]).unwrap().unwrap();
        m.link_nodes(lina, berlin, "تعيش في", "t").unwrap();
        let (fact, _) = m.add_fact("لينا طبيبة أطفال", "", "user", "core").unwrap();
        m.mention(lina, "fact", &fact.to_string()).unwrap();
        m.add_fact("أشرب القهوة بلا سكر", "", "user", "core").unwrap();
        m.add_turn("user", "خطة زيارة", "web", "x", "conv_trip", &json!([]), "", "", &[]).unwrap();
        m.set_conversation_summary("conv_trip", "خطط المستخدم لزيارة لينا").unwrap();
        m.mention(lina, "conversation", "conv_trip").unwrap();
        m.regroup().unwrap();
        (lina, berlin, fact)
    }

    #[test]
    fn memory_becomes_linked_pages() {
        let (_f, m, vault) = memory();
        let (_, _, fact) = fill(&m);
        let report = vault.sync(&m).unwrap();
        assert_eq!(report.written, 5, "home, two nodes, one conversation, one area");
        let lina = read(&vault, "People/لينا.md");
        assert!(lina.starts_with("---\njarvis: node-"));
        assert!(lina.contains("aliases: [\"Lina\"]"));
        assert!(lina.contains(&format!("- لينا طبيبة أطفال ^f{fact}")));
        assert!(lina.contains("- تعيش في [[برلين]]"));
        assert!(read(&vault, "Places/برلين.md").contains("- [[لينا]] تعيش في"));
        let day = chrono::Local::now().format("%Y-%m-%d");
        assert!(lina.contains(&format!("[[{day} خطة زيارة]]")), "{lina}");
        assert!(read(&vault, &format!("Conversations/{day} خطة زيارة.md")).contains("[[لينا]]"));
        let home = read(&vault, &format!("{}.md", ARABIC.home));
        assert!(home.contains("أشرب القهوة بلا سكر ^f") && home.contains("[[مجال"), "{home}");
        assert_eq!(vault.sync(&m).unwrap(), SyncReport::default(), "nothing changed: nothing written");
    }

    #[test]
    fn edits_in_obsidian_come_back_to_memory() {
        let (folder, m, vault) = memory();
        let (lina, _, fact) = fill(&m);
        vault.sync(&m).unwrap();
        let page = read(&vault, "People/لينا.md")
            .replace("أخت المستخدم", "أختي الكبرى")
            .replace("لينا طبيبة أطفال", "لينا طبيبة أطفال في مستشفى شاريتيه")
            .replace("## ملاحظاتي\n", "## ملاحظاتي\nعيد ميلادها في أيار\n- [ ] هدية\n")
            .replace(&format!("^f{fact}\n"), &format!("^f{fact}\n- لينا تحب الرسم\n"));
        std::fs::write(vault.root().join("People/لينا.md"), page).unwrap();
        let home_page = format!("{}.md", ARABIC.home);
        let home = read(&vault, &home_page);
        let coffee = home.lines().find(|l| l.contains("القهوة")).unwrap().to_string();
        std::fs::write(vault.root().join(&home_page), home.replace(&format!("{coffee}\n"), "")).unwrap();

        let report = vault.sync(&m).unwrap();
        assert_eq!(report.read_back, 2);
        let node = m.nodes(&[lina]).unwrap().pop().unwrap();
        assert_eq!((node.summary.as_str(), node.pinned), ("أختي الكبرى", true));
        assert_eq!(m.fact(fact).unwrap().unwrap()["text"], "لينا طبيبة أطفال في مستشفى شاريتيه");
        let texts: Vec<String> = m.facts_of(lina, 10).unwrap().iter().map(|f| f["text"].as_str().unwrap().to_string()).collect();
        assert!(texts.contains(&"لينا تحب الرسم".to_string()), "{texts:?}");
        assert!(m.loose_facts(10).unwrap().is_empty(), "the removed line is archived");
        let again = read(&vault, "People/لينا.md");
        assert!(again.contains("عيد ميلادها في أيار\n- [ ] هدية"), "my notes stay: {again}");
        assert!(again.contains("لينا تحب الرسم ^f"), "the new fact now has its id");
        assert_eq!(std::fs::read_dir(folder.path().join("vault/Jarvis/.history")).unwrap().count(), 2, "edited pages are copied first");
    }

    #[test]
    fn pages_of_things_gone_are_retired_not_lost() {
        let (folder, m, vault) = memory();
        fill(&m);
        vault.sync(&m).unwrap();
        m.delete_conversation("conv_trip").unwrap();
        let report = vault.sync(&m).unwrap();
        assert_eq!(report.retired, 1);
        assert!(std::fs::read_dir(vault.root().join("Conversations")).unwrap().next().is_none());
        assert_eq!(std::fs::read_dir(folder.path().join("vault/Jarvis/.history")).unwrap().count(), 1);
    }

    #[test]
    fn names_never_clash_or_escape() {
        assert_eq!(file_name("a/b: [c]|d#e^"), "a b c d e");
        assert_eq!(file_name("../.."), "untitled");
        let words = Words::for_language("en");
        let view = View {
            nodes: ["Rust", "rust"].iter().enumerate().map(|(i, l)| Node {
                id: i as i64 + 1, label: l.to_string(), kind: "topic".into(), summary: String::new(), aliases: vec![],
                area: i as i64 + 1, pinned: false, updated_at: String::new(),
            }).collect(),
            edges: vec![], facts: HashMap::new(), conversations: vec![], talked_about: HashMap::new(), loose: vec![],
        };
        let paths: Vec<String> = pages(&view, words).into_iter().map(|p| p.path).collect();
        assert_eq!(paths, vec!["Topics/Rust.md", "Topics/rust (2).md", "Jarvis Memory.md"]);
    }

    #[test]
    fn a_page_parses_in_either_language() {
        let page = "---\njarvis: node-1\n---\n# X\n\nAbout X.\n\n## Facts\n- one ^f3\n* two\n\n## Links\n- y\n\n## My notes\nmine\n\nmore\n";
        assert_eq!(parse_page(page), Parsed {
            summary: "About X.".into(), facts: vec![(Some(3), "one".into()), (None, "two".into())], my_notes: "mine\n\nmore".into(),
        });
    }

    #[test]
    fn old_notes_are_copied_into_the_vault() {
        let folder = tempfile::tempdir().unwrap();
        let (old, new) = (folder.path().join("old"), folder.path().join("vault/Notes"));
        std::fs::create_dir_all(&old).unwrap();
        std::fs::write(old.join("تسوق.md"), "# تسوق\n").unwrap();
        std::fs::write(old.join("x.txt"), "").unwrap();
        assert_eq!(adopt_notes(&old, &new), 1);
        assert_eq!(adopt_notes(&old, &new), 0, "never over a note already there");
        assert!(old.join("تسوق.md").exists());
    }
}
