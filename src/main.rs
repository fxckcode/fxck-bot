use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};
use fxck_bot::{
    anthropic::AnthropicSummarizer,
    github_api::GithubRest,
    github_auth::{GithubAppSource, TokenCache},
    memory::{InMemoryDeliveryStore, InMemoryQueue},
    ports::{DeliveryStore, JobQueue},
    redis_adapters::{self, RedisDeliveryStore, RedisQueue},
    runner::{Runner, default_backoff},
    webhook::{self, AppState},
    worker::Worker,
};
use tokio::sync::watch;
use tracing_subscriber::EnvFilter;

/// Jobs processed at once. Keeps us far from GitHub's 100-concurrent-request secondary limit.
const MAX_CONCURRENT_JOBS: usize = 4;
/// Deliveries of one job before it is dead-lettered.
const MAX_ATTEMPTS: u32 = 3;
/// Key prefix for everything this bot stores in Redis.
const REDIS_PREFIX: &str = "fxckbot";

fn required_env(name: &str) -> Result<String> {
    required_value(name, std::env::var(name))
}

fn required_value(name: &str, value: Result<String, std::env::VarError>) -> Result<String> {
    let value = match value {
        Ok(value) => value,
        Err(std::env::VarError::NotPresent) => anyhow::bail!("{name} is not set"),
        Err(std::env::VarError::NotUnicode(_)) => anyhow::bail!("{name} must be valid Unicode"),
    };
    anyhow::ensure!(!value.trim().is_empty(), "{name} must not be blank");
    Ok(value)
}

fn env_or(name: &str, default: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| default.to_owned())
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .init();

    let webhook_secret = required_env("GITHUB_WEBHOOK_SECRET")?;
    let app_id = required_env("GITHUB_APP_ID")?;
    let key_path = required_env("GITHUB_PRIVATE_KEY_PATH")?;
    let bot_login = required_env("GITHUB_BOT_LOGIN")?;
    let anthropic_key = required_env("ANTHROPIC_API_KEY")?;
    let port: u16 = env_or("PORT", "3000")
        .parse()
        .context("PORT must be a number")?;
    let github_api = env_or("GITHUB_API_URL", "https://api.github.com");

    let pem = std::fs::read(&key_path).with_context(|| format!("reading {key_path}"))?;
    let source = GithubAppSource::new(&app_id, &pem, &github_api)?;

    let worker = Arc::new(Worker {
        tokens: Arc::new(TokenCache::new(source)),
        api: Arc::new(GithubRest::new(&github_api, &bot_login)?),
        summarizer: Arc::new(AnthropicSummarizer::new(
            &anthropic_key,
            &env_or("ANTHROPIC_MODEL", "claude-haiku-5-5"),
            &env_or("ANTHROPIC_API_URL", "https://api.anthropic.com"),
        )?),
    });

    let (queue, store): (Arc<dyn JobQueue>, Arc<dyn DeliveryStore>) =
        match std::env::var("REDIS_URL") {
            Ok(url) => {
                let conn = redis_adapters::connect(&url).await?;
                let queue = RedisQueue::new(conn.clone(), REDIS_PREFIX, MAX_ATTEMPTS);
                // Single consumer process: anything still "in flight" belongs to a crashed run.
                let recovered = queue.recover_in_flight().await?;
                tracing::info!(recovered, "using Redis for the queue and delivery dedupe");
                (
                    Arc::new(queue),
                    Arc::new(RedisDeliveryStore::new(conn, REDIS_PREFIX)),
                )
            }
            Err(_) => {
                tracing::warn!(
                    "REDIS_URL not set: in-memory queue, jobs and dedupe state are lost on restart"
                );
                (
                    Arc::new(InMemoryQueue::new(MAX_ATTEMPTS)),
                    Arc::new(InMemoryDeliveryStore::default()),
                )
            }
        };
    let state = AppState {
        secret: Arc::from(webhook_secret.into_bytes()),
        store: store.clone(),
        queue: queue.clone(),
    };

    // One signal fans out to the HTTP server and the job runner.
    let (stop_tx, stop_rx) = watch::channel(false);
    tokio::spawn(async move {
        shutdown_signal().await;
        tracing::info!("shutdown signal received");
        let _ = stop_tx.send(true);
    });
    let stopped = |mut rx: watch::Receiver<bool>| async move {
        let _ = rx.wait_for(|stop| *stop).await;
    };

    let runner = Runner {
        queue,
        store,
        handler: worker,
        concurrency: MAX_CONCURRENT_JOBS,
        backoff: default_backoff,
        poll: Duration::from_secs(1),
    };
    let runner_task = tokio::spawn({
        let shutdown = stopped(stop_rx.clone());
        async move { runner.run(shutdown).await }
    });

    let listener = tokio::net::TcpListener::bind(("0.0.0.0", port)).await?;
    tracing::info!(port, "listening");
    axum::serve(listener, webhook::router(state))
        .with_graceful_shutdown(stopped(stop_rx))
        .await?;

    // HTTP is down; let in-flight jobs finish before exiting.
    runner_task.await?;
    Ok(())
}

/// Completes on Ctrl+C, or on SIGTERM where available (what container orchestrators send).
async fn shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let mut term = signal(SignalKind::terminate()).expect("install SIGTERM handler");
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = term.recv() => {}
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_required_value_is_rejected() {
        let err = required_value("REQUIRED", Err(std::env::VarError::NotPresent)).unwrap_err();
        assert_eq!(err.to_string(), "REQUIRED is not set");
    }

    #[test]
    fn blank_required_values_are_rejected_without_echoing_them() {
        for value in ["", "  ", "\t\n", "\u{2003}"] {
            let err = required_value("REQUIRED", Ok(value.into())).unwrap_err();
            assert_eq!(err.to_string(), "REQUIRED must not be blank");
        }
    }

    #[test]
    fn valid_required_value_is_preserved() {
        let value = "  value\t";
        assert_eq!(required_value("REQUIRED", Ok(value.into())).unwrap(), value);
    }

    #[test]
    fn invalid_unicode_is_rejected_without_echoing_the_value() {
        let err = required_value(
            "REQUIRED",
            Err(std::env::VarError::NotUnicode("private value".into())),
        )
        .unwrap_err();
        assert_eq!(format!("{err:?}"), "REQUIRED must be valid Unicode");
    }
}
