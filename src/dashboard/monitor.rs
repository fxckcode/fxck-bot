//! Watches the connections and remembers when one drops or comes back.

use std::sync::Arc;
use std::time::Duration;

use tokio::time::{Instant, timeout};

use super::Dashboard;
use crate::failure::{self, Failure};
use crate::ports::QueueCounts;
use crate::releases::{self, VersionCheck};

const EVERY: Duration = Duration::from_secs(5);
const PATIENCE: Duration = Duration::from_secs(3);
const ASK_GITHUB_EVERY: Duration = Duration::from_secs(10 * 60);
const ASK_GITHUB_AGAIN: Duration = Duration::from_secs(60);
const ASK_VERSION_EVERY: Duration = Duration::from_secs(12 * 3600);

/// The last thing known about each connection.
#[derive(Debug, Clone, Default)]
pub struct Signals {
    /// `None` when the queue does not answer.
    pub queue: Option<QueueCounts>,
    /// Outer `None` until GitHub is asked for the first time.
    pub github: Option<Result<(), Failure>>,
    pub(super) version_check: VersionCheck,
}

impl Dashboard {
    /// Reads the queue now and updates what is known about it.
    pub(super) async fn read_queue(&self) -> Option<QueueCounts> {
        let found = match timeout(PATIENCE, self.sources.queue.counts()).await {
            Ok(Ok(counts)) => Some(counts),
            Ok(Err(err)) => {
                tracing::warn!(%err, "the queue did not answer the dashboard");
                None
            }
            Err(_) => None,
        };
        let before = std::mem::replace(&mut self.signals.write().await.queue, found);
        if before != found {
            self.sources.history.touch();
        }
        found
    }

    async fn ask_github(&self) {
        let asked = timeout(PATIENCE * 5, self.sources.installations.installation_ids()).await;
        let found = match asked {
            Ok(Ok(_)) => Ok(()),
            Ok(Err(err)) => Err(Failure::of(None, &err.0)),
            Err(_) => Err(failure::GITHUB_DOWN),
        };
        let before = self.signals.write().await.github.replace(found);
        let history = &self.sources.history;
        match (before, found) {
            (Some(Ok(())) | None, Err(f)) if f == failure::GITHUB_AUTH => {
                history.system("auth_error", "GitHub rejected the app’s credentials.");
            }
            (Some(Err(f)), Ok(())) if f == failure::GITHUB_AUTH => {
                history.system("auth_ok", "GitHub accepts the app’s credentials again.");
            }
            _ => history.touch(),
        }
    }

    async fn ask_version(&self, http: &reqwest::Client) {
        let result =
            releases::check_version(http, releases::LATEST, env!("CARGO_PKG_VERSION")).await;
        self.signals.write().await.version_check = result;
        self.sources.history.touch();
    }

    /// Runs until it is dropped.
    pub(super) async fn watch(self: Arc<Self>) {
        let history = self.sources.history.clone();
        history.system("started", "The bot started.");
        let http = reqwest::Client::new();
        let (mut redis_up, mut discord_up, mut has_titles) = (true, false, false);
        let mut next_github = Instant::now();
        let mut next_version = Instant::now();
        let mut next_prune = Instant::now();
        loop {
            let is_up = self.read_queue().await.is_some();
            if is_up != redis_up {
                redis_up = is_up;
                if is_up {
                    history.system("redis_up", "Redis answers again.");
                } else {
                    history.system("redis_down", "Redis stopped answering.");
                }
            }
            if let Some(discord) = &self.sources.discord {
                let is_up = *discord.borrow();
                if is_up != discord_up {
                    discord_up = is_up;
                    if is_up {
                        history.system("discord_up", "Discord connected.");
                    } else {
                        history.system("discord_down", "Discord disconnected.");
                    }
                }
            }
            let now = Instant::now();
            if now >= next_github {
                self.ask_github().await;
                let is_fine = matches!(self.signals.read().await.github, Some(Ok(())));
                if is_fine && !has_titles {
                    has_titles = true;
                    // A restart forgets the titles, and this brings back the open ones.
                    let app = self.clone();
                    tokio::spawn(async move {
                        let _ = app.refresh_prs(&mut *app.prs.lock().await).await;
                    });
                }
                next_github = now
                    + if is_fine {
                        ASK_GITHUB_EVERY
                    } else {
                        ASK_GITHUB_AGAIN
                    };
            }
            if self.config.checks_updates && now >= next_version {
                self.ask_version(&http).await;
                next_version = now + ASK_VERSION_EVERY;
            }
            if now >= next_prune {
                if let Err(err) = history.prune(self.config.history_days) {
                    tracing::error!(%err, "old history could not be removed");
                }
                next_prune = now + Duration::from_secs(3600);
            }
            tokio::time::sleep(EVERY).await;
        }
    }
}
