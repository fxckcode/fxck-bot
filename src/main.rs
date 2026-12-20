use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};
use fxck_bot::{
    acp::AcpAgent,
    activity::Activity,
    anthropic::AnthropicSummarizer,
    discord,
    github_api::GithubRest,
    github_auth::{GithubAppSource, TokenCache},
    github_prs::GithubOpenPrs,
    memory::InMemoryQueue,
    ports::{Agent, DeliveryStore, JobQueue, Summarizer},
    redis_adapters::{self, RedisQueue},
    review::{ReviewService, Reviews, parse_agents},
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

fn optional_value(name: &str, value: Result<String, std::env::VarError>) -> Result<Option<String>> {
    match value {
        Ok(value) => Ok(Some(value)),
        Err(std::env::VarError::NotPresent) => Ok(None),
        Err(std::env::VarError::NotUnicode(_)) => anyhow::bail!("{name} must be valid Unicode"),
    }
}

fn acp_launch(
    env: &impl Fn(&str) -> Result<String, std::env::VarError>,
) -> Result<(String, Vec<String>)> {
    let preset = match optional_value("ACP_AGENT", env("ACP_AGENT"))?.as_deref() {
        None => None,
        Some("claude") => Some(("claude-agent-acp", &[][..])),
        Some("codex") => Some(("codex-acp", &[][..])),
        Some("opencode") => Some(("opencode", &["acp"][..])),
        Some("agy") => Some(("agy", &["acp", "--process-per-session"][..])),
        Some(_) => anyhow::bail!("ACP_AGENT must be claude, codex, opencode, or agy"),
    };
    let command = match (env("ACP_COMMAND"), preset) {
        (Err(std::env::VarError::NotPresent), Some((command, _))) => command.into(),
        (value, _) => required_value("ACP_COMMAND", value)?,
    };
    let args = match optional_value("ACP_ARGS", env("ACP_ARGS"))? {
        Some(args) => serde_json::from_str::<Vec<String>>(&args)
            .map_err(|_| anyhow::anyhow!("ACP_ARGS must be a JSON array of strings"))?,
        None => preset
            .map(|(_, args)| args.iter().map(|arg| (*arg).into()).collect())
            .unwrap_or_default(),
    };
    Ok((command, args))
}

fn review_summarizer(
    env: impl Fn(&str) -> Result<String, std::env::VarError>,
) -> Result<Arc<dyn Summarizer>> {
    match optional_value("REVIEW_BACKEND", env("REVIEW_BACKEND"))?.as_deref() {
        None | Some("api") => Ok(Arc::new(AnthropicSummarizer::new(
            &required_value("ANTHROPIC_API_KEY", env("ANTHROPIC_API_KEY"))?,
            &env("ANTHROPIC_MODEL").unwrap_or_else(|_| "claude-haiku-5-5".into()),
            &env("ANTHROPIC_API_URL").unwrap_or_else(|_| "https://api.anthropic.com".into()),
        )?)),
        Some("acp") => {
            let (command, args) = acp_launch(&env)?;
            Ok(Arc::new(AcpAgent::new(command, args)))
        }
        Some(_) => anyhow::bail!("REVIEW_BACKEND must be api or acp"),
    }
}

/// Agents offered by `/review`. `None` when reviews are not configured.
fn review_agents(
    env: impl Fn(&str) -> Result<String, std::env::VarError>,
) -> Result<Option<BTreeMap<String, Arc<dyn Agent>>>> {
    let Some(json) = optional_value("REVIEW_AGENTS", env("REVIEW_AGENTS"))?
        .filter(|json| !json.trim().is_empty())
    else {
        return Ok(None);
    };
    let agents = parse_agents(&json)?.into_iter().map(|(name, mut argv)| {
        let command = argv.remove(0);
        (
            name,
            Arc::new(AcpAgent::new(command, argv)) as Arc<dyn Agent>,
        )
    });
    Ok(Some(agents.collect()))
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
    let summarizer = review_summarizer(|name| std::env::var(name))?;
    let discord_config = discord::Config::from_env(|name| std::env::var(name))?;
    let agents = review_agents(|name| std::env::var(name))?;
    let port: u16 = env_or("PORT", "3000")
        .parse()
        .context("PORT must be a number")?;
    let github_api = env_or("GITHUB_API_URL", "https://api.github.com");

    let pem = std::fs::read(&key_path).with_context(|| format!("reading {key_path}"))?;
    let source = GithubAppSource::new(&app_id, &pem, &github_api)?;

    let tokens = Arc::new(TokenCache::new(source));
    let api = Arc::new(GithubRest::new(&github_api, &bot_login)?);
    let worker = Arc::new(Worker {
        tokens: tokens.clone(),
        api: api.clone(),
        summarizer,
    });

    let (queue, store): (Arc<dyn JobQueue>, Arc<dyn DeliveryStore>) =
        match std::env::var("REDIS_URL") {
            Ok(url) => {
                let conn = redis_adapters::connect(&url).await?;
                let queue = RedisQueue::new(conn, REDIS_PREFIX, MAX_ATTEMPTS);
                // Single consumer process: anything still "in flight" belongs to a crashed run.
                let recovered = queue.recover_in_flight().await?;
                tracing::info!(recovered, "using Redis for the queue and delivery dedupe");
                let queue = Arc::new(queue);
                (queue.clone(), queue)
            }
            Err(_) => {
                tracing::warn!(
                    "REDIS_URL not set: in-memory queue, jobs and dedupe state are lost on restart"
                );
                let queue = Arc::new(InMemoryQueue::new(MAX_ATTEMPTS));
                (queue.clone(), queue)
            }
        };
    let state = AppState {
        secret: Arc::from(webhook_secret.into_bytes()),
        store: store.clone(),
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

    if discord_config.is_none() && agents.is_some() {
        tracing::warn!("REVIEW_AGENTS is set but Discord is not, so nobody can ask for a review");
    }
    let discord_task = discord_config.map(|config| {
        let activity = Activity::new();
        let features = discord::Features {
            reviews: agents.map(|agents| {
                let (tokens, api) = (tokens.clone(), api.clone());
                Arc::new(ReviewService::new(tokens, api, agents, activity.clone()))
                    as Arc<dyn Reviews>
            }),
            prs: Arc::new(GithubOpenPrs::new(tokens, api)),
            activity,
        };
        let shutdown = stopped(stop_rx.clone());
        tokio::spawn(async move {
            // Pull request webhooks keep working without Discord.
            if let Err(err) = discord::run(config, features, shutdown).await {
                tracing::error!("Discord stopped, restart the bot to reconnect: {err:#}");
            }
        })
    });

    let listener = tokio::net::TcpListener::bind(("0.0.0.0", port)).await?;
    tracing::info!(port, "listening");
    axum::serve(listener, webhook::router(state))
        .with_graceful_shutdown(stopped(stop_rx))
        .await?;

    // HTTP is down; let in-flight jobs finish before exiting.
    runner_task.await?;
    if let Some(task) = discord_task {
        task.await?;
    }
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

    fn test_env<'a>(
        entries: &'a [(&'a str, &'a str)],
    ) -> impl Fn(&str) -> Result<String, std::env::VarError> + 'a {
        |key| {
            entries
                .iter()
                .find(|(name, _)| *name == key)
                .map(|(_, value)| (*value).into())
                .ok_or(std::env::VarError::NotPresent)
        }
    }

    #[test]
    fn api_is_the_default_and_requires_an_anthropic_key() {
        for options in [&[][..], &[("REVIEW_BACKEND", "api")][..]] {
            let err = review_summarizer(test_env(options)).err().unwrap();
            assert_eq!(err.to_string(), "ANTHROPIC_API_KEY is not set");
        }
        assert!(review_summarizer(test_env(&[("ANTHROPIC_API_KEY", "key")])).is_ok());
    }

    #[test]
    fn acp_requires_a_command_and_validates_json_arguments_but_needs_no_api_key() {
        let mut entries = vec![("REVIEW_BACKEND", "acp")];
        let err = review_summarizer(test_env(&entries)).err().unwrap();
        assert_eq!(err.to_string(), "ACP_COMMAND is not set");
        entries.push(("ACP_COMMAND", "python3"));
        assert!(review_summarizer(test_env(&entries)).is_ok());
        entries.push(("ACP_ARGS", r#"["path with spaces", "--some-arg"]"#));
        assert!(review_summarizer(test_env(&entries)).is_ok());
        entries[2].1 = r#"["private value", 12]"#;
        let err = review_summarizer(test_env(&entries)).err().unwrap();
        assert_eq!(err.to_string(), "ACP_ARGS must be a JSON array of strings");
    }

    #[test]
    fn acp_agent_presets_select_stdio_commands() {
        for (agent, expected_command, expected_args) in [
            ("claude", "claude-agent-acp", &[][..]),
            ("codex", "codex-acp", &[][..]),
            ("opencode", "opencode", &["acp"][..]),
            ("agy", "agy", &["acp", "--process-per-session"][..]),
        ] {
            let entries = [("REVIEW_BACKEND", "acp"), ("ACP_AGENT", agent)];
            let (command, args) = acp_launch(&test_env(&entries)).unwrap();
            assert_eq!(command, expected_command);
            assert_eq!(args, expected_args);
            assert!(review_summarizer(test_env(&entries)).is_ok());
        }
    }

    #[test]
    fn acp_command_and_args_override_preset_fields_independently() {
        let command_entries = [
            ("ACP_AGENT", "opencode"),
            ("ACP_COMMAND", "/path to/wrapper"),
        ];
        let (command, args) = acp_launch(&test_env(&command_entries)).unwrap();
        assert_eq!(command, "/path to/wrapper");
        assert_eq!(args, ["acp"]);

        let args_entries = [("ACP_AGENT", "agy"), ("ACP_ARGS", "[]")];
        let (command, args) = acp_launch(&test_env(&args_entries)).unwrap();
        assert_eq!(command, "agy");
        assert!(args.is_empty());
    }

    #[test]
    fn invalid_acp_agent_does_not_select_a_command() {
        let err = acp_launch(&test_env(&[("ACP_AGENT", "private value")])).unwrap_err();
        assert_eq!(
            err.to_string(),
            "ACP_AGENT must be claude, codex, opencode, or agy"
        );
    }

    #[test]
    fn review_agents_are_optional_but_never_silently_wrong() {
        let agents = |value| review_agents(test_env(&[("REVIEW_AGENTS", value)]));
        assert!(review_agents(test_env(&[])).unwrap().is_none());
        assert!(agents(" ").unwrap().is_none());
        assert_eq!(
            agents(r#"{"codex": ["codex-acp"]}"#)
                .unwrap()
                .unwrap()
                .len(),
            1
        );
        assert!(agents("codex").is_err());
    }

    #[test]
    fn invalid_backend_does_not_fall_back_to_api() {
        let err = review_summarizer(test_env(&[("REVIEW_BACKEND", "other")]))
            .err()
            .unwrap();
        assert_eq!(err.to_string(), "REVIEW_BACKEND must be api or acp");
    }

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
