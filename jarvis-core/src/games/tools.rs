//! What Jarvis can do with games when you ask.

use std::sync::Arc;

use serde_json::{json, Value};

use super::engine::Target;
use super::{writer, Game, Games, Kind, State, MOST_TRIES};
use crate::permissions::Risk;
use crate::tools::{arg_str, schema, Assessment, Registry, Tool};

/// A game as Jarvis tells of it.
fn told(games: &Games, game: &Game) -> String {
    let state = match game.state {
        State::Ready => "ready to play",
        State::Working => "being made",
        State::Stopped => "stopped before it was finished",
        State::Failed => "the last wish did not come out right",
    };
    let mut lines = vec![format!("game {} \u{ab}{}\u{bb}: {state}", game.id, game.title), format!("folder: {}", games.path(game).display())];
    lines.extend((!game.step.is_empty()).then(|| format!("now: {} of at most {MOST_TRIES}", game.step)));
    lines.extend((!game.error.is_empty()).then(|| format!("problem: {}", game.error)));
    lines.extend((!game.report.problems.is_empty()).then(|| format!("wrong in the last run: {}", game.report.problems.join(" | "))));
    lines.extend((!game.doubt.is_empty()).then(|| format!("it looks wrong: {}", game.doubt)));
    lines.extend((game.unseen && game.state == State::Ready).then(|| "it runs without errors, but no model could look at it: the user should judge it".to_string()));
    lines.extend(game.versions.iter().filter(|v| !v.wish.is_empty()).map(|v| format!("made: {}", v.wish)));
    lines.extend(game.exports.iter().map(|(kind, file)| format!("exported ({kind}): {file}")));
    lines.join("\n")
}

async fn act(games: &Arc<Games>, args: &Value) -> Result<String, String> {
    let (name, wish, by) = (arg_str(args, "game"), arg_str(args, "wish"), arg_str(args, "writer"));
    let begun = |game: Game| format!("{}\nIt works in the background: the code is written, the game is tried and mended. The user is told when it is ready. Do not wait for it.", told(games, &game));
    match arg_str(args, "action").as_str() {
        "new" => {
            if wish.trim().is_empty() {
                return Err("say what the game should be like".into());
            }
            writer::known(&by)?;
            let kind = if arg_str(args, "kind") == "3d" { Kind::ThreeD } else { Kind::TwoD };
            let title = arg_str(args, "title");
            let title = if title.trim().is_empty() { wish.chars().take(40).collect() } else { title };
            let game = games.create(&title, kind).await?;
            games.make(&game.id, &wish, &by).map(begun)
        }
        "change" => games.make(&name, &wish, &by).map(begun),
        "play" => games.show(&name, false).map(|g| format!("\u{ab}{}\u{bb} is opening", g.title)),
        "editor" => games.show(&name, true).map(|g| format!("Godot's editor is opening with \u{ab}{}\u{bb}", g.title)),
        "check" => games.check(&name).await.map(|report| match report.problems.as_slice() {
            [] if report.moved => "it runs without errors and reacts to its keys".into(),
            [] => "it runs without errors, but nothing on the screen changed while its keys were pressed".into(),
            problems => format!("wrong: {}", problems.join(" | ")),
        }),
        "undo" => games.undo(&name).await.map(|g| format!("\u{ab}{}\u{bb} is as it was before the last wish", g.title)),
        "add" => games.give(&name, &arg_str(args, "thing")).await.map(|g| format!("\u{ab}{}\u{bb} has it now; use action=change to say where it should appear", g.title)),
        "export_linux" => games.export(&name, Target::Linux).await.map(|file| format!("exported: {}", file.display())),
        "export_web" => games.export(&name, Target::Web).await.map(|file| format!("exported as a web page: {}. It must be put on a web server or a game site; opened as a file it does not run.", file.display())),
        "stop" => games.stop(&name).map(|_| "stopped".into()),
        "status" => games.get(&name).map(|g| told(games, &g)),
        "list" => Ok(match games.all().as_slice() {
            [] => "no games yet".into(),
            all => all.iter().map(|g| format!("{} \u{ab}{}\u{bb} {}", g.id, g.title, json!(g.state).as_str().unwrap_or_default())).collect::<Vec<_>>().join("\n"),
        }),
        other => Err(format!("unknown action {other:?}")),
    }
}

/// Who would write: what the call names, else the game's last writer.
fn writer_of(games: &Games, args: &Value) -> String {
    let named = arg_str(args, "writer");
    match arg_str(args, "action").as_str() {
        "new" | "change" if !named.is_empty() => named,
        "change" => games.get(&arg_str(args, "game")).map(|g| g.writer).unwrap_or_default(),
        _ => String::new(),
    }
}

pub fn register(games: &Arc<Games>, registry: &mut Registry) {
    let (g, asked, summed) = (games.clone(), games.clone(), games.clone());
    let writers: Vec<Value> = games.writers().iter().map(|w| w["id"].clone()).collect();
    registry.add(Tool::new("game", "Make and run small computer games with Godot on this computer. new: a game from the user's words, written, tried and mended by itself; \
         change: something other or more in a game that is there; play: open its window; editor: open it in Godot; check: try it and tell what is wrong; undo the last wish; \
         add a studio picture or sound; export it as a Linux program or a web page; stop; status; list.",
        schema(json!({
            "action": {"type": "string", "enum": ["new", "change", "play", "editor", "check", "undo", "add", "export_linux", "export_web", "stop", "status", "list"]},
            "wish": {"type": "string", "description": "new and change: the user's whole request, word for word"},
            "title": {"type": "string", "description": "new: a short name"},
            "kind": {"type": "string", "enum": ["2d", "3d"], "description": "new: default 2d"},
            "game": {"type": "string", "description": "its id or title (default: the newest)"},
            "writer": {"type": "string", "enum": writers, "description": "who writes the code; only when the user names one. Coding agents use the user's paid account"},
            "thing": {"type": "string", "description": "add: the studio id of a picture or sound (default: the newest picture)"},
        }), &["action"]), Risk::Safe, move |args| {
            let g = g.clone();
            async move { act(&g, &args).await }
        })
        .with_assess(move |args| {
            let by = writer_of(&asked, args);
            // An agent spends the user's money or allowance.
            Assessment::of(if by.is_empty() || by == writer::OWN { Risk::Safe } else { Risk::Write })
        })
        .with_summary(move |args| {
            let by = writer_of(&summed, args);
            let cost = match (by.as_str(), summed.most_usd(&by)) {
                ("" | writer::OWN, _) => String::new(),
                (by, Some(most)) => format!(" · يكتبها {by} من رصيدك، بحد أقصى {most:.2}$"),
                (by, None) => format!(" · يكتبها {by} من رصيدك، حتى {MOST_TRIES} محاولات بلا حد للإنفاق"),
            };
            format!("الألعاب: {} {}{cost}", arg_str(args, "action"), arg_str(args, "wish"))
        })
        .timeout(Some(std::time::Duration::from_secs(400)))
        .tags(&["media"])
        .private());
}
