use std::sync::Arc;

use anyhow::{Context, Result};
use gh_bot::{
    memory::{InMemoryDeliveryStore, InMemoryQueue},
    webhook::{self, AppState},
};
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .init();

    let secret = std::env::var("GITHUB_WEBHOOK_SECRET").context("GITHUB_WEBHOOK_SECRET is not set")?;
    let port: u16 = std::env::var("PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(3000);

    let (queue, mut rx) = InMemoryQueue::new();
    let state = AppState {
        secret: Arc::from(secret.into_bytes()),
        store: Arc::new(InMemoryDeliveryStore::default()),
        queue: Arc::new(queue),
    };

    // Placeholder worker; replaced by the real PR worker in T4.
    tokio::spawn(async move {
        while let Some(job) = rx.recv().await {
            tracing::info!(delivery_id = %job.delivery_id, event = %job.event, bytes = job.payload.len(), "job received");
        }
    });

    let listener = tokio::net::TcpListener::bind(("0.0.0.0", port)).await?;
    tracing::info!(port, "listening");
    axum::serve(listener, webhook::router(state)).await?;
    Ok(())
}
