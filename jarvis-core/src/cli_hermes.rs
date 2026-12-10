//! `jarvis hermes …`: the optional Hermes agent worker from the terminal.

use std::path::Path;
use std::sync::Arc;

use anyhow::{bail, Result};
use clap::Subcommand;
use jarvis::config::Settings;
use jarvis::connectors::hermes::profile::{model_problem, HermesModel};
use jarvis::connectors::hermes::skills::{self, SkillShelf};
use jarvis::connectors::hermes::HermesService;
use serde_json::{json, Map, Value};

use crate::confirm;

#[derive(Subcommand)]
pub enum Hermes {
    /// Whether Hermes is on, installed and ready
    Status,
    /// Hermes's ranked models: reorder them, switch one off, or test which answer now
    Models {
        /// Send one small request to each model
        #[arg(long)]
        test: bool,
        /// Put this number first
        #[arg(long, default_value_t = 0)]
        first: usize,
        /// Switch this number on or off
        #[arg(long, default_value_t = 0)]
        toggle: usize,
    },
    /// Allow Hermes; its container starts when there is a task
    On,
    /// Switch Hermes off and stop its container
    Off,
    /// Reach Hermes from the phone through its own Telegram bot (web tools only)
    Telegram {
        /// Your numeric Telegram id(s), comma separated; "off" to stop
        #[arg(default_value = "")]
        users: String,
    },
    /// The skills Hermes may use: reviewed copies, read-only in its container
    Skills {
        /// list | add | diff | sync | remove | verify
        #[arg(default_value = "list")]
        action: String,
        /// A skill folder (add) or a skill name
        #[arg(default_value = "")]
        target: String,
    },
    /// Download the pinned Hermes image (about 3.3 GB on disk)
    Install,
    /// The container's recent log
    Logs {
        #[arg(long, short = 'n', default_value_t = 80)]
        lines: usize,
    },
    /// Move to another pinned image: back up, download, restart, check, undo if it fails
    Update {
        /// nousresearch/hermes-agent@sha256:… (or sha256:…)
        image: String,
    },
    /// Back to the image used before the last update
    Rollback,
}

fn print_models(models: &[HermesModel]) {
    println!("models, best first:");
    for (number, entry) in models.iter().enumerate() {
        let note = if entry.enabled { model_problem(entry) } else { "off".into() };
        let note = if note.is_empty() { String::new() } else { format!("  ({note})") };
        println!("  {}. {}/{}{note}", number + 1, entry.provider, entry.model);
    }
}

fn change(key: &str, value: Value) -> Map<String, Value> {
    Map::from_iter([(key.to_string(), value)])
}

pub async fn run(settings: &Settings, action: Hermes) -> Result<()> {
    let service = HermesService::new(settings.hermes.clone(), &settings.app.data_path(), None);
    let failed = |e: String| anyhow::anyhow!(e);
    match action {
        Hermes::Status => status(&service).await,
        Hermes::Models { test, first, toggle } => {
            let mut models = service.options().models;
            for number in [first, toggle] {
                if number != 0 && !(1..=models.len()).contains(&number) {
                    bail!("there are {} models", models.len());
                }
            }
            if toggle != 0 {
                models[toggle - 1].enabled = !models[toggle - 1].enabled;
            }
            if first != 0 {
                let chosen = models.remove(first - 1);
                models.insert(0, chosen);
            }
            if first != 0 || toggle != 0 {
                // The list is fixed when the container is created.
                service.stop().await;
                models = service.update_options(&change("models", json!(models))).map_err(failed)?.models;
            }
            print_models(&models);
            if test {
                let http = reqwest::Client::new();
                for entry in &models {
                    let result = jarvis::connectors::hermes::runs::probe_model(&http, entry).await;
                    println!("{}: {} {} {}s", entry.model, text(&result["result"]), text(&result["detail"]), result["seconds"]);
                }
            }
        }
        Hermes::On => {
            if !confirm("Turn on the Hermes agent (its model provider sees the tasks)?")? {
                std::process::exit(1);
            }
            service.update_options(&change("enabled", json!(true))).map_err(failed)?;
            let problem = service.problem();
            println!("{}", if problem.is_empty() { "Hermes is on".into() } else { problem });
        }
        Hermes::Off => {
            service.update_options(&change("enabled", json!(false))).map_err(failed)?;
            service.stop().await;
            println!("Hermes is off");
        }
        Hermes::Telegram { users } => telegram(&service, &users)?,
        Hermes::Skills { action, target } => skills(&service.root, &action, &target)?,
        Hermes::Install => {
            println!("downloading…");
            service.install().await.map_err(failed)?;
            println!("installed");
        }
        Hermes::Logs { lines } => println!("{}", service.logs(lines).await),
        Hermes::Update { image } => {
            println!("now: {}", service.pinned());
            let out = service.update(&image).await.map_err(failed)?;
            if out["changed"] != true {
                println!("already on this image");
            } else {
                println!("✓ {}\nbackup: {} · undo: jarvis hermes rollback", text(&out["image"]), text(&out["backup"]));
            }
        }
        Hermes::Rollback => {
            let out = service.rollback().await.map_err(failed)?;
            println!("✓ back on {}", text(&out["image"]));
        }
    }
    Ok(())
}

async fn status(service: &Arc<HermesService>) {
    let status = service.status().await;
    println!("state: {} · free disk: {} GB", text(&status["state"]), status["free_gb"]);
    for (name, value) in status["options"].as_object().into_iter().flatten() {
        let shown = match value {
            Value::String(s) if s.is_empty() => "-".into(),
            Value::String(s) => s.clone(),
            Value::Array(list) if list.is_empty() => "-".into(),
            other => other.to_string(),
        };
        if name != "models" {
            println!("  {name}: {shown}");
        }
    }
    print_models(&service.options().models);
    for line in [&status["problem"], &status["error"]] {
        if !text(line).is_empty() {
            println!("{}", text(line));
        }
    }
}

fn telegram(service: &HermesService, users: &str) -> Result<()> {
    let failed = |e: String| anyhow::anyhow!(e);
    if users.trim().eq_ignore_ascii_case("off") {
        service.update_options(&change("telegram_users", json!([]))).map_err(failed)?;
        println!("Telegram for Hermes is off; restart Hermes to apply");
        return Ok(());
    }
    if !users.trim().is_empty() {
        println!("Messages to the bot pass through Telegram's servers without end-to-end encryption, and you");
        println!("talk to Hermes, not Jarvis: no control of this computer, no full memory.");
        if !confirm("Allow these Telegram ids to talk to Hermes?")? {
            std::process::exit(1);
        }
        if service.update_options(&change("telegram_users", json!(users))).map_err(failed)?.telegram_users.is_empty() {
            bail!("no valid numeric id given");
        }
    }
    let allowed = service.options().telegram_users;
    println!("allowed: {}", if allowed.is_empty() { "nobody".into() } else { allowed.join(", ") });
    let problem = service.telegram_problem();
    println!("{}", if problem.is_empty() { "ready; restart Hermes to apply".into() } else { problem });
    Ok(())
}

fn skills(root: &Path, action: &str, target: &str) -> Result<()> {
    let shelf = SkillShelf::new(root);
    let failed = |e: String| anyhow::anyhow!(e);
    let show = |change: &skills::Change| {
        for (kind, files) in [("added", &change.added), ("removed", &change.removed), ("changed", &change.changed)] {
            files.iter().for_each(|item| println!("{kind:8} {item}"));
        }
    };
    match action {
        "list" => {
            let lock = shelf.lock();
            for (name, entry) in &lock {
                println!("{name}  {}  {}", text(&entry["sha256"]).chars().take(12).collect::<String>(), text(&entry["source"]));
            }
            if lock.is_empty() {
                println!("no skills yet: jarvis hermes skills add <folder>");
            }
        }
        "add" => {
            if target.is_empty() {
                bail!("give the folder of the skill");
            }
            let source = skills::check_source(Path::new(target)).map_err(failed)?;
            let scripts = skills::scripts_in(&source);
            if !scripts.is_empty() {
                println!("This skill holds code Hermes may run:");
                scripts.iter().for_each(|item| println!("  {}", source.join(item).display()));
                if !confirm("Did you read them, and add the skill?")? {
                    std::process::exit(1);
                }
            }
            let entry = shelf.add(&source, "").map_err(failed)?;
            println!("added {}; restart Hermes to use it", text(&entry["name"]));
        }
        "diff" => {
            let change = shelf.diff(target).map_err(failed)?;
            if change.is_empty() {
                println!("no change at the source");
            }
            show(&change);
        }
        "sync" => {
            let change = shelf.diff(target).map_err(failed)?;
            if change.is_empty() {
                println!("already the same as the source");
                return Ok(());
            }
            show(&change);
            if !confirm("Copy these changes for Hermes?")? {
                std::process::exit(1);
            }
            shelf.sync(target).map_err(failed)?;
            println!("synced; restart Hermes to use it");
        }
        "remove" => println!("{}", if shelf.remove(target).map_err(failed)? { "removed" } else { "no such skill" }),
        "verify" => {
            let bad = shelf.verify();
            if !bad.is_empty() {
                println!("changed: {}", bad.join(", "));
                std::process::exit(1);
            }
            println!("all copies match the lock");
        }
        other => bail!("unknown action {other:?}"),
    }
    Ok(())
}

fn text(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_string()
}
