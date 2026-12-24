//! Permission engine: every tool call has a risk; the mode decides what runs by itself.
//!
//! ```text
//! strict    everything asks
//! balanced  reading, safe actions and new documents run; changes ask
//! full      everything runs
//! ```
//!
//! A question goes to the dashboard (`confirm_request` event, answered through
//! `POST /api/confirm`) or to a confirmer set by the terminal or the voice loop. No answer
//! before the timeout means no.
//!
//! While a job runs with nobody watching ([`UNATTENDED`] is set), reading and safe actions
//! run whatever the mode, and anything else is kept for the user to approve later.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::sync::oneshot;

use crate::audit::AuditLog;
use crate::events::{now, EventBus};

/// The actions an unattended job wanted but could not do alone.
pub type Deferred = Arc<Mutex<Vec<Value>>>;

tokio::task_local! {
    /// Set while a job runs with nobody watching (a scheduled job).
    pub static UNATTENDED: Deferred;
}

tokio::task_local! {
    /// Set while a turn arrived from afar (the Telegram bot): dangerous actions are then
    /// asked on the dashboard whatever the mode, since the phone may not be in your hand.
    pub static REMOTE: ();
}

/// True inside a turn that arrived from afar.
pub fn remote() -> bool {
    REMOTE.try_with(|_| ()).is_ok()
}

/// The current unattended job's list, when there is one.
pub fn unattended() -> Option<Deferred> {
    UNATTENDED.try_with(Clone::clone).ok()
}

/// How to ask for an action.
#[derive(Debug, Clone, Copy, Default)]
pub struct Ask {
    /// Ask even when the permission mode would allow it (e.g. a call that may carry
    /// private data out after reading outside content).
    pub always: bool,
    /// A request from another agent, arriving in the middle of anything: no mode of Jarvis
    /// agreed to it, and a spoken "yes" meant for something else must not answer it, so
    /// only the dashboard does.
    pub on_screen: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum Risk {
    Read,
    Safe,
    WriteNew,
    Write,
    #[serde(rename = "danger")]
    Dangerous,
}

impl Risk {
    pub fn as_str(self) -> &'static str {
        match self {
            Risk::Read => "read",
            Risk::Safe => "safe",
            Risk::WriteNew => "write_new",
            Risk::Write => "write",
            Risk::Dangerous => "danger",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Risk::Read => "قراءة",
            Risk::Safe => "آمن",
            Risk::WriteNew => "إنشاء جديد",
            Risk::Write => "تعديل",
            Risk::Dangerous => "خطير",
        }
    }

    pub fn parse(text: &str) -> Option<Risk> {
        Some(match text {
            "read" => Risk::Read,
            "safe" => Risk::Safe,
            "write_new" => Risk::WriteNew,
            "write" => Risk::Write,
            "danger" | "dangerous" => Risk::Dangerous,
            _ => return None,
        })
    }
}

pub const MODES: &[&str] = &["strict", "balanced", "full"];

pub fn mode_label(mode: &str) -> &'static str {
    match mode {
        "strict" => "صارم — كل إجراء يحتاج تأكيد",
        "balanced" => "متوازن — القراءة والمستندات الجديدة تلقائية، والتعديل والحذف يحتاجان تأكيد",
        "full" => "كامل — كل شيء تلقائي (غير موصى به)",
        _ => "",
    }
}

pub fn auto_allowed(mode: &str, risk: Risk) -> bool {
    match mode {
        "full" => true,
        "balanced" => matches!(risk, Risk::Read | Risk::Safe | Risk::WriteNew),
        _ => false,
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ConfirmationRequest {
    pub id: String,
    pub tool: String,
    pub arguments: Value,
    pub risk: String,
    pub risk_label: String,
    pub summary: String,
    pub source: String,
    pub created_at: f64,
}

pub type Confirmer =
    Arc<dyn Fn(ConfirmationRequest) -> futures::future::BoxFuture<'static, bool> + Send + Sync>;

struct Inner {
    mode: String,
    /// Each question, and where its answer goes: (approved, who answered).
    pending: HashMap<String, (ConfirmationRequest, oneshot::Sender<(bool, String)>)>,
}

#[derive(Clone)]
pub struct PermissionManager {
    inner: Arc<Mutex<Inner>>,
    bus: Option<EventBus>,
    pub timeout: Duration,
    pub source: String,
    /// The other way to answer (the terminal or the voice), with its name for the audit.
    confirmer: Arc<Mutex<Option<(String, Confirmer)>>>,
    audit: Arc<std::sync::OnceLock<AuditLog>>,
}

impl PermissionManager {
    pub fn new(mode: &str, bus: Option<EventBus>, timeout_secs: f64) -> anyhow::Result<Self> {
        if !MODES.contains(&mode) {
            anyhow::bail!("unknown permission mode {mode:?}");
        }
        Ok(Self {
            inner: Arc::new(Mutex::new(Inner { mode: mode.into(), pending: HashMap::new() })),
            bus,
            timeout: Duration::from_secs_f64(timeout_secs.max(1.0)),
            source: "web".into(),
            confirmer: Arc::new(Mutex::new(None)),
            audit: Arc::default(),
        })
    }

    pub fn mode(&self) -> String {
        self.inner.lock().unwrap().mode.clone()
    }

    pub fn set_mode(&self, mode: &str) -> anyhow::Result<String> {
        if !MODES.contains(&mode) {
            anyhow::bail!("unknown permission mode {mode:?}");
        }
        self.inner.lock().unwrap().mode = mode.into();
        if let Some(bus) = &self.bus {
            bus.publish("permissions", json!({"mode": mode, "label": mode_label(mode)}));
        }
        Ok(mode.into())
    }

    /// Where the questions and answers are published.
    pub fn bus(&self) -> Option<&EventBus> {
        self.bus.as_ref()
    }

    /// Who else may answer, named for the audit log ("terminal", "voice").
    pub fn set_confirmer(&self, name: &str, confirmer: Option<Confirmer>) {
        *self.confirmer.lock().unwrap() = confirmer.map(|c| (name.to_string(), c));
    }

    /// Keep a lasting row of each decision.
    pub fn set_audit(&self, log: AuditLog) {
        let _ = self.audit.set(log);
    }

    pub fn audit(&self) -> Option<&AuditLog> {
        self.audit.get()
    }

    pub fn pending(&self) -> Vec<ConfirmationRequest> {
        let mut list: Vec<_> =
            self.inner.lock().unwrap().pending.values().map(|(r, _)| r.clone()).collect();
        list.sort_by(|a, b| a.created_at.total_cmp(&b.created_at));
        list
    }

    /// Answer a pending question (dashboard button). False when it is gone.
    pub fn resolve(&self, id: &str, approved: bool) -> bool {
        self.resolve_by(id, approved, "dashboard")
    }

    pub fn resolve_by(&self, id: &str, approved: bool, by: &str) -> bool {
        let found = self.inner.lock().unwrap().pending.remove(id);
        match found {
            Some((request, tx)) => {
                let _ = tx.send((approved, by.to_string()));
                self.announce(&request, approved);
                true
            }
            None => false,
        }
    }

    fn announce(&self, request: &ConfirmationRequest, approved: bool) {
        if let Some(bus) = &self.bus {
            bus.publish(
                "confirm_result",
                json!({"id": request.id, "tool": request.tool, "approved": approved}),
            );
        }
    }

    /// True when the action may run, asking the user when the mode requires it.
    pub async fn require(&self, tool: &str, arguments: &Value, risk: Risk, summary: &str) -> bool {
        self.require_with(tool, arguments, risk, summary, Ask::default()).await
    }

    pub async fn require_with(&self, tool: &str, arguments: &Value, risk: Risk, summary: &str, ask: Ask) -> bool {
        let (approved, by) = self.decide(tool, arguments, risk, summary, ask).await;
        if let Some(log) = self.audit.get() {
            log.record(crate::audit::Entry {
                kind: "approval",
                tool: tool.into(),
                arguments: arguments.clone(),
                risk: risk.as_str().into(),
                decision: if approved { "allowed" } else { "denied" }.into(),
                decided_by: by,
                detail: summary.into(),
                source: self.source.clone(),
                ..Default::default()
            })
            .await;
        }
        approved
    }

    /// Whether the action may run, and who decided: the mode, the dashboard, the
    /// terminal or the voice, a timeout. Writes no audit row (the caller does).
    pub async fn decide(&self, tool: &str, arguments: &Value, risk: Risk, summary: &str, mut ask: Ask) -> (bool, String) {
        if risk == Risk::Dangerous && remote() {
            ask.on_screen = true;
        }
        let always_ask = ask.always || ask.on_screen;
        if let Some(deferred) = unattended() {
            if matches!(risk, Risk::Read | Risk::Safe) && !always_ask {
                return (true, "auto (unattended)".into());
            }
            let summary = if summary.is_empty() { tool } else { summary };
            deferred.lock().unwrap().push(
                json!({"tool": tool, "arguments": arguments, "risk": risk.as_str(), "summary": summary}),
            );
            return (false, "unattended: waits for your approval".into());
        }
        let mode = self.mode();
        if !always_ask && auto_allowed(&mode, risk) {
            return (true, format!("auto ({mode})"));
        }
        let confirmer = self.confirmer.lock().unwrap().clone().filter(|_| !ask.on_screen);
        if self.bus.is_none() && confirmer.is_none() {
            return (false, "nobody to ask".into()); // never do something risky silently
        }
        let request = ConfirmationRequest {
            id: format!("cfm_{}", &uuid::Uuid::new_v4().simple().to_string()[..12]),
            tool: tool.into(),
            arguments: arguments.clone(),
            risk: risk.as_str().into(),
            risk_label: risk.label().into(),
            summary: if summary.is_empty() { tool.into() } else { summary.into() },
            source: self.source.clone(),
            created_at: now(),
        };
        let (tx, rx) = oneshot::channel();
        self.inner.lock().unwrap().pending.insert(request.id.clone(), (request.clone(), tx));
        if let Some(bus) = &self.bus {
            bus.publish("confirm_request", serde_json::to_value(&request).unwrap_or(json!({})));
        }
        // The dashboard and the confirmer (voice, terminal) race; the first answer wins.
        let manager = self.clone();
        let from_confirmer = confirmer.map(|(name, ask)| {
            let request = request.clone();
            tokio::spawn(async move {
                let answer = ask(request.clone()).await;
                manager.resolve_by(&request.id, answer, &name);
            })
        });
        // Also when the turn that asks is stopped: nobody is asked for nothing.
        let _question = Question { manager: self, request: &request, confirmer: from_confirmer };
        match tokio::time::timeout(self.timeout, rx).await {
            Ok(Ok(answer)) => answer,
            _ => (false, "timeout".into()),
        }
    }
}

/// A question on the screen; gone with whoever asked it.
struct Question<'a> {
    manager: &'a PermissionManager,
    request: &'a ConfirmationRequest,
    confirmer: Option<tokio::task::JoinHandle<()>>,
}

impl Drop for Question<'_> {
    fn drop(&mut self) {
        let open = self.manager.inner.lock().unwrap().pending.remove(&self.request.id).is_some();
        if open {
            self.manager.announce(self.request, false);
        }
        if let Some(task) = &self.confirmer {
            task.abort();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn modes_and_dashboard_answers() {
        let bus = EventBus::new();
        let pm = PermissionManager::new("balanced", Some(bus.clone()), 5.0).unwrap();
        assert!(pm.require("read_file", &json!({}), Risk::Read, "").await);
        let mut rx = bus.subscribe();
        let asker = pm.clone();
        let task =
            tokio::spawn(async move { asker.require("delete", &json!({}), Risk::Write, "x").await });
        let event = loop {
            let ev = rx.recv().await.unwrap();
            if ev["type"] == "confirm_request" {
                break ev;
            }
        };
        assert_eq!(pm.pending().len(), 1);
        assert!(pm.resolve(event["id"].as_str().unwrap(), true));
        assert!(task.await.unwrap());
        assert!(!pm.resolve("nope", true));
        pm.set_mode("strict").unwrap();
        assert!(pm.set_mode("weird").is_err());
    }

    #[tokio::test]
    async fn timeout_means_no_and_nobody_means_no() {
        let pm = PermissionManager::new("strict", Some(EventBus::new()), 1.0).unwrap();
        assert!(!pm.require("x", &json!({}), Risk::Read, "").await);
        assert!(pm.pending().is_empty());
        let alone = PermissionManager::new("balanced", None, 1.0).unwrap();
        assert!(!alone.require("x", &json!({}), Risk::Write, "").await);
    }

    #[tokio::test]
    async fn confirmer_answers() {
        let pm = PermissionManager::new("strict", None, 5.0).unwrap();
        pm.set_confirmer("terminal", Some(Arc::new(|r: ConfirmationRequest| {
            Box::pin(async move { r.tool == "ok" })
        })));
        assert!(pm.require("ok", &json!({}), Risk::Write, "").await);
        assert!(!pm.require("no", &json!({}), Risk::Write, "").await);
    }
}
