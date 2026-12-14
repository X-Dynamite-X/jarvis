//! Organising memory in the background. Each conversation that grew since it was last
//! read, once Jarvis has been quiet for a while, is read by a model once: it writes a
//! title and a summary, names the people, projects, places and topics that matter, how
//! they relate, and lasting facts. Those go into the graph, so later turns find them
//! without reading the old conversation again. Only what was said is read, never tool
//! output, and a conversation read before is read from where it was left.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use rusqlite::{params, OptionalExtension};
use serde::Deserialize;

use super::graph::{clean, index_conversation, name_key, Node};
use super::{now, MemoryStore};

/// The most of a conversation the model reads in one go, and of one turn (characters).
const READ_CHARS: usize = 7000;
const TURN_CHARS: usize = 700;
const MAX_ENTITIES: usize = 10;
const MAX_RELATIONS: usize = 12;
const MAX_FACTS: usize = 6;
/// Known nodes shown to the model, so it reuses their names.
const KNOWN: usize = 40;
/// Conversations read per round.
const PER_ROUND: usize = 3;

const INSTRUCTIONS: &str = "You organise a personal assistant's long-term memory. Read the conversation \
between the user and the assistant and answer with one JSON object only, no other text:
{\"title\": \"...\", \"summary\": \"...\", \"entities\": [{\"name\": \"...\", \"kind\": \"...\", \"about\": \"...\", \"aliases\": []}], \
\"relations\": [{\"from\": \"...\", \"to\": \"...\", \"relation\": \"...\"}], \"facts\": [{\"text\": \"...\", \"about\": [\"...\"]}]}
- title: at most 8 words.
- summary: 2 to 4 sentences: what the user wanted, what was decided or done, what is still open. When a previous summary is given, write one summary covering both.
- entities: at most 10, and only what has a lasting place in the user's life: people they know (by name, or by role such as \"my sister\"), their projects and work, places they live in or go to, organizations they deal with, lasting interests. kind is one of person, project, place, organization, topic, thing, event. about: one line, what it is to the user. When a known entity is meant, use its name exactly. Never list the user or the assistant, nor what one command touched once (a window, a button, the mouse, a song played, a file opened), nor dates, greetings or insults. For small talk and one-off commands the right answer is an empty list.
- relations: at most 12 links between two listed or known entities, each stated in the conversation, with a short verb phrase (\"sister of\", \"works on\", \"lives in\"). Never guess one.
- facts: at most 6 lasting things about the user's life (who they are, people around them, their work and plans, what they like or decided), each a full sentence that makes sense alone, with the names of the entities it concerns. Never: today's date or time, what the assistant is or runs on, one-off commands, anything the conversation does not say. An empty list is fine.
Write title, summary, about and facts in the language the user writes in.";

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct Extraction {
    pub title: String,
    pub summary: String,
    pub entities: Vec<Entity>,
    pub relations: Vec<Relation>,
    pub facts: Vec<FactIn>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(from = "EntityShape")]
pub struct Entity {
    pub name: String,
    pub kind: String,
    pub about: String,
    pub aliases: Vec<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct Relation {
    pub from: String,
    pub to: String,
    pub relation: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(from = "FactShape")]
pub struct FactIn {
    pub text: String,
    pub about: Vec<String>,
}

/// Small models write a list as one string now and then, or a fact as bare text.
#[derive(Deserialize)]
#[serde(untagged)]
enum Strings {
    One(String),
    Many(Vec<String>),
    Nothing(()),
}

impl From<Strings> for Vec<String> {
    fn from(found: Strings) -> Self {
        match found {
            Strings::One(text) if !text.trim().is_empty() => vec![text],
            Strings::Many(list) => list,
            _ => vec![],
        }
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum EntityShape {
    Name(String),
    Full {
        #[serde(default)]
        name: String,
        #[serde(default)]
        kind: String,
        #[serde(default)]
        about: String,
        #[serde(default = "no_strings")]
        aliases: Strings,
    },
}

#[derive(Deserialize)]
#[serde(untagged)]
enum FactShape {
    Text(String),
    Full {
        #[serde(default)]
        text: String,
        #[serde(default = "no_strings")]
        about: Strings,
    },
}

fn no_strings() -> Strings {
    Strings::Nothing(())
}

impl From<EntityShape> for Entity {
    fn from(shape: EntityShape) -> Self {
        match shape {
            EntityShape::Name(name) => Entity { name, kind: "topic".into(), ..Default::default() },
            EntityShape::Full { name, kind, about, aliases } => Entity { name, kind, about, aliases: aliases.into() },
        }
    }
}

impl From<FactShape> for FactIn {
    fn from(shape: FactShape) -> Self {
        match shape {
            FactShape::Text(text) => FactIn { text, about: vec![] },
            FactShape::Full { text, about } => FactIn { text, about: about.into() },
        }
    }
}

/// Arabic words for "the assistant" (and "my/your assistant"). Not "مساعده": once
/// normalised it is also "مساعدة" (help).
const ASSISTANT_WORDS: &[&str] = &["المساعد", "للمساعد", "والمساعد", "بالمساعد", "مساعدي", "مساعدك"];

/// Leave out what is about the assistant itself: small models list it even when told not to.
/// `names`: what the assistant is called.
pub fn without_assistant(mut found: Extraction, names: &[String]) -> Extraction {
    let bare = |text: &str| -> String { crate::textsim::normalize_ar(text).chars().filter(|c| c.is_alphanumeric()).collect() };
    let mut own: HashSet<String> = names.iter().map(|n| bare(n)).filter(|n| n.chars().count() >= 3).collect();
    own.insert("assistant".into());
    let arabic: HashSet<String> = ASSISTANT_WORDS.iter().map(|w| crate::textsim::normalize_ar(w)).collect();
    let is_own = |name: &str| own.contains(&bare(name)) || arabic.contains(&crate::textsim::normalize_ar(name.trim()));
    let mentions_own = |text: &str| {
        let flat = bare(text);
        own.iter().any(|n| flat.contains(n.as_str()))
            || crate::textsim::words(text).iter().any(|w| arabic.contains(&crate::textsim::normalize_ar(w)))
    };
    found.entities.retain(|e| !is_own(&e.name));
    found.relations.retain(|r| !is_own(&r.from) && !is_own(&r.to));
    found.facts.retain(|f| !mentions_own(&f.text) && !f.about.iter().any(|a| is_own(a)));
    found
}

/// The JSON object in a model's answer (it may come in a code fence or with words around it).
pub fn parse(answer: &str) -> Option<Extraction> {
    let (start, end) = (answer.find('{')?, answer.rfind('}')?);
    serde_json::from_str(answer.get(start..=end)?).ok()
}

/// A conversation waiting to be read.
#[derive(Debug, Clone)]
pub struct Pending {
    pub id: String,
    pub title: String,
    /// The title Jarvis gave it from the first message: a better one may replace it.
    pub auto_title: String,
    pub summary: String,
    /// Turns read so far, of `total`; `new` holds the rest as (role, text).
    pub read: usize,
    pub total: usize,
    pub new: Vec<(String, String)>,
}

/// What one reading added.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Applied {
    pub nodes: usize,
    pub links: usize,
    pub facts: usize,
}

fn auto_title(first: &str) -> String {
    first.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(72).collect()
}

fn cut(text: &str, max: usize) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= max {
        return flat;
    }
    format!("{}…", flat.chars().take(max).collect::<String>())
}

/// The model's message: known names, the summary so far and the new part, newest kept
/// when it is too long.
pub fn prompt(pending: &Pending, known: &[Node]) -> String {
    let mut lines: Vec<String> = vec![];
    let mut used = 0;
    for (role, text) in pending.new.iter().rev() {
        let line = format!("[{role}] {}", cut(text, TURN_CHARS));
        used += line.chars().count() + 1;
        if used > READ_CHARS && !lines.is_empty() {
            lines.push("(earlier messages left out)".into());
            break;
        }
        lines.push(line);
    }
    lines.reverse();
    let mut out = String::new();
    if !known.is_empty() {
        out.push_str("Known entities:\n");
        for node in known {
            let about = if node.summary.is_empty() { String::new() } else { format!(": {}", cut(&node.summary, 120)) };
            out.push_str(&format!("- {} ({}){about}\n", node.label, node.kind));
        }
        out.push('\n');
    }
    if !pending.summary.is_empty() {
        out.push_str(&format!("Previous summary: {}\n\n", pending.summary));
    }
    out.push_str(&format!("Conversation:\n{}", lines.join("\n")));
    out
}

impl MemoryStore {
    /// Conversations with turns not read yet whose last turn is older than `quiet_since`,
    /// newest first.
    pub fn pending_conversations(&self, quiet_since: &str, limit: usize) -> anyhow::Result<Vec<String>> {
        self.with(|c| {
            c.prepare(
                "SELECT c.id FROM conversations c JOIN turns t ON t.conversation_id = c.id
                 WHERE t.role IN ('user', 'assistant') AND TRIM(t.content) <> ''
                 GROUP BY c.id HAVING COUNT(t.id) > c.organized_turns AND MAX(t.created_at) < ?
                 ORDER BY MAX(t.created_at) DESC LIMIT ?",
            )?
            .query_map(params![quiet_since, limit as i64], |r| r.get(0))?
            .collect()
        })
    }

    /// When anything was last said, in any conversation.
    pub fn last_turn_at(&self) -> anyhow::Result<String> {
        self.with(|c| c.query_row("SELECT IFNULL(MAX(created_at), '') FROM turns", [], |r| r.get(0)))
    }

    pub fn read_for_organizing(&self, id: &str) -> anyhow::Result<Option<Pending>> {
        self.with(|c| {
            let Some((title, summary, read)) = c
                .query_row("SELECT title, summary, organized_turns FROM conversations WHERE id = ?", [id], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?))
                })
                .optional()?
            else {
                return Ok(None);
            };
            let turns: Vec<(String, String)> = c
                .prepare(
                    "SELECT role, content FROM turns WHERE conversation_id = ? AND role IN ('user', 'assistant')
                     AND TRIM(content) <> '' ORDER BY id",
                )?
                .query_map([id], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<_>>()?;
            let first = turns.iter().find(|(role, _)| role == "user").map(|(_, text)| auto_title(text)).unwrap_or_default();
            let read = (read.max(0) as usize).min(turns.len());
            Ok(Some(Pending {
                id: id.to_string(), title, auto_title: first, summary, read, total: turns.len(),
                new: turns.into_iter().skip(read).collect(),
            }))
        })
    }

    /// Nodes the conversation's new part names, for the model to reuse.
    pub fn known_for(&self, pending: &Pending) -> anyhow::Result<Vec<Node>> {
        let text: String = pending.new.iter().map(|(_, t)| cut(t, TURN_CHARS)).collect::<Vec<_>>().join("\n");
        let ids: Vec<i64> = self.find_nodes(&text, KNOWN)?.into_iter().map(|(id, _)| id).collect();
        self.nodes(&ids)
    }

    /// Mark a conversation read without learning from it (the model's answer was no use).
    pub fn skip_reading(&self, pending: &Pending) -> anyhow::Result<()> {
        self.with(|c| c.execute("UPDATE conversations SET organized_turns = ? WHERE id = ?", params![pending.total as i64, pending.id]))?;
        Ok(())
    }

    /// Store what the model read in a conversation.
    pub fn apply_extraction(&self, pending: &Pending, found: &Extraction) -> anyhow::Result<Applied> {
        let title = clean(&found.title, 100);
        let summary = clean(&found.summary, 1200);
        self.with(|c| {
            let replace = !title.is_empty() && (pending.title.is_empty() || pending.title == pending.auto_title);
            c.execute(
                "UPDATE conversations SET organized_turns = ?1, summary = CASE WHEN ?2 <> '' THEN ?2 ELSE summary END,
                    title = CASE WHEN ?3 THEN ?4 ELSE title END WHERE id = ?5",
                params![pending.total as i64, summary, replace, title, pending.id],
            )?;
            index_conversation(c, &pending.id)
        })?;
        let mut applied = Applied::default();
        let mut ids: HashMap<String, i64> = HashMap::new();
        for entity in found.entities.iter().take(MAX_ENTITIES) {
            let Some(id) = self.upsert_node(&entity.name, &entity.kind, &entity.about, &entity.aliases)? else { continue };
            for name in std::iter::once(&entity.name).chain(&entity.aliases) {
                ids.insert(name_key(name), id);
            }
            self.mention(id, "conversation", &pending.id)?;
            applied.nodes += 1;
        }
        let resolve = |name: &str| -> anyhow::Result<Option<i64>> {
            match ids.get(&name_key(name)) {
                Some(id) => Ok(Some(*id)),
                None => self.node_named(name),
            }
        };
        let source = format!("conversation:{}", pending.id);
        for relation in found.relations.iter().take(MAX_RELATIONS) {
            if let (Some(a), Some(b)) = (resolve(&relation.from)?, resolve(&relation.to)?) {
                applied.links += usize::from(self.link_nodes(a, b, &relation.relation, &source)?);
            }
        }
        for fact in found.facts.iter().take(MAX_FACTS) {
            let text = clean(&fact.text, 300);
            if text.chars().count() < 8 {
                continue;
            }
            let about: Vec<i64> = fact.about.iter().map(|name| resolve(name)).collect::<anyhow::Result<Vec<_>>>()?.into_iter().flatten().collect();
            let names: Vec<&str> = fact.about.iter().map(String::as_str).collect();
            let (id, created) = self.add_fact(&text, &names.join(", "), &source, "episodic")?;
            for node in about {
                self.mention(node, "fact", &id.to_string())?;
            }
            applied.facts += usize::from(created);
        }
        Ok(applied)
    }
}

/// The model that reads conversations (a fake one in tests).
#[async_trait::async_trait]
pub trait Reader: Send + Sync {
    async fn read(&self, instructions: &str, prompt: &str) -> Result<String, String>;
}

/// A model from the catalog; an empty reference follows the conversation's model.
pub struct ModelReader {
    pub quick: Arc<crate::quick::QuickModel>,
    pub model: String,
}

#[async_trait::async_trait]
impl Reader for ModelReader {
    async fn read(&self, instructions: &str, prompt: &str) -> Result<String, String> {
        use crate::providers::Message;
        let messages = vec![Message::system(instructions), Message::user(prompt)];
        self.quick.ask_messages(messages, 1200, &self.model).await.map_err(|e| e.message)
    }
}

/// What one round did.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Report {
    pub conversations: usize,
    pub skipped: usize,
    pub added: Applied,
}

pub struct Organizer {
    store: MemoryStore,
    reader: Arc<dyn Reader>,
    /// What the assistant is called: never a node or a fact.
    assistant: Vec<String>,
    /// How long nothing must have been said before a round starts.
    quiet: Duration,
}

impl Organizer {
    pub fn new(store: MemoryStore, reader: Arc<dyn Reader>, assistant: Vec<String>, quiet: Duration) -> Arc<Self> {
        Arc::new(Self { store, reader, assistant, quiet })
    }

    fn quiet_since(&self) -> String {
        let since = chrono::Local::now() - chrono::Duration::from_std(self.quiet).unwrap_or_default();
        since.to_rfc3339_opts(chrono::SecondsFormat::Micros, false)
    }

    /// Read up to `limit` waiting conversations, then regroup the areas. `force` reads even
    /// while a conversation is going on.
    pub async fn run_once(&self, limit: usize, force: bool) -> Result<Report, String> {
        let since = if force { now() } else { self.quiet_since() };
        let started = now();
        let busy = |since: &str| -> Result<bool, String> { Ok(!force && self.store.last_turn_at().map_err(|e| e.to_string())?.as_str() >= since) };
        if busy(&since)? {
            return Ok(Report::default());
        }
        let ids = self.store.pending_conversations(&since, limit).map_err(|e| e.to_string())?;
        let mut report = Report::default();
        for id in ids {
            // The user is back: the model is theirs again; the rest waits for the next quiet.
            if busy(&started)? {
                break;
            }
            let Some(pending) = self.store.read_for_organizing(&id).map_err(|e| e.to_string())? else { continue };
            let known = self.store.known_for(&pending).map_err(|e| e.to_string())?;
            // A model that cannot answer now (switched off, offline) is tried again later.
            let answer = self.reader.read(INSTRUCTIONS, &prompt(&pending, &known)).await?;
            match parse(&answer).map(|found| without_assistant(found, &self.assistant)) {
                Some(found) => {
                    let added = self.store.apply_extraction(&pending, &found).map_err(|e| e.to_string())?;
                    report.conversations += 1;
                    report.added.nodes += added.nodes;
                    report.added.links += added.links;
                    report.added.facts += added.facts;
                }
                None => {
                    tracing::warn!("memory organizer: no JSON for {id}: {}", cut(&answer, 200));
                    self.store.skip_reading(&pending).map_err(|e| e.to_string())?;
                    report.skipped += 1;
                }
            }
        }
        if report.conversations > 0 {
            self.store.regroup().map_err(|e| e.to_string())?;
        }
        Ok(report)
    }

    /// A round every `every`, while Jarvis is quiet.
    pub fn start(self: &Arc<Self>, every: Duration, bus: crate::events::EventBus) {
        let me = self.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(every).await;
                match me.run_once(PER_ROUND, false).await {
                    Ok(report) if report.conversations + report.skipped > 0 => {
                        tracing::info!("memory organizer: {report:?}");
                        bus.publish("memory_organized", serde_json::json!({
                            "conversations": report.conversations, "nodes": report.added.nodes,
                            "links": report.added.links, "facts": report.added.facts,
                        }));
                    }
                    Ok(_) => {}
                    Err(e) => tracing::warn!("memory organizer: {e}"),
                }
            }
        });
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

    struct Fake(String);

    #[async_trait::async_trait]
    impl Reader for Fake {
        async fn read(&self, _: &str, prompt: &str) -> Result<String, String> {
            assert!(prompt.contains("Conversation:"));
            Ok(self.0.clone())
        }
    }

    fn talk(m: &MemoryStore, cid: &str, lines: &[(&str, &str)]) {
        for (role, text) in lines {
            m.add_turn(role, text, "web", "x/y", cid, &json!([]), "", "", &[]).unwrap();
        }
    }

    const ANSWER: &str = r#"Sure: ```json
{"title": "زيارة لينا في برلين", "summary": "خطط المستخدم لزيارة أخته لينا في برلين في الربيع.",
 "entities": [{"name": "لينا", "kind": "person", "about": "أخت المستخدم", "aliases": "Lina"},
              {"name": "برلين", "kind": "place", "about": "حيث تعيش لينا"}, "السفر"],
 "relations": [{"from": "لينا", "to": "برلين", "relation": "تعيش في"}, {"from": "لينا", "to": "أحد ما", "relation": "تعرف"}],
 "facts": [{"text": "أخت المستخدم لينا تعيش في برلين", "about": ["لينا", "برلين"]}, "قصير", "المستخدم يخطط لزيارة برلين في الربيع"]}
```"#;

    #[test]
    fn loose_answers_still_parse() {
        let found = parse(ANSWER).unwrap();
        assert_eq!(found.entities.len(), 3);
        assert_eq!(found.entities[0].aliases, vec!["Lina".to_string()]);
        assert_eq!(found.entities[2].kind, "topic");
        assert_eq!(found.facts[2].about, Vec::<String>::new());
        assert!(parse("no json here").is_none());
        assert!(parse("{\"title\": 3}").is_none());
    }

    #[test]
    fn the_assistant_is_never_a_memory() {
        let found = parse(r#"{"entities": [{"name": "J.A.R.V.I.S.", "kind": "person"}, {"name": "المساعد"}, {"name": "لينا", "kind": "person"}],
            "relations": [{"from": "لينا", "to": "Jarvis", "relation": "talks to"}],
            "facts": ["The user's assistant is named J.A.R.V.I.S.", "المساعد يرفض الطلبات غير اللائقة", "طلب المستخدم مساعدة في كتابة سيرته الذاتية",
                      {"text": "Jarvis runs on Gemini", "about": ["Jarvis"]}]}"#).unwrap();
        let kept = without_assistant(found, &["Jarvis".into(), "".into()]);
        assert_eq!(kept.entities.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(), vec!["لينا"]);
        assert!(kept.relations.is_empty());
        assert_eq!(kept.facts.iter().map(|f| f.text.as_str()).collect::<Vec<_>>(), vec!["طلب المستخدم مساعدة في كتابة سيرته الذاتية"], "help is not the assistant");
    }

    #[test]
    fn a_prompt_keeps_the_newest_turns() {
        let pending = Pending {
            id: "c".into(), title: String::new(), auto_title: String::new(), summary: "قبل".into(), read: 0, total: 30,
            new: (0..30).map(|i| ("user".to_string(), format!("message {i} {}", "x".repeat(800)))).collect(),
        };
        let text = prompt(&pending, &[]);
        assert!(text.contains("Previous summary: قبل"));
        assert!(text.contains("message 29") && !text.contains("message 0 "));
        assert!(text.contains("(earlier messages left out)"));
        assert!(text.chars().count() < READ_CHARS + 1500);
    }

    #[tokio::test]
    async fn a_quiet_conversation_is_read_once_into_the_graph() {
        let (_f, m) = store();
        talk(&m, "conv_a", &[("user", "أريد زيارة أختي لينا في برلين"), ("assistant", "فكرة جميلة، متى؟"), ("user", "في الربيع")]);
        let organizer = Organizer::new(m.clone(), Arc::new(Fake(ANSWER.into())), vec!["Jarvis".into()], Duration::from_secs(600));
        assert_eq!(organizer.run_once(3, false).await.unwrap(), Report::default(), "a conversation going on now waits");
        let report = organizer.run_once(3, true).await.unwrap();
        assert_eq!(report.conversations, 1);
        assert_eq!(report.added, Applied { nodes: 3, links: 1, facts: 2 });
        let lina = m.node_named("Lina").unwrap().unwrap();
        let explained = m.explain(lina).unwrap().unwrap();
        assert_eq!(explained.node.summary, "أخت المستخدم");
        assert_eq!(explained.links.len(), 1);
        assert_eq!(explained.facts.len(), 1);
        assert_eq!(explained.facts[0]["tier"], "episodic");
        assert_eq!(explained.conversations[0].title, "زيارة لينا في برلين", "the automatic title gives way");
        assert_eq!(m.find_conversations("برلين", 3).unwrap()[0].id, "conv_a");
        assert_eq!(organizer.run_once(3, true).await.unwrap().conversations, 0, "nothing new: nothing read");

        talk(&m, "conv_a", &[("user", "وسآخذ معي الكاميرا")]);
        let pending = m.read_for_organizing("conv_a").unwrap().unwrap();
        assert_eq!((pending.read, pending.new.len()), (3, 1), "only the new part is read");
        assert!(prompt(&pending, &m.known_for(&pending).unwrap()).contains("Previous summary"));
    }

    /// Answers, and meanwhile the user says something.
    struct Interrupted(MemoryStore);

    #[async_trait::async_trait]
    impl Reader for Interrupted {
        async fn read(&self, _: &str, _: &str) -> Result<String, String> {
            talk(&self.0, "conv_new", &[("user", "أنا هنا")]);
            Ok(ANSWER.into())
        }
    }

    #[tokio::test]
    async fn the_round_stops_when_the_user_is_back() {
        let (_f, m) = store();
        talk(&m, "conv_1", &[("user", "أول")]);
        talk(&m, "conv_2", &[("user", "ثاني")]);
        m.with(|c| c.execute("UPDATE turns SET created_at = '2020-01-01T00:00:00+00:00'", [])).unwrap();
        let organizer = Organizer::new(m.clone(), Arc::new(Interrupted(m.clone())), vec![], Duration::from_secs(60));
        assert_eq!(organizer.run_once(3, false).await.unwrap().conversations, 1, "the second waits");
    }

    #[tokio::test]
    async fn a_useless_answer_is_not_retried_forever() {
        let (_f, m) = store();
        talk(&m, "conv_b", &[("user", "مرحبا"), ("assistant", "أهلا")]);
        let organizer = Organizer::new(m.clone(), Arc::new(Fake("sorry".into())), vec![], Duration::from_secs(0));
        assert_eq!(organizer.run_once(3, true).await.unwrap().skipped, 1);
        assert!(m.pending_conversations(&now(), 5).unwrap().is_empty());
    }
}
