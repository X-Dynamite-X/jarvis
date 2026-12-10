//! Meta tools: switch the model, change the permission mode or incognito, list the models,
//! and steer the parallel agents.

use std::sync::{Arc, OnceLock, Weak};

use serde_json::{json, Value};

use super::{arg_bool, arg_str, schema, Assessment, Later, Registry, Tool};
use crate::agents::pool::AgentPool;
use crate::assistant::Assistant;
use crate::config::ModelsConfig;
use crate::connectors::agents::agent_for;
use crate::permissions::Risk;
use crate::providers::Catalog;

/// What the meta tools reach. The assistant exists after the registry: it is attached later.
pub struct Meta {
    models: ModelsConfig,
    providers: Vec<String>,
    catalog: Arc<Catalog>,
    pool: Arc<AgentPool>,
    tools: Later,
    assistant: OnceLock<Weak<Assistant>>,
}

impl Meta {
    pub fn new(models: ModelsConfig, catalog: Arc<Catalog>, pool: Arc<AgentPool>, tools: Later) -> Arc<Self> {
        let providers = catalog.providers.keys().cloned().collect();
        Arc::new(Self { models, providers, catalog, pool, tools, assistant: OnceLock::new() })
    }

    pub fn attach(&self, assistant: &Arc<Assistant>) {
        let _ = self.assistant.set(Arc::downgrade(assistant));
    }

    async fn switch_model(&self, args: Value) -> Result<String, String> {
        let target = arg_str(&args, "model");
        if target.trim().is_empty() {
            return Ok("error: model is required".into());
        }
        let reference = model_reference(&target, &arg_str(&args, "submodel"), &self.models, &self.providers);
        let Some(assistant) = self.assistant.get().and_then(Weak::upgrade) else {
            return Ok("error: no active conversation".into());
        };
        Ok(match assistant.set_model(&reference).await {
            Ok(model) => format!("switched active model to {model}"),
            Err(e) => format!("error switching model: {e}"),
        })
    }

    fn set_permission_mode(&self, args: Value) -> String {
        let mode = match arg_str(&args, "mode").trim().to_lowercase().as_str() {
            "متوازن" => "balanced".to_string(),
            "صارم" => "strict".to_string(),
            "كامل" => "full".to_string(),
            other => other.to_string(),
        };
        let Some(registry) = self.tools.get() else { return "error: the tools are not ready".into() };
        match registry.permissions.set_mode(&mode) {
            Ok(_) => format!("permission mode set to {mode}"),
            Err(e) => format!("error: {e}"),
        }
    }

    async fn list_models(&self) -> String {
        self.catalog
            .list_models()
            .await
            .iter()
            .map(|p| {
                let models = if p.models.is_empty() {
                    "no models found".to_string()
                } else {
                    p.models.iter().take(30).cloned().collect::<Vec<_>>().join(", ")
                };
                let error = p.error.as_ref().map(|e| format!(" (error: {e})")).unwrap_or_default();
                format!("{}: {models}{error}{}", p.name, cli_submodels(p))
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    async fn spawn_agent(&self, args: Value) -> Result<String, String> {
        let task = arg_str(&args, "task");
        if task.trim().is_empty() {
            return Ok("error: task is required".into());
        }
        let wait = arg_bool(&args, "wait", false);
        let agent = self.pool.spawn(task.trim(), &arg_str(&args, "name"), &arg_str(&args, "model"), wait).await?;
        let detail = if wait { agent.output } else { "running".into() };
        Ok(format!("agent {} ({}) is {}: {detail}", agent.name, agent.id, agent.status))
    }

    fn list_agents(&self) -> String {
        let agents = self.pool.list();
        if agents.is_empty() {
            return "no parallel agents are running".into();
        }
        agents
            .iter()
            .map(|a| format!("{} ({}) — {} — {}", text(&a["name"]), text(&a["id"]), text(&a["status"]), text(&a["model"])))
            .collect::<Vec<_>>()
            .join("\n")
    }

    async fn message_agent(&self, args: Value) -> Result<String, String> {
        let (agent, message) = (arg_str(&args, "agent"), arg_str(&args, "message"));
        if agent.trim().is_empty() || message.trim().is_empty() {
            return Ok("error: agent and message are required".into());
        }
        self.pool.send(agent.trim(), message.trim()).await.map_err(|e| e.to_string())
    }
}

/// A coding-agent provider's well-known sub-models, a few per agent: "id(tier)".
fn cli_submodels(provider: &crate::providers::ProviderModels) -> String {
    let Some(catalog) = provider.details.as_ref().and_then(|d| d.get("catalog")) else { return String::new() };
    let tiers: Vec<String> = provider
        .models
        .iter()
        .filter_map(|name| {
            let service = if name == "default" { &provider.name } else { name };
            let entries = catalog[service.as_str()].as_array().filter(|e| !e.is_empty())?;
            let sample: Vec<String> = entries.iter().take(6).map(|e| format!("{}({})", text(&e["id"]), text(&e["tier"]))).collect();
            Some(format!("{name}[{}]", sample.join(", ")))
        })
        .collect();
    if tiers.is_empty() { String::new() } else { format!("\n  CLI sub-models: {}", tiers.join("; ")) }
}

fn text(value: &Value) -> &str {
    value.as_str().unwrap_or("")
}

/// The model reference a request names: a role shortcut ("fast", "ذكي", "local"…), a coding
/// agent ("claude", "كوديكس", "codex:o3", "claude/opus") or `provider/model`, with an
/// optional model inside the provider (or the agent).
pub fn model_reference(target: &str, submodel: &str, models: &ModelsConfig, providers: &[String]) -> String {
    let target = target.trim();
    let mut reference = match target.to_lowercase().as_str() {
        "fast" | "voice_fast" | "سريع" => models.voice_fast.clone(),
        "smart" | "voice_smart" | "ذكي" => models.voice_smart.clone(),
        "default" | "local" | "محلي" | "المحلي" | "افتراضي" => models.default.clone(),
        word => match agent_for(word) {
            Some(agent) => format!("cli/{}", agent.name),
            None => target.to_string(),
        },
    };
    // An agent written as one word may carry its model: "codex:o3", "claude/opus".
    let one_word = |word: &str| word.is_ascii() && !word.contains(' ');
    if !reference.contains('/') {
        if let Some((head, sub)) = reference.split_once(':') {
            if let Some(agent) = agent_for(head).filter(|_| one_word(head)) {
                reference = format!("cli/{}/{}", agent.name, sub.trim());
            }
        }
    } else if let Some((head, _)) = reference.split_once('/') {
        if agent_for(head).is_some() && one_word(head) && providers.iter().any(|p| p == "cli") {
            reference = format!("cli/{reference}");
        }
    }
    let submodel = submodel.trim();
    if !submodel.is_empty() {
        if let Some((provider, rest)) = reference.split_once('/') {
            reference = if provider == "cli" {
                let service = rest.split('/').next().unwrap_or("").split(':').next().unwrap_or("");
                format!("cli/{service}/{submodel}")
            } else {
                format!("{provider}/{submodel}")
            };
        } else if providers.contains(&reference) {
            reference = format!("{reference}/{submodel}");
        }
    }
    reference
}

fn mode_risk(args: &Value) -> Assessment {
    Assessment::of(if arg_str(args, "mode") == "full" { Risk::Dangerous } else { Risk::Safe })
}

pub fn register(meta: &Arc<Meta>, registry: &mut Registry) {
    let m = meta.clone();
    registry.add(
        Tool::new("switch_model", "Switch Jarvis's active AI model. Accepts 'provider/model' \
            (e.g. 'ollama/qwen3:8b', 'openrouter/google/gemini-2.5-pro') or shortcuts ('fast', 'smart', 'local').",
            schema(json!({
                "model": {"type": "string", "description": "provider/model reference or shortcut (fast|smart|local)"},
                "submodel": {"type": "string", "description": "Optional model inside the provider"}}), &["model"]),
            Risk::Safe,
            move |a| {
                let m = m.clone();
                async move { m.switch_model(a).await }
            })
            .with_summary(|a| format!("تبديل الموديل إلى {}", arg_str(a, "model")))
            .tags(&["meta"]),
    );
    let m = meta.clone();
    registry.add(
        Tool::new("set_permission_mode", "Change Jarvis's permission mode: strict, balanced, or full.",
            schema(json!({"mode": {"type": "string", "enum": ["strict", "balanced", "full"]}}), &["mode"]),
            Risk::Safe,
            move |a| {
                let m = m.clone();
                async move { Ok(m.set_permission_mode(a)) }
            })
            .with_assess(mode_risk)
            .with_summary(|a| format!("تغيير وضع الصلاحيات إلى {}", arg_str(a, "mode")))
            .tags(&["meta"]),
    );
    let tools = meta.tools.clone();
    registry.add(
        Tool::new("set_incognito", "Turn incognito mode on or off. While on, nothing is saved or recalled \
            and the screen cannot be read.",
            schema(json!({"on": {"type": "boolean"}}), &["on"]), Risk::Safe,
            move |a| {
                let tools = tools.clone();
                async move {
                    let on = arg_bool(&a, "on", true);
                    let registry = tools.get().ok_or("the tools are not ready")?;
                    registry.set_incognito(on);
                    Ok(format!("incognito mode is {}", if on { "on" } else { "off" }))
                }
            })
            .tags(&["meta"]),
    );
    let m = meta.clone();
    registry.add(
        Tool::new("list_available_models", "List configured and currently available AI models.",
            schema(json!({}), &[]), Risk::Safe,
            move |_| {
                let m = m.clone();
                async move { Ok(m.list_models().await) }
            })
            .tags(&["meta"]),
    );
    register_agents(meta, registry);
}

fn register_agents(meta: &Arc<Meta>, registry: &mut Registry) {
    let m = meta.clone();
    registry.add(
        Tool::new("spawn_agent", "Start a parallel Jarvis agent on an independent task.",
            schema(json!({"task": {"type": "string"}, "name": {"type": "string"}, "model": {"type": "string"},
                          "wait": {"type": "boolean"}}), &["task"]),
            Risk::Safe,
            move |a| {
                let m = m.clone();
                async move { m.spawn_agent(a).await }
            })
            .with_summary(|a| format!("تشغيل وكيل: {}", arg_str(a, "task").chars().take(80).collect::<String>()))
            .tags(&["meta", "agents"]),
    );
    let m = meta.clone();
    registry.add(
        Tool::new("list_agents", "List the status and output of parallel Jarvis agents.",
            schema(json!({}), &[]), Risk::Safe,
            move |_| {
                let m = m.clone();
                async move { Ok(m.list_agents()) }
            })
            .tags(&["meta", "agents"]),
    );
    let m = meta.clone();
    registry.add(
        Tool::new("message_agent", "Send a follow-up message to a completed parallel Jarvis agent.",
            schema(json!({"agent": {"type": "string"}, "message": {"type": "string"}}), &["agent", "message"]),
            Risk::Safe,
            move |a| {
                let m = m.clone();
                async move { m.message_agent(a).await }
            })
            .tags(&["meta", "agents"]),
    );
    let m = meta.clone();
    registry.add(
        Tool::new("stop_agent", "Stop a running parallel Jarvis agent.",
            schema(json!({"agent": {"type": "string"}}), &["agent"]), Risk::Safe,
            move |a| {
                let m = m.clone();
                async move {
                    let target = arg_str(&a, "agent");
                    if target.trim().is_empty() {
                        return Ok("error: agent is required".into());
                    }
                    let found = m.pool.stop(target.trim());
                    Ok(format!("agent {target} {}", if found { "stopped" } else { "was not found" }))
                }
            })
            .tags(&["meta", "agents"]),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_references_from_shortcuts() {
        let models = ModelsConfig::default();
        let providers = vec!["ollama".to_string(), "openrouter".to_string()];
        assert_eq!(model_reference("ذكي", "", &models, &providers), models.voice_smart);
        assert_eq!(model_reference("Local", "", &models, &providers), models.default);
        assert_eq!(model_reference("ollama/qwen3:8b", "llama3", &models, &providers), "ollama/llama3");
        assert_eq!(model_reference("openrouter", "google/gemini", &models, &providers), "openrouter/google/gemini");
        assert_eq!(model_reference("mystery", "x", &models, &providers), "mystery");
        // Coding agents, by any of their names.
        assert_eq!(model_reference("كلود", "", &models, &providers), "cli/claude");
        assert_eq!(model_reference("antigravity", "gemini-4", &models, &providers), "cli/agy/gemini-4");
        assert_eq!(model_reference("codex:o3", "", &models, &providers), "cli/codex/o3");
        assert_eq!(model_reference("claude/opus", "", &models, &providers), "claude/opus");
        let with_cli = vec!["cli".to_string()];
        assert_eq!(model_reference("claude/opus", "", &models, &with_cli), "cli/claude/opus");
        assert_eq!(model_reference("cli/claude:opus/x", "sonnet", &models, &with_cli), "cli/claude/sonnet");
    }
}
