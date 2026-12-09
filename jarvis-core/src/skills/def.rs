//! What a skill is: the front matter of its `SKILL.md`, read and written.

use std::collections::BTreeMap;
use std::sync::LazyLock;

use regex::Regex;
use serde::Serialize;
use serde_json::{json, Map, Value};

pub const SKILL_FILE: &str = "SKILL.md";
const MAX_INSTRUCTIONS: usize = 20_000;

static NAME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[a-z][a-z0-9_]{1,39}$").expect("valid"));
static NOT_NAME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[^a-z0-9_]+").expect("valid"));
static BRACES: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\{([A-Za-z_][A-Za-z0-9_]*)\}").expect("valid"));
pub static ENV_REF: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\$\{([A-Za-z_][A-Za-z0-9_]*)\}").expect("valid"));
static FRONT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?s)^\x{feff}?---\s*\n(.*?)\n---\s*(?:\n|$)(.*)$").expect("valid"));

/// The `{name}` placeholders of `text` (not `${NAME}`, which reads the environment):
/// (start, end, name) of each.
pub fn placeholders(text: &str) -> Vec<(usize, usize, String)> {
    BRACES
        .captures_iter(text)
        .filter_map(|c| {
            let whole = c.get(0)?;
            let after_dollar = text[..whole.start()].ends_with('$');
            (!after_dollar).then(|| (whole.start(), whole.end(), c[1].to_string()))
        })
        .collect()
}

/// `text` with each placeholder replaced by `fill(name)`.
pub fn fill_placeholders(text: &str, mut fill: impl FnMut(&str) -> String) -> String {
    let mut out = String::new();
    let mut last = 0;
    for (start, end, name) in placeholders(text) {
        out.push_str(&text[last..start]);
        out.push_str(&fill(&name));
        last = end;
    }
    out.push_str(&text[last..]);
    out
}

/// One argument of a command or request skill.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SkillParam {
    /// string | integer | number | boolean
    #[serde(rename = "type")]
    pub kind: String,
    pub description: String,
    pub required: bool,
    pub default: Value,
    #[serde(rename = "enum")]
    pub choices: Option<Vec<Value>>,
    /// A value starting with "-" could pass as an option to the program; refused unless set.
    pub allow_dash: bool,
}

/// A web request skill: n8n, Home Assistant, a webhook, any API.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SkillRequest {
    pub method: String,
    pub url: String,
    pub headers: BTreeMap<String, String>,
    pub query: BTreeMap<String, String>,
    #[serde(rename = "json")]
    pub body: Value,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SkillDef {
    pub name: String,
    pub description: String,
    /// instructions | command | http
    pub kind: String,
    pub command: Vec<String>,
    pub cwd: String,
    pub env: BTreeMap<String, String>,
    pub request: Option<SkillRequest>,
    pub params: BTreeMap<String, SkillParam>,
    /// read | safe | write | danger
    pub risk: String,
    pub timeout: f64,
    pub enabled: bool,
    /// user | jarvis | github
    pub origin: String,
    /// Words that bring the skill to Jarvis's attention.
    pub triggers: Vec<String>,
    pub instructions: String,
}

type Fields<'a> = &'a Map<String, Value>;

fn text(fields: Fields, key: &str) -> Result<String, String> {
    match fields.get(key) {
        None | Some(Value::Null) => Ok(String::new()),
        Some(Value::String(s)) => Ok(s.clone()),
        Some(_) => Err(format!("{key}: should be text")),
    }
}

fn one_of(fields: Fields, key: &str, allowed: &[&str], default: &str) -> Result<String, String> {
    let value = text(fields, key)?;
    if value.is_empty() && !fields.contains_key(key) {
        return Ok(default.into());
    }
    if allowed.contains(&value.as_str()) {
        Ok(value)
    } else {
        Err(format!("{key}: should be one of {}", allowed.join(", ")))
    }
}

fn texts(fields: Fields, key: &str) -> Result<BTreeMap<String, String>, String> {
    match fields.get(key) {
        None | Some(Value::Null) => Ok(BTreeMap::new()),
        Some(Value::Object(map)) => map
            .iter()
            .map(|(k, v)| v.as_str().map(|v| (k.clone(), v.to_string())).ok_or(format!("{key}.{k}: should be text")))
            .collect(),
        Some(_) => Err(format!("{key}: should be a mapping")),
    }
}

/// Words separated by commas (Latin or Arabic), lower-cased; at most 20.
fn word_list(value: Option<&Value>) -> Vec<String> {
    let items: Vec<String> = match value {
        Some(Value::String(s)) => s.split([',', '،']).map(String::from).collect(),
        Some(Value::Array(list)) => list.iter().map(value_text).collect(),
        _ => vec![],
    };
    items.iter().map(|w| w.trim().to_lowercase()).filter(|w| !w.is_empty()).take(20).collect()
}

/// A JSON value as text, the way Python's `str()` writes it.
pub fn value_text(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Bool(true) => "True".into(),
        Value::Bool(false) => "False".into(),
        Value::Null => "None".into(),
        other => other.to_string(),
    }
}

/// A command written as one line, split as a POSIX shell would (quotes, backslashes).
pub fn split_line(line: &str) -> Result<Vec<String>, String> {
    let (mut words, mut word, mut quote, mut started) = (vec![], String::new(), None::<char>, false);
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some('"'), '\\') => match chars.next() {
                Some(next @ ('"' | '\\' | '$' | '`')) => word.push(next),
                Some(next) => word.extend(['\\', next]),
                None => return Err("command: no closing quotation".into()),
            },
            (Some(_), c) => word.push(c),
            (None, '\'' | '"') => (quote, started) = (Some(c), true),
            (None, '\\') => {
                word.extend(chars.next());
                started = true;
            }
            (None, c) if c.is_whitespace() => {
                if started {
                    words.push(std::mem::take(&mut word));
                    started = false;
                }
            }
            (None, c) => {
                word.push(c);
                started = true;
            }
        }
    }
    if quote.is_some() {
        return Err("command: no closing quotation".into());
    }
    if started {
        words.push(word);
    }
    Ok(words)
}

impl SkillParam {
    fn from_value(name: &str, raw: &Value) -> Result<Self, String> {
        let empty = Map::new();
        let fields = raw.as_object().unwrap_or(&empty);
        let kind = one_of(fields, "type", &["string", "integer", "number", "boolean"], "string")
            .map_err(|e| format!("params.{name}.{e}"))?;
        let choices = match fields.get("enum") {
            None | Some(Value::Null) => None,
            Some(Value::Array(list)) => Some(list.clone()),
            Some(_) => return Err(format!("params.{name}.enum: should be a list")),
        };
        Ok(Self {
            kind,
            description: text(fields, "description")?,
            required: fields.get("required") == Some(&json!(true)),
            default: fields.get("default").cloned().unwrap_or(Value::Null),
            choices,
            allow_dash: fields.get("allow_dash") == Some(&json!(true)),
        })
    }

    fn non_default(&self) -> Map<String, Value> {
        let mut out = Map::new();
        if self.kind != "string" {
            out.insert("type".into(), json!(self.kind));
        }
        if !self.description.is_empty() {
            out.insert("description".into(), json!(self.description));
        }
        if self.required {
            out.insert("required".into(), json!(true));
        }
        if !self.default.is_null() {
            out.insert("default".into(), self.default.clone());
        }
        if let Some(choices) = &self.choices {
            out.insert("enum".into(), json!(choices));
        }
        if self.allow_dash {
            out.insert("allow_dash".into(), json!(true));
        }
        out
    }
}

impl SkillRequest {
    fn from_value(raw: &Value) -> Result<Self, String> {
        let fields = raw.as_object().ok_or("request: should be a mapping")?;
        let method = one_of(fields, "method", &["GET", "POST", "PUT", "PATCH", "DELETE"], "POST")
            .map_err(|e| format!("request.{e}"))?;
        let url = text(fields, "url").map_err(|e| format!("request.{e}"))?.trim().to_string();
        if !(url.starts_with("http://") || url.starts_with("https://") || url.starts_with("${")) {
            return Err("request.url: url must start with http:// or https://".into());
        }
        Ok(Self {
            method,
            url,
            headers: texts(fields, "headers").map_err(|e| format!("request.{e}"))?,
            query: texts(fields, "query").map_err(|e| format!("request.{e}"))?,
            body: fields.get("json").cloned().unwrap_or(Value::Null),
        })
    }
}

impl SkillDef {
    /// Check and complete a skill from its fields (the front matter, or the form's).
    pub fn from_value(raw: &Value) -> Result<Self, String> {
        let fields = raw.as_object().ok_or("front matter must be a mapping")?;
        let name = NOT_NAME.replace_all(&value_text(fields.get("name").unwrap_or(&Value::Null)).trim().to_lowercase(), "_").trim_matches('_').to_string();
        if !NAME.is_match(&name) || fields.get("name").is_none_or(Value::is_null) {
            return Err("name: 2–40 letters, digits or _ (starting with a letter)".into());
        }
        let description: String = text(fields, "description")?.split_whitespace().collect::<Vec<_>>().join(" ");
        if description.is_empty() {
            return Err("description is required: it tells Jarvis when to use the skill".into());
        }
        let command = match fields.get("command") {
            None | Some(Value::Null) => vec![],
            Some(Value::String(line)) => split_line(line)?,
            Some(Value::Array(parts)) => parts.iter().map(value_text).collect(),
            Some(_) => return Err("command: should be a list or one line".into()),
        };
        let request = match fields.get("request") {
            None | Some(Value::Null) => None,
            Some(raw) => Some(SkillRequest::from_value(raw)?),
        };
        let params = match fields.get("params") {
            None | Some(Value::Null) => BTreeMap::new(),
            Some(Value::Object(map)) => {
                map.iter().map(|(k, v)| SkillParam::from_value(k, v).map(|p| (k.clone(), p))).collect::<Result<_, _>>()?
            }
            Some(_) => return Err("params: should be a mapping".into()),
        };
        let timeout = match fields.get("timeout") {
            None | Some(Value::Null) => 120.0,
            Some(value) => value.as_f64().filter(|t| (1.0..=3600.0).contains(t)).ok_or("timeout: 1 to 3600 seconds")?,
        };
        let enabled = match fields.get("enabled") {
            None | Some(Value::Null) => true,
            Some(Value::Bool(on)) => *on,
            Some(_) => return Err("enabled: should be true or false".into()),
        };
        let mut triggers = word_list(fields.get("triggers"));
        if triggers.is_empty() {
            // Claude-style tags also say when the skill is wanted.
            let tags = match fields.get("tags") {
                Some(Value::String(tag)) => vec![tag.clone()],
                Some(Value::Array(list)) => list.iter().map(value_text).collect(),
                _ => vec![],
            };
            triggers = tags.iter().map(|t| t.trim().to_lowercase().replace('-', " ")).take(20).collect();
        }
        let skill = Self {
            name,
            description: description.chars().take(600).collect(),
            kind: one_of(fields, "kind", &["instructions", "command", "http"], "instructions")?,
            command,
            cwd: text(fields, "cwd")?,
            env: texts(fields, "env")?,
            request,
            params,
            risk: one_of(fields, "risk", &["read", "safe", "write", "danger"], "write")?,
            timeout,
            enabled,
            origin: one_of(fields, "origin", &["user", "jarvis", "github"], "user")?,
            triggers,
            instructions: text(fields, "instructions")?.trim().chars().take(MAX_INSTRUCTIONS).collect(),
        };
        skill.check()?;
        Ok(skill)
    }

    fn check(&self) -> Result<(), String> {
        if self.kind == "command" && self.command.is_empty() {
            return Err("a command skill needs 'command'".into());
        }
        if self.kind == "http" && self.request.is_none() {
            return Err("an http skill needs 'request'".into());
        }
        let mut used: Vec<String> = self.command.iter().flat_map(|part| placeholders(part)).map(|(_, _, n)| n).collect();
        if let Some(request) = &self.request {
            let written = serde_json::to_string(request).unwrap_or_default();
            used.extend(placeholders(&written).into_iter().map(|(_, _, n)| n));
        }
        let mut unknown: Vec<String> = used.into_iter().filter(|n| n != "dir" && !self.params.contains_key(n)).collect();
        unknown.sort();
        unknown.dedup();
        if !unknown.is_empty() {
            return Err(format!("placeholders without a param: {}", unknown.join(", ")));
        }
        Ok(())
    }

    /// The fields as the dashboard and the fixture see them.
    pub fn to_value(&self) -> Value {
        serde_json::to_value(self).unwrap_or_default()
    }

    /// The front matter: name, description and kind first, then what differs from the defaults.
    fn front_matter(&self) -> Vec<(&'static str, Value)> {
        let mut fields: Vec<(&'static str, Value)> = vec![("name", json!(self.name)), ("description", json!(self.description))];
        let mut add = |key: &'static str, keep: bool, value: Value| {
            if keep {
                fields.push((key, value));
            }
        };
        add("kind", self.kind != "instructions", json!(self.kind));
        add("command", !self.command.is_empty(), json!(self.command));
        add("cwd", !self.cwd.is_empty(), json!(self.cwd));
        add("env", !self.env.is_empty(), json!(self.env));
        if let Some(request) = &self.request {
            let mut shown = Map::new();
            if request.method != "POST" {
                shown.insert("method".into(), json!(request.method));
            }
            shown.insert("url".into(), json!(request.url));
            for (key, map) in [("headers", &request.headers), ("query", &request.query)] {
                if !map.is_empty() {
                    shown.insert(key.into(), json!(map));
                }
            }
            if !request.body.is_null() {
                shown.insert("json".into(), request.body.clone());
            }
            add("request", true, Value::Object(shown));
        }
        let params: Map<String, Value> = self.params.iter().map(|(k, p)| (k.clone(), Value::Object(p.non_default()))).collect();
        add("params", !params.is_empty(), Value::Object(params));
        add("risk", self.risk != "write", json!(self.risk));
        add("timeout", self.timeout != 120.0, json!(self.timeout));
        add("enabled", !self.enabled, json!(false));
        add("origin", self.origin != "user", json!(self.origin));
        add("triggers", !self.triggers.is_empty(), json!(self.triggers));
        fields
    }
}

/// A `SKILL.md` (front matter + instructions) as a skill definition.
pub fn parse_skill(text: &str) -> Result<SkillDef, String> {
    let found = FRONT.captures(text).ok_or("SKILL.md must start with front matter between --- lines")?;
    let mut meta: Value =
        yaml_serde::from_str(&found[1]).map_err(|e| format!("front matter is not valid YAML: {e}"))?;
    if meta.is_null() {
        meta = json!({});
    }
    let fields = meta.as_object_mut().ok_or("front matter must be a mapping")?;
    fields.entry("instructions").or_insert_with(|| json!(&found[2]));
    SkillDef::from_value(&meta)
}

pub fn render_skill(skill: &SkillDef) -> String {
    let mut mapping = yaml_serde::Mapping::new();
    for (key, value) in skill.front_matter() {
        mapping.insert(yaml_serde::Value::String(key.into()), yaml_serde::to_value(value).unwrap_or(yaml_serde::Value::Null));
    }
    let meta = yaml_serde::to_string(&yaml_serde::Value::Mapping(mapping)).unwrap_or_default();
    format!("---\n{}\n---\n\n{}\n", meta.trim(), skill.instructions)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> Value {
        serde_json::from_str(include_str!("../../tests/data/skills_cases.json")).unwrap()
    }

    fn sources() -> Value {
        serde_json::from_str(include_str!("../../tests/data/skills_sources.json")).unwrap()
    }

    #[test]
    fn skill_files_read_like_jarvis() {
        let (fixture, sources) = (fixture(), sources());
        for (key, expected) in fixture["parse"].as_object().unwrap() {
            let parsed = parse_skill(sources[key].as_str().unwrap());
            match parsed {
                Ok(skill) => {
                    assert_eq!(expected["ok"], true, "{key} should fail: {}", expected["error"]);
                    assert_eq!(skill.to_value(), expected["skill"], "{key}");
                }
                Err(e) => assert_eq!(expected["ok"], false, "{key} failed: {e}"),
            }
        }
    }

    #[test]
    fn a_written_skill_reads_back_the_same() {
        let sources = sources();
        for key in ["plain", "cmd", "cmd_line", "http"] {
            let skill = parse_skill(sources[key].as_str().unwrap()).unwrap();
            let again = parse_skill(&render_skill(&skill)).unwrap();
            assert_eq!(again, skill, "{key}:\n{}", render_skill(&skill));
        }
    }

    #[test]
    fn placeholders_leave_the_environment_alone() {
        let found: Vec<String> = placeholders("${HOST}/x/{path}?q={term}").into_iter().map(|(_, _, n)| n).collect();
        assert_eq!(found, ["path", "term"]);
        assert_eq!(split_line(r#"echo "a b" 'c d' e\ f"#).unwrap(), ["echo", "a b", "c d", "e f"]);
        assert!(split_line("echo 'open").is_err());
    }
}
