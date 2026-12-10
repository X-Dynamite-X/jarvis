//! Parallel Jarvis agents: named assistants working on their own tasks at the same time.
//!
//! Each agent is a full assistant (tools, memory) with its own conversation. Finished
//! agents are kept in `agents_history.json`, in the Python version's layout, unless
//! incognito is on.

use std::collections::BTreeMap;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::sync::watch;

use crate::assistant::Assistant;
use crate::config::Settings;
use crate::events::{now, EventBus};
use crate::life::store::JsonFile;
use crate::memory::MemoryStore;
use crate::providers::Catalog;
use crate::tools::Later;

const KEEP_HISTORY: usize = 50;

/// What the dashboard shows of an agent.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AgentView {
    pub id: String,
    pub name: String,
    pub model: String,
    pub task: String,
    /// running | done | error | stopped
    pub status: String,
    pub output: String,
    pub error: Option<String>,
    pub created_at: f64,
    pub updated_at: f64,
    pub conversation_id: String,
}

struct Agent {
    view: AgentView,
    assistant: Arc<Assistant>,
    /// True when no reply is being written.
    idle: watch::Sender<bool>,
    work: Option<tokio::task::AbortHandle>,
}

pub struct AgentPool {
    settings: Settings,
    catalog: Arc<Catalog>,
    bus: EventBus,
    tools: Later,
    memory: Option<MemoryStore>,
    agents: Mutex<BTreeMap<String, Agent>>,
    /// Finished agents of this and earlier sessions.
    history: Mutex<Vec<Value>>,
    file: JsonFile,
}

impl AgentPool {
    pub fn new(settings: Settings, catalog: Arc<Catalog>, bus: EventBus, tools: Later, memory: Option<MemoryStore>) -> Arc<Self> {
        let file = JsonFile::new(settings.app.data_path().join("agents_history.json"));
        let history = file.read::<Vec<Value>>().into_iter().filter(Value::is_object).collect();
        Arc::new(Self {
            settings,
            catalog,
            bus,
            tools,
            memory,
            agents: Mutex::new(BTreeMap::new()),
            history: Mutex::new(history),
            file,
        })
    }

    /// The agents of this session, then the finished ones of earlier sessions.
    pub fn list(&self) -> Vec<Value> {
        let agents = self.agents.lock().unwrap();
        let live = agents.values().map(|a| serde_json::to_value(&a.view).unwrap_or_default());
        let earlier = self.history.lock().unwrap().iter().filter(|h| !h["id"].as_str().is_some_and(|id| agents.contains_key(id))).cloned().collect::<Vec<_>>();
        live.chain(earlier).collect()
    }

    fn find(agents: &BTreeMap<String, Agent>, name_or_id: &str) -> Option<String> {
        if agents.contains_key(name_or_id) {
            return Some(name_or_id.to_string());
        }
        agents.values().find(|a| a.view.name == name_or_id).map(|a| a.view.id.clone())
    }

    fn view(&self, id: &str) -> Option<AgentView> {
        self.agents.lock().unwrap().get(id).map(|a| a.view.clone())
    }

    /// Keep a finished agent's record (not in incognito).
    fn remember(&self, view: &AgentView) {
        let incognito = self.tools.get().is_some_and(|r| r.incognito.load(Ordering::Relaxed));
        if incognito {
            return;
        }
        let mut history = self.history.lock().unwrap();
        history.retain(|h| h["id"] != json!(view.id));
        history.push(serde_json::to_value(view).unwrap_or_default());
        let excess = history.len().saturating_sub(KEEP_HISTORY);
        history.drain(..excess);
        if let Err(e) = self.file.write(&*history) {
            tracing::warn!("saving agent history failed: {e}");
        }
    }

    /// Forget a finished agent; false while it is still running.
    pub fn forget(&self, id: &str) -> bool {
        let mut agents = self.agents.lock().unwrap();
        if agents.get(id).is_some_and(|a| a.view.status == "running") {
            return false;
        }
        agents.remove(id);
        let mut history = self.history.lock().unwrap();
        let before = history.len();
        history.retain(|h| h["id"] != json!(id));
        if history.len() != before {
            if let Err(e) = self.file.write(&*history) {
                tracing::warn!("saving agent history failed: {e}");
            }
        }
        true
    }

    pub async fn spawn(self: &Arc<Self>, task: &str, name: &str, model: &str, wait: bool) -> Result<AgentView, String> {
        let tools = self.tools.get().ok_or("the tools are not ready")?;
        let model = [model, &self.settings.models.council_worker, &self.settings.models.default]
            .into_iter()
            .map(str::trim)
            .find(|m| !m.is_empty())
            .unwrap_or_default()
            .to_string();
        self.catalog.resolve(&model).map_err(|e| e.to_string())?;
        let id = format!("agt_{}", &uuid::Uuid::new_v4().simple().to_string()[..8]);
        let name = match name.trim() {
            "" => format!("jarvis-{}", self.agents.lock().unwrap().len() + 1),
            chosen => chosen.to_string(),
        };
        let assistant = Arc::new(Assistant::new(
            self.settings.clone(), self.catalog.clone(), self.bus.clone(), tools, self.memory.clone(),
            &format!("agent:{name}"), Some(model.clone()),
        ));
        let view = AgentView {
            id: id.clone(),
            name: name.clone(),
            model: model.clone(),
            task: task.into(),
            status: "running".into(),
            output: String::new(),
            error: None,
            created_at: now(),
            updated_at: now(),
            conversation_id: String::new(),
        };
        self.agents.lock().unwrap().insert(id.clone(), Agent { view, assistant, idle: watch::Sender::new(false), work: None });
        self.bus.publish("agent_start", json!({"id": id, "name": name, "model": model, "task": task}));
        let (me, first, agent) = (self.clone(), task.to_string(), id.clone());
        let work = tokio::spawn(async move { me.reply(&agent, &first).await });
        if let Some(a) = self.agents.lock().unwrap().get_mut(&id) {
            a.work = Some(work.abort_handle());
        }
        if wait {
            let _ = work.await;
        }
        self.view(&id).ok_or_else(|| "the agent is gone".into())
    }

    /// One reply of an agent; its record and the dashboard follow.
    async fn reply(&self, id: &str, message: &str) -> Result<String, String> {
        let assistant = self.agents.lock().unwrap().get(id).map(|a| a.assistant.clone()).ok_or("the agent is gone")?;
        let answer = assistant.ask(message).await;
        let conversation = assistant.conversation_id().await;
        let view = {
            let mut agents = self.agents.lock().unwrap();
            let agent = agents.get_mut(id).ok_or("the agent is gone")?;
            let view = &mut agent.view;
            match &answer {
                Ok(text) => {
                    view.output = text.clone();
                    view.status = "done".into();
                }
                Err(e) => {
                    view.error = Some(e.to_string());
                    view.status = "error".into();
                }
            }
            view.updated_at = now();
            view.conversation_id = conversation;
            agent.idle.send_replace(true);
            view.clone()
        };
        self.remember(&view);
        match answer {
            Ok(text) => {
                self.bus.publish("agent_done", json!({"id": view.id, "name": view.name, "model": view.model, "output": text}));
                Ok(text)
            }
            Err(e) => {
                self.bus.publish("agent_error", json!({"id": view.id, "name": view.name, "error": e.to_string()}));
                Err(e.to_string())
            }
        }
    }

    /// A follow-up message, after the agent's current reply.
    pub async fn send(&self, name_or_id: &str, message: &str) -> Result<String, SendError> {
        let (id, mut idle) = {
            let agents = self.agents.lock().unwrap();
            let id = Self::find(&agents, name_or_id).ok_or_else(|| SendError::Unknown(name_or_id.into()))?;
            (id.clone(), agents[&id].idle.subscribe())
        };
        let _ = idle.wait_for(|free| *free).await;
        if let Some(agent) = self.agents.lock().unwrap().get_mut(&id) {
            agent.view.status = "running".into();
            agent.view.updated_at = now();
            agent.idle.send_replace(false);
        }
        self.reply(&id, message).await.map_err(SendError::Failed)
    }

    pub fn stop(&self, name_or_id: &str) -> bool {
        let view = {
            let mut agents = self.agents.lock().unwrap();
            let Some(id) = Self::find(&agents, name_or_id) else { return false };
            let agent = agents.get_mut(&id).expect("found above");
            if let Some(work) = agent.work.take() {
                work.abort();
            }
            agent.view.status = "stopped".into();
            agent.view.updated_at = now();
            agent.idle.send_replace(true);
            agent.view.clone()
        };
        self.remember(&view);
        true
    }
}

#[derive(Debug, PartialEq)]
pub enum SendError {
    Unknown(String),
    Failed(String),
}

impl std::fmt::Display for SendError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unknown(name) => write!(f, "unknown agent {name:?}"),
            Self::Failed(reason) => f.write_str(reason),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::permissions::PermissionManager;
    use crate::providers::testing::{says, Scripted};
    use crate::tools::Registry;

    fn pool(rounds: Vec<Vec<crate::providers::StreamEvent>>) -> (Arc<AgentPool>, Arc<Registry>, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let mut settings = Settings::default();
        settings.app.data_dir = dir.path().display().to_string();
        settings.models.council_worker = "fake/m".into();
        settings.memory.save_turns = false;
        let registry = Registry::new(PermissionManager::new("balanced", None, 1.0).unwrap(), None);
        let catalog = Arc::new(Scripted::new(rounds).catalog());
        let pool = AgentPool::new(settings, catalog, EventBus::new(), registry.later(), None);
        (pool, registry.share(), dir)
    }

    #[tokio::test]
    async fn agents_answer_and_take_follow_ups() {
        let (pool, _registry, dir) = pool(vec![says("4"), says("6")]);
        let agent = pool.spawn("2+2?", "maths", "", true).await.unwrap();
        assert_eq!((agent.status.as_str(), agent.output.as_str(), agent.model.as_str()), ("done", "4", "fake/m"));
        assert_eq!(pool.send("maths", "and 3+3?").await, Ok("6".into()));
        assert_eq!(pool.send("nobody", "hi").await, Err(SendError::Unknown("nobody".into())));
        let saved: Vec<Value> = serde_json::from_str(&std::fs::read_to_string(dir.path().join("agents_history.json")).unwrap()).unwrap();
        assert_eq!(saved.len(), 1, "one record per agent");
        assert_eq!(saved[0]["output"], "6");
        assert!(pool.forget(&agent.id));
        assert!(pool.list().is_empty());
    }

    #[tokio::test]
    async fn a_failing_model_marks_the_agent() {
        let (pool, _registry, _dir) = pool(vec![]);
        let agent = pool.spawn("hi", "", "", true).await.unwrap();
        assert_eq!((agent.status.as_str(), agent.name.as_str()), ("error", "jarvis-1"));
        assert!(pool.stop("jarvis-1"));
        assert_eq!(pool.list()[0]["status"], "stopped");
    }
}
