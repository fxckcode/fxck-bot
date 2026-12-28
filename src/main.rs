use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};
use fxck_bot::{
    acp::AcpAgent,
    activity::Activity,
    anthropic::AnthropicSummarizer,
    config,
    dashboard::{
        self, Backend, Dashboard, Sources,
        settings::{self, public_address, public_command},
    },
    discord,
    github_api::GithubRest,
    github_auth::{GithubAppSource, TokenCache},
    github_prs::GithubOpenPrs,
    history::History,
    memory::InMemoryQueue,
    poll::Poller,
    ports::{Agent, DeliveryStore, JobQueue, NoHistory, QueueAdmin, Recorder, Summarizer},
    redis_adapters::{self, RedisQueue},
    releases::Announcer,
    review::{ReviewService, Reviews, parse_agents},
    runner::{JobHandler, Runner, default_backoff},
    setup,
    triage::{RoutedWorker, Triage},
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

fn required_value(name: &str, value: Result<String, std::env::VarError>) -> Result<String> {
    let value = match value {
        Ok(value) => value,
        Err(std::env::VarError::NotPresent) => anyhow::bail!("{name} is not set"),
        Err(std::env::VarError::NotUnicode(_)) => anyhow::bail!("{name} must be valid Unicode"),
    };
    anyhow::ensure!(!value.trim().is_empty(), "{name} must not be blank");
    Ok(value)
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
            &env("ANTHROPIC_MODEL").unwrap_or_else(|_| DEFAULT_MODEL.into()),
            &env("ANTHROPIC_API_URL").unwrap_or_else(|_| DEFAULT_ANTHROPIC_API.into()),
        )?)),
        Some("acp") => {
            let (command, args) = acp_launch(&env)?;
            Ok(Arc::new(AcpAgent::new(command, args)))
        }
        Some(_) => anyhow::bail!("REVIEW_BACKEND must be api or acp"),
    }
}

const DEFAULT_MODEL: &str = "claude-haiku-5-5";
const DEFAULT_ANTHROPIC_API: &str = "https://api.anthropic.com";
const DEFAULT_GITHUB_API: &str = "https://api.github.com";

/// Whether nothing about GitHub has been configured yet.
fn is_fresh_install(env: impl Fn(&str) -> Result<String, std::env::VarError>) -> bool {
    [
        "GITHUB_APP_ID",
        "GITHUB_WEBHOOK_SECRET",
        "GITHUB_PRIVATE_KEY_PATH",
    ]
    .iter()
    .all(|name| env(name) == Err(std::env::VarError::NotPresent))
}

/// What the dashboard may say about the backend chosen by [`review_summarizer`].
fn backend_info(env: impl Fn(&str) -> Result<String, std::env::VarError>) -> Result<Backend> {
    if env("REVIEW_BACKEND").as_deref() == Ok("acp") {
        let (command, args) = acp_launch(&env)?;
        let argv: Vec<_> = std::iter::once(command).chain(args).collect();
        return Ok(Backend {
            kind: "acp",
            name: env("ACP_AGENT").unwrap_or_else(|_| "custom".into()),
            api_url: String::new(),
            command: public_command(&argv),
        });
    }
    let url = env("ANTHROPIC_API_URL").unwrap_or_else(|_| DEFAULT_ANTHROPIC_API.into());
    Ok(Backend {
        kind: "api",
        name: env("ANTHROPIC_MODEL").unwrap_or_else(|_| DEFAULT_MODEL.into()),
        api_url: public_address(&url),
        command: String::new(),
    })
}

/// Name and public command of each agent in `REVIEW_AGENTS`.
fn agent_commands(
    env: impl Fn(&str) -> Result<String, std::env::VarError>,
) -> Result<BTreeMap<String, String>> {
    let json = optional_value("REVIEW_AGENTS", env("REVIEW_AGENTS"))?.unwrap_or_default();
    if json.trim().is_empty() {
        return Ok(BTreeMap::new());
    }
    let agents = parse_agents(&json)?.into_iter();
    Ok(agents
        .map(|(name, argv)| (name, public_command(&argv)))
        .collect())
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

    let config_path = config::path(|name| std::env::var(name));
    let load = || match &config_path {
        Some(path) => config::Saved::load(path),
        None => Ok(config::Saved::default()),
    };
    let mut saved = load()?;
    if let Some(path) = &config_path
        && is_fresh_install(|name| saved.get(|n| std::env::var(n), name))
    {
        let get = |name: &str| saved.get(|n| std::env::var(n), name);
        let port: u16 = get("PORT")
            .unwrap_or_else(|_| "3000".into())
            .parse()
            .context("PORT must be a number")?;
        let github_api = get("GITHUB_API_URL").unwrap_or_else(|_| DEFAULT_GITHUB_API.into());
        // Elsewhere than this computer, a missing setting stays an error.
        if let Some(panel) =
            dashboard::Config::from_env(get, port)?.filter(|panel| panel.address.ip().is_loopback())
        {
            let done = setup::run(panel.address, path.clone(), github_api, shutdown_signal());
            if !done.await? {
                return Ok(());
            }
            saved = load()?;
        }
    }
    let env = |name: &str| saved.get(|n| std::env::var(n), name);
    let required_env = |name: &str| required_value(name, env(name));
    let env_or = |name: &str, default: &str| env(name).unwrap_or_else(|_| default.to_owned());

    let polls = match env_or("GITHUB_EVENTS", "webhook").as_str() {
        "webhook" => false,
        "poll" => true,
        _ => anyhow::bail!("GITHUB_EVENTS must be webhook or poll"),
    };
    let webhook_secret = required_env("GITHUB_WEBHOOK_SECRET")?;
    let app_id = required_env("GITHUB_APP_ID")?;
    let key_path = required_env("GITHUB_PRIVATE_KEY_PATH")?;
    let bot_login = required_env("GITHUB_BOT_LOGIN")?;
    let summarizer = review_summarizer(env)?;
    let discord_config = discord::Config::from_env(env)?;
    let agents = review_agents(env)?;
    let port: u16 = env_or("PORT", "3000")
        .parse()
        .context("PORT must be a number")?;
    let github_api = env_or("GITHUB_API_URL", DEFAULT_GITHUB_API);
    let dashboard_config = dashboard::Config::from_env(env, port)?;
    let backend = backend_info(env)?;
    let agent_commands = agent_commands(env)?;
    let redis_url = env("REDIS_URL").ok();
    let redis_address = redis_url.as_deref().map(public_address);

    // The bot works without its dashboard: a problem with it is only logged.
    let dashboard_config = dashboard_config.filter(|config| {
        if config.is_exposed() {
            tracing::error!(
                "the dashboard is off: DASHBOARD_BIND is not localhost, so set DASHBOARD_PASSWORD"
            );
        }
        !config.is_exposed()
    });
    let history = dashboard_config.as_ref().and_then(open_history);
    let recorder: Arc<dyn Recorder> = match &history {
        Some(history) => history.clone(),
        None => Arc::new(NoHistory),
    };

    let pem = std::fs::read(&key_path).with_context(|| format!("reading {key_path}"))?;
    let source = GithubAppSource::new(&app_id, &pem, &github_api)?;

    let tokens = Arc::new(TokenCache::new(source));
    let api = Arc::new(GithubRest::new(&github_api, &bot_login)?);
    let triage = optional_value("TRIAGE_REPOS", env("TRIAGE_REPOS"))?
        .map(|repos| -> Result<_> {
            anyhow::ensure!(!polls, "TRIAGE_REPOS requires webhooks");
            let config = discord_config
                .as_ref()
                .context("TRIAGE_REPOS requires Discord")?;
            let channel = required_env("TRIAGE_CHANNEL_ID")?.parse::<u64>()?;
            anyhow::ensure!(channel > 0, "invalid TRIAGE_CHANNEL_ID");
            let path = env_or("TRIAGE_DB_PATH", "triage.sqlite");
            anyhow::ensure!(
                !path.trim().is_empty() && path != ":memory:",
                "triage requires a persistent database"
            );
            let service = Triage::new(
                &repos,
                rusqlite::Connection::open(path)?,
                config.announcements(channel),
                tokens.clone(),
                api.clone(),
            )?;
            Ok((channel, Arc::new(service)))
        })
        .transpose()?;
    let worker: Arc<dyn JobHandler> = Arc::new(Worker {
        tokens: tokens.clone(),
        api: api.clone(),
        summarizer,
        history: recorder.clone(),
    });

    let (queue, store, admin): (
        Arc<dyn JobQueue>,
        Arc<dyn DeliveryStore>,
        Arc<dyn QueueAdmin>,
    ) = match redis_url {
        Some(url) => {
            let conn = redis_adapters::connect(&url).await?;
            let queue = RedisQueue::new(conn, REDIS_PREFIX, MAX_ATTEMPTS);
            // Single consumer process: anything still "in flight" belongs to a crashed run.
            let recovered = queue.recover_in_flight().await?;
            tracing::info!(recovered, "using Redis for the queue and delivery dedupe");
            let queue = Arc::new(queue);
            (queue.clone(), queue.clone(), queue)
        }
        None => {
            tracing::warn!(
                "REDIS_URL not set: in-memory queue, jobs and dedupe state are lost on restart"
            );
            let queue = Arc::new(InMemoryQueue::new(MAX_ATTEMPTS));
            (queue.clone(), queue.clone(), queue)
        }
    };
    let state = AppState {
        triage: triage
            .as_ref()
            .map(|(_, t)| Arc::new(t.repositories()))
            .unwrap_or_default(),
        secret: Arc::from(webhook_secret.into_bytes()),
        store: store.clone(),
        history: recorder.clone(),
    };
    if let Some(history) = &history {
        let result = match admin.dead_jobs().await {
            Ok(dead) => history.reconcile(&dead, redis_address.is_some()),
            Err(err) => Err(err.into()),
        };
        if let Err(err) = result {
            tracing::error!("the history may not match the queue: {err:#}");
        }
    }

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

    let poll_task = polls.then(|| {
        let seen = config_path
            .as_ref()
            .and_then(|path| path.parent())
            .map_or_else(|| "seen.json".into(), |folder| folder.join("seen.json"));
        let poller = Poller {
            app: tokens.clone(),
            api: api.clone(),
            store: store.clone(),
            history: recorder.clone(),
            seen,
        };
        tokio::spawn(poller.run(stopped(stop_rx.clone())))
    });

    let worker: Arc<dyn JobHandler> = if let Some((_, service)) = &triage {
        tokio::spawn(service.clone().daily());
        Arc::new(RoutedWorker {
            automatic: worker,
            triage: service.clone(),
        })
    } else {
        worker
    };
    let runner = Runner {
        queue,
        store,
        handler: worker,
        history: recorder.clone(),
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
    let prs = Arc::new(GithubOpenPrs::new(tokens.clone(), api.clone()));
    let (connected, discord_state) = watch::channel(false);
    let dashboard_task = dashboard_config.zip(history).map(|(config, history)| {
        let sources = Sources {
            history,
            queue: admin,
            installations: tokens.clone(),
            prs: prs.clone(),
            discord: discord_config.as_ref().map(|_| discord_state),
            discord_people: discord_config.as_ref().map_or(0, |c| c.users().len()),
            webhook_port: port,
            settings: settings::sections(&settings::Running {
                app_id: &app_id,
                bot_login: &bot_login,
                github_api: &github_api,
                port,
                backend: &backend,
                agents: &agent_commands,
                discord: discord_config.as_ref(),
                redis: redis_address.as_deref(),
                log_filter: &env_or("RUST_LOG", "info"),
                dashboard: &config,
            }),
            redis: redis_address,
            bot_login,
            backend,
            agents: agent_commands,
        };
        let (dashboard, stop) = (Dashboard::new(config, sources), stop_rx.clone());
        tokio::spawn(async move {
            if let Err(err) = dashboard::serve(dashboard, stop).await {
                tracing::error!("the dashboard is off: {err:#}");
            }
        })
    });

    // Kept beside the history, which is the folder that survives an update.
    let announced = announcement_path(env("DASHBOARD_DB_PATH").ok().as_deref());
    let discord_task = discord_config.map(|config| {
        let announcer = Announcer::new(announced, env!("CARGO_PKG_VERSION"));
        let activity = Activity::new();
        let features = discord::Features {
            triage,
            reviews: agents.map(|agents| {
                Arc::new(ReviewService::new(
                    tokens,
                    api,
                    agents,
                    activity.clone(),
                    recorder,
                )) as Arc<dyn Reviews>
            }),
            prs,
            activity,
            connected,
        };
        let shutdown = stopped(stop_rx.clone());
        tokio::spawn(async move {
            // Pull request webhooks keep working without Discord.
            if let Err(err) = discord::run(config, features, shutdown, announcer).await {
                tracing::error!("Discord stopped, restart the bot to reconnect: {err:#}");
            }
        })
    });

    // Nothing is sent to a computer that asks, so it listens to nobody else.
    let host = if polls { "127.0.0.1" } else { "0.0.0.0" };
    let listener = tokio::net::TcpListener::bind((host, port)).await?;
    tracing::info!(port, "listening");
    axum::serve(listener, webhook::router(state))
        .with_graceful_shutdown(stopped(stop_rx))
        .await?;

    // HTTP is down; let in-flight jobs finish before exiting.
    runner_task.await?;
    for task in [discord_task, dashboard_task, poll_task]
        .into_iter()
        .flatten()
    {
        task.await?;
    }
    Ok(())
}

fn announcement_path(database: Option<&str>) -> std::path::PathBuf {
    dashboard::database_path(database).with_file_name("announced-release")
}

/// Opens the history file, or keeps it in memory when that is not possible.
fn open_history(config: &dashboard::Config) -> Option<Arc<History>> {
    let opened = History::open(Some(&config.database)).or_else(|err| {
        tracing::error!("the history will be lost on restart: {err:#}");
        History::open(None)
    });
    match opened {
        Ok(history) => Some(Arc::new(history)),
        Err(err) => {
            tracing::error!("the dashboard is off, it has no history: {err:#}");
            None
        }
    }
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
    fn release_marker_stays_beside_the_dashboard_database() {
        for (path, expected) in [
            (Some(" /data/history.sqlite"), "/data/announced-release"),
            (
                Some("  data folder/history.sqlite  "),
                "data folder/announced-release",
            ),
            (Some("   "), "announced-release"),
            (None, "announced-release"),
        ] {
            assert_eq!(announcement_path(path), std::path::Path::new(expected));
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
    fn what_the_dashboard_shows_of_a_command_leaves_its_arguments_out() {
        let entries = [
            ("REVIEW_BACKEND", "acp"),
            ("ACP_COMMAND", "wrapper"),
            ("ACP_ARGS", r#"["--key", "private value"]"#),
            (
                "REVIEW_AGENTS",
                r#"{"codex": ["codex-acp", "private value"]}"#,
            ),
        ];
        let backend = backend_info(test_env(&entries)).unwrap();
        let agents = agent_commands(test_env(&entries)).unwrap();
        assert_eq!(backend.command, "wrapper, with 2 arguments");
        assert_eq!(agents["codex"], "codex-acp, with 1 argument");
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
