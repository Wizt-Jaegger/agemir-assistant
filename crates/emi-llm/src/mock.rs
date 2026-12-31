//! Deterministic offline mock provider for unit and integration testing.

use std::collections::VecDeque;

use serde_json::Value;

use crate::traits::{ModelError, TurnModel};

/// Single call captured by [`MockProvider`].
#[derive(Debug, Clone, PartialEq)]
pub struct MockCall {
    pub system: String,
    pub user: String,
    pub schema: Value,
}

/// Scripted [`TurnModel`] that records every prompt and schema it receives.
#[derive(Debug, Default)]
pub struct MockProvider {
    replies: VecDeque<Result<String, ModelError>>,
    calls: Vec<MockCall>,
}

impl MockProvider {
    /// Creates a [`MockProvider`] queued with successful string replies.
    pub fn new(replies: impl IntoIterator<Item = String>) -> Self {
        Self {
            replies: replies.into_iter().map(Ok).collect(),
            calls: Vec::new(),
        }
    }

    /// Creates a [`MockProvider`] queued with arbitrary `Result` replies.
    pub fn from_results(replies: impl IntoIterator<Item = Result<String, ModelError>>) -> Self {
        Self {
            replies: replies.into_iter().collect(),
            calls: Vec::new(),
        }
    }

    /// Queues an additional successful reply at the back of the FIFO queue.
    pub fn push_reply(&mut self, reply: impl Into<String>) {
        self.replies.push_back(Ok(reply.into()));
    }

    /// Queues an error reply at the back of the FIFO queue.
    pub fn push_error(&mut self, err: ModelError) {
        self.replies.push_back(Err(err));
    }

    /// Returns all `(system, user, schema)` calls captured so far in order.
    pub fn calls(&self) -> &[MockCall] {
        &self.calls
    }
}

impl TurnModel for MockProvider {
    fn complete(&mut self, system: &str, user: &str, schema: &Value) -> Result<String, ModelError> {
        self.calls.push(MockCall {
            system: system.to_string(),
            user: user.to_string(),
            schema: schema.clone(),
        });
        self.replies
            .pop_front()
            .unwrap_or_else(|| Err(ModelError::new("MockProvider has no remaining replies")))
    }
}
