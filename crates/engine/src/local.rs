//! Shell for local models. Nothing here runs a model yet.
//!
//! To finish it, translate `Request` into a call to Ollama's `/api/chat`:
//! - Set `options.num_ctx` on every request. Ollama's default window is small
//!   and it drops older text silently when a prompt doesn't fit.
//! - Refuse a request that won't fit instead of letting it be cut.
//! - Only talk to a loopback address (or `host.docker.internal` from Docker),
//!   so "local" always means local.
//! - Give small models a lower `Limits::max_steps`; they lose track sooner.
use crate::model::{Model, ModelError, Reply, Request};
use async_trait::async_trait;

pub struct LocalModel {
    pub model: String,
    pub base_url: String,
    pub context_window: u64,
}

#[async_trait]
impl Model for LocalModel {
    fn name(&self) -> &str {
        &self.model
    }
    fn context_window(&self) -> u64 {
        self.context_window
    }
    async fn complete(&self, _req: &Request) -> Result<Reply, ModelError> {
        Err(ModelError::NotAvailable)
    }
}
