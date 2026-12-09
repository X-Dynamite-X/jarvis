//! MCP servers you add from the dashboard, kept in `<data>/mcp.json`.
//!
//! The file uses the format most MCP apps print in their README (Claude Desktop, Cursor):
//! `{"mcpServers": {"name": {"command": …, "args": […], "env": {…}}}}` or, for a remote
//! server, `{"url": …, "headers": {…}}`. Paste one of those and it works. Jarvis's own
//! keys: `risk` (how much to ask before each call) and `disabled`.
//!
//! Write keys as `${VAR}` and put them in `.env`: they are filled in when the server
//! starts, so the file holds no secrets. Servers in `jarvis.toml` still work and win over
//! a same-named one here.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use regex::Regex;
use serde::de::DeserializeOwned;
use serde_json::{json, Map, Value};

use crate::config::{McpServerConfig, McpTransport};
use crate::connectors::hermes::private_write;
use crate::skills::call::{fill_env, EnvLookup};

pub const FILE: &str = "mcp.json";
static NAME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Za-z0-9][A-Za-z0-9_-]{0,39}$").expect("valid"));
static WEB: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^https?://").expect("valid"));

/// Ready-made servers. `{path}` etc. are asked for in the dashboard; `${VAR}` go in .env.
pub static PRESETS: LazyLock<Vec<Value>> = LazyLock::new(|| {
    vec![
        json!({
            "id": "filesystem", "name": "files",
            "title": ["الملفات", "Files"],
            "about": ["قراءة وكتابة الملفات داخل مجلد تختاره.", "Read and write files in one folder."],
            "server": {"command": "npx", "args": ["-y", "@modelcontextprotocol/server-filesystem", "{path}"], "risk": "write"},
            "inputs": {"path": ["المجلد", "Folder"]},
            "needs": ["npx"],
        }),
        json!({
            "id": "fetch", "name": "fetch",
            "title": ["جلب الصفحات", "Fetch"],
            "about": ["يقرأ أي صفحة ويب ويحوّلها إلى نص.", "Reads any web page as text."],
            "server": {"command": "uvx", "args": ["mcp-server-fetch"], "risk": "safe"},
            "needs": ["uvx"],
        }),
        json!({
            "id": "time", "name": "time",
            "title": ["الوقت والمناطق", "Time zones"],
            "about": ["الوقت الآن والتحويل بين المناطق.", "Current time, time zone conversion."],
            "server": {"command": "uvx", "args": ["mcp-server-time"], "risk": "read"},
            "needs": ["uvx"],
        }),
        json!({
            "id": "playwright", "name": "browser",
            "title": ["متصفح آلي", "Browser"],
            "about": ["يفتح المواقع ويضغط ويملأ النماذج.", "Opens sites, clicks, fills forms."],
            "server": {"command": "npx", "args": ["-y", "@playwright/mcp@latest"], "risk": "write"},
            "needs": ["npx"],
        }),
        json!({
            "id": "github", "name": "github",
            "title": ["GitHub", "GitHub"],
            "about": ["المستودعات والمشكلات وطلبات الدمج.", "Repositories, issues, pull requests."],
            "server": {
                "url": "https://api.githubcopilot.com/mcp/",
                "headers": {"Authorization": "Bearer ${GITHUB_TOKEN}"},
                "risk": "write",
            },
            "env": ["GITHUB_TOKEN"],
        }),
        json!({
            "id": "context7", "name": "docs",
            "title": ["توثيق المكتبات", "Library docs"],
            "about": ["توثيق حديث لأي مكتبة برمجية.", "Up-to-date docs for any library."],
            "server": {"url": "https://mcp.context7.com/mcp", "risk": "safe"},
        }),
    ]
});

pub type Servers = BTreeMap<String, McpServerConfig>;

/// Python's truth: false, 0, "", [], {} and null are false.
fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|n| n != 0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

fn text_of(value: Option<&Value>) -> String {
    match value {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(other) => other.to_string(),
    }
}

/// One field read as `T`, or an error naming it.
fn field<T: DeserializeOwned>(data: &Map<String, Value>, key: &str, what: &str) -> Result<Option<T>, String> {
    data.get(key).map(|v| serde_json::from_value(v.clone()).map_err(|_| format!("{key}: should be {what}"))).transpose()
}

/// One server entry in the common JSON format as Jarvis's server settings.
pub fn to_config(raw: &Value) -> Result<McpServerConfig, String> {
    let data = raw.as_object().ok_or("each server must be an object")?;
    let kind = [data.get("type"), data.get("transport")]
        .into_iter()
        .flatten()
        .find(|v| truthy(v))
        .map(|v| text_of(Some(v)).to_lowercase())
        .unwrap_or_default();
    let mut transport = match kind.as_str() {
        "stdio" => Some(McpTransport::Stdio),
        "http" | "streamable-http" | "streamablehttp" => Some(McpTransport::Http),
        "sse" => Some(McpTransport::Sse),
        _ => None,
    }
    .unwrap_or(if data.get("command").is_some_and(truthy) { McpTransport::Stdio } else { McpTransport::Http });
    let url = text_of(data.get("url"));
    if transport == McpTransport::Http && url.trim_end_matches('/').ends_with("/sse") {
        transport = McpTransport::Sse;
    }
    if transport == McpTransport::Stdio && !data.get("command").is_some_and(truthy) {
        return Err("a local server needs 'command'".into());
    }
    if transport != McpTransport::Stdio && !WEB.is_match(&url) {
        return Err("a remote server needs 'url' starting with http(s)://".into());
    }
    let defaults = McpServerConfig::default();
    Ok(McpServerConfig {
        transport,
        command: field(data, "command", "text")?.unwrap_or_default(),
        args: field(data, "args", "a list of text")?.unwrap_or_default(),
        env: field(data, "env", "an object of text values")?.unwrap_or_default(),
        url: field(data, "url", "text")?.unwrap_or_default(),
        headers: field(data, "headers", "an object of text values")?.unwrap_or_default(),
        enabled: !data.get("disabled").is_some_and(truthy) && data.get("enabled").is_none_or(truthy),
        risk: field(data, "risk", "one of read, safe, write, danger")?.unwrap_or(defaults.risk),
        description: field(data, "description", "text")?.unwrap_or_default(),
    })
}

/// The server as it is written in `mcp.json`.
pub fn to_entry(config: &McpServerConfig) -> Value {
    let mut entry = Map::new();
    if config.transport == McpTransport::Stdio {
        entry.insert("command".into(), json!(config.command));
        if !config.args.is_empty() {
            entry.insert("args".into(), json!(config.args));
        }
        if !config.env.is_empty() {
            entry.insert("env".into(), json!(config.env));
        }
    } else {
        entry.insert("type".into(), json!(config.transport.as_str()));
        entry.insert("url".into(), json!(config.url));
        if !config.headers.is_empty() {
            entry.insert("headers".into(), json!(config.headers));
        }
    }
    entry.insert("risk".into(), json!(config.risk.as_str()));
    if !config.description.is_empty() {
        entry.insert("description".into(), json!(config.description));
    }
    if !config.enabled {
        entry.insert("disabled".into(), json!(true));
    }
    Value::Object(entry)
}

/// Servers from pasted JSON: a whole `mcpServers` block, a map, or one server.
pub fn parse_paste(text: &str, name: &str) -> Result<Servers, String> {
    let data: Value =
        serde_json::from_str(text).map_err(|e| format!("not valid JSON (line {}, column {})", e.line(), e.column()))?;
    let mut data = data.as_object().ok_or("expected a JSON object")?.clone();
    for key in ["mcpServers", "servers", "mcp_servers"] {
        if let Some(Value::Object(inner)) = data.get(key) {
            data = inner.clone();
            break;
        }
    }
    if data.contains_key("command") || data.contains_key("url") {
        if name.is_empty() {
            return Err("give the server a name".into());
        }
        data = Map::from_iter([(name.to_string(), Value::Object(data))]);
    }
    let mut servers = Servers::new();
    for (key, raw) in &data {
        if !NAME.is_match(key) {
            return Err(format!("bad server name '{key}': letters, digits, - or _"));
        }
        servers.insert(key.clone(), to_config(raw).map_err(|e| format!("{key}: {e}"))?);
    }
    if servers.is_empty() {
        return Err("no servers found in the pasted text".into());
    }
    Ok(servers)
}

pub fn preset(id: &str) -> Option<&'static Value> {
    PRESETS.iter().find(|p| p["id"] == id)
}

/// A ready-made server with your answers (`values`) filled in.
pub fn from_preset(id: &str, values: &Map<String, Value>, name: &str) -> Result<(String, McpServerConfig), String> {
    let preset = preset(id).ok_or(format!("unknown preset {id}"))?;
    let mut server = preset["server"].clone();
    for key in preset["inputs"].as_object().into_iter().flatten().map(|(k, _)| k) {
        let mut value = text_of(values.get(key)).trim().to_string();
        if value.is_empty() {
            return Err(format!("{key} is required"));
        }
        if key == "path" {
            value = crate::tools::paths::expand(&value).to_string_lossy().into_owned();
        }
        if let Some(args) = server["args"].as_array_mut() {
            for arg in args {
                *arg = json!(arg.as_str().unwrap_or_default().replace(&format!("{{{key}}}"), &value));
            }
        }
    }
    let name = if name.is_empty() { preset["name"].as_str().unwrap_or(id) } else { name };
    Ok((name.to_string(), to_config(&server)?))
}

/// `${VAR}` filled from the environment; a missing one is an error naming it.
pub fn expand(config: &McpServerConfig, env: EnvLookup) -> Result<McpServerConfig, String> {
    let fill = |text: &String| fill_env(text, env).map_err(|name| format!("{name} is not set in .env"));
    let fill_map = |map: &BTreeMap<String, String>| -> Result<BTreeMap<String, String>, String> {
        map.iter().map(|(k, v)| Ok((k.clone(), fill(v)?))).collect()
    };
    Ok(McpServerConfig {
        url: fill(&config.url)?,
        args: config.args.iter().map(fill).collect::<Result<_, _>>()?,
        env: fill_map(&config.env)?,
        headers: fill_map(&config.headers)?,
        ..config.clone()
    })
}

/// `<data>/mcp.json`: the servers added in the dashboard.
pub struct McpUserStore {
    pub path: PathBuf,
}

impl McpUserStore {
    pub fn new(data: &Path) -> Self {
        Self { path: data.join(FILE) }
    }

    fn parsed(&self) -> Option<Result<Servers, String>> {
        let text = std::fs::read_to_string(&self.path).ok()?;
        Some(parse_paste(&text, ""))
    }

    /// The servers, none when the file is missing or broken.
    pub fn load(&self) -> Servers {
        self.parsed().and_then(Result::ok).unwrap_or_default()
    }

    /// Why the file cannot be read ("" when it can, or there is none).
    pub fn error(&self) -> String {
        self.parsed().and_then(Result::err).unwrap_or_default()
    }

    pub fn save(&self, servers: &Servers) -> Result<(), String> {
        let entries: Map<String, Value> = servers.iter().map(|(n, c)| (n.clone(), to_entry(c))).collect();
        let body = serde_json::to_string_pretty(&json!({"mcpServers": entries})).map_err(|e| e.to_string())?;
        let tmp = self.path.with_extension("tmp");
        private_write(&tmp, &(body + "\n")).and_then(|()| std::fs::rename(&tmp, &self.path)).map_err(|e| e.to_string())
    }

    /// Add (or replace) `servers`; a name set in jarvis.toml (`reserved`) is refused.
    pub fn put(&self, servers: Servers, reserved: &[String]) -> Result<(), String> {
        let taken: Vec<&str> = servers.keys().filter(|n| reserved.contains(n)).map(String::as_str).collect();
        if !taken.is_empty() {
            return Err(format!("already set in jarvis.toml: {}", taken.join(", ")));
        }
        let mut current = self.load();
        current.extend(servers);
        self.save(&current)
    }

    pub fn remove(&self, name: &str) -> Result<bool, String> {
        let mut current = self.load();
        if current.remove(name).is_none() {
            return Ok(false);
        }
        self.save(&current).map(|()| true)
    }

    pub fn set_enabled(&self, name: &str, enabled: bool) -> Result<bool, String> {
        let mut current = self.load();
        let Some(server) = current.get_mut(name) else { return Ok(false) };
        server.enabled = enabled;
        self.save(&current).map(|()| true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cases() -> Value {
        let text = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/mcp_cases.json")).unwrap();
        serde_json::from_str(&text).unwrap()
    }

    fn shown(result: Result<Servers, String>) -> Value {
        match result {
            Ok(servers) => json!({"ok": servers.iter().map(|(n, c)| (n.clone(), to_entry(c))).collect::<Map<_, _>>()}),
            Err(e) => json!({"error": e}),
        }
    }

    /// The JSON reader and the field checks word their messages their own way: what
    /// failed, and where, must still match.
    fn worded(answer: &Value) -> Value {
        let Some(message) = answer["error"].as_str() else { return answer.clone() };
        let cut = ["Input should", "should be", "Expecting", "(line"].iter().filter_map(|w| message.find(w)).min();
        json!({"error": message[..cut.unwrap_or(message.len())].trim_end_matches([' ', ':'])})
    }

    #[test]
    fn pasted_servers_read_like_jarvis() {
        for case in cases()["paste"].as_array().unwrap() {
            let got = shown(parse_paste(case["text"].as_str().unwrap(), case["name"].as_str().unwrap()));
            assert_eq!(worded(&got), worded(&case["want"]), "{case}");
        }
    }

    #[test]
    fn presets_and_keys_fill_like_jarvis() {
        for case in cases()["preset"].as_array().unwrap() {
            let values = case["values"].as_object().unwrap();
            let got = match from_preset(case["id"].as_str().unwrap(), values, case["name"].as_str().unwrap()) {
                Ok((name, config)) => json!({"name": name, "entry": to_entry(&config)}),
                Err(e) => json!({"error": e}),
            };
            assert_eq!(got, case["want"], "{case}");
        }
        let env = |name: &str| (name == "TOKEN").then(|| "abc".to_string());
        let (_, github) = from_preset("github", &Map::new(), "").unwrap();
        let mut config = github.clone();
        config.headers.insert("Authorization".into(), "Bearer ${TOKEN}".into());
        assert_eq!(expand(&config, &env).unwrap().headers["Authorization"], "Bearer abc");
        assert_eq!(expand(&github, &env).unwrap_err(), "GITHUB_TOKEN is not set in .env");
    }

    #[test]
    fn the_file_keeps_what_you_add() {
        let dir = std::env::temp_dir().join(format!("jarvis-mcp-user-{}", std::process::id()));
        let store = McpUserStore::new(&dir);
        assert!(store.load().is_empty() && store.error().is_empty());
        let servers = parse_paste(r#"{"mcpServers": {"a": {"command": "x"}, "b": {"url": "https://h/sse"}}}"#, "").unwrap();
        store.put(servers.clone(), &[]).unwrap();
        assert_eq!(store.load(), servers);
        assert!(store.put(servers, &["a".into()]).unwrap_err().contains("jarvis.toml"));
        assert!(store.set_enabled("a", false).unwrap());
        assert!(!store.load()["a"].enabled);
        assert!(store.remove("b").unwrap() && !store.remove("b").unwrap());
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&store.path).unwrap().permissions().mode() & 0o777, 0o600);
        std::fs::write(&store.path, "{").unwrap();
        assert!(store.load().is_empty() && !store.error().is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }
}
