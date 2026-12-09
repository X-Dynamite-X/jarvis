//! Who is calling Jarvis over MCP, and what each one may do.
//!
//! Every agent you connect gets its own token with its own scopes, so a coding agent can
//! be allowed to send a notification without also reading your memory, and one token is
//! revoked without touching the others. Only the SHA-256 of each token is kept
//! (`<data>/mcp_clients.json`, readable by you only); the token itself is shown once.
//!
//! A call without a token gets `[mcp] default_scopes`. A wrong token is refused outright.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::connectors::hermes::private_write;

pub const SCOPES: [(&str, &str); 6] = [
    ("notify", "desktop notifications and speaking"),
    ("memory:read", "search the memory and past conversations"),
    ("memory:propose", "propose facts (you accept them in the memory map)"),
    ("ask", "ask Jarvis (it may use its tools, under your permissions)"),
    ("council", "run the multi-agent council"),
    ("models", "list the configured models"),
];
/// How a stdio client passes its token.
pub const TOKEN_ENV: &str = "JARVIS_MCP_TOKEN";
pub const DEPTH_HEADER: &str = "x-jarvis-depth";
const PREFIX: &str = "jmcp_";
/// Tools that make Jarvis run a model, and so possibly start an agent again.
const NESTING_TOOLS: [&str; 2] = ["jarvis_ask", "jarvis_council"];
static NAME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Za-z0-9_.-]{1,40}$").expect("valid"));

/// The scope a tool of Jarvis's MCP server needs.
pub fn scope_for(tool: &str) -> Option<&'static str> {
    Some(match tool {
        "jarvis_notify" | "jarvis_speak" => "notify",
        "jarvis_memory_search" | "jarvis_conversations_search" => "memory:read",
        "jarvis_memory_save" => "memory:propose",
        "jarvis_ask" => "ask",
        "jarvis_council" => "council",
        "jarvis_list_models" => "models",
        _ => return None,
    })
}

fn digest(token: &str) -> String {
    Sha256::digest(token.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

/// Constant-time comparison: the time taken never tells how much of a guess was right.
fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

pub fn clean_scopes(scopes: &[String]) -> Result<Vec<String>, String> {
    let wanted: BTreeSet<String> = scopes.iter().map(|s| s.trim()).filter(|s| !s.is_empty()).map(String::from).collect();
    let known: Vec<&str> = SCOPES.iter().map(|(name, _)| *name).collect();
    let unknown: Vec<&str> = wanted.iter().map(String::as_str).filter(|s| !known.contains(s)).collect();
    if !unknown.is_empty() {
        return Err(format!("unknown scope(s): {}; known: {}", unknown.join(", "), known.join(", ")));
    }
    Ok(wanted.into_iter().collect())
}

#[derive(Serialize, Deserialize, Clone)]
struct Client {
    #[serde(default)]
    hash: String,
    #[serde(default)]
    scopes: Vec<String>,
    #[serde(default)]
    created: f64,
}

/// `<data>/mcp_clients.json`.
pub struct McpClients {
    path: PathBuf,
    lock: Mutex<()>,
}

impl McpClients {
    pub fn new(data: &Path) -> Self {
        Self { path: data.join("mcp_clients.json"), lock: Mutex::new(()) }
    }

    fn read(&self) -> BTreeMap<String, Client> {
        std::fs::read_to_string(&self.path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
    }

    fn write(&self, clients: &BTreeMap<String, Client>) -> Result<(), String> {
        let text = serde_json::to_string_pretty(clients).map_err(|e| e.to_string())?;
        let tmp = self.path.with_extension("tmp");
        private_write(&tmp, &text).and_then(|()| std::fs::rename(&tmp, &self.path)).map_err(|e| e.to_string())
    }

    /// Create (or replace) a client; returns its token, which is not kept.
    pub fn add(&self, name: &str, scopes: &[String]) -> Result<String, String> {
        if !NAME.is_match(name) {
            return Err("name: letters, digits, . _ - (up to 40)".into());
        }
        let scopes = clean_scopes(scopes)?;
        if scopes.is_empty() {
            return Err("give at least one scope".into());
        }
        let token = format!("{PREFIX}{}", URL_SAFE_NO_PAD.encode(rand::random::<[u8; 32]>()));
        let _held = self.lock.lock().unwrap();
        let mut clients = self.read();
        clients.insert(name.into(), Client { hash: digest(&token), scopes, created: crate::events::now() });
        self.write(&clients)?;
        Ok(token)
    }

    pub fn remove(&self, name: &str) -> Result<bool, String> {
        let _held = self.lock.lock().unwrap();
        let mut clients = self.read();
        if clients.remove(name).is_none() {
            return Ok(false);
        }
        self.write(&clients).map(|()| true)
    }

    pub fn listing(&self) -> Vec<Value> {
        self.read()
            .into_iter()
            .map(|(name, c)| json!({"name": name, "scopes": c.scopes, "created": c.created}))
            .collect()
    }

    /// The client a token belongs to, and its scopes.
    pub fn identify(&self, token: &str) -> Option<(String, Vec<String>)> {
        let hash = digest(token);
        self.read().into_iter().find(|(_, c)| same(&c.hash, &hash)).map(|(name, c)| (name, c.scopes))
    }
}

/// Who one call comes from.
#[derive(Debug, Clone, PartialEq)]
pub struct Caller {
    /// The client's name; "local" for a call without a client token.
    pub name: String,
    pub scopes: BTreeSet<String>,
    /// How deep in a chain of agents the call is (0 = straight from the user).
    pub depth: u32,
}

impl Caller {
    /// From a presented token ("" for none): a client's own scopes, or the defaults.
    pub fn from_token(clients: &McpClients, token: &str, defaults: &[String], depth: u32) -> Result<Self, String> {
        let token = token.trim();
        if token.is_empty() {
            return Ok(Self { name: "local".into(), scopes: defaults.iter().cloned().collect(), depth });
        }
        let (name, scopes) = clients.identify(token).ok_or("unknown or revoked MCP token")?;
        Ok(Self { name, scopes: scopes.into_iter().collect(), depth })
    }

    /// Ok when this caller may use `tool`; the refusal otherwise.
    pub fn check(&self, tool: &str) -> Result<(), String> {
        let needed = scope_for(tool).ok_or_else(|| format!("unknown tool {tool}"))?;
        if !self.scopes.contains(needed) {
            return Err(format!("the MCP client '{}' has no '{needed}' scope", self.name));
        }
        if self.depth > 1 || (self.depth == 1 && NESTING_TOOLS.contains(&tool)) {
            return Err(format!(
                "{tool} refused: the caller was itself started by Jarvis (depth {}); an agent cannot ask Jarvis to start more agents",
                self.depth
            ));
        }
        Ok(())
    }
}

/// The depth a request names (`x-jarvis-depth`), else this process's own.
pub fn depth_of(header: Option<&str>) -> u32 {
    match header.map(str::trim) {
        Some(raw) if !raw.is_empty() => raw.parse().unwrap_or(1), // unreadable: count it as nested
        _ => crate::tools::exec::call_depth(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_client_has_its_own_token_and_scopes() {
        let dir = std::env::temp_dir().join(format!("jarvis-mcp-clients-{}", std::process::id()));
        let clients = McpClients::new(&dir);
        assert!(clients.add("bad name", &["notify".into()]).is_err());
        assert!(clients.add("x", &[]).unwrap_err().contains("at least one"));
        assert!(clients.add("x", &["root".into()]).unwrap_err().starts_with("unknown scope(s): root"));
        let token = clients.add("claude-code", &["notify".into(), " notify".into()]).unwrap();
        assert!(token.starts_with(PREFIX) && token.len() == PREFIX.len() + 43);
        assert!(!std::fs::read_to_string(dir.join("mcp_clients.json")).unwrap().contains(&token));
        assert_eq!(clients.identify(&token), Some(("claude-code".into(), vec!["notify".into()])));
        assert_eq!(clients.listing()[0]["scopes"], json!(["notify"]));

        let defaults = vec!["ask".to_string(), "notify".into()];
        let agent = Caller::from_token(&clients, &token, &defaults, 0).unwrap();
        assert!(agent.check("jarvis_notify").is_ok());
        assert_eq!(agent.check("jarvis_ask").unwrap_err(), "the MCP client 'claude-code' has no 'ask' scope");
        assert_eq!(Caller::from_token(&clients, "jmcp_wrong", &defaults, 0).unwrap_err(), "unknown or revoked MCP token");
        let local = Caller::from_token(&clients, "", &defaults, 0).unwrap();
        assert_eq!(local.name, "local");
        assert!(local.check("jarvis_ask").is_ok());
        let nested = Caller { depth: 1, ..local.clone() };
        assert!(nested.check("jarvis_ask").unwrap_err().contains("depth 1"));
        assert!(nested.check("jarvis_notify").is_ok());
        assert!(Caller { depth: 2, ..local }.check("jarvis_notify").is_err());
        assert_eq!(depth_of(Some("3")), 3);
        assert_eq!(depth_of(Some("x")), 1);

        assert!(clients.remove("claude-code").unwrap() && !clients.remove("claude-code").unwrap());
        assert!(clients.identify(&token).is_none());
        let _ = std::fs::remove_dir_all(dir);
    }
}
