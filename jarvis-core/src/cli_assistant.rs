//! `jarvis models`, `jarvis config` and `jarvis council`: what the assistant can use and how
//! it is set up, and a debate run from the terminal.

use std::path::PathBuf;

use anyhow::Result;
use clap::Args;
use serde_json::Value;

use jarvis::agents::council::CouncilRequest;
use jarvis::config::Settings;
use jarvis::providers::Catalog;
use jarvis::runtime::Runtime;

/// One line of a council event, or None for events not shown.
fn council_line(event: &Value) -> Option<String> {
    let text = |key: &str| event[key].as_str().unwrap_or("").to_string();
    match event["type"].as_str()? {
        "council_phase" => Some(format!("\n◆ {}", text("label"))),
        "council_turn" => Some(format!("  · {} ({}) يفكر…", text("member"), text("model"))),
        "council_message" => {
            let content = text("content").split_whitespace().collect::<Vec<_>>().join(" ");
            let short: String = if content.chars().count() > 220 {
                content.chars().take(217).chain(['…']).collect()
            } else {
                content
            };
            Some(format!("  ✓ {} ({}) {short}", text("member"), text("phase")))
        }
        "council_error" => Some(format!("  ✕ {}", text("message"))),
        "council_done" => Some(format!(
            "\nاكتمل النقاش — {}s، {} مقترح، {} نقد",
            event["seconds"].as_f64().map_or("?".into(), |s| format!("{s:.0}")),
            event["proposals"],
            event["critiques"]
        )),
        _ => None,
    }
}

/// Every configured provider's models, the CLI agents with their vendors' model tiers.
pub async fn models(settings: &Settings) {
    println!("fetching models…");
    let catalog = Catalog::new(settings);
    let mut total = 0;
    for provider in catalog.list_models().await {
        if let Some(error) = &provider.error {
            let named = error.starts_with(&format!("{}:", provider.name));
            println!("{}{error}", if named { String::new() } else { format!("{}: ", provider.name) });
            continue;
        }
        total += provider.models.len();
        println!("\n{} ({} models)", provider.name, provider.models.len());
        let tiers = provider.details.as_ref().and_then(|d| d.get("catalog")).cloned().unwrap_or_default();
        for name in &provider.models {
            let service = if name == "default" { &provider.name } else { name };
            match tier_summary(&tiers[service.as_str()]) {
                summary if summary.is_empty() => println!("  {name}"),
                summary => println!("  {name:<24} {summary}"),
            }
        }
    }
    println!("\n{total} models available. Use provider/model, e.g. {}", settings.models.default);
}

/// "fast: a, b | powerful: c" from a CLI agent's catalog entries, up to three per tier.
fn tier_summary(entries: &Value) -> String {
    let mut tiers: Vec<(String, Vec<String>)> = vec![];
    for item in entries.as_array().into_iter().flatten() {
        let (tier, id) = (item["tier"].as_str().unwrap_or(""), item["id"].as_str().unwrap_or(""));
        match tiers.iter_mut().find(|(t, _)| t == tier) {
            Some((_, ids)) => ids.push(id.into()),
            None => tiers.push((tier.into(), vec![id.into()])),
        }
    }
    tiers.iter().map(|(tier, ids)| format!("{tier}: {}", ids[..ids.len().min(3)].join(", "))).collect::<Vec<_>>().join(" | ")
}

/// The configuration in use; with `show_prompt`, the whole system prompt as sent.
pub fn config(settings: &Settings, show_prompt: bool) {
    let shown = |path: Option<PathBuf>| path.map_or("—".into(), |p| p.display().to_string());
    let folder = settings.config_path.as_ref().and_then(|p| p.parent()).map(|p| p.join("prompts").join("jarvis.md"));
    println!("config: {}", shown(settings.config_path.clone()));
    println!("prompt: {}", shown(folder.filter(|p| p.is_file())));
    println!("data:   {}", settings.app.data_path().display());
    println!("default model: {}", settings.models.default);
    println!("permissions: {}", settings.permissions.mode);
    println!("language: {}", settings.app.language);
    if show_prompt {
        println!("\n{}", jarvis::assistant::build_system_prompt(settings));
    }
}

#[derive(Args)]
pub struct CouncilArgs {
    /// The task or idea to debate
    task: String,
    /// debate, or project (each worker in its own git worktree)
    #[arg(long, default_value = "debate")]
    mode: String,
    /// The project folder for project mode
    #[arg(long, default_value = "")]
    cwd: String,
    #[arg(long, short, value_parser = clap::value_parser!(u32).range(1..=3))]
    rounds: Option<u32>,
    /// A worker's model (repeat for several)
    #[arg(long = "worker", short)]
    workers: Vec<String>,
    /// A critic's model (repeat for several)
    #[arg(long = "critic")]
    critics: Vec<String>,
    #[arg(long)]
    judge: Option<String>,
    /// A file with extra context for every member
    #[arg(long)]
    context: Option<PathBuf>,
    /// Write the whole debate to this file
    #[arg(long)]
    transcript: Option<PathBuf>,
}

/// Workers propose, critics review, the judge decides; each step printed as it happens.
pub async fn council(settings: Settings, args: CouncilArgs) -> Result<()> {
    let context = match &args.context {
        Some(path) => std::fs::read_to_string(path).map_err(|e| anyhow::anyhow!("{}: {e}", path.display()))?,
        None => String::new(),
    };
    let some = |list: Vec<String>| Some(list).filter(|l| !l.is_empty());
    let request = CouncilRequest {
        mode: args.mode,
        cwd: args.cwd,
        rounds: args.rounds,
        workers: some(args.workers),
        critics: some(args.critics),
        judge: args.judge,
        context,
        ..CouncilRequest::new(&args.task)
    };
    let runtime = Runtime::new(settings).await?;
    let (workers, critics, judge) = runtime.council.plan(&request);
    let rounds = request.rounds.unwrap_or(runtime.settings.council.rounds);
    println!("Council · mode {} · rounds {rounds} · {} worker(s), {} critic(s)", request.mode, workers.len(), critics.len());
    for seat in workers.iter().chain(&critics).chain([&judge]) {
        println!("  {:<6} {}", seat.role, seat.model);
    }

    let mut events = runtime.bus.subscribe();
    let solve = runtime.council.solve(&request);
    tokio::pin!(solve);
    let outcome = loop {
        tokio::select! {
            done = &mut solve => break done,
            Ok(event) = events.recv() => if let Some(line) = council_line(&event) { println!("{line}") },
        }
    };
    runtime.close().await;
    let result = outcome.map_err(|e| anyhow::anyhow!(e))?;
    println!("\n── الحكم النهائي · {:.0}s ──\n{}", result.seconds, result.final_answer);
    if let Some(path) = args.transcript {
        std::fs::write(&path, result.transcript())?;
        println!("transcript → {}", path.display());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn cli_agents_show_up_to_three_models_per_tier() {
        let entries = json!([
            {"tier": "fast", "id": "a"}, {"tier": "fast", "id": "b"}, {"tier": "fast", "id": "c"},
            {"tier": "fast", "id": "d"}, {"tier": "max", "id": "e"}]);
        assert_eq!(tier_summary(&entries), "fast: a, b, c | max: e");
        assert_eq!(tier_summary(&Value::Null), "");
    }

    #[test]
    fn long_council_messages_are_cut() {
        let line = council_line(&json!({"type": "council_message", "member": "w1", "phase": "propose",
            "content": "x ".repeat(300)})).unwrap();
        assert!(line.ends_with('…') && line.chars().count() < 260);
        assert!(council_line(&json!({"type": "council_start"})).is_none());
    }
}
