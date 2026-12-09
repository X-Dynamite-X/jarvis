//! Quick questions to the active model outside the conversation (sorting mail, the
//! morning digest, proactive offers). Nothing is added to the chat.

use std::sync::{Arc, RwLock, Weak};

use crate::events::EventBus;
use crate::providers::{Catalog, Message, ProviderError};

pub struct QuickModel {
    catalog: Arc<Catalog>,
    current: RwLock<String>,
}

impl QuickModel {
    pub fn new(catalog: Arc<Catalog>, model: &str) -> Arc<Self> {
        Arc::new(Self { catalog, current: RwLock::new(model.into()) })
    }

    /// Follow the conversation's model: the assistant announces each change on the bus.
    pub fn follow(self: &Arc<Self>, bus: &EventBus) {
        let me: Weak<Self> = Arc::downgrade(self);
        let mut events = bus.subscribe();
        tokio::spawn(async move {
            loop {
                let event = match events.recv().await {
                    Ok(event) => event,
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(_) => break,
                };
                let Some(me) = me.upgrade() else { break };
                if let (Some("model"), Some(model)) = (event["type"].as_str(), event["model"].as_str()) {
                    me.set(model);
                }
            }
        });
    }

    pub fn set(&self, model: &str) {
        *self.current.write().unwrap() = model.into();
    }

    /// The active model, as `provider/model`.
    pub fn reference(&self) -> String {
        self.current.read().unwrap().clone()
    }

    /// A model on this machine: what it reads never leaves it.
    pub fn is_local(&self) -> bool {
        self.catalog.is_local(&self.reference())
    }

    pub async fn ask(&self, prompt: &str, max_tokens: u32) -> Result<String, ProviderError> {
        self.ask_messages(vec![Message::user(prompt)], max_tokens, "").await
    }

    /// With a system message, say; `model` overrides the active one when not empty.
    pub async fn ask_messages(&self, messages: Vec<Message>, max_tokens: u32, model: &str) -> Result<String, ProviderError> {
        let reference = if model.trim().is_empty() { self.reference() } else { model.trim().to_string() };
        self.catalog.complete(&reference, messages, max_tokens).await
    }
}
