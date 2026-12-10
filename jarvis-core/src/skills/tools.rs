//! Each skill as a `skill_*` tool, kept in step with the folders; and the tools that let
//! Jarvis write a skill when you ask ("علّم نفسك أن…"), always with your approval.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};

use super::call::{build_argv, run_skill};
use super::def::SkillDef;
use super::store::{SkillManager, Source};
use crate::events::EventBus;
use crate::permissions::Risk;
use crate::tools::{arg_bool, arg_str, Assessment, Later, Registry, Tool};

/// The tag of every skill tool: they are replaced together on a reload.
pub const TAG: &str = "custom_skill";

pub fn tool_name(skill: &SkillDef) -> String {
    format!("skill_{}", skill.name)
}

fn risk_of(word: &str) -> Risk {
    match word {
        "read" => Risk::Read,
        "safe" => Risk::Safe,
        "danger" => Risk::Dangerous,
        _ => Risk::Write,
    }
}

fn parameters(skill: &SkillDef) -> Value {
    let mut properties = serde_json::Map::new();
    for (name, param) in &skill.params {
        let mut prop = json!({"type": param.kind});
        if !param.description.is_empty() {
            prop["description"] = json!(param.description);
        }
        if let Some(choices) = &param.choices {
            prop["enum"] = json!(choices);
        }
        if !param.default.is_null() {
            prop["default"] = param.default.clone();
        }
        properties.insert(name.clone(), prop);
    }
    let required: Vec<&String> = skill.params.iter().filter(|(_, p)| p.required).map(|(n, _)| n).collect();
    let mut schema = json!({"type": "object", "properties": properties});
    if !required.is_empty() {
        schema["required"] = json!(required);
    }
    schema
}

/// `trusted`: your own folder, not from GitHub. Other text is read as quoted data.
pub fn skill_tool(skill: SkillDef, folder: PathBuf, trusted: bool) -> Tool {
    let mut description = format!("[skill] {}", skill.description);
    if skill.kind == "instructions" {
        description.push_str(" — call this first to read how to do it.");
    } else if !skill.instructions.is_empty() {
        description.push_str(&format!("\n{}", skill.instructions.chars().take(600).collect::<String>()));
    }
    let kind: &'static str = match skill.kind.as_str() {
        "command" => "command",
        "http" => "http",
        _ => "instructions",
    };
    let mut tags = vec![TAG, kind];
    if kind != "instructions" {
        tags.push("connector");
    }
    let mut triggers = vec![skill.name.replace('_', " ")];
    triggers.extend(skill.triggers.iter().cloned());
    let risk = if kind == "instructions" { Risk::Read } else { risk_of(&skill.risk) };
    let timeout = Duration::from_secs_f64(skill.timeout + 5.0);
    let shared = Arc::new((skill, folder));
    let (run, said) = (shared.clone(), shared.clone());
    let mut tool = Tool::new(&tool_name(&shared.0), &description, parameters(&shared.0), risk, move |args| {
        let run = run.clone();
        async move { run_skill(&run.0, &run.1, &args).await }
    })
    .with_summary(move |args| {
        let (skill, folder) = (&said.0, &said.1);
        match skill.kind.as_str() {
            "command" => match build_argv(skill, args, folder) {
                Ok(argv) => format!("run: {}", argv.join(" ").chars().take(300).collect::<String>()),
                Err(e) => format!("{}: {e}", skill.name),
            },
            "http" => {
                let request = skill.request.as_ref().map(|r| (r.method.as_str(), r.url.as_str())).unwrap_or_default();
                let sent: String = args.to_string().chars().take(200).collect();
                format!("{} {} {sent}", request.0, request.1.chars().take(200).collect::<String>())
            }
            _ => format!("read skill {}", skill.name),
        }
    })
    .tags(&tags)
    .triggers(triggers)
    .timeout(Some(timeout));
    if kind != "instructions" || !trusted {
        tool = tool.untrusted();
    }
    tool
}

/// Your skills, ready as tools.
pub struct Skills {
    pub manager: SkillManager,
    registry: Later,
    bus: Option<EventBus>,
}

impl Skills {
    pub fn new(manager: SkillManager, registry: &Registry) -> Arc<Self> {
        Arc::new(Self { manager, registry: registry.later(), bus: registry.bus.clone() })
    }

    /// Put the skill tools in `registry` (before it is shared, at start).
    pub fn load_into(&self, registry: &Registry) -> usize {
        let (all, _) = self.manager.all();
        let tools: Vec<Tool> = all
            .into_iter()
            .filter(|(skill, _, _)| skill.enabled)
            .map(|(skill, folder, source)| {
                let trusted = source == Source::Own && skill.origin != "github";
                skill_tool(skill, folder, trusted)
            })
            .collect();
        let count = tools.len();
        for name in registry.replace_added(TAG, tools) {
            tracing::warn!("skill tool {name} not added: a built-in tool already has this name");
        }
        count
    }

    /// Read the folders again after a change.
    pub fn reload(&self) {
        let Some(registry) = self.registry.get() else { return };
        let count = self.load_into(&registry);
        if let Some(bus) = &self.bus {
            bus.publish("log", json!({"message": format!("skills: {count} ready")}));
        }
    }
}

fn create_risk(args: &Value) -> Assessment {
    let kind = arg_str(args, "kind");
    Assessment::of(if kind.is_empty() || kind == "instructions" { Risk::Write } else { Risk::Dangerous })
}

fn create(skills: &Skills, args: &Value) -> Result<String, String> {
    let mut data = args.clone();
    data["origin"] = json!("jarvis");
    let kind = arg_str(args, "kind");
    if !kind.is_empty() && kind != "instructions" && ["read", "safe"].contains(&arg_str(args, "risk").as_str()) {
        data["risk"] = json!("write"); // what Jarvis writes for itself still asks before it runs
    }
    if let Some(fields) = data.as_object_mut() {
        fields.remove("replace");
    }
    let skill = SkillDef::from_value(&data)?;
    skills.manager.store.save(&skill, arg_bool(args, "replace", false))?;
    skills.reload();
    Ok(format!("saved skill {}; the tool {} is ready", skill.name, tool_name(&skill)))
}

fn list(skills: &Skills) -> String {
    let status = skills.manager.status();
    let mut lines: Vec<String> = status["skills"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|s| {
            let state = if s["enabled"] == true { "on" } else { "off" };
            let problem = s["problem"].as_str().filter(|p| !p.is_empty()).map(|p| format!(" [{p}]")).unwrap_or_default();
            format!("- {} ({}, {state}): {}{problem}", text(&s["tool"]), text(&s["kind"]), text(&s["description"]))
        })
        .collect();
    for (folder, error) in status["errors"].as_object().into_iter().flatten() {
        lines.push(format!("- {folder}: broken — {}", text(error)));
    }
    if lines.is_empty() {
        format!("no skills yet (folder {})", text(&status["dir"]))
    } else {
        lines.join("\n")
    }
}

fn text(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_string()
}

pub fn register(skills: &Arc<Skills>, registry: &mut Registry) {
    let param = json!({
        "type": "object",
        "properties": {
            "type": {"type": "string", "enum": ["string", "integer", "number", "boolean"]},
            "description": {"type": "string"},
            "required": {"type": "boolean"},
            "default": {},
        },
    });
    let parameters = json!({
        "type": "object",
        "properties": {
            "name": {"type": "string", "description": "short_snake_case"},
            "description": {"type": "string", "description": "when to use it"},
            "kind": {"type": "string", "enum": ["instructions", "command", "http"]},
            "instructions": {"type": "string"},
            "command": {"type": "array", "items": {"type": "string"}},
            "cwd": {"type": "string"},
            "request": {"type": "object", "properties": {
                "method": {"type": "string"}, "url": {"type": "string"}, "headers": {"type": "object"},
                "query": {"type": "object"}, "json": {},
            }},
            "params": {"type": "object", "additionalProperties": param},
            "risk": {"type": "string", "enum": ["read", "safe", "write", "danger"]},
            "timeout": {"type": "number"},
            "replace": {"type": "boolean"},
        },
        "required": ["name", "description"],
    });
    let s = skills.clone();
    registry.add(
        Tool::new(
            "create_skill",
            "Save a new skill for Jarvis when the user asks to teach or add one. kind: 'instructions' (text to \
             follow), 'command' (one program, argv list, {param} placeholders, no shell) or 'http' (a web \
             request). Secrets are written as ${VAR} and live in .env. The user approves before it is saved.",
            parameters,
            Risk::Write,
            move |args| {
                let s = s.clone();
                async move { create(&s, &args) }
            },
        )
        .with_assess(create_risk)
        .with_summary(|a| {
            let kind = Some(arg_str(a, "kind")).filter(|k| !k.is_empty()).unwrap_or_else(|| "instructions".into());
            let what = match &a["command"] {
                Value::Null => a["request"]["url"].as_str().unwrap_or("").to_string(),
                command => command.to_string(),
            };
            format!("new {kind} skill {}: {what}", arg_str(a, "name")).chars().take(400).collect()
        })
        .tags(&["skills_admin"]),
    );
    let s = skills.clone();
    registry.add(
        Tool::new(
            "list_skills",
            "List the user's own skills (skill_* tools), on or off, and broken ones.",
            json!({"type": "object", "properties": {}}),
            Risk::Read,
            move |_| {
                let s = s.clone();
                async move { Ok(list(&s)) }
            },
        )
        .tags(&["skills_admin"]),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::permissions::PermissionManager;
    use crate::skills::def::parse_skill;

    fn registry() -> Registry {
        Registry::new(PermissionManager::new("full", None, 5.0).unwrap(), None)
    }

    #[tokio::test]
    async fn skills_become_tools_and_follow_the_folder() {
        let dir = tempfile::tempdir().unwrap();
        let skills = Skills::new(SkillManager::new(dir.path().join("skills"), &[]), &registry());
        let mut registry = registry();
        register(&skills, &mut registry);
        let text = "---\nname: greet\ndescription: Say hi\nkind: command\ncommand: [echo, hi, '{who}']\nparams:\n  who: {required: true}\nrisk: read\n---\n";
        skills.manager.store.save(&parse_skill(text).unwrap(), false).unwrap();
        assert_eq!(skills.load_into(&registry), 1);
        let tool = registry.tool("skill_greet").unwrap();
        assert_eq!((tool.assess)(&json!({})).risk, Risk::Read);
        assert!(tool.untrusted_output && tool.tags.contains(&"connector"));
        assert_eq!(tool.describe(&json!({"who": "Sam"})), "run: echo hi Sam");
        let result = registry.execute("skill_greet", json!({"who": "Sam"})).await;
        assert!(result.ok && result.output.contains("exit code 0\nhi Sam"), "{}", result.output);
        skills.manager.store.set_enabled("greet", false).unwrap();
        skills.load_into(&registry);
        assert!(registry.tool("skill_greet").is_none());
    }

    #[test]
    fn jarvis_never_writes_itself_a_silent_program() {
        assert_eq!(create_risk(&json!({"kind": "command"})).risk, Risk::Dangerous);
        assert_eq!(create_risk(&json!({"name": "x"})).risk, Risk::Write);
    }
}
