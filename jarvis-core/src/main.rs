//! `jarvis` — the command line: serve the dashboard, chat in the terminal, import Jarvis.

use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::sync::Arc;

use anyhow::Result;
use clap::{Parser, Subcommand};
use jarvis::{config, import, runtime::Runtime, server};

mod cli_assistant;
mod cli_hermes;
mod cli_popup;
mod cli_voice;

#[derive(Parser)]
#[command(name = "jarvis", version, about = "Jarvis — the Rust desktop version")]
struct Cli {
    /// Path to jarvis.toml (default: search the usual places)
    #[arg(long, global = true)]
    config: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Serve the dashboard and API (open the printed address in a browser)
    Serve {
        #[arg(long)]
        host: Option<String>,
        #[arg(long)]
        port: Option<u16>,
    },
    /// Chat in the terminal (one question with --once)
    Chat {
        #[arg(long)]
        once: Option<String>,
        #[arg(long, short)]
        model: Option<String>,
    },
    /// Copy memory, profile and skills from Jarvis (~/.local/share/jarvis) once
    Import {
        /// Jarvis's data folder
        #[arg(long, default_value = "~/.local/share/jarvis")]
        from: String,
        /// Replace what Jarvis already has
        #[arg(long)]
        force: bool,
    },
    /// List the tools and their risks
    Tools,
    /// Talk to Jarvis: say "hey jarvis" (or --no-wake to listen at once); Ctrl+C stops
    Voice {
        #[arg(long)]
        no_wake: bool,
    },
    /// Download the local speech-to-text model (Whisper large-v3-turbo q8_0, about 870 MB)
    VoiceSetup,
    /// Say a sentence with the current voice (checks the speech engines)
    Say { text: String },
    /// Run Jarvis itself as an MCP server on stdin/stdout (for Claude Code, OpenCode, Antigravity)
    McpServer,
    /// MCP client and server utilities
    #[command(subcommand)]
    Mcp(Mcp),
    /// Index folders of your documents so Jarvis can search them
    #[command(subcommand)]
    Index(Index),
    /// Back up the memory, profile, notes and history (never the keys), or restore one
    Backup {
        /// create | list | restore
        #[arg(default_value = "list")]
        action: String,
        /// The backup to restore (from `jarvis backup list`)
        #[arg(default_value = "")]
        name: String,
        /// Protect the archive with a password
        #[arg(long)]
        encrypt: bool,
        /// Restore even while Jarvis is running
        #[arg(long)]
        force: bool,
    },
    /// Tokens, cost and speed of model calls (cost needs <data>/prices.json)
    Usage {
        /// day | week | month
        #[arg(long, short, default_value = "day")]
        period: String,
    },
    /// Check models on your kind of requests (tool choice, facts, Arabic); nothing runs
    Eval {
        /// Comma-separated provider/model refs
        #[arg(long, short)]
        models: String,
        /// Only one kind: tool | contains | arabic
        #[arg(long, default_value = "")]
        kind: String,
        /// The first N tasks only (a quick check)
        #[arg(long, default_value_t = 0)]
        limit: usize,
        /// N tasks of each kind (mixed, quicker)
        #[arg(long, default_value_t = 0)]
        per_kind: usize,
        /// Continue the last stopped run (errors are asked again)
        #[arg(long)]
        resume: bool,
        /// Seconds per answer
        #[arg(long, default_value_t = 180.0)]
        timeout: f64,
    },
    /// What Jarvis ran on this machine and who allowed it
    Audit {
        /// list | verify
        #[arg(default_value = "list")]
        action: String,
        #[arg(long, default_value = "")]
        tool: String,
        #[arg(long, short, default_value = "")]
        query: String,
        /// allowed | denied | blocked
        #[arg(long, default_value = "")]
        decision: String,
        #[arg(long, short = 'n', default_value_t = 40)]
        limit: i64,
    },
    /// Check the setup: config, data, memory, server, Telegram, Twring, speech, providers
    Doctor,
    /// Show Jarvis's log (secrets are masked when written)
    Logs {
        /// Keep printing new lines
        #[arg(long, short)]
        follow: bool,
        #[arg(long, short = 'n', default_value_t = 60)]
        lines: usize,
    },
    /// Start Jarvis at login (a systemd --user unit running `jarvis serve`)
    InstallService {
        /// Overwrite an existing unit file
        #[arg(long)]
        force: bool,
        /// Also reload systemd and start the service now
        #[arg(long)]
        enable: bool,
    },
    /// Keys for your phone or tablet (one each, removable)
    #[command(subcommand)]
    Device(Device),
    /// Long-term memory: list, search, add, forget, clear
    #[command(subcommand)]
    Memory(Memory),
    /// The optional Hermes agent worker
    #[command(subcommand)]
    Hermes(cli_hermes::Hermes),
    /// The models every configured provider offers
    Models,
    /// The configuration in use
    Config {
        /// Also print the whole system prompt
        #[arg(long)]
        prompt: bool,
    },
    /// A debate: workers propose, critics review, a judge decides
    Council(cli_assistant::CouncilArgs),
    /// The small silent-ask window of a running Jarvis
    Popup {
        /// Bind a free keyboard shortcut to it (XFCE)
        #[arg(long)]
        install_hotkey: bool,
        /// The shortcut to bind, e.g. '<Super>space'
        #[arg(long, default_value = "")]
        keys: String,
        #[arg(long)]
        remove_hotkey: bool,
    },
    /// The word under the mouse, explained in a card beside it
    Word {
        /// Bind a free keyboard shortcut to it (XFCE)
        #[arg(long)]
        install_hotkey: bool,
        /// The shortcut to bind, e.g. '<Super>w'
        #[arg(long, default_value = "")]
        keys: String,
        #[arg(long)]
        remove_hotkey: bool,
    },
    /// Hand gestures from the webcam: on, off, or flip it (no argument)
    Gestures {
        /// on | off | status; nothing flips it
        state: Option<String>,
        /// Bind a free keyboard shortcut that flips it (XFCE)
        #[arg(long)]
        install_hotkey: bool,
        /// The shortcut to bind, e.g. '<Super>g'
        #[arg(long, default_value = "")]
        keys: String,
        #[arg(long)]
        remove_hotkey: bool,
    },
    /// Push-to-talk: one spoken question, answered aloud
    Ptt {
        #[arg(long, short)]
        model: Option<String>,
        /// Only on a running Jarvis
        #[arg(long, short)]
        remote: bool,
    },
    /// Your name and gender, and the assistant's dialect, voice and personality
    Setup,
    /// Jarvis's voices and their ElevenLabs mapping, or ElevenLabs voices to map
    Voices {
        /// Your ElevenLabs voices
        #[arg(long)]
        elevenlabs: bool,
        /// Search the ElevenLabs voice library
        #[arg(long)]
        search: bool,
        /// Library filter: language code
        #[arg(long = "lang", default_value = "ar")]
        language: String,
        /// Library filter: female | male
        #[arg(long, default_value = "female")]
        gender: String,
        /// Library filter, e.g. levantine, egyptian
        #[arg(long, default_value = "")]
        accent: String,
    },
    /// Hear a sample with another dialect, voice or engine (the saved choice stays)
    TtsTest {
        #[arg(long)]
        dialect: Option<String>,
        /// e.g. egyptian.f2
        #[arg(long)]
        voice: Option<String>,
        /// gemini_live | gemini | elevenlabs | edge | piper
        #[arg(long)]
        engine: Option<String>,
        #[arg(long)]
        text: Option<String>,
    },
    /// Record five sentences so Jarvis knows your voice (others get only time and weather)
    VoiceEnroll {
        /// Length of each sentence
        #[arg(long, default_value_t = 5.0)]
        seconds: f64,
    },
    /// Say something and see whether Jarvis takes it for your voice
    VoiceVerify {
        #[arg(long, default_value_t = 4.0)]
        seconds: f64,
        /// Delete the voiceprint
        #[arg(long)]
        forget: bool,
    },
}

#[derive(Subcommand)]
enum Memory {
    /// Saved facts, newest first
    List {
        #[arg(long, short = 'n', default_value_t = 30)]
        limit: usize,
    },
    /// Search long-term memory
    Search {
        query: String,
        #[arg(long, short = 'n', default_value_t = 10)]
        limit: usize,
    },
    /// Save a fact
    Add {
        text: String,
        /// Comma-separated tags
        #[arg(long, short, default_value = "")]
        tags: String,
    },
    /// Delete one fact by its id
    Forget { id: i64 },
    /// Read waiting conversations into the memory graph now, with the organizer model
    Organize {
        /// How many conversations at most
        #[arg(long, short = 'n', default_value_t = 20)]
        limit: usize,
    },
    /// What memory holds around a subject, as a turn would get it
    Explore { query: String },
    /// Write memory to the Obsidian vault now, reading your edits back first
    Vault,
    /// Delete every saved fact (conversations are kept)
    Clear {
        /// Do not ask first
        #[arg(long, short)]
        yes: bool,
    },
}

#[derive(Subcommand)]
enum Device {
    /// Make a key for one device; it is shown once
    Add {
        /// e.g. phone
        name: String,
    },
    /// Devices with a key
    List,
    /// Cut one device off at once
    Remove { name: String },
}

#[derive(Subcommand)]
enum Index {
    /// Add a folder and index it now
    Add { folder: String },
    /// Stop indexing a folder (its passages leave the index)
    Remove { folder: String },
    /// Folders, files and passages in the index
    Status,
    /// Read every file again (after changing the embedding model)
    Rebuild,
    /// Which embedding model finds the right passage in your own files (top 5)
    Eval {
        /// JSONL: {"q": "...", "file": "part of the path"}
        questions: PathBuf,
        #[arg(long, short, default_value = "bge-m3,nomic-embed-text")]
        models: String,
    },
}

#[derive(Subcommand)]
enum Mcp {
    /// Print ready-to-paste MCP settings for Antigravity, Claude Code and OpenCode
    Snippet,
    /// Connect the configured MCP servers and list their tools
    Status,
    /// Give each agent that calls Jarvis over MCP its own token and scopes
    Token {
        #[command(subcommand)]
        action: TokenAction,
    },
}

#[derive(Subcommand)]
enum TokenAction {
    /// A new client: its token is shown once
    Add {
        /// A name for the client, e.g. claude-code
        name: String,
        /// Comma list: notify,memory:read,memory:propose,ask,council,models
        #[arg(long, default_value = "notify")]
        scopes: String,
    },
    /// The clients and their scopes
    List,
    /// Revoke a client's token
    Remove { name: String },
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    let settings = config::load(cli.config.as_deref())?;
    jarvis::logs::init(Some(&settings.app.data_path()));
    match cli.command {
        Command::Import { from, force } => {
            let source = jarvis::tools::paths::expand(&from);
            println!("{}", import::from_jarvis(&source, &settings.app.data_path(), force)?);
        }
        Command::Serve { host, port } => {
            let host = host.unwrap_or_else(|| settings.server.host.clone());
            let port = port.unwrap_or(settings.server.port);
            if let Some(other) = server::running(&settings.app.data_path()) {
                eprintln!("Jarvis already runs (pid {}) at {} — stop it first", other.pid, other.url);
                std::process::exit(jarvis::service::ALREADY_RUNNING);
            }
            let runtime = Runtime::new(settings).await?;
            let (addr, token, task) = server::serve(runtime.clone(), &host, port, None).await?;
            println!("Jarvis dashboard → http://{addr}/?token={token}");
            let mut ended = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
            tokio::select! {
                served = task => served?,
                _ = tokio::signal::ctrl_c() => runtime.close().await,
                _ = ended.recv() => runtime.close().await,
            }
        }
        Command::Chat { once, model } => {
            let runtime = Runtime::new(settings).await?;
            runtime.start_services();
            if let Some(model) = model {
                runtime.assistant.set_model(&model).await.map_err(|e| anyhow::anyhow!(e.message))?;
            }
            terminal_confirm(&runtime);
            let print = |delta: &str| {
                print!("{delta}");
                let _ = std::io::stdout().flush();
            };
            if let Some(question) = once {
                runtime.assistant.ask_with(&question, Some(&print)).await.map_err(|e| anyhow::anyhow!(e.message))?;
                println!();
                return Ok(());
            }
            println!(
                "Jarvis — model {} · {} tools · permissions {} (Ctrl+D to quit)",
                runtime.assistant.model().await,
                runtime.tools.len(),
                runtime.tools.permissions.mode()
            );
            let stdin = std::io::stdin();
            loop {
                print!("You › ");
                std::io::stdout().flush()?;
                let mut line = String::new();
                if stdin.lock().read_line(&mut line)? == 0 {
                    println!();
                    break;
                }
                let text = line.trim();
                if text.is_empty() {
                    continue;
                }
                if text == "/quit" || text == "/exit" {
                    break;
                }
                print!("Jarvis › ");
                if let Err(e) = runtime.assistant.ask_with(text, Some(&print)).await {
                    eprintln!("\n{}", e.message);
                }
                println!("\n");
            }
        }
        Command::VoiceSetup => {
            let target = settings.app.data_path().join("models").join(jarvis::voice::stt::MODEL_FILE);
            if target.is_file() {
                println!("already there: {}", target.display());
                return Ok(());
            }
            std::fs::create_dir_all(target.parent().unwrap())?;
            println!("downloading {} …", jarvis::voice::stt::MODEL_URL);
            let mut response = reqwest::get(jarvis::voice::stt::MODEL_URL).await?.error_for_status()?;
            let part = target.with_extension("part");
            let mut file = tokio::fs::File::create(&part).await?;
            let (mut got, total) = (0u64, response.content_length().unwrap_or(0));
            use tokio::io::AsyncWriteExt;
            while let Some(chunk) = response.chunk().await? {
                file.write_all(&chunk).await?;
                got += chunk.len() as u64;
                if let Some(percent) = (got * 100).checked_div(total) {
                    print!("\r{percent:>3}%");
                    std::io::stdout().flush()?;
                }
            }
            file.flush().await?;
            std::fs::rename(&part, &target)?;
            println!("\nsaved {}", target.display());
        }
        Command::Say { text } => {
            let runtime = Runtime::new(settings).await?;
            runtime.voice().say(&text, None).await;
        }
        Command::Voice { no_wake } => {
            let runtime = Runtime::new(settings).await?;
            let voice = runtime.voice();
            let mut events = runtime.bus.subscribe();
            voice.start(no_wake).await?;
            println!("{}", if no_wake { "Listening — speak. Ctrl+C stops." } else { "Say \"hey jarvis\". Ctrl+C stops." });
            loop {
                tokio::select! {
                    _ = tokio::signal::ctrl_c() => break,
                    event = events.recv() => match event {
                        Ok(e) => match e["type"].as_str().unwrap_or("") {
                            "wake" => println!("· wake word ({})", e["score"]),
                            "user_text" => println!("You › {}", e["text"].as_str().unwrap_or("")),
                            "assistant_done" => println!("Jarvis › {}\n", e["text"].as_str().unwrap_or("")),
                            "error" => eprintln!("! {}", e["message"].as_str().unwrap_or("")),
                            "state"
                                if e["state"] == "listening" => { println!("· listening…"); }
                            _ => {}
                        },
                        Err(_) => continue,
                    },
                }
            }
            voice.stop().await;
        }
        Command::McpServer => {
            let runtime = Runtime::new(settings).await?;
            let token = std::env::var(jarvis::mcp::clients::TOKEN_ENV).unwrap_or_default();
            let depth = jarvis::tools::exec::call_depth();
            let defaults = &runtime.settings.mcp.default_scopes;
            let caller = jarvis::mcp::clients::Caller::from_token(&runtime.mcp_server.clients, &token, defaults, depth)
                .map_err(|e| anyhow::anyhow!(e))?;
            jarvis::mcp::server::serve_stdio(runtime.clone(), caller).await?;
            runtime.close().await;
        }
        Command::Mcp(Mcp::Snippet) => {
            println!("{}", serde_json::to_string_pretty(&jarvis::mcp::server::config_snippets(&settings))?);
        }
        Command::Mcp(Mcp::Status) => {
            let runtime = Runtime::new(settings).await?;
            runtime.mcp.reload().await;
            for info in runtime.mcp.status() {
                let state = match (&info["connected"], info["error"].as_str()) {
                    (serde_json::Value::Bool(true), _) => "connected".to_string(),
                    (_, Some(error)) => error.to_string(),
                    _ if info["enabled"] == false => "off".to_string(),
                    _ => "disconnected".to_string(),
                };
                let tools = info["tools"].as_array().map_or(0, Vec::len);
                println!("{} ({}) — {state} · {tools} tools", text(&info["name"]), text(&info["transport"]));
            }
            runtime.mcp.stop().await;
        }
        Command::Mcp(Mcp::Token { action }) => {
            use jarvis::mcp::clients::{McpClients, SCOPES, TOKEN_ENV};
            let clients = McpClients::new(&settings.app.data_path());
            match action {
                TokenAction::Add { name, scopes } => {
                    let scopes: Vec<String> = scopes.split(',').map(String::from).collect();
                    let token = clients.add(&name, &scopes).map_err(|e| anyhow::anyhow!(e))?;
                    println!("✓ {name}: {}", scopes.join(","));
                    println!("The token is shown only now. Give it to that client as either:");
                    println!("  HTTP:  Authorization: Bearer {token}");
                    println!("  stdio: {TOKEN_ENV}={token}");
                }
                TokenAction::Remove { name } => {
                    let gone = clients.remove(&name).map_err(|e| anyhow::anyhow!(e))?;
                    println!("{}", if gone { "✓ removed" } else { "no such client" });
                }
                TokenAction::List => {
                    for item in clients.listing() {
                        let scopes: Vec<String> = item["scopes"].as_array().into_iter().flatten().map(text).collect();
                        println!("{}: {}", text(&item["name"]), scopes.join(", "));
                    }
                    println!("scopes: {}", SCOPES.map(|(name, _)| name).join(", "));
                }
            }
        }
        Command::Index(action) => {
            let index = jarvis::knowledge::build(&settings).map_err(|e| anyhow::anyhow!(e))?;
            let shown = |counts: jarvis::knowledge::Counts| serde_json::to_string(&counts).unwrap_or_default();
            match action {
                Index::Add { folder } => {
                    let path = index.add_folder(&folder).map_err(|e| anyhow::anyhow!(e))?;
                    println!("{path}: {}", shown(index.update(false).await.map_err(|e| anyhow::anyhow!(e))?));
                }
                Index::Remove { folder } => {
                    if !index.remove_folder(&folder).map_err(|e| anyhow::anyhow!(e))? {
                        anyhow::bail!("not an added folder (folders in jarvis.toml stay)");
                    }
                    println!("{}", shown(index.update(false).await.map_err(|e| anyhow::anyhow!(e))?));
                }
                Index::Status => {
                    for (key, value) in index.status().as_object().into_iter().flatten() {
                        println!("{key}: {value}");
                    }
                }
                Index::Rebuild => println!("{}", shown(index.update(true).await.map_err(|e| anyhow::anyhow!(e))?)),
                Index::Eval { questions, models } => index_eval(&settings, &index.folders(), &questions, &models).await?,
            }
        }
        Command::Backup { action, name, encrypt, force } => {
            let data = settings.app.data_path();
            let fail = |e: String| anyhow::anyhow!(e);
            match action.as_str() {
                "create" => {
                    let password = if encrypt { new_password()? } else { String::new() };
                    let made = jarvis::backup::create(&data, &password, "manual").map_err(fail)?;
                    let size = std::fs::metadata(&made).map_or(0, |m| m.len()) / 1024;
                    println!("✓ {}  ({size} KB)", made.display());
                }
                "list" => {
                    let items = jarvis::backup::listing(&data);
                    if items.is_empty() {
                        println!("no backups yet: jarvis backup create");
                    }
                    for item in items {
                        let lock = if item["encrypted"] == true { " 🔒" } else { "" };
                        println!("{}  {}  {} KB{lock}", text(&item["at"]), text(&item["name"]), number(&item["size"]) / 1024);
                    }
                }
                "restore" => {
                    if name.is_empty() {
                        anyhow::bail!("name the backup: jarvis backup restore <name>");
                    }
                    if !force && std::net::TcpStream::connect(("127.0.0.1", settings.server.port)).is_ok() {
                        anyhow::bail!("Jarvis is running: stop it first (or pass --force).");
                    }
                    let password = if name.ends_with(jarvis::backup::ENCRYPTED) { read_password("Password: ")? } else { String::new() };
                    let before = jarvis::backup::counts(&data);
                    let out = jarvis::backup::restore(&data, std::path::Path::new(&name), &password).map_err(fail)?;
                    println!("✓ restored {} files", out["restored"].as_array().map_or(0, Vec::len));
                    println!("memory: {before} → {}", jarvis::backup::counts(&data));
                    println!("what was there before is kept as {}", text(&out["previous"]));
                }
                _ => anyhow::bail!("action is create, list or restore"),
            }
        }
        Command::Usage { period } => {
            let data_dir = settings.app.data_path();
            let log = jarvis::usage::configure(&data_dir).ok_or_else(|| anyhow::anyhow!("the usage log cannot be opened"))?;
            let data = log.summary(jarvis::usage::period_start(&period), None)?;
            let (as_of, prices) = log.prices();
            println!("usage — {period}");
            println!("model                                    role        calls         in       out    cached               cost $   1st ms");
            for row in data["models"].as_array().into_iter().flatten() {
                let mut cost = row["cost_usd"].as_f64().map_or("unknown".to_string(), |c| format!("{c:.4}"));
                if row["cost_usd"].is_f64() && row["cost_complete"] == false {
                    cost.push_str(" (+unpriced)");
                }
                let first = row["avg_first_token_ms"].as_i64().map_or(String::new(), |ms| ms.to_string());
                println!("{:<40} {:<10} {:>6} {:>10} {:>9} {:>9} {cost:>20} {first:>8}",
                    text(&row["model"]), text(&row["role"]), number(&row["calls"]), number(&row["input_tokens"]),
                    number(&row["output_tokens"]), number(&row["cached_tokens"]));
            }
            let total = data["cost_usd"].as_f64().map_or("unknown".to_string(), |c| format!("${c:.4}"));
            println!("total: {} calls, cost {total}", data["calls"]);
            if prices.is_empty() {
                println!("no price list yet: add {} to see costs", data_dir.join(jarvis::usage::PRICES_FILE).display());
            } else if !as_of.is_empty() {
                println!("prices as of {as_of}");
            }
        }
        Command::Eval { models, kind, limit, per_kind, resume, timeout } => {
            model_eval(settings, &models, &kind, limit, per_kind, resume, timeout).await?;
        }
        Command::Audit { action, tool, query, decision, limit } => {
            let log = jarvis::audit::AuditLog::new(&settings.app.data_path().join(jarvis::audit::AUDIT_FILE), Arc::default());
            if action == "verify" {
                let (intact, checked, broken) = log.verify()?;
                if !intact {
                    println!("✗ changed at row #{broken} ({checked} rows)");
                    std::process::exit(1);
                }
                println!("✓ intact ({checked} rows)");
                return Ok(());
            }
            println!("    #  when                 tool                   risk       decision by                 ok s");
            for row in log.rows(&tool, &query, &decision, limit)?.iter().rev() {
                let ok = row["ok"].as_bool().map_or("", |ok| if ok { "✓" } else { "✗" });
                let seconds = row["seconds"].as_f64().map_or(String::new(), |s| format!("{s:.1}"));
                let when: String = text(&row["at"]).chars().take(19).collect::<String>().replace('T', " ");
                println!("{:>5}  {when:<19}  {:<22} {:<10} {:<8} {:<18} {ok:<2} {seconds}",
                    row["id"].as_i64().unwrap_or(0), text(&row["tool"]), text(&row["risk"]), text(&row["decision"]), text(&row["decided_by"]));
            }
        }
        Command::Doctor => {
            let runtime = Runtime::new(settings).await?;
            println!("Jarvis doctor\n");
            let checks = jarvis::doctor::run(&runtime).await;
            for c in &checks {
                println!("{:<26} {:<5} {}", c.label, if c.ok { "ok" } else { "FAIL" }, c.detail);
            }
            let failures = checks.iter().filter(|c| !c.ok).count();
            if failures == 0 {
                println!("\nEverything looks good.");
            } else {
                println!("\n{failures} check(s) need attention.");
            }
            runtime.close().await;
        }
        Command::Logs { follow, lines } => show_log(&jarvis::logs::log_file(&settings.app.data_path()), follow, lines)?,
        Command::InstallService { force, enable } => {
            match jarvis::service::install(settings.config_path.as_deref(), force, enable) {
                Ok(done) => done.iter().for_each(|line| println!("{line}")),
                Err(e) => {
                    eprintln!("{e}");
                    std::process::exit(1);
                }
            }
        }
        Command::Device(action) => device(&settings.app.data_path(), action)?,
        Command::Memory(action) => memory(&settings, action).await?,
        Command::Hermes(action) => cli_hermes::run(&settings, action).await?,
        Command::Models => cli_assistant::models(&settings).await,
        Command::Config { prompt } => cli_assistant::config(&settings, prompt),
        Command::Council(args) => cli_assistant::council(settings, args).await?,
        Command::Popup { install_hotkey, keys, remove_hotkey } => cli_popup::popup(&settings, install_hotkey, &keys, remove_hotkey)?,
        Command::Word { install_hotkey, keys, remove_hotkey } => cli_popup::word(&settings, install_hotkey, &keys, remove_hotkey).await?,
        Command::Gestures { state, install_hotkey, keys, remove_hotkey } => {
            cli_popup::gestures(&settings, state.as_deref(), install_hotkey, &keys, remove_hotkey).await?
        }
        Command::Ptt { model, remote } => cli_voice::ptt(settings, model, remote).await?,
        Command::Setup => cli_voice::setup(&settings).await?,
        Command::Voices { elevenlabs, search, language, gender, accent } => {
            let args = cli_voice::VoicesArgs { elevenlabs, search, language: &language, gender: &gender, accent: &accent };
            cli_voice::voices(&settings, args).await?;
        }
        Command::TtsTest { dialect, voice, engine, text } => {
            cli_voice::tts_test(&settings, dialect.as_deref(), voice.as_deref(), engine.as_deref(), text.as_deref()).await?;
        }
        Command::VoiceEnroll { seconds } => cli_voice::voice_enroll(&settings, seconds).await?,
        Command::VoiceVerify { seconds, forget } => cli_voice::voice_verify(&settings, seconds, forget).await?,
        Command::Tools => {
            let runtime = Runtime::new(settings).await?;
            for tool in runtime.tools.describe() {
                println!(
                    "{:<22} {:<10} {}",
                    tool["name"].as_str().unwrap_or(""),
                    tool["risk"].as_str().unwrap_or(""),
                    tool["description"].as_str().unwrap_or("").chars().take(80).collect::<String>()
                );
            }
        }
    }
    Ok(())
}

/// The last lines of the log; with `follow`, new lines as they come (Ctrl+C stops).
fn show_log(path: &std::path::Path, follow: bool, lines: usize) -> Result<()> {
    use std::io::{Read, Seek, SeekFrom};
    if !path.is_file() {
        println!("no log yet: {}", path.display());
        return Ok(());
    }
    jarvis::logs::tail(path, lines)?.iter().for_each(|line| println!("{line}"));
    if !follow {
        return Ok(());
    }
    let mut file = std::fs::File::open(path)?;
    let mut at = file.seek(SeekFrom::End(0))?;
    loop {
        std::thread::sleep(std::time::Duration::from_millis(500));
        let size = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
        if size < at {
            // A new file after rotation.
            file = std::fs::File::open(path)?;
            at = 0;
        }
        file.seek(SeekFrom::Start(at))?;
        let mut new = String::new();
        at += file.read_to_string(&mut new)? as u64;
        print!("{new}");
        std::io::stdout().flush()?;
    }
}

fn device(data: &std::path::Path, action: Device) -> Result<()> {
    let keys = jarvis::devices::DeviceKeys::new(data);
    match action {
        Device::Add { name } => {
            let token = keys.add(&name).map_err(|e| anyhow::anyhow!(e))?;
            println!("key for {name} (shown once — keep it like a password):\n{token}");
            println!("Open the dashboard on that device and add ?token=<key> once. The device must reach");
            println!("Jarvis: [server] host = \"0.0.0.0\" and its address in [server] allowed_hosts.");
        }
        Device::List => {
            let found = keys.names();
            for (name, added) in &found {
                let day = chrono::DateTime::from_timestamp(*added, 0).map(|t| t.with_timezone(&chrono::Local).format("%Y-%m-%d").to_string());
                println!("{name}  (added {})", day.unwrap_or_default());
            }
            if found.is_empty() {
                println!("no device keys");
            }
        }
        Device::Remove { name } => match keys.remove(&name).map_err(|e| anyhow::anyhow!(e))? {
            true => println!("removed {name}"),
            false => println!("no device {name}"),
        },
    }
    Ok(())
}

async fn memory(settings: &config::Settings, action: Memory) -> Result<()> {
    if !settings.memory.enabled {
        println!("memory is disabled in config ([memory] enabled = false)");
        return Ok(());
    }
    let store = jarvis::memory::MemoryStore::open(&settings.memory_path(), settings.memory.recall_limit)?;
    let facts = match action {
        Memory::List { limit } => store.list_facts(limit.clamp(1, 200), 0)?,
        Memory::Search { query, limit } => store.search_facts(&query, limit.clamp(1, 200), false)?,
        Memory::Add { text, tags } => {
            let (id, created) = store.add_fact(&text, &tags, "user", "core")?;
            println!("{} #{id}: {text}", if created { "saved" } else { "already known" });
            return Ok(());
        }
        Memory::Forget { id } => {
            println!("{}", if store.forget(id)? { format!("forgot #{id}") } else { format!("no memory #{id}") });
            return Ok(());
        }
        Memory::Organize { limit } => return organize_memory(settings, store, limit).await,
        Memory::Explore { query } => {
            let block = store.recall_block(&query, "", settings.memory.recall_limit);
            println!("{}", if block.is_empty() { "nothing in memory relates to that".into() } else { block });
            return Ok(());
        }
        Memory::Vault => {
            let vault = jarvis::obsidian::Vault::from_settings(settings)
                .ok_or_else(|| anyhow::anyhow!("no vault: set [obsidian] vault in jarvis.toml"))?;
            let report = vault.sync(&store)?;
            println!("{}: {} written, {} read back, {} retired", vault.root().display(), report.written, report.read_back, report.retired);
            return Ok(());
        }
        Memory::Clear { yes } => {
            if !yes && !confirm("Delete every saved fact?")? {
                println!("nothing deleted");
                return Ok(());
            }
            println!("removed {} facts", store.clear_facts()?);
            return Ok(());
        }
    };
    if facts.is_empty() {
        println!("no memories yet");
    }
    for fact in &facts {
        let tags = text(&fact["tags"]);
        let tags = if tags.is_empty() { String::new() } else { format!("  [{tags}]") };
        let updated: String = text(&fact["updated_at"]).chars().take(16).collect::<String>().replace('T', " ");
        println!("#{:<5} {}{tags}  ({}, {updated})", number(&fact["id"]), text(&fact["text"]), text(&fact["tier"]));
    }
    let stats = store.stats()?;
    println!("\n{} facts · {} saved turns · {}", stats["facts"], stats["turns"], store.path.display());
    Ok(())
}

/// Read waiting conversations into the graph, a few at a time, saying what each round added.
async fn organize_memory(settings: &config::Settings, store: jarvis::memory::MemoryStore, limit: usize) -> Result<()> {
    use jarvis::memory::organize::{ModelReader, Organizer};
    let catalog = std::sync::Arc::new(jarvis::providers::Catalog::new(settings));
    let model = if settings.memory.organizer_model.is_empty() { settings.models.default.clone() } else { settings.memory.organizer_model.clone() };
    println!("reading conversations with {model}…");
    let quick = jarvis::quick::QuickModel::new(catalog, &model);
    let reader = std::sync::Arc::new(ModelReader { quick, model: String::new() });
    let organizer = Organizer::new(store.clone(), reader, jarvis::runtime::assistant_names(settings), std::time::Duration::ZERO);
    let mut left = limit;
    while left > 0 {
        let report = organizer.run_once(left.min(3), true).await.map_err(|e| anyhow::anyhow!(e))?;
        let read = report.conversations + report.skipped;
        if read == 0 {
            break;
        }
        println!("{} read ({} skipped): +{} nodes, +{} links, +{} facts", report.conversations, report.skipped, report.added.nodes, report.added.links, report.added.facts);
        left = left.saturating_sub(read);
    }
    let nodes = store.all_nodes()?;
    println!("memory graph: {} nodes, {} links", nodes.len(), store.all_edges()?.len());
    Ok(())
}

/// A yes/no question in the terminal; only "y" (or "نعم") is yes.
fn confirm(question: &str) -> Result<bool> {
    eprint!("{question} [y/N] ");
    let mut answer = String::new();
    std::io::stdin().lock().read_line(&mut answer)?;
    Ok(matches!(answer.trim().to_lowercase().as_str(), "y" | "yes" | "ن" | "نعم"))
}

/// Questions in the terminal: "y" approves, anything else refuses.
fn terminal_confirm(runtime: &Arc<Runtime>) {
    runtime.tools.permissions.set_confirmer("terminal", Some(Arc::new(|request| {
        Box::pin(async move {
            tokio::task::spawn_blocking(move || {
                eprint!("\n⚠ {} [{}] — allow? [y/N] ", request.summary, request.risk_label);
                let mut answer = String::new();
                let _ = std::io::stdin().lock().read_line(&mut answer);
                matches!(answer.trim().to_lowercase().as_str(), "y" | "yes" | "ن" | "نعم")
            })
            .await
            .unwrap_or(false)
        })
    })));
}

/// A password typed twice, unseen.
fn new_password() -> Result<String> {
    let first = read_password("Password: ")?;
    if first.is_empty() || first != read_password("Repeat for confirmation: ")? {
        anyhow::bail!("the two passwords differ (or are empty)");
    }
    Ok(first)
}

/// A line read from the terminal without showing it.
fn read_password(prompt: &str) -> Result<String> {
    use std::io::Write;
    eprint!("{prompt}");
    std::io::stderr().flush()?;
    // SAFETY: tcgetattr/tcsetattr only read and write the termios struct given to them.
    let saved = unsafe {
        let mut term: libc::termios = std::mem::zeroed();
        (libc::tcgetattr(0, &mut term) == 0).then(|| {
            let mut quiet = term;
            quiet.c_lflag &= !libc::ECHO;
            libc::tcsetattr(0, libc::TCSANOW, &quiet);
            term
        })
    };
    let mut line = String::new();
    let read = std::io::stdin().read_line(&mut line);
    if let Some(term) = saved {
        // SAFETY: puts back the settings read above.
        unsafe { libc::tcsetattr(0, libc::TCSANOW, &term) };
        eprintln!();
    }
    read?;
    Ok(line.trim_end_matches(['\r', '\n']).to_string())
}

/// A share as a whole percent; "—" when there is none.
fn percent(value: &serde_json::Value) -> String {
    value.as_f64().map_or("—".into(), |v| format!("{:.0}%", v * 100.0))
}

async fn model_eval(
    settings: config::Settings,
    models: &str,
    kind: &str,
    limit: usize,
    per_kind: usize,
    resume: bool,
    timeout: f64,
) -> Result<()> {
    use jarvis::evals::{self, Evaluator, KINDS};
    let kinds: Vec<&str> = if KINDS.contains(&kind) { vec![kind] } else { KINDS.to_vec() };
    let mut tasks = evals::load_tasks(&kinds).map_err(|e| anyhow::anyhow!(e))?;
    if per_kind > 0 {
        tasks = evals::sample(&tasks, per_kind);
    }
    if limit > 0 {
        tasks.truncate(limit);
    }
    let refs: Vec<String> = models.split(',').map(str::trim).filter(|m| !m.is_empty()).map(String::from).collect();
    let folder = settings.app.data_path().join("evals");
    let runtime = Runtime::new(settings.clone()).await?;
    let evaluator = Evaluator { settings, catalog: runtime.catalog.clone(), registry: runtime.tools.clone() };
    let done = if resume { evals::load_results(&folder.join("latest.json")) } else { vec![] };
    if !done.is_empty() {
        println!("resuming: {} results kept from the last run", done.len());
    }
    println!("{} tasks × {} models — one at a time…", tasks.len(), refs.len());
    let progress = |r: &evals::Outcome| {
        let line = format!("{} {} {} {:.1}s {}", if r.ok { "✓" } else { "✗" }, r.model, r.task, r.seconds, r.detail);
        println!("{}", line.chars().take(160).collect::<String>());
    };
    let timeout = std::time::Duration::from_secs_f64(timeout.max(1.0));
    let results = evaluator.run(&refs, &tasks, done, Some(&folder), timeout, progress).await;
    println!("\nModel check-up");
    println!("{:<44} {:>8} {:>6} {:>9} {:>7} {:>7} {:>10}", "model", "success", "tool", "contains", "arabic", "avg s", "cost $");
    for row in evals::table(&results) {
        let cost = row["cost"].as_f64().map_or("unknown".into(), |c| format!("{c:.4}"));
        println!("{:<44} {:>8} {:>6} {:>9} {:>7} {:>7.1} {cost:>10}", text(&row["model"]), percent(&row["success"]),
            percent(&row["tool"]), percent(&row["contains"]), percent(&row["arabic"]), row["seconds"].as_f64().unwrap_or(0.0));
    }
    for r in results.iter().filter(|r| !r.ok) {
        println!("✗ {} {}: {}", r.model, r.task, r.detail);
    }
    println!("saved {}", evals::save(&folder, &results, "")?.display());
    runtime.close().await;
    Ok(())
}

async fn index_eval(settings: &config::Settings, folders: &[String], questions: &std::path::Path, models: &str) -> Result<()> {
    use jarvis::evals::index::{compare, load_questions, GOAL, WORDS};
    let asked = load_questions(questions).map_err(|e| anyhow::anyhow!(e))?;
    let base = jarvis::knowledge::ollama_base(settings);
    let wanted: Vec<String> = models.split(',').map(str::trim).filter(|m| !m.is_empty()).map(String::from).collect();
    println!("{} questions · {} folders · building one index per model (this takes a while)…", asked.len(), folders.len());
    let embedder = |model: &str| jarvis::knowledge::ollama_embedder(model, &base);
    let scores = compare(folders, &asked, &wanted, embedder).await.map_err(|e| anyhow::anyhow!(e))?;
    println!("\nFound in the first 5 (goal {:.0}%)", GOAL * 100.0);
    println!("{:<28} {:>9} {:>6} {:>11}  note", "model", "found", "rate", "s/question");
    for score in &scores {
        let note = if !score.error.is_empty() { score.error.clone() } else if score.rate() >= GOAL { "✓".into() } else { String::new() };
        println!("{:<28} {:>9} {:>5.0}% {:>11.2}  {note}", score.model, format!("{}/{}", score.found, score.total),
            score.rate() * 100.0, score.seconds);
    }
    let out = settings.app.data_path().join("evals").join(format!("index-{}.json", chrono::Local::now().format("%Y%m%d-%H%M")));
    std::fs::create_dir_all(out.parent().unwrap_or(std::path::Path::new(".")))?;
    let saved: Vec<serde_json::Value> = scores.iter().map(|s| s.as_json()).collect();
    std::fs::write(&out, serde_json::to_string_pretty(&saved)?)?;
    if let Some(best) = scores.iter().find(|s| s.error.is_empty() && s.model != WORDS) {
        println!("best: {} — set [knowledge] embedding_model = \"{}\" and run `jarvis index rebuild`", best.model, best.model);
    }
    println!("saved {}", out.display());
    Ok(())
}

fn number(value: &serde_json::Value) -> i64 {
    value.as_i64().unwrap_or(0)
}

fn text(value: &serde_json::Value) -> String {
    value.as_str().unwrap_or_default().to_string()
}
