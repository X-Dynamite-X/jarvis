//! A scripted model for tests: each request takes the next prepared answer.

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde_json::Value;

use super::{Catalog, EventStream, Provider, ProviderError, Request, StreamEvent, ToolCall, Usage};
use crate::config::Settings;

pub struct Scripted {
    rounds: Mutex<Vec<Vec<StreamEvent>>>,
    pub seen: Mutex<Vec<Request>>,
}

impl Scripted {
    pub fn new(rounds: Vec<Vec<StreamEvent>>) -> Arc<Self> {
        Arc::new(Self { rounds: Mutex::new(rounds), seen: Mutex::new(vec![]) })
    }

    /// A catalog whose only provider is this one, as `fake/m`.
    pub fn catalog(self: &Arc<Self>) -> Catalog {
        let mut settings = Settings::default();
        settings.providers.insert("fake".into(), Default::default());
        let mut catalog = Catalog::new(&settings);
        catalog.providers.insert("fake".into(), self.clone());
        catalog
    }
}

/// An answer in words.
pub fn says(text: &str) -> Vec<StreamEvent> {
    vec![StreamEvent::Delta(text.into()), StreamEvent::Done(Usage::default())]
}

/// An answer that calls one tool.
pub fn calls(name: &str, arguments: Value) -> Vec<StreamEvent> {
    let call = ToolCall { id: format!("c_{name}"), name: name.into(), arguments, signature: None };
    vec![StreamEvent::ToolCalls(vec![call]), StreamEvent::Done(Usage::default())]
}

#[async_trait]
impl Provider for Scripted {
    fn kind(&self) -> &'static str {
        "openai"
    }

    fn name(&self) -> &str {
        "fake"
    }

    async fn list_models(&self) -> Result<Vec<String>, ProviderError> {
        Ok(vec!["m".into()])
    }

    fn stream(&self, request: Request) -> EventStream {
        self.seen.lock().unwrap().push(request);
        let mut rounds = self.rounds.lock().unwrap();
        if rounds.is_empty() {
            let failed: Result<StreamEvent, ProviderError> = Err(ProviderError::new("fake", "no answer left"));
            return Box::pin(futures::stream::iter([failed]));
        }
        Box::pin(futures::stream::iter(rounds.remove(0).into_iter().map(Ok)))
    }
}
