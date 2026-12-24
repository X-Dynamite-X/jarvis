//! Settings, read from `jarvis.toml` (same layout as Jarvis's `jarvis.toml`).
//!
//! Search order: `$JARVIS_RS_CONFIG`, `./config/jarvis.toml`, `~/.config/jarvis-rs/jarvis.toml`,
//! then Jarvis's own file as a last resort. Secrets come from the environment or a `.env`
//! next to the config folder, never from the file. Unknown sections are kept in `raw` so
//! later phases can read them without breaking older configs.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{anyhow, Context, Result};
use serde::{Deserialize, Serialize};

pub const FALLBACK_PROMPT: &str = "You are Jarvis, a personal voice assistant running on the \
user's own Linux machine.\nYou are calm, precise and practical. Reply in the language the user \
just used (Arabic, English, or a natural mix). Keep spoken answers short unless asked for \
detail. Never claim to have done something you did not do. Before destructive actions, ask for \
confirmation unless permission mode is 'full'.";

fn expand(path: &str) -> PathBuf {
    if let Some(rest) = path.strip_prefix("~/") {
        if let Some(home) = dirs::home_dir() {
            return home.join(rest);
        }
    }
    PathBuf::from(path)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub name: String,
    pub language: String,
    pub data_dir: String,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            name: "Jarvis".into(),
            language: "auto".into(),
            data_dir: "~/.local/share/jarvis-rs".into(),
        }
    }
}

impl AppConfig {
    pub fn data_path(&self) -> PathBuf {
        expand(&self.data_dir)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ProviderConfig {
    #[serde(rename = "type")]
    pub kind: String,
    pub base_url: Option<String>,
    pub api_key_env: Option<String>,
    pub api_key: Option<String>,
    pub headers: BTreeMap<String, String>,
    pub timeout: f64,
    pub models: Vec<String>,
    pub default_model: String,
    pub prompt_cache: bool,
    pub think: Option<bool>,
    /// Which tools its models are sent when `[tools] profile` is auto: core (those the request
    /// asks for) or full. Empty: by the kind of provider.
    pub tools_profile: String,
    pub keep_alive: Option<String>,
    pub num_thread: Option<i64>,
    pub num_ctx: Option<i64>,
    /// `type = "cli"`: a custom command template (`{prompt}`, `{model}`, `{cwd}`, `{mode}`);
    /// empty means the built-in coding agents (claude, codex, opencode, agy).
    pub command: Vec<String>,
    /// The sub-model each coding agent uses when none is named, by agent.
    pub cli_models: BTreeMap<String, String>,
    pub cli_mode: String,
    /// The folder the agents work in (default: where Jarvis started).
    pub cwd: String,
}

impl Default for ProviderConfig {
    fn default() -> Self {
        Self {
            kind: "openai".into(),
            base_url: None,
            api_key_env: None,
            api_key: None,
            headers: BTreeMap::new(),
            timeout: 180.0,
            models: vec![],
            default_model: String::new(),
            prompt_cache: true,
            think: None,
            tools_profile: String::new(),
            keep_alive: None,
            num_thread: None,
            num_ctx: None,
            command: vec![],
            cli_models: BTreeMap::new(),
            cli_mode: String::new(),
            cwd: String::new(),
        }
    }
}

impl ProviderConfig {
    pub fn resolve_key(&self) -> Option<String> {
        if let Some(key) = self.api_key.as_ref().filter(|k| !k.is_empty()) {
            return Some(key.clone());
        }
        let name = self.api_key_env.as_ref()?;
        std::env::var(name).ok().filter(|v| !v.trim().is_empty())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ModelsConfig {
    pub default: String,
    pub voice_fast: String,
    pub voice_smart: String,
    pub council_worker: String,
    pub council_critic: String,
    pub council_judge: String,
    pub vision: String,
    /// Operates apps (`ui_goal`): a quick one, since it is asked at each look. Empty: `vision`,
    /// else the conversation's.
    pub control: String,
    pub summary: String,
    pub max_output_tokens: u32,
}

impl Default for ModelsConfig {
    fn default() -> Self {
        Self {
            default: "ollama/qwen3:8b".into(),
            voice_fast: "ollama/qwen3:8b".into(),
            voice_smart: "ollama/qwen2.5:32b".into(),
            council_worker: "ollama/qwen2.5-coder:7b".into(),
            council_critic: "ollama/qwen3:8b".into(),
            council_judge: "ollama/qwen3:8b".into(),
            vision: String::new(),
            control: String::new(),
            summary: String::new(),
            max_output_tokens: 800,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct PermissionsConfig {
    pub mode: String,
    pub confirm_timeout: f64,
}

impl Default for PermissionsConfig {
    fn default() -> Self {
        Self { mode: "balanced".into(), confirm_timeout: 90.0 }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ToolsConfig {
    pub enabled: bool,
    pub allow_shell: bool,
    pub max_steps: u32,
    pub profile: String,
    pub allowed_roots: Vec<String>,
    pub env_passthrough: Vec<String>,
    /// Search engines filter adult results (web_search, the browser's searches).
    pub safe_search: bool,
}

impl Default for ToolsConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            allow_shell: true,
            max_steps: 6,
            profile: "auto".into(),
            allowed_roots: vec![],
            env_passthrough: vec![],
            safe_search: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct MemoryConfig {
    pub enabled: bool,
    pub path: String,
    pub max_history: usize,
    pub restore_history: bool,
    pub save_turns: bool,
    pub auto_recall: bool,
    pub recall_limit: usize,
    /// Read quiet conversations in the background into the memory graph
    /// (`crate::memory::organize`).
    pub organize: bool,
    /// The model that reads them; empty = the conversation's model.
    pub organizer_model: String,
    /// How long nothing must have been said before a conversation is read.
    pub organize_quiet_minutes: u64,
}

impl Default for MemoryConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            path: String::new(),
            max_history: 20,
            restore_history: true,
            save_turns: true,
            auto_recall: true,
            recall_limit: 5,
            organize: true,
            organizer_model: String::new(),
            organize_quiet_minutes: 10,
        }
    }
}

/// Jarvis's memory as pages of an Obsidian vault (`crate::obsidian`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ObsidianConfig {
    /// The vault folder; empty = no vault.
    pub vault: String,
    /// The folder inside the vault Jarvis writes in; nothing outside it is touched.
    pub folder: String,
    /// Keep Jarvis's notes in `<folder>/Notes` of the vault.
    pub notes: bool,
    pub sync_seconds: u64,
}

impl Default for ObsidianConfig {
    fn default() -> Self {
        Self { vault: String::new(), folder: "Jarvis".into(), notes: true, sync_seconds: 60 }
    }
}

impl ObsidianConfig {
    /// Jarvis's folder in the vault, when there is a vault.
    pub fn root(&self) -> Option<PathBuf> {
        let folder = self.folder.trim().trim_matches('/');
        let folder = if folder.is_empty() || folder.split('/').any(|part| part == "..") { "Jarvis" } else { folder };
        (!self.vault.trim().is_empty()).then(|| expand(self.vault.trim()).join(folder))
    }
}

/// The picture studio (`crate::studio`). Which models there are and what each does is not
/// here but in the dashboard.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct StudioConfig {
    /// stable-diffusion.cpp's `sd-server`.
    pub engine: String,
    /// The folder of acestep.cpp's `ace-lm` and `ace-synth` (music).
    pub acestep: String,
    /// sa3.cpp's `sa3-generate` (sound effects).
    pub sa3: String,
    /// The folder of the model files.
    pub models_dir: String,
    /// The engine is stopped after this long without work.
    pub idle_minutes: u64,
    /// Put an Arabic description into English (with the conversation's model) first.
    pub translate: bool,
}

impl Default for StudioConfig {
    fn default() -> Self {
        Self {
            engine: "~/my-ai/studio/build/bin/sd-server".into(), models_dir: "~/my-ai/studio/models".into(),
            acestep: "~/my-ai/studio/acestep.cpp/build".into(), sa3: "~/my-ai/studio/sa3.cpp/build-vulkan/bin/sa3-generate".into(),
            idle_minutes: 10, translate: true,
        }
    }
}

impl StudioConfig {
    pub fn engine_path(&self) -> PathBuf {
        expand(self.engine.trim())
    }

    pub fn models_path(&self) -> PathBuf {
        expand(self.models_dir.trim())
    }

    pub fn sound_programs(&self) -> crate::studio::sound::run::Programs {
        crate::studio::sound::run::Programs { acestep: expand(self.acestep.trim()), sa3: expand(self.sa3.trim()) }
    }
}

/// The game studio (`crate::games`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct GamesConfig {
    /// Godot 4; the export templates are in `templates` beside it.
    pub engine: String,
    /// Where the games' projects are.
    pub folder: String,
    /// The model that writes the code (provider/model); empty = the conversation's.
    pub model: String,
}

impl Default for GamesConfig {
    fn default() -> Self {
        Self { engine: "~/my-ai/studio/godot/godot".into(), folder: "~/my-ai/studio/games".into(), model: String::new() }
    }
}

impl GamesConfig {
    pub fn engine_path(&self) -> PathBuf {
        expand(self.engine.trim())
    }

    pub fn folder_path(&self) -> PathBuf {
        expand(self.folder.trim())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ServerConfig {
    pub host: String,
    pub port: u16,
    pub allowed_hosts: Vec<String>,
    pub auth_token: String,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            host: "127.0.0.1".into(),
            port: 8766,
            allowed_hosts: vec!["127.0.0.1".into(), "localhost".into()],
            auth_token: String::new(),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct LoggingConfig {
    pub level: String,
}

/// Google Calendar: read only unless `write`, which asks for more at the next connect.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct CalendarConfig {
    pub enabled: bool,
    pub write: bool,
}

impl Default for CalendarConfig {
    fn default() -> Self {
        Self { enabled: true, write: false }
    }
}

/// The morning briefing, prepared at `time` and read out at the first activity after it.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct DigestConfig {
    pub enabled: bool,
    /// `HH:MM`, local time.
    pub time: String,
    /// For the weather; empty = no weather.
    pub city: String,
    pub language: String,
    /// Empty = the active model.
    pub model: String,
}

impl Default for DigestConfig {
    fn default() -> Self {
        Self { enabled: false, time: "07:30".into(), city: String::new(), language: "Arabic".into(), model: String::new() }
    }
}

/// Deep research. `engine`: auto | duckduckgo | searxng | brave | tavily; Brave and Tavily
/// read BRAVE_API_KEY / TAVILY_API_KEY from `.env`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ResearchConfig {
    pub engine: String,
    pub searxng_url: String,
    /// Empty = the active model.
    pub model: String,
}

impl Default for ResearchConfig {
    fn default() -> Self {
        Self { engine: "auto".into(), searxng_url: String::new(), model: String::new() }
    }
}

/// Hermes Agent as an isolated background worker (see `connectors::hermes`). Whether it
/// is on, and which models it uses, is chosen in the dashboard (`profile.json`); these are
/// the machine-level knobs.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct HermesConfig {
    /// Pinned by digest: upgrading is a deliberate change here.
    pub image: String,
    pub container: String,
    /// Published on 127.0.0.1 only.
    pub port: u16,
    pub start_timeout: f64,
    /// Another machine (`place = remote` in the dashboard): its own key, and more patience.
    pub ssh_key: String,
    pub remote_start_timeout: f64,
    pub run_timeout: f64,
    /// Refuse to download the image below this.
    pub min_free_gb: f64,
}

impl Default for HermesConfig {
    fn default() -> Self {
        Self {
            image: "nousresearch/hermes-agent@sha256:ef0650d523ee1b5ab32c779acabc446d9936869a9932591553688a62bcf0c42f".into(),
            container: "jarvis-hermes".into(),
            port: 8642,
            start_timeout: 120.0,
            ssh_key: "~/.ssh/jarvis_hermes".into(),
            remote_start_timeout: 300.0,
            run_timeout: 1800.0,
            min_free_gb: 8.0,
        }
    }
}

/// The coding-agent tools (claude_code_run, codex_run, opencode_run, antigravity_run).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ConnectorsConfig {
    pub enabled: bool,
    pub opencode_model: String,
    pub claude_model: String,
    pub agy_model: String,
    pub codex_model: String,
    pub claude_budget_usd: f64,
    /// Seconds one delegated task may run.
    pub timeout: f64,
}

impl Default for ConnectorsConfig {
    fn default() -> Self {
        Self {
            enabled: true, opencode_model: String::new(), claude_model: String::new(),
            agy_model: String::new(), codex_model: String::new(), claude_budget_usd: 0.75, timeout: 900.0,
        }
    }
}

/// The council: workers propose, critics attack, the judge decides. Empty seat lists fall
/// back to `models.council_*`. A seat is a model reference, `jarvis:<ref>` (a model that may
/// read files and run commands), a coding agent (`claude`, `codex:<model>`…) or `hermes`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct CouncilConfig {
    pub rounds: u32,
    pub max_tokens: u32,
    pub parallel: bool,
    pub workers: Vec<String>,
    pub critics: Vec<String>,
    pub judge: Option<String>,
    /// Seconds a `hermes` seat may spend on its web research.
    pub hermes_timeout: f64,
}

impl Default for CouncilConfig {
    fn default() -> Self {
        Self {
            rounds: 1, max_tokens: 1200, parallel: true,
            workers: vec![], critics: vec![], judge: None, hermes_timeout: 300.0,
        }
    }
}

/// Your own skills live in `<data>/skills`; folders listed here are read as well, read
/// only (text skills only), e.g. `~/.agents/skills`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SkillsConfig {
    pub external_dirs: Vec<String>,
}

/// Folders of your documents to index and search (`crate::knowledge`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct KnowledgeConfig {
    pub folders: Vec<String>,
    /// Ollama embedding model for search by meaning ("bge-m3" handles Arabic well);
    /// empty = words only.
    pub embedding_model: String,
    pub rescan_seconds: u64,
}

impl Default for KnowledgeConfig {
    fn default() -> Self {
        Self { folders: vec![], embedding_model: String::new(), rescan_seconds: 60 }
    }
}

/// The private Telegram bot (`crate::connectors::telegram`). The token and the owner ids
/// live in `.env` (TELEGRAM_BOT_TOKEN, TELEGRAM_ALLOWED_USERS), never here.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct TelegramConfig {
    /// Still needs both variables in `.env`.
    pub enabled: bool,
    /// Empty = the dashboard's active model.
    pub model: String,
    /// Sent to the phone unasked: reminder, monitor, schedule, schedule_stopped, digest, research, meeting, heat.
    pub notify: Vec<String>,
}

impl Default for TelegramConfig {
    fn default() -> Self {
        let notify = ["reminder", "monitor", "schedule", "schedule_stopped", "digest"];
        Self { enabled: true, model: String::new(), notify: notify.map(String::from).to_vec() }
    }
}

/// Phone calls through Twring (`crate::connectors::twring`). Pair the connector with
/// `scripts/twring_setup.sh`; its token stays in ~/.config/cord-connect, never here.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct TwringConfig {
    pub enabled: bool,
    /// Empty = the dashboard's active model.
    pub model: String,
    /// Empty = TWRING_CONNECTOR or ~/.local/share/jarvis/twring/twring-connect.mjs.
    pub connector: String,
    /// The connector agent id that rings; empty = the one running twring_turn.py.
    pub agent: String,
    /// Jarvis rings you for these on its own: reminder, monitor, schedule, schedule_stopped,
    /// digest, research, confirm (an approval waiting on you). [] = only when you ask.
    pub ring: Vec<String>,
    /// …and writes these in your Twring chat without ringing.
    pub message: Vec<String>,
}

impl Default for TwringConfig {
    fn default() -> Self {
        let words = |list: &[&str]| list.iter().map(|w| w.to_string()).collect();
        Self {
            enabled: true,
            model: String::new(),
            connector: String::new(),
            agent: String::new(),
            ring: words(&["reminder", "monitor", "schedule_stopped", "confirm"]),
            message: words(&["schedule", "digest", "research"]),
        }
    }
}

/// Spending caps for cloud models (`crate::budget`). 0 = no cap.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct BudgetConfig {
    pub daily_usd: f64,
    pub monthly_usd: f64,
    /// The share of a cap that brings the warning.
    pub warn_at: f64,
    /// Past a cap: "local" answers with models on this machine only; "ask" asks once a
    /// day (on screen) before spending more.
    pub over: String,
}

impl Default for BudgetConfig {
    fn default() -> Self {
        Self { daily_usd: 0.0, monthly_usd: 0.0, warn_at: 0.8, over: "local".into() }
    }
}

/// How Jarvis reaches an MCP server: a program it starts, or a URL.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum McpTransport {
    #[default]
    Stdio,
    Http,
    Sse,
}

impl McpTransport {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Stdio => "stdio",
            Self::Http => "http",
            Self::Sse => "sse",
        }
    }
}

/// How much to ask before each call to a server's tools.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum McpRisk {
    Read,
    #[default]
    Safe,
    Write,
    Danger,
}

impl McpRisk {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Safe => "safe",
            Self::Write => "write",
            Self::Danger => "danger",
        }
    }
}

/// One MCP server: `command` + `args` + `env` (stdio), or `url` + `headers`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct McpServerConfig {
    pub transport: McpTransport,
    pub command: String,
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
    pub url: String,
    pub headers: BTreeMap<String, String>,
    pub enabled: bool,
    pub risk: McpRisk,
    pub description: String,
}

impl Default for McpServerConfig {
    fn default() -> Self {
        Self {
            transport: McpTransport::Stdio, command: String::new(), args: vec![], env: BTreeMap::new(),
            url: String::new(), headers: BTreeMap::new(), enabled: true, risk: McpRisk::Safe,
            description: String::new(),
        }
    }
}

/// MCP servers Jarvis uses, and what a caller of Jarvis's own MCP server may do when it
/// carries no client token (see `jarvis mcp token`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct McpConfig {
    pub enabled: bool,
    pub servers: BTreeMap<String, McpServerConfig>,
    pub default_scopes: Vec<String>,
}

impl Default for McpConfig {
    fn default() -> Self {
        let scopes = ["notify", "memory:read", "memory:propose", "ask", "council", "models"];
        Self { enabled: true, servers: BTreeMap::new(), default_scopes: scopes.map(String::from).to_vec() }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub app: AppConfig,
    pub providers: BTreeMap<String, ProviderConfig>,
    pub models: ModelsConfig,
    pub permissions: PermissionsConfig,
    pub tools: ToolsConfig,
    pub memory: MemoryConfig,
    pub server: ServerConfig,
    pub logging: LoggingConfig,
    pub calendar: CalendarConfig,
    pub digest: DigestConfig,
    pub research: ResearchConfig,
    pub council: CouncilConfig,
    pub connectors: ConnectorsConfig,
    pub hermes: HermesConfig,
    pub skills: SkillsConfig,
    pub mcp: McpConfig,
    pub knowledge: KnowledgeConfig,
    pub obsidian: ObsidianConfig,
    pub studio: StudioConfig,
    pub games: GamesConfig,
    pub budget: BudgetConfig,
    pub telegram: TelegramConfig,
    pub twring: TwringConfig,
    pub system_prompt: String,
    pub security_prompt: String,
    #[serde(skip)]
    pub config_path: Option<PathBuf>,
    /// Every section as written, for the parts later phases read (voice, mcp, hermes…).
    #[serde(skip)]
    pub raw: toml::Table,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            app: AppConfig::default(),
            providers: BTreeMap::new(),
            models: ModelsConfig::default(),
            permissions: PermissionsConfig::default(),
            tools: ToolsConfig::default(),
            memory: MemoryConfig::default(),
            server: ServerConfig::default(),
            logging: LoggingConfig::default(),
            calendar: CalendarConfig::default(),
            digest: DigestConfig::default(),
            research: ResearchConfig::default(),
            council: CouncilConfig::default(),
            connectors: ConnectorsConfig::default(),
            hermes: HermesConfig::default(),
            skills: SkillsConfig::default(),
            mcp: McpConfig::default(),
            knowledge: KnowledgeConfig::default(),
            obsidian: ObsidianConfig::default(),
            studio: StudioConfig::default(),
            games: GamesConfig::default(),
            budget: BudgetConfig::default(),
            telegram: TelegramConfig::default(),
            twring: TwringConfig::default(),
            system_prompt: FALLBACK_PROMPT.into(),
            security_prompt: String::new(),
            config_path: None,
            raw: toml::Table::new(),
        }
    }
}

impl Settings {
    /// `provider/model` → (its provider settings, the model part).
    pub fn provider_for_ref(&self, reference: &str) -> Result<(&ProviderConfig, String)> {
        let (name, model) = reference
            .split_once('/')
            .filter(|(p, m)| !p.is_empty() && !m.is_empty())
            .ok_or_else(|| anyhow!("invalid model reference: {reference:?}"))?;
        let cfg = self.providers.get(name).ok_or_else(|| {
            let known: Vec<_> = self.providers.keys().cloned().collect();
            anyhow!("unknown provider {name:?} (configured: {})", known.join(", "))
        })?;
        Ok((cfg, model.to_string()))
    }

    pub fn memory_path(&self) -> PathBuf {
        if self.memory.path.is_empty() {
            self.app.data_path().join("memory.db")
        } else {
            expand(&self.memory.path)
        }
    }

    /// Where Jarvis's notes live: the vault's Notes folder when `[obsidian] notes` is on,
    /// else `<data>/workspace/notes`.
    pub fn notes_path(&self, data: &Path) -> PathBuf {
        match self.obsidian.root().filter(|_| self.obsidian.notes) {
            Some(root) => root.join(crate::obsidian::NOTES),
            None => data.join("workspace").join("notes"),
        }
    }

    /// Parse a TOML document (no files touched): used by `load` and by tests.
    pub fn from_toml(text: &str) -> Result<Self> {
        let raw: toml::Table = toml::from_str(text).context("jarvis.toml is not valid TOML")?;
        let mut settings: Settings = toml::Value::Table(raw.clone())
            .try_into()
            .context("jarvis.toml has a wrong value")?;
        if settings.system_prompt.trim().is_empty() {
            settings.system_prompt = FALLBACK_PROMPT.into();
        }
        settings.raw = raw;
        for reference in [&settings.models.default, &settings.models.voice_fast] {
            if !reference.contains('/') {
                return Err(anyhow!("model reference {reference:?} must look like 'provider/model'"));
            }
        }
        Ok(settings)
    }
}

/// The default config the `.deb` package installs; used when no other is found.
pub const PACKAGED_CONFIG: &str = "/usr/share/jarvis-rs/config/jarvis.toml";

pub fn candidates(explicit: Option<&Path>) -> Vec<PathBuf> {
    if let Some(path) = explicit {
        return vec![path.to_path_buf()];
    }
    let mut out = vec![];
    if let Ok(path) = std::env::var("JARVIS_RS_CONFIG") {
        out.push(expand(&path));
    }
    if let Ok(cwd) = std::env::current_dir() {
        out.push(cwd.join("config").join("jarvis.toml"));
    }
    if let Ok(exe) = std::env::current_exe() {
        // Installed next to the program (…/jarvis/config/jarvis.toml).
        for parent in exe.ancestors().skip(1).take(4) {
            out.push(parent.join("config").join("jarvis.toml"));
        }
    }
    out.push(expand("~/.config/jarvis-rs/jarvis.toml"));
    out.push(PathBuf::from(PACKAGED_CONFIG));
    out
}

/// Load `.env` entries from `path`, respecting already non-empty process env vars
/// while allowing a later non-empty entry in `.env` to override an earlier empty one.
fn load_dotenv_file(path: &Path) {
    let Ok(iter) = dotenvy::from_path_iter(path) else {
        return;
    };
    for (key, val) in iter.flatten() {
        let existing_non_empty = std::env::var(&key)
            .ok()
            .is_some_and(|v| !v.trim().is_empty());
        if existing_non_empty {
            continue;
        }
        if !val.trim().is_empty() || std::env::var_os(&key).is_none() {
            std::env::set_var(&key, &val);
        }
    }
}

/// Load the first config found, with its prompts and the `.env` beside it.
pub fn load(explicit: Option<&Path>) -> Result<Settings> {
    let tried = candidates(explicit);
    let path = tried.iter().find(|p| p.is_file()).cloned().ok_or_else(|| {
        let list: Vec<String> = tried.iter().map(|p| format!("  - {}", p.display())).collect();
        anyhow!("no jarvis.toml found. Tried:\n{}", list.join("\n"))
    })?;
    let folder = path.parent().unwrap_or(Path::new(".")).to_path_buf();
    for env in [folder.join("..").join(".env"), PathBuf::from(".env")] {
        if env.is_file() {
            load_dotenv_file(&env);
        }
    }
    let text = std::fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
    let mut settings = Settings::from_toml(&text)?;
    let prompts = folder.join("prompts");
    for name in ["jarvis.md"] {
        if let Ok(prompt) = std::fs::read_to_string(prompts.join(name)) {
            if !settings.raw.contains_key("system_prompt") {
                settings.system_prompt = prompt;
            }
            break;
        }
    }
    if let Ok(security) = std::fs::read_to_string(prompts.join("security.md")) {
        settings.security_prompt = security;
    }
    settings.config_path = Some(path);
    Ok(settings)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_jarvis_style_toml() {
        let s = Settings::from_toml(
            r#"
            [app]
            data_dir = "/tmp/x"
            [providers.ollama]
            type = "ollama"
            base_url = "http://localhost:11434"
            [models]
            default = "ollama/qwen3:8b"
            [voice]
            wake_word = "hey_jarvis"
            "#,
        )
        .unwrap();
        assert_eq!(s.app.data_path(), PathBuf::from("/tmp/x"));
        let (cfg, model) = s.provider_for_ref("ollama/qwen3:8b").unwrap();
        assert_eq!(cfg.kind, "ollama");
        assert_eq!(model, "qwen3:8b");
        assert!(s.raw.contains_key("voice"));
        assert!(s.provider_for_ref("nope/x").is_err());
        assert!(Settings::from_toml("[models]\ndefault = \"bad\"").is_err());
    }

    #[test]
    fn dotenv_empty_then_set_overrides_empty_entry() {
        let key = "JARVIS_TEST_DOTENV_EMPTY_THEN_SET";
        std::env::remove_var(key);
        let file = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(file.path(), format!("{key}=\n{key}=sk-or-test-123\n")).unwrap();
        load_dotenv_file(file.path());
        assert_eq!(std::env::var(key).as_deref(), Ok("sk-or-test-123"));
        std::env::remove_var(key);
    }

    #[test]
    fn dotenv_set_then_empty_keeps_non_empty_entry() {
        let key = "JARVIS_TEST_DOTENV_SET_THEN_EMPTY";
        std::env::remove_var(key);
        let file = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(file.path(), format!("{key}=sk-or-keep\n{key}=\n")).unwrap();
        load_dotenv_file(file.path());
        assert_eq!(std::env::var(key).as_deref(), Ok("sk-or-keep"));
        std::env::remove_var(key);
    }

    #[test]
    fn dotenv_existing_non_empty_env_not_overridden() {
        let key = "JARVIS_TEST_DOTENV_EXISTING_NON_EMPTY";
        std::env::set_var(key, "from-process");
        let file = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(file.path(), format!("{key}=\n{key}=from-file\n")).unwrap();
        load_dotenv_file(file.path());
        assert_eq!(std::env::var(key).as_deref(), Ok("from-process"));
        std::env::remove_var(key);
    }

    #[test]
    fn dotenv_existing_empty_env_is_populated_by_non_empty_entry() {
        let key = "JARVIS_TEST_DOTENV_EXISTING_EMPTY";
        std::env::set_var(key, "");
        let file = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(file.path(), format!("{key}=from-file\n")).unwrap();
        load_dotenv_file(file.path());
        assert_eq!(std::env::var(key).as_deref(), Ok("from-file"));
        std::env::remove_var(key);
    }
}
