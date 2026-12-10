//! The MCP servers Jarvis uses (jarvis.toml, then the dashboard's `mcp.json`): connected
//! together at start, their tools added as `mcp__<server>__<tool>`, and connected again
//! when the list changes.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

use super::link::Session;
use super::user::{expand, from_preset, parse_paste, McpUserStore, Servers, PRESETS};
use crate::config::{McpConfig, McpRisk, McpServerConfig};
use crate::events::EventBus;
use crate::permissions::Risk;
use crate::providers::ToolSpec;
use crate::skills::call::real_env;
use crate::tools::{arg_str, Later, Registry, Tool};

pub const TAG: &str = "mcp";
const CALL_TIMEOUT: Duration = Duration::from_secs(120);
const START_TIMEOUT: Duration = Duration::from_secs(25);

/// `mcp__<server>__<tool>`, at most 64 characters (a longer one ends in a short hash).
pub fn tool_name(server: &str, tool: &str) -> String {
    let safe = |text: &str| text.chars().map(|c| if c.is_alphanumeric() || c == '_' { c } else { '_' }).collect::<String>();
    let raw = format!("mcp__{}__{}", safe(server), safe(tool));
    if raw.chars().count() <= 64 {
        return raw;
    }
    let digest = Sha256::digest(raw.as_bytes());
    let short: String = digest.iter().take(4).map(|b| format!("{b:02x}")).collect();
    format!("{}_{short}", raw.chars().take(55).collect::<String>())
}

fn risk_of(risk: McpRisk) -> Risk {
    match risk {
        McpRisk::Read => Risk::Read,
        McpRisk::Safe => Risk::Safe,
        McpRisk::Write => Risk::Write,
        McpRisk::Danger => Risk::Dangerous,
    }
}

/// One server's tool as a Jarvis tool. What it answers comes from outside: untrusted.
fn wrap(server: &str, risk: McpRisk, session: Arc<Session>, spec: ToolSpec) -> Tool {
    let description = format!("[MCP:{server}] {}", if spec.description.is_empty() { &spec.name } else { &spec.description });
    let called = spec.name.clone();
    let shown = format!("{server}/{}", spec.name);
    Tool::new(&tool_name(server, &spec.name), &description, spec.parameters, risk_of(risk), move |args| {
        let (session, name) = (session.clone(), called.clone());
        async move {
            match tokio::time::timeout(CALL_TIMEOUT, session.call_tool(&name, args)).await {
                Ok(answer) => answer,
                Err(_) => Err(format!("MCP call '{name}' timed out after {}s", CALL_TIMEOUT.as_secs())),
            }
        }
    })
    .with_summary(move |args| {
        let rendered = args.to_string();
        let rendered = if rendered.chars().count() > 160 {
            format!("{}…", rendered.chars().take(157).collect::<String>())
        } else {
            rendered
        };
        format!("{shown} {rendered}")
    })
    .tags(&[TAG])
    .untrusted()
    .timeout(Some(CALL_TIMEOUT + Duration::from_secs(5)))
}

/// How one server's connection went.
#[derive(Default)]
struct Link {
    session: Option<Arc<Session>>,
    tools: Vec<String>,
    error: Option<String>,
}

pub struct McpManager {
    settings: McpConfig,
    pub user: McpUserStore,
    bus: Option<EventBus>,
    registry: Later,
    links: Mutex<BTreeMap<String, Link>>,
    /// One start or reload at a time.
    turn: tokio::sync::Mutex<()>,
}

impl McpManager {
    pub fn new(settings: &McpConfig, data: &Path, registry: &Registry) -> Arc<Self> {
        Arc::new(Self {
            settings: settings.clone(),
            user: McpUserStore::new(data),
            bus: registry.bus.clone(),
            registry: registry.later(),
            links: Mutex::default(),
            turn: tokio::sync::Mutex::new(()),
        })
    }

    pub fn enabled(&self) -> bool {
        self.settings.enabled
    }

    /// Names set in jarvis.toml: the dashboard cannot add or change those.
    pub fn reserved(&self) -> Vec<String> {
        self.settings.servers.keys().cloned().collect()
    }

    /// Servers from the dashboard, then jarvis.toml (which wins a shared name).
    pub fn servers(&self) -> Servers {
        let mut all = self.user.load();
        all.extend(self.settings.servers.clone());
        all
    }

    fn source(&self, name: &str) -> &'static str {
        if self.settings.servers.contains_key(name) { "config" } else { "dashboard" }
    }

    pub fn status(&self) -> Vec<Value> {
        let links = self.links.lock().unwrap();
        self.servers()
            .into_iter()
            .map(|(name, config)| {
                let link = links.get(&name);
                json!({
                    "name": name,
                    "source": self.source(&name),
                    "description": config.description,
                    "args": config.args,
                    "enabled": config.enabled,
                    "transport": config.transport.as_str(),
                    "command": config.command,
                    "url": config.url,
                    "risk": config.risk.as_str(),
                    "connected": link.is_some_and(|l| l.session.is_some()),
                    "error": link.and_then(|l| l.error.clone()),
                    "tools": link.map(|l| l.tools.clone()).unwrap_or_default(),
                })
            })
            .collect()
    }

    /// Connect one server and read its tools, in time or not at all.
    async fn open(config: McpServerConfig) -> Result<(Session, Vec<ToolSpec>), String> {
        let opening = async {
            let session = Session::connect(&config).await?;
            let tools = session.list_tools().await?;
            Ok((session, tools))
        };
        tokio::time::timeout(START_TIMEOUT, opening)
            .await
            .unwrap_or_else(|_| Err(format!("did not start in {}s", START_TIMEOUT.as_secs())))
    }

    /// (Re)connect every enabled server and put their tools in place of the old ones.
    /// Returns how many tools there are now.
    pub async fn reload(&self) -> usize {
        let _turn = self.turn.lock().await;
        self.close_all().await;
        let servers: Vec<(String, McpServerConfig)> = if self.settings.enabled {
            self.servers().into_iter().filter(|(_, c)| c.enabled).collect()
        } else {
            vec![]
        };
        let opened = futures::future::join_all(servers.into_iter().map(|(name, config)| async move {
            let result = match expand(&config, &real_env) {
                Ok(filled) => Self::open(filled).await,
                Err(e) => Err(e), // a key missing from .env: say which, start the rest
            };
            (name, config.risk, result)
        }))
        .await;

        let mut tools = vec![];
        let mut links = BTreeMap::new();
        for (name, risk, result) in opened {
            let link = match result {
                Ok((session, specs)) => {
                    let session = Arc::new(session);
                    let names = specs.iter().map(|s| s.name.clone()).collect();
                    tools.extend(specs.into_iter().map(|spec| wrap(&name, risk, session.clone(), spec)));
                    Link { session: Some(session), tools: names, error: None }
                }
                Err(error) => {
                    tracing::warn!("MCP server {name} failed: {error}");
                    self.publish("error", format!("MCP {name}: {error}"));
                    Link { error: Some(error), ..Link::default() }
                }
            };
            links.insert(name, link);
        }
        let connected = links.values().filter(|l| l.session.is_some()).count();
        *self.links.lock().unwrap() = links;
        let count = tools.len();
        if let Some(registry) = self.registry.get() {
            for name in registry.replace_added(TAG, tools) {
                tracing::warn!("MCP tool {name} not added: another tool already has this name");
            }
        }
        if count > 0 {
            self.publish("log", format!("connected {connected} MCP server(s), {count} tools"));
        }
        count
    }

    async fn close_all(&self) {
        let sessions: Vec<Arc<Session>> =
            std::mem::take(&mut *self.links.lock().unwrap()).into_values().filter_map(|l| l.session).collect();
        futures::future::join_all(sessions.iter().map(|s| s.close())).await;
    }

    /// Before the program ends.
    pub async fn stop(&self) {
        let _turn = self.turn.lock().await;
        self.close_all().await;
        if let Some(registry) = self.registry.get() {
            registry.replace_added(TAG, vec![]);
        }
    }

    fn publish(&self, kind: &str, message: String) {
        if let Some(bus) = &self.bus {
            bus.publish(kind, json!({"message": message}));
        }
    }

    /// What `add_mcp_server` and the dashboard add: a preset with its values, or pasted JSON.
    pub fn add(&self, name: &str, preset: &str, values: &Map<String, Value>, server: &str) -> Result<Servers, String> {
        let servers = if preset.is_empty() {
            parse_paste(server, name)?
        } else {
            let (name, config) = from_preset(preset, values, name)?;
            Servers::from([(name, config)])
        };
        self.user.put(servers.clone(), &self.reserved())?;
        Ok(servers)
    }
}

/// `add_mcp_server`: Jarvis adds a server you asked for — always approved on screen.
pub fn register(manager: &Arc<McpManager>, registry: &mut Registry) {
    let presets: Vec<&str> = PRESETS.iter().filter_map(|p| p["id"].as_str()).collect();
    let description = format!(
        "Connect a new MCP server when the user asks. Either preset ({}; values e.g. {{'path': '/home/me/docs'}}) \
         or server: the JSON entry from the server's README ({{command, args, env}} or {{url, headers}}). \
         Keys go in .env as ${{VAR}}, never in the arguments.",
        presets.join(", ")
    );
    let params = json!({
        "type": "object",
        "properties": {
            "name": {"type": "string"},
            "preset": {"type": "string"},
            "values": {"type": "object"},
            "server": {"type": "object"},
        },
    });
    let manager = manager.clone();
    let tool = Tool::new("add_mcp_server", &description, params, Risk::Dangerous, move |args: Value| {
        let manager = manager.clone();
        async move {
            let values = args["values"].as_object().cloned().unwrap_or_default();
            let server = match &args["server"] {
                Value::String(text) => text.clone(),
                Value::Null => "{}".into(),
                other => other.to_string(),
            };
            let added = manager.add(arg_str(&args, "name").trim(), &arg_str(&args, "preset"), &values, &server)?;
            let count = manager.reload().await;
            let names: Vec<&str> = added.keys().map(String::as_str).collect();
            Ok(format!("added MCP server {}; {count} MCP tools now available", names.join(", ")))
        }
    })
    .with_summary(|args| {
        let preset = arg_str(args, "preset");
        let what = if preset.is_empty() { args["server"].to_string() } else { preset };
        format!("add MCP server {}: {what}", arg_str(args, "name")).chars().take(500).collect()
    })
    .tags(&["skills_admin"])
    .timeout(Some(START_TIMEOUT + Duration::from_secs(10))); // it starts a program or reaches a new service
    registry.add(tool);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::permissions::PermissionManager;

    #[test]
    fn tool_names_fit() {
        assert_eq!(tool_name("my-server", "read.file"), "mcp__my_server__read_file");
        let long = tool_name("server", &"t".repeat(80));
        assert_eq!(long.chars().count(), 64);
        assert!(long.starts_with("mcp__server__ttt"));
        assert_ne!(long, tool_name("server", &"t".repeat(81)));
    }

    #[tokio::test]
    async fn servers_come_and_go_as_tools() {
        let dir = std::env::temp_dir().join(format!("jarvis-mcp-manager-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut settings = McpConfig::default();
        let script = "read -r l; echo '{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"protocolVersion\":\"2025-06-18\",\"capabilities\":{}}}'; \
                      read -r l; read -r l; echo '{\"jsonrpc\":\"2.0\",\"id\":2,\"result\":{\"tools\":[{\"name\":\"now\",\"inputSchema\":{\"type\":\"object\"}}]}}'; \
                      while read -r l; do :; done";
        let clock = McpServerConfig { command: "sh".into(), args: vec!["-c".into(), script.into()], risk: McpRisk::Read, ..Default::default() };
        settings.servers.insert("clock".into(), clock);
        let registry = Registry::new(PermissionManager::new("full", None, 5.0).unwrap(), None);
        let manager = McpManager::new(&settings, &dir, &registry);
        let registry = registry.share();

        manager.add("broken", "", &Map::new(), r#"{"url": "https://${NOT_SET_ANYWHERE_X}/mcp"}"#).unwrap();
        assert!(manager.add("clock", "", &Map::new(), r#"{"command": "x"}"#).unwrap_err().contains("jarvis.toml"));
        assert_eq!(manager.reload().await, 1);
        let tool = registry.tool("mcp__clock__now").expect("the server's tool is added");
        assert!(tool.description.starts_with("[MCP:clock] now") && tool.untrusted_output && tool.tags == [TAG]);
        let status = manager.status();
        let by_name = |n: &str| status.iter().find(|s| s["name"] == n).unwrap().clone();
        assert_eq!(by_name("clock")["connected"], true);
        assert_eq!(by_name("clock")["source"], "config");
        assert_eq!(by_name("broken")["error"], "NOT_SET_ANYWHERE_X is not set in .env");
        assert_eq!(by_name("broken")["source"], "dashboard");

        manager.stop().await;
        assert!(registry.tool("mcp__clock__now").is_none());
        let _ = std::fs::remove_dir_all(dir);
    }
}
