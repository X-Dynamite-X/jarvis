//! Talk to files and check claims: only the passages that matter reach the model.
//!
//! PDF pages come from `pdftotext`; Word, Excel and PowerPoint files are zip packages of
//! XML parts, read here directly. Every document becomes short passages, and the ones
//! closest to the question are returned in reading order.

use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::Duration;

use quick_xml::escape::resolve_predefined_entity;
use quick_xml::events::{BytesStart, Event};
use quick_xml::{Reader, XmlVersion};
use regex::Regex;
use serde_json::{json, Value};

use super::exec::{run, which};
use super::files::read_risk;
use super::paths::resolve_path;
use super::web::public_url;
use super::{arg_bool, arg_str, schema, Later, Registry, Tool};
use crate::permissions::Risk;
use crate::textsim::semantic_similarity;

const MAX_BYTES: u64 = 40_000_000;
/// The most one XML part may inflate to (a guard against zip bombs).
const MAX_PART: u64 = 200_000_000;
const CHUNK: usize = 900;
const TOP: usize = 6;
const RELEVANT: f64 = 0.12;
const SHEET_ROWS: usize = 5000;
const ROWS_PER_PASSAGE: usize = 12;
const PDF_TIMEOUT: Duration = Duration::from_secs(120);

/// A short piece of a document and where it was found ("صفحة 3", "شريحة 2", a URL).
#[derive(Debug, Clone, PartialEq)]
pub struct Passage {
    pub place: String,
    pub text: String,
}

// ---------------------------------------------------------------------------
// Reading documents
// ---------------------------------------------------------------------------

/// The file's text as passages of at most [`CHUNK`] characters.
pub async fn read_passages(path: &Path) -> Result<Vec<Passage>, String> {
    let size = std::fs::metadata(path).map_err(|e| e.to_string())?.len();
    if size > MAX_BYTES {
        return Err("the file is too large (max 40 MB)".into());
    }
    let extension = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase();
    let parts = if extension == "pdf" {
        read_pdf(path).await?
    } else {
        let path = path.to_path_buf();
        tokio::task::spawn_blocking(move || read_local(&path, &extension))
            .await
            .map_err(|e| e.to_string())??
    };
    Ok(parts.iter().flat_map(|(place, text)| split(place, text)).collect())
}

async fn read_pdf(path: &Path) -> Result<Vec<(String, String)>, String> {
    if which("pdftotext").is_none() {
        return Err("reading PDF files needs pdftotext (the poppler-utils package)".into());
    }
    let argv = ["pdftotext", "-enc", "UTF-8"].map(String::from);
    let argv = [&argv[..], &[path.display().to_string(), "-".into()]].concat();
    let out = run(&argv, PDF_TIMEOUT, None, None, None).await;
    if out.code != 0 {
        if out.stderr.to_lowercase().contains("password") {
            return Err("the PDF is password protected".into());
        }
        return Err(format!("cannot read the PDF: {}", crate::google::one_line(&out.stderr, 200)));
    }
    // pdftotext ends every page with a form feed.
    let mut pages: Vec<&str> = out.stdout.split('\x0c').collect();
    if pages.last().is_some_and(|p| p.trim().is_empty()) {
        pages.pop();
    }
    Ok(pages.iter().enumerate().map(|(n, page)| (format!("صفحة {}", n + 1), page.to_string())).collect())
}

pub(crate) fn read_local(path: &Path, extension: &str) -> Result<Vec<(String, String)>, String> {
    match extension {
        "docx" => word(&mut Package::open(path)?),
        "xlsx" | "xlsm" => workbook(&mut Package::open(path)?),
        "pptx" => slides(&mut Package::open(path)?),
        _ => plain_text(path, extension),
    }
}

fn plain_text(path: &Path, extension: &str) -> Result<Vec<(String, String)>, String> {
    let raw = std::fs::read(path).map_err(|e| e.to_string())?;
    if raw.iter().take(4096).any(|b| *b == 0) {
        let kind = if extension.is_empty() { "this".to_string() } else { format!(".{extension}") };
        return Err(format!("{kind} files cannot be read as text"));
    }
    Ok(vec![("النص".into(), String::from_utf8_lossy(&raw).into_owned())])
}

/// An Office file: a zip archive of XML parts.
struct Package(zip::ZipArchive<File>);

impl Package {
    fn open(path: &Path) -> Result<Self, String> {
        let file = File::open(path).map_err(|e| e.to_string())?;
        zip::ZipArchive::new(file).map(Self).map_err(|_| "the file is damaged or not an Office document".into())
    }

    /// The part's text, or None when the package has no such part.
    fn part(&mut self, name: &str) -> Result<Option<String>, String> {
        let Ok(entry) = self.0.by_name(name) else {
            return Ok(None);
        };
        let mut text = String::new();
        entry.take(MAX_PART).read_to_string(&mut text).map_err(|e| format!("cannot read {name}: {e}"))?;
        Ok(Some(text))
    }

    fn names(&self) -> Vec<String> {
        self.0.file_names().map(String::from).collect()
    }
}

// ---------------------------------------------------------------------------
// XML, reduced to what the readers need
// ---------------------------------------------------------------------------

struct Element {
    name: String,
    attributes: Vec<(String, String)>,
}

impl Element {
    fn read(start: &BytesStart) -> Self {
        let attributes = start
            .attributes()
            .flatten()
            .map(|a| {
                let key = a.key.local_name().as_ref().to_string();
                let value = a.normalized_value(XmlVersion::Implicit1_0).map(Cow::into_owned).unwrap_or_default();
                (key, value)
            })
            .collect();
        Self { name: start.local_name().as_ref().to_string(), attributes }
    }

    fn get(&self, key: &str) -> Option<&str> {
        self.attributes.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
    }
}

enum Node {
    Open(Element),
    Close(String),
    Text(String),
}

/// Feeds the elements and text of `xml` to `visit` until it returns false or the end.
fn walk(xml: &str, mut visit: impl FnMut(Node) -> bool) -> Result<(), String> {
    let mut reader = Reader::from_str(xml);
    loop {
        let node = match reader.read_event().map_err(|e| format!("the document is damaged: {e}"))? {
            Event::Start(start) => Node::Open(Element::read(&start)),
            Event::Empty(start) => {
                let element = Element::read(&start);
                let name = element.name.clone();
                if !visit(Node::Open(element)) {
                    return Ok(());
                }
                Node::Close(name)
            }
            Event::End(end) => Node::Close(end.local_name().as_ref().to_string()),
            Event::Text(text) => Node::Text(text.xml_content(XmlVersion::Implicit1_0).into_owned()),
            Event::GeneralRef(reference) => {
                let name = reference.xml_content(XmlVersion::Implicit1_0);
                let text = match reference.resolve_char_ref() {
                    Ok(Some(c)) => c.to_string(),
                    _ => resolve_predefined_entity(&name).unwrap_or_default().to_string(),
                };
                Node::Text(text)
            }
            Event::Eof => return Ok(()),
            _ => continue,
        };
        if !visit(node) {
            return Ok(());
        }
    }
}

// ---------------------------------------------------------------------------
// Word
// ---------------------------------------------------------------------------

/// Paragraphs as lines; a table row as its cells joined by " | ".
#[derive(Default)]
struct WordText {
    lines: Vec<String>,
    line: String,
    cell: Option<String>,
    row: Vec<String>,
    in_text: bool,
}

impl WordText {
    fn target(&mut self) -> &mut String {
        self.cell.as_mut().unwrap_or(&mut self.line)
    }

    fn visit(&mut self, node: Node) {
        match node {
            Node::Open(e) if e.name == "t" => self.in_text = true,
            Node::Close(name) if name == "t" => self.in_text = false,
            Node::Text(text) if self.in_text => self.target().push_str(&text),
            // In a run these carry no attributes; tab stops and page settings do.
            Node::Open(e) if e.name == "tab" && e.attributes.is_empty() => self.target().push('\t'),
            Node::Open(e) if (e.name == "br" || e.name == "cr") && e.attributes.is_empty() => self.target().push('\n'),
            Node::Open(e) if e.name == "tc" => self.cell = Some(String::new()),
            Node::Close(name) => match name.as_str() {
                "p" if self.cell.is_some() => self.target().push(' '),
                "p" => self.lines.push(std::mem::take(&mut self.line)),
                "tc" => {
                    let cell = self.cell.take().unwrap_or_default();
                    self.row.push(cell.trim().to_string());
                }
                "tr" => self.lines.push(std::mem::take(&mut self.row).join(" | ")),
                _ => {}
            },
            _ => {}
        }
    }
}

fn word(package: &mut Package) -> Result<Vec<(String, String)>, String> {
    let xml = package.part("word/document.xml")?.ok_or("not a Word document")?;
    let mut text = WordText::default();
    walk(&xml, |node| {
        text.visit(node);
        true
    })?;
    Ok(vec![("المستند".into(), text.lines.join("\n"))])
}

// ---------------------------------------------------------------------------
// PowerPoint
// ---------------------------------------------------------------------------

fn slides(package: &mut Package) -> Result<Vec<(String, String)>, String> {
    static SLIDE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^ppt/slides/slide(\d+)\.xml$").unwrap());
    let mut numbered: Vec<(u32, String)> = package
        .names()
        .into_iter()
        .filter_map(|name| Some((SLIDE.captures(&name)?[1].parse().ok()?, name)))
        .collect();
    numbered.sort();
    let mut out = vec![];
    for (place, (_, name)) in numbered.iter().enumerate() {
        let xml = package.part(name)?.unwrap_or_default();
        let (mut text, mut in_text) = (String::new(), false);
        walk(&xml, |node| {
            match node {
                Node::Open(e) if e.name == "t" => in_text = true,
                Node::Close(name) if name == "t" => in_text = false,
                Node::Text(t) if in_text => text.push_str(&t),
                Node::Close(name) if name == "p" => text.push('\n'),
                _ => {}
            }
            true
        })?;
        out.push((format!("شريحة {}", place + 1), text.trim_end().to_string()));
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Excel
// ---------------------------------------------------------------------------

fn workbook(package: &mut Package) -> Result<Vec<(String, String)>, String> {
    let book = package.part("xl/workbook.xml")?.ok_or("not an Excel workbook")?;
    let links = relationships(&package.part("xl/_rels/workbook.xml.rels")?.unwrap_or_default())?;
    let shared = match package.part("xl/sharedStrings.xml")? {
        Some(xml) => shared_strings(&xml)?,
        None => vec![],
    };
    let mut sheets = vec![];
    walk(&book, |node| {
        if let Node::Open(e) = node {
            if e.name == "sheet" {
                sheets.push((e.get("name").unwrap_or("").to_string(), e.get("id").unwrap_or("").to_string()));
            }
        }
        true
    })?;
    let mut out = vec![];
    for (title, link) in sheets {
        let Some(target) = links.get(&link) else { continue };
        let part = match target.strip_prefix('/') {
            Some(absolute) => absolute.to_string(),
            None => format!("xl/{target}"),
        };
        let Some(xml) = package.part(&part)? else { continue };
        out.extend(sheet_passages(&title, &sheet_rows(&xml, &shared)?));
    }
    Ok(out)
}

/// Relationship id → target, from a `.rels` part.
fn relationships(xml: &str) -> Result<HashMap<String, String>, String> {
    let mut links = HashMap::new();
    walk(xml, |node| {
        if let Node::Open(e) = node {
            if let (Some(id), Some(target)) = (e.get("Id"), e.get("Target")) {
                links.insert(id.to_string(), target.to_string());
            }
        }
        true
    })?;
    Ok(links)
}

fn shared_strings(xml: &str) -> Result<Vec<String>, String> {
    let (mut strings, mut current, mut in_text, mut phonetic) = (vec![], String::new(), false, false);
    walk(xml, |node| {
        match node {
            Node::Open(e) if e.name == "rPh" => phonetic = true,
            Node::Close(name) if name == "rPh" => phonetic = false,
            Node::Open(e) if e.name == "t" => in_text = !phonetic,
            Node::Close(name) if name == "t" => in_text = false,
            Node::Text(t) if in_text => current.push_str(&t),
            Node::Close(name) if name == "si" => strings.push(std::mem::take(&mut current)),
            _ => {}
        }
        true
    })?;
    Ok(strings)
}

/// "C12" → column 2 (counted from 0).
fn column_of(reference: &str) -> Option<usize> {
    let letters: Vec<u8> = reference.bytes().take_while(u8::is_ascii_alphabetic).collect();
    if letters.is_empty() {
        return None;
    }
    let number = letters.iter().fold(0usize, |n, b| n * 26 + usize::from(b.to_ascii_uppercase() - b'A' + 1));
    Some(number - 1)
}

/// The sheet's first rows as cell texts, gaps filled with empty cells.
fn sheet_rows(xml: &str, shared: &[String]) -> Result<Vec<Vec<String>>, String> {
    let mut rows: BTreeMap<usize, BTreeMap<usize, String>> = BTreeMap::new();
    let (mut row, mut column, mut kind) = (0usize, 0usize, String::new());
    let (mut value, mut in_value) = (String::new(), false);
    walk(xml, |node| {
        match node {
            Node::Open(e) if e.name == "row" => {
                row = e.get("r").and_then(|r| r.parse().ok()).unwrap_or(row + 1);
                column = 0;
                if row > SHEET_ROWS {
                    return false;
                }
            }
            Node::Open(e) if e.name == "c" => {
                column = e.get("r").and_then(column_of).unwrap_or(column);
                kind = e.get("t").unwrap_or("n").to_string();
                value.clear();
            }
            Node::Open(e) if e.name == "v" || e.name == "t" => in_value = true,
            Node::Close(name) if name == "v" || name == "t" => in_value = false,
            Node::Text(t) if in_value => value.push_str(&t),
            Node::Close(name) if name == "c" => {
                let shown = match kind.as_str() {
                    "s" => value.trim().parse::<usize>().ok().and_then(|i| shared.get(i)).cloned().unwrap_or_default(),
                    "b" => (if value.trim() == "1" { "True" } else { "False" }).to_string(),
                    _ => value.clone(),
                };
                if !shown.is_empty() {
                    rows.entry(row).or_default().insert(column, shown);
                }
                column += 1;
            }
            _ => {}
        }
        true
    })?;
    let width = rows.values().filter_map(|cells| cells.keys().max()).max().map_or(0, |c| c + 1);
    let last = rows.keys().max().copied().unwrap_or(0);
    Ok((1..=last)
        .map(|r| {
            let cells = rows.get(&r);
            (0..width).map(|c| cells.and_then(|cs| cs.get(&c)).cloned().unwrap_or_default()).collect()
        })
        .collect())
}

/// Every [`ROWS_PER_PASSAGE`] rows under the header row, so each passage keeps its titles.
fn sheet_passages(title: &str, rows: &[Vec<String>]) -> Vec<(String, String)> {
    let lines: Vec<String> = rows.iter().map(|cells| cells.join(" | ")).collect();
    let head = lines.first().cloned().unwrap_or_default();
    (1..lines.len().max(2))
        .step_by(ROWS_PER_PASSAGE)
        .map(|start| {
            let end = (start + ROWS_PER_PASSAGE).min(lines.len());
            let body = lines.get(start..end).unwrap_or_default();
            let block = std::iter::once(&head).chain(body).cloned().collect::<Vec<_>>().join("\n");
            (format!("ورقة {title} · صف {}", start + 1), block)
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Passages
// ---------------------------------------------------------------------------

fn char_count(text: &str) -> usize {
    text.chars().count()
}

/// The text cut at paragraph, sentence and line ends into passages of at most [`CHUNK`].
pub fn split(place: &str, text: &str) -> Vec<Passage> {
    static SPACES: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[ \t]+").unwrap());
    static BREAKS: LazyLock<fancy_regex::Regex> =
        LazyLock::new(|| fancy_regex::Regex::new(r"\n\s*\n|(?<=[.!?؟])\s+|\n").unwrap());
    let passage = |text: &str| Passage { place: place.to_string(), text: text.to_string() };
    let squeezed = SPACES.replace_all(text, " ");
    let text = squeezed.trim();
    if char_count(text) <= CHUNK {
        return if text.is_empty() { vec![] } else { vec![passage(text)] };
    }
    let mut blocks = vec![];
    let mut from = 0;
    for found in BREAKS.find_iter(text).flatten() {
        blocks.push(&text[from..found.start()]);
        from = found.end();
    }
    blocks.push(&text[from..]);

    let mut out = vec![];
    let mut current = String::new();
    for mut block in blocks {
        while char_count(block) > CHUNK {
            // One endless line.
            let cut = block.char_indices().nth(CHUNK).map_or(block.len(), |(i, _)| i);
            out.push(passage(&block[..cut]));
            block = &block[cut..];
        }
        if !current.is_empty() && char_count(&current) + char_count(block) > CHUNK {
            out.push(passage(&current));
            current = block.to_string();
        } else {
            current = format!("{current}\n{block}").trim().to_string();
        }
    }
    if !current.is_empty() {
        out.push(passage(&current));
    }
    out
}

/// The most relevant passages, in reading order; the opening when nothing matches.
pub fn best_passages(passages: &[Passage], question: &str, top: usize) -> Vec<Passage> {
    let mut scored: Vec<(f64, usize)> =
        passages.iter().enumerate().map(|(i, p)| (semantic_similarity(question, &p.text), i)).collect();
    scored.sort_by(|a, b| b.0.total_cmp(&a.0).then(b.1.cmp(&a.1)));
    let mut chosen: Vec<usize> =
        scored.iter().take(top).filter(|(score, _)| *score > RELEVANT).map(|(_, i)| *i).collect();
    chosen.sort_unstable();
    if chosen.is_empty() {
        chosen = (0..top.min(passages.len())).collect();
    }
    chosen.into_iter().map(|i| passages[i].clone()).collect()
}

// ---------------------------------------------------------------------------
// Tools
// ---------------------------------------------------------------------------

async fn file_ask(args: Value) -> Result<String, String> {
    let path: PathBuf = resolve_path(&arg_str(&args, "path"), true)?;
    if !path.is_file() {
        return Ok(format!("{} is not a file", path.display()));
    }
    let passages = read_passages(&path).await?;
    if passages.is_empty() {
        return Ok("no readable text in the file (it may be a scan)".into());
    }
    let question = arg_str(&args, "question");
    let total = passages.len();
    let chosen = tokio::task::spawn_blocking(move || best_passages(&passages, &question, TOP))
        .await
        .map_err(|e| e.to_string())?;
    let body = chosen.iter().map(|p| format!("[{}]\n{}", p.place, p.text)).collect::<Vec<_>>().join("\n\n");
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    Ok(format!("{name}: {total} passages, the most relevant:\n\n{body}"))
}

/// The addresses a search result links to, each once, in order.
fn result_links(results: &str) -> Vec<String> {
    static LINK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\((https?://[^\s)]+)\)").unwrap());
    let mut links: Vec<String> = vec![];
    for found in LINK.captures_iter(results) {
        if !links.iter().any(|l| l == &found[1]) {
            links.push(found[1].to_string());
        }
    }
    links
}

fn squeeze(text: &str, limit: usize) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(limit).collect()
}

async fn fact_check(later: Later, args: Value) -> Result<String, String> {
    let Some(registry) = later.get() else {
        return Ok("error: the tools are not ready".into());
    };
    let mut claim = squeeze(&arg_str(&args, "claim"), 300);
    if arg_bool(&args, "from_screen", false) && claim.is_empty() {
        let seen = registry
            .execute("screen_point", json!({"question": "Quote the factual claim the user points at."}))
            .await;
        if !seen.ok {
            return Ok(format!("error: {}", seen.output));
        }
        claim = squeeze(&seen.output, 300);
    }
    if claim.is_empty() {
        return Ok("error: claim is required".into());
    }
    let search = registry.execute("web_search", json!({"query": claim})).await;
    if !search.ok {
        return Ok(format!("error: {}", search.output));
    }
    let results: String = search.output.chars().take(4000).collect();
    let mut parts = vec![format!("Claim: {claim}"), format!("Search results:\n{results}")];
    let mut read = 0;
    for url in result_links(&search.output).into_iter().take(5) {
        if read == 3 || !public_url(&url).await {
            continue;
        }
        let page = registry.execute("web_fetch", json!({"url": url})).await;
        if !page.ok || page.output.starts_with("error") {
            continue;
        }
        read += 1;
        let pieces = split(&url, &page.output);
        let text = best_passages(&pieces, &claim, 2).into_iter().map(|p| p.text).collect::<Vec<_>>().join("\n");
        parts.push(format!("Source: {url}\n{}", text.chars().take(1600).collect::<String>()));
    }
    parts.push(
        "Say whether the sources support, contradict or do not settle the claim, and name the source \
         addresses. If they disagree, say so."
            .into(),
    );
    Ok(parts.join("\n\n"))
}

pub fn register(registry: &mut Registry) {
    registry.add(
        Tool::new(
            "file_ask",
            "Find the passages of a PDF, Word, Excel, PowerPoint or text file that answer a question. \
             Prefer it over read_file for documents.",
            schema(json!({"path": {"type": "string"}, "question": {"type": "string"}}), &["path", "question"]),
            Risk::Read,
            file_ask,
        )
        .with_assess(read_risk)
        .with_summary(|a| format!("البحث داخل الملف {}", arg_str(a, "path")))
        .tags(&["file"])
        .untrusted(),
    );
    let later = registry.later();
    registry.add(
        Tool::new(
            "fact_check",
            "Check a claim on the web and return sources (claim, or from the screen).",
            schema(json!({"claim": {"type": "string"}, "from_screen": {"type": "boolean"}}), &[]),
            Risk::Read,
            move |a| fact_check(later.clone(), a),
        )
        .with_summary(|a| {
            let claim = arg_str(a, "claim");
            format!("التحقق من: {}", if claim.is_empty() { "ما تشير إليه".into() } else { claim })
        })
        .tags(&["web"])
        .untrusted(),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn package(path: &Path, parts: &[(&str, &str)]) {
        let mut zip = zip::ZipWriter::new(File::create(path).unwrap());
        for (name, body) in parts {
            zip.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
            zip.write_all(body.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
    }

    #[test]
    fn short_text_is_one_passage_and_long_text_is_cut() {
        assert_eq!(split("x", "  hello \t world  "), vec![Passage { place: "x".into(), text: "hello world".into() }]);
        assert!(split("x", " \n ").is_empty());
        let sentence = "word ".repeat(30).trim().to_string() + ". ";
        let pieces = split("x", &sentence.repeat(20));
        assert!(pieces.len() > 1);
        assert!(pieces.iter().all(|p| char_count(&p.text) <= CHUNK));
        let endless = "a".repeat(2000);
        let cut = split("x", &endless);
        assert_eq!(cut.iter().map(|p| char_count(&p.text)).collect::<Vec<_>>(), vec![900, 900, 200]);
    }

    #[test]
    fn best_passages_keep_reading_order_or_fall_back_to_the_opening() {
        let passages: Vec<Passage> = ["the cat sleeps", "invoice total due", "weather is nice", "invoice number"]
            .iter()
            .map(|t| Passage { place: "p".into(), text: t.to_string() })
            .collect();
        let found = best_passages(&passages, "invoice", 2);
        assert_eq!(found.iter().map(|p| p.text.as_str()).collect::<Vec<_>>(), ["invoice total due", "invoice number"]);
        assert_eq!(best_passages(&passages, "zzzz", 2).len(), 2);
        assert_eq!(best_passages(&passages, "zzzz", 2)[0].text, "the cat sleeps");
    }

    #[test]
    fn columns_from_cell_references() {
        assert_eq!(column_of("A1"), Some(0));
        assert_eq!(column_of("C12"), Some(2));
        assert_eq!(column_of("AA3"), Some(26));
        assert_eq!(column_of("12"), None);
    }

    #[test]
    fn links_from_search_results() {
        let results = "1. A (https://a.example/x) b\n2. B (https://b.example) (https://a.example/x)";
        assert_eq!(result_links(results), ["https://a.example/x", "https://b.example"]);
    }

    #[test]
    fn reads_word_documents_with_tables() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.docx");
        package(&path, &[("word/document.xml", r#"<w:document xmlns:w="w"><w:body>
            <w:p><w:pPr><w:tabs><w:tab w:val="left" w:pos="10"/></w:tabs></w:pPr>
              <w:r><w:t>Hello</w:t></w:r><w:r><w:tab/><w:t xml:space="preserve">Tom &amp; Jerry</w:t></w:r></w:p>
            <w:tbl><w:tr><w:tc><w:p><w:r><w:t>a</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>b</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
            <w:p><w:r><w:t>&#1605;&#1585;&#1581;&#1576;&#1575;</w:t></w:r></w:p>
            </w:body></w:document>"#)]);
        let parts = read_local(&path, "docx").unwrap();
        assert_eq!(parts, vec![("المستند".into(), "Hello\tTom & Jerry\na | b\nمرحبا".into())]);
    }

    #[test]
    fn reads_slides_in_number_order() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.pptx");
        let slide = |t: &str| format!(r#"<p:sld xmlns:a="a" xmlns:p="p"><a:p><a:r><a:t>{t}</a:t></a:r></a:p><a:p><a:r><a:t>more</a:t></a:r></a:p></p:sld>"#);
        let (ten, two) = (slide("ten"), slide("two"));
        package(&path, &[("ppt/slides/slide10.xml", &ten), ("ppt/slides/slide2.xml", &two)]);
        let parts = read_local(&path, "pptx").unwrap();
        assert_eq!(parts, vec![("شريحة 1".into(), "two\nmore".into()), ("شريحة 2".into(), "ten\nmore".into())]);
    }

    #[test]
    fn reads_sheets_with_shared_strings_and_gaps() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.xlsx");
        package(&path, &[
            ("xl/workbook.xml", r#"<workbook xmlns:r="r"><sheets><sheet name="Data" sheetId="1" r:id="rId1"/></sheets></workbook>"#),
            ("xl/_rels/workbook.xml.rels", r#"<Relationships><Relationship Id="rId1" Target="worksheets/sheet1.xml"/></Relationships>"#),
            ("xl/sharedStrings.xml", r#"<sst><si><t>Name</t></si><si><r><t>Ag</t></r><r><t>e</t></r></si><si><t>Ali</t></si></sst>"#),
            ("xl/worksheets/sheet1.xml", r#"<worksheet><sheetData>
                <row r="1"><c r="A1" t="s"><v>0</v></c><c r="B1" t="s"><v>1</v></c></row>
                <row r="3"><c r="A3" t="s"><v>2</v></c><c r="C3"><v>30</v></c><c r="D3" t="b"><v>1</v></c></row>
                </sheetData></worksheet>"#),
        ]);
        let parts = read_local(&path, "xlsx").unwrap();
        assert_eq!(parts, vec![("ورقة Data · صف 2".into(), "Name | Age |  | \n |  |  | \nAli |  | 30 | True".into())]);
    }

    #[test]
    fn binary_files_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.bin");
        std::fs::write(&path, b"ab\0cd").unwrap();
        assert_eq!(read_local(&path, "bin").unwrap_err(), ".bin files cannot be read as text");
    }
}
