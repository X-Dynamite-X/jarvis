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
