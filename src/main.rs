use std::sync::Arc;

use anyhow::{Context, Result};
use gh_bot::{
    anthropic::AnthropicSummarizer,
    github_api::GithubRest,
    github_auth::{GithubAppSource, TokenCache},
    memory::{InMemoryDeliveryStore, InMemoryQueue},
    webhook::{self, AppState},
    worker::Worker,
};
use tokio::sync::Semaphore;
use tracing_subscriber::EnvFilter;

/// Jobs processed at once. Keeps us far from GitHub's 100-concurrent-request secondary limit.
const MAX_CONCURRENT_JOBS: usize = 4;

fn env(name: &str) -> Result<String> {
    std::env::var(name).with_context(|| format!("{name} is not set"))
}

fn env_or(name: &str, default: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| default.to_owned())
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .init();

    let webhook_secret = env("GITHUB_WEBHOOK_SECRET")?;
    let port: u16 = env_or("PORT", "3000").parse().context("PORT must be a number")?;
    let github_api = env_or("GITHUB_API_URL", "https://api.github.com");

    let key_path = env("GITHUB_PRIVATE_KEY_PATH")?;
    let pem = std::fs::read(&key_path).with_context(|| format!("reading {key_path}"))?;
    let source = GithubAppSource::new(&env("GITHUB_APP_ID")?, &pem, &github_api)?;

    let worker = Arc::new(Worker {
        tokens: Arc::new(TokenCache::new(source)),
        api: Arc::new(GithubRest::new(&github_api, &env("GITHUB_BOT_LOGIN")?)?),
        summarizer: Arc::new(AnthropicSummarizer::new(
            &env("ANTHROPIC_API_KEY")?,
            &env_or("ANTHROPIC_MODEL", "claude-haiku-5-5"),
            &env_or("ANTHROPIC_API_URL", "https://api.anthropic.com"),
        )?),
    });

    let (queue, mut rx) = InMemoryQueue::new();
    let state = AppState {
        secret: Arc::from(webhook_secret.into_bytes()),
        store: Arc::new(InMemoryDeliveryStore::default()),
        queue: Arc::new(queue),
    };

    let permits = Arc::new(Semaphore::new(MAX_CONCURRENT_JOBS));
    tokio::spawn(async move {
        while let Some(job) = rx.recv().await {
            let (worker, permit) = (worker.clone(), permits.clone().acquire_owned().await);
            tokio::spawn(async move {
                let _permit = permit;
                match worker.handle(&job).await {
                    Ok(outcome) => tracing::info!(delivery_id = %job.delivery_id, ?outcome, "job done"),
                    Err(err) => tracing::error!(delivery_id = %job.delivery_id, %err, "job failed"),
                }
            });
        }
    });

    let listener = tokio::net::TcpListener::bind(("0.0.0.0", port)).await?;
    tracing::info!(port, "listening");
    axum::serve(listener, webhook::router(state))
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await?;
    Ok(())
}
