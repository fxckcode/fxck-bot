//! The dashboard: a private web page about this bot, on its own port.
//!
//! It only answers to the machine it runs on. Listening anywhere else needs a password.

mod api;
mod assets;
mod auth;
mod monitor;
mod queries;
mod server;
pub mod settings;

use std::collections::BTreeMap;
use std::env::VarError;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context as _, Result, ensure};
use tokio::sync::{Mutex, RwLock, watch};
use tokio::time::Instant;

use crate::history::History;
use crate::ports::{Installations, OpenPrSource, QueueAdmin, RepoPrs};

use auth::Sessions;
use monitor::Signals;
use settings::Section;

pub use server::serve;

const MIN_PASSWORD: usize = 12;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    pub address: SocketAddr,
    /// `None` only when nobody else can reach the address.
    pub password: Option<String>,
    pub session: Duration,
    pub history_days: u32,
    pub database: PathBuf,
    pub checks_updates: bool,
}

pub fn database_path(value: Option<&str>) -> PathBuf {
    value
        .map(str::trim)
        .filter(|path| !path.is_empty())
        .unwrap_or("fxck-bot.sqlite")
        .into()
}

impl Config {
    /// `None` when the dashboard is off.
    pub fn from_env(
        env: impl Fn(&str) -> Result<String, VarError>,
        port: u16,
    ) -> Result<Option<Self>> {
        let get = |name: &str| match env(name) {
            Ok(value) if value.trim().is_empty() => Ok(None),
            Ok(value) => Ok(Some(value.trim().to_owned())),
            Err(VarError::NotPresent) => Ok(None),
            Err(VarError::NotUnicode(_)) => anyhow::bail!("{name} must be valid Unicode"),
        };
        let flag = |name: &str, default: bool| match get(name)?.as_deref() {
            None => Ok(default),
            Some("true") => Ok(true),
            Some("false") => Ok(false),
            Some(_) => anyhow::bail!("{name} must be true or false"),
        };
        let number = |name: &str, default: u32, max: u32| {
            let value = match get(name)? {
                None => default,
                Some(text) => text
                    .parse()
                    .ok()
                    .with_context(|| format!("{name} must be a number"))?,
            };
            ensure!(
                (1..=max).contains(&value),
                "{name} must be between 1 and {max}"
            );
            Ok(value)
        };
        if !flag("DASHBOARD_ENABLED", true)? {
            return Ok(None);
        }
        let ip: IpAddr = match get("DASHBOARD_BIND")? {
            None => Ipv4Addr::LOCALHOST.into(),
            Some(text) => text
                .parse()
                .ok()
                .context("DASHBOARD_BIND must be an IP address")?,
        };
        let own_port = number("DASHBOARD_PORT", 3001, u32::from(u16::MAX))? as u16;
        ensure!(
            own_port != port,
            "DASHBOARD_PORT must be different from PORT"
        );
        let password = get("DASHBOARD_PASSWORD")?;
        ensure!(
            password
                .as_ref()
                .is_none_or(|p| p.chars().count() >= MIN_PASSWORD),
            "DASHBOARD_PASSWORD must have at least {MIN_PASSWORD} characters"
        );
        Ok(Some(Self {
            address: SocketAddr::new(ip, own_port),
            password,
            session: Duration::from_secs(
                3600 * u64::from(number("DASHBOARD_SESSION_HOURS", 12, 720)?),
            ),
            history_days: number("DASHBOARD_HISTORY_DAYS", 30, 3650)?,
            database: database_path(get("DASHBOARD_DB_PATH")?.as_deref()),
            checks_updates: flag("DASHBOARD_UPDATE_CHECK", false)?,
        }))
    }

    /// Whether others could reach it without signing in.
    pub fn is_exposed(&self) -> bool {
        !self.address.ip().is_loopback() && self.password.is_none()
    }
}

/// Who writes the automatic summaries.
#[derive(Debug, Clone)]
pub struct Backend {
    /// `api` or `acp`.
    pub kind: &'static str,
    /// The model, or the name of the agent.
    pub name: String,
    pub api_url: String,
    pub command: String,
}

/// What the dashboard shows of a bot that is running.
pub struct Sources {
    pub history: Arc<History>,
    pub queue: Arc<dyn QueueAdmin>,
    pub installations: Arc<dyn Installations>,
    pub prs: Arc<dyn OpenPrSource>,
    /// `None` when Discord is off.
    pub discord: Option<watch::Receiver<bool>>,
    /// How many people can use the Discord commands.
    pub discord_people: usize,
    /// Host and port of Redis, or `None` without it.
    pub redis: Option<String>,
    pub webhook_port: u16,
    pub bot_login: String,
    pub backend: Backend,
    /// Each review agent and its program.
    pub agents: BTreeMap<String, String>,
    pub settings: Vec<Section>,
}

struct CachedPrs {
    at: Instant,
    at_ms: i64,
    /// `None` when the app is not installed anywhere.
    found: Option<(Vec<RepoPrs>, usize)>,
}

pub struct Dashboard {
    config: Config,
    sources: Sources,
    sessions: Sessions,
    signals: RwLock<Signals>,
    prs: Mutex<Option<CachedPrs>>,
    started_at: i64,
}

impl Dashboard {
    pub fn new(config: Config, sources: Sources) -> Arc<Self> {
        Arc::new(Self {
            sessions: Sessions::new(config.password.as_deref(), config.session),
            config,
            sources,
            signals: RwLock::default(),
            prs: Mutex::default(),
            started_at: crate::history::now_ms(),
        })
    }
}

#[cfg(test)]
mod tests;
