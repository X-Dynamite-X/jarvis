//! `jarvis` — the command line: serve the dashboard, chat in the terminal, import Jarvis.

use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::sync::Arc;

use anyhow::Result;
use clap::{Parser, Subcommand};
use jarvis::{config, import, runtime::Runtime, server};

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
    /// Download the local speech-to-text model (Whisper large-v3-turbo, about 550 MB)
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
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_env("JARVIS_RS_LOG"))
        .with_writer(std::io::stderr)
        .init();
    let cli = Cli::parse();
    let settings = config::load(cli.config.as_deref())?;
    match cli.command {
        Command::Import { from, force } => {
            let source = jarvis::tools::paths::expand(&from);
            println!("{}", import::from_jarvis(&source, &settings.app.data_path(), force)?);
        }
        Command::Serve { host, port } => {
            let host = host.unwrap_or_else(|| settings.server.host.clone());
            let port = port.unwrap_or(settings.server.port);
            let runtime = Runtime::new(settings).await?;
            let (addr, token, task) = server::serve(runtime.clone(), &host, port, None).await?;
            println!("Jarvis dashboard → http://{addr}/?token={token}");
            tokio::select! {
                served = task => served?,
                _ = tokio::signal::ctrl_c() => runtime.close().await,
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
            }
        }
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

/// Questions in the terminal: "y" approves, anything else refuses.
fn terminal_confirm(runtime: &Arc<Runtime>) {
    runtime.tools.permissions.set_confirmer(Some(Arc::new(|request| {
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

fn text(value: &serde_json::Value) -> String {
    value.as_str().unwrap_or_default().to_string()
}
