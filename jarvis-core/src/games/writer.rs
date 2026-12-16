//! Who writes a game's code: the conversation's own model, or a coding agent on this computer.

use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, LazyLock};

use futures::future::BoxFuture;
use regex::Regex;
use serde_json::json;

use super::{Asset, Kind};
use crate::connectors::agents::{Connectors, AGENTS};

/// Gives a coding agent (by name) a task in a folder.
pub type Agent = Arc<dyn Fn(&'static str, PathBuf, String) -> BoxFuture<'static, Result<String, String>> + Send + Sync>;

/// The conversation's model, as a writer.
pub const OWN: &str = "jarvis";
/// All the code the own model is shown.
const MOST_CODE: usize = 60_000;
pub const ANSWER_TOKENS: u32 = 8_000;
const KINDS_OF_FILE: &[&str] = &["gd", "tscn", "tres", "gdshader", "godot", "json", "csv", "txt", "md"];

pub fn agent_of(connectors: &Arc<Connectors>) -> Agent {
    let connectors = connectors.clone();
    Arc::new(move |name, folder, prompt| {
        let connectors = connectors.clone();
        Box::pin(async move { connectors.delegate(name, &json!({"prompt": prompt, "cwd": folder})).await })
    })
}

/// The agent a writer's name means; None = the own model.
pub fn known(name: &str) -> Result<Option<&'static str>, String> {
    if name.is_empty() || name == OWN {
        return Ok(None);
    }
    AGENTS.iter().find(|a| a.name == name).map(|a| Some(a.name)).ok_or_else(|| format!("there is no writer {name:?}"))
}

/// What to do in one go.
pub struct Task<'a> {
    pub kind: Kind,
    pub wish: &'a str,
    /// What was asked for before: it must go on working.
    pub before: &'a [String],
    pub assets: &'a [Asset],
    /// What the last try showed to be wrong; empty = the first go.
    pub problems: &'a [String],
}

impl Task<'_> {
    fn words(&self, project: &Path) -> String {
        let kind = match self.kind { Kind::TwoD => "2D", Kind::ThreeD => "3D" };
        let mut text = format!("You write a small {kind} game in Godot 4.8 with GDScript. The project runs already; change it into what is asked.\n<wish>\n{}\n</wish>\n", self.wish);
        if !self.before.is_empty() {
            text += &format!("The game was made by these earlier wishes; what they asked for stays:\n- {}\n", self.before.join("\n- "));
        }
        if !self.assets.is_empty() {
            let list: Vec<String> = self.assets.iter().map(|a| format!("res://{} ({})", a.file, a.about)).collect();
            text += &format!("Pictures and sounds you may load():\n- {}\n", list.join("\n- "));
        }
        if !self.problems.is_empty() {
            let problems: Vec<String> = self.problems.iter().map(|p| explained(project, p)).collect();
            text += &format!("The game was just tried and this is wrong. Mend the cause of it:\n- {}\n", problems.join("\n- "));
        }
        text + "Rules:\n\
            - GDScript of Godot 4 only (CharacterBody2D, move_and_slide() without arguments, signal.connect(callable), await, @export).\n\
            - Build things in code as the project does; main.tscn stays a root node with main.gd. Draw with _draw, polygons, meshes and colors; use no file that is not there.\n\
            - Keys are in controls.gd: add an action there before you use it, and always have a way to play with the keyboard.\n\
            - The game can be won or lost and shows the score, and can be started again. Show on the screen which keys do what.\n\
            - No network, no OS.execute, no files outside of user://, no addons, no @tool.\n"
    }

    /// For an agent, that works in the folder itself.
    pub fn for_agent(&self, project: &Path) -> String {
        self.words(project) + "Work only in the current folder. Read the project's files first, then edit them. You need not run Godot: the game is tried after you, and you are told what is wrong."
    }

    /// For a model that sees only what it is shown.
    pub fn for_model(&self, project: &Path) -> Result<String, String> {
        let mut code = String::new();
        for name in code_files(project) {
            let text = std::fs::read_to_string(project.join(&name)).map_err(|e| format!("{name}: {e}"))?;
            code += &format!("<file path=\"{name}\">\n{}\n</file>\n", text.trim_end());
        }
        if code.len() > MOST_CODE {
            return Err("the game is too large for Jarvis's own model: choose a coding agent".into());
        }
        Ok(format!(
            "{}\nThe project now:\n{code}\nAnswer with every file you change or add, whole, in the same form: <file path=\"main.gd\"> then the complete new text, then </file>. \
             Leave out files that stay as they are. GDScript is indented with tabs. No other words.", self.words(project)
        ))
    }
}

/// A problem with the line it is about and, where the way out is always the same, that way:
/// small models repeat a fault they are only told of.
fn explained(project: &Path, problem: &str) -> String {
    static PLACE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^res://([^:]+):(\d+): ").unwrap());
    static UNKNOWN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"Identifier "(\w+)" not declared"#).unwrap());
    static ACTION: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"InputMap action "(\w+)" doesn't exist"#).unwrap());
    let mut text = problem.to_string();
    let line = PLACE.captures(problem).and_then(|place| {
        let code = std::fs::read_to_string(project.join(&place[1])).ok()?;
        code.lines().nth(place[2].parse::<usize>().ok()?.checked_sub(1)?).map(|l| l.trim().to_string())
    });
    text.extend(line.filter(|l| !l.is_empty()).map(|l| format!(" The line: `{l}`.")));
    if problem.contains("Resource file not found") {
        text += " There is no such file and you cannot make one: take this line out and draw it with _draw() or a Polygon2D.";
    } else if let Some(action) = ACTION.captures(problem) {
        text += &format!(" Add \"{}\" to KEYS in controls.gd, or do not ask for it.", &action[1]);
    } else if let Some(name) = UNKNOWN.captures(problem).map(|c| c[1].to_string()) {
        let file = format!("{}.gd", name.to_lowercase());
        if code_files(project).contains(&file) {
            text += &format!(" Write `class_name {name}` as the first line of {file}.");
        }
    }
    text
}

/// The text files of a game, as paths from its folder.
fn code_files(project: &Path) -> Vec<String> {
    fn walk(root: &Path, folder: &Path, found: &mut Vec<String>) {
        for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
            let (path, Ok(kind)) = (entry.path(), entry.file_type()) else { continue };
            if entry.file_name().to_string_lossy().starts_with('.') {
                continue;
            }
            if kind.is_dir() {
                walk(root, &path, found);
            } else if kind.is_file() && right_kind(&path) {
                found.extend(path.strip_prefix(root).ok().map(|p| p.display().to_string()));
            }
        }
    }
    let mut found = vec![];
    walk(project, project, &mut found);
    found.sort();
    found
}

fn right_kind(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| KINDS_OF_FILE.contains(&e))
}

/// Put the files of a model's answer in their places. Returns their names.
pub fn take(project: &Path, said: &str) -> Result<Vec<String>, String> {
    static FILE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(?s)<file path="([^"\n]+)">[ \t]*\n(.*?)\n?</file>"#).unwrap());
    let mut files = vec![];
    for found in FILE.captures_iter(said) {
        let name = found[1].trim().trim_start_matches("res://").trim_start_matches("./").to_string();
        let path = Path::new(&name);
        let inside = path.components().all(|c| matches!(c, Component::Normal(part) if !part.to_string_lossy().starts_with('.')));
        if name.is_empty() || !inside || !right_kind(path) || name.starts_with("addons/") {
            return Err(format!("the model wanted to write {name:?}, which is not a file of the game"));
        }
        files.push((name, format!("{}\n", unfenced(&found[2]).trim_end())));
    }
    if files.is_empty() {
        return Err("the model's answer had no files in it".into());
    }
    for (name, text) in &files {
        let path = project.join(name);
        // A link would lead out of the game.
        let linked = path.ancestors().take_while(|p| *p != project).any(|p| p.is_symlink());
        if linked {
            return Err(format!("{name} is a link"));
        }
        path.parent().map(std::fs::create_dir_all).transpose().and_then(|_| std::fs::write(&path, text)).map_err(|e| format!("{name}: {e}"))?;
    }
    Ok(files.into_iter().map(|(name, _)| name).collect())
}

/// Without the ``` lines some models put around code.
fn unfenced(text: &str) -> &str {
    let inner = text.trim_matches('\n');
    match inner.strip_prefix("```").and_then(|rest| rest.split_once('\n')) {
        Some((_, rest)) => rest.trim_end().strip_suffix("```").unwrap_or(rest),
        None => inner,
    }
}
