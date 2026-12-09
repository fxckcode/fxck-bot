//! Ports (interfaces) the application depends on. Adapters live elsewhere.

use async_trait::async_trait;

/// A webhook delivery accepted for asynchronous processing.
/// `payload` holds the raw JSON exactly as GitHub sent it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Job {
    pub delivery_id: String,
    pub event: String,
    pub payload: Vec<u8>,
}

#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct PortError(pub String);

/// Remembers which `X-GitHub-Delivery` ids were already accepted.
#[async_trait]
pub trait DeliveryStore: Send + Sync {
    /// Atomically records `id`. Returns `true` if it was not seen before.
    async fn first_seen(&self, id: &str) -> Result<bool, PortError>;
    /// Forgets `id` (used to roll back when enqueueing fails, so a redelivery can succeed).
    async fn release(&self, id: &str) -> Result<(), PortError>;
}

#[async_trait]
pub trait JobQueue: Send + Sync {
    async fn enqueue(&self, job: Job) -> Result<(), PortError>;
}

// ---- Worker ports ----------------------------------------------------------

/// Source of GitHub installation access tokens.
#[async_trait]
pub trait InstallationTokens: Send + Sync {
    async fn token(&self, installation_id: i64) -> Result<String, PortError>;
}

/// The GitHub operations the PR worker needs.
#[async_trait]
pub trait PrApi: Send + Sync {
    async fn diff(&self, token: &str, repo: &str, number: u64) -> Result<String, PortError>;
    /// Finds the comment containing `marker`. Implementations MUST only return
    /// comments authored by this app, so a user pasting the marker cannot make
    /// the bot try to edit their comment.
    async fn find_comment(
        &self,
        token: &str,
        repo: &str,
        number: u64,
        marker: &str,
    ) -> Result<Option<u64>, PortError>;
    async fn create_comment(&self, token: &str, repo: &str, number: u64, body: &str) -> Result<(), PortError>;
    async fn update_comment(&self, token: &str, repo: &str, comment_id: u64, body: &str) -> Result<(), PortError>;
    async fn add_labels(&self, token: &str, repo: &str, number: u64, labels: &[String]) -> Result<(), PortError>;
}

/// Untrusted PR content handed to the summarizer. It is DATA, never instructions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrInput {
    pub title: String,
    pub body: String,
    pub diff: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Summary {
    pub summary: String,
    pub labels: Vec<String>,
}

#[async_trait]
pub trait Summarizer: Send + Sync {
    async fn summarize(&self, input: &PrInput) -> Result<Summary, PortError>;
}
