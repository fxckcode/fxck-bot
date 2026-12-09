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
