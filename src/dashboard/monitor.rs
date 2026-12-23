//! Watches the connections and remembers when one drops or comes back.

use std::sync::Arc;
use std::time::Duration;

use tokio::time::{Instant, timeout};

use super::Dashboard;
use crate::failure::{self, Failure};
use crate::ports::QueueCounts;

const EVERY: Duration = Duration::from_secs(5);
const PATIENCE: Duration = Duration::from_secs(3);
const ASK_GITHUB_EVERY: Duration = Duration::from_secs(10 * 60);
const ASK_GITHUB_AGAIN: Duration = Duration::from_secs(60);
const ASK_VERSION_EVERY: Duration = Duration::from_secs(12 * 3600);
const LATEST: &str = "https://api.github.com/repos/fxckcode/fxck-bot/releases/latest";

/// The last thing known about each connection.
#[derive(Debug, Clone, Default)]
pub struct Signals {
    /// `None` when the queue does not answer.
    pub queue: Option<QueueCounts>,
    /// Outer `None` until GitHub is asked for the first time.
    pub github: Option<Result<(), Failure>>,
    pub latest_version: Option<String>,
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
        #[derive(serde::Deserialize)]
        struct Release {
            tag_name: String,
        }
        let ask = http
            .get(LATEST)
            .header("user-agent", "fxck-bot")
            .timeout(PATIENCE * 3);
        let Ok(reply) = ask.send().await else { return };
        let Ok(release) = reply.json::<Release>().await else {
            return;
        };
        let latest = release.tag_name.trim_start_matches('v').to_owned();
        let is_newer = is_newer(&latest, env!("CARGO_PKG_VERSION"));
        self.signals.write().await.latest_version = is_newer.then_some(latest);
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

/// Compares versions such as `0.2.0`. Anything else is never newer.
fn is_newer(latest: &str, current: &str) -> bool {
    let parts = |text: &str| -> Option<Vec<u64>> {
        text.split('.').map(|part| part.parse().ok()).collect()
    };
    match (parts(latest), parts(current)) {
        (Some(latest), Some(current)) => latest > current,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::is_newer;

    #[test]
    fn only_a_higher_release_is_newer() {
        assert!(is_newer("0.10.0", "0.9.3"));
        assert!(!is_newer("0.9.3", "0.9.3"));
        assert!(!is_newer("0.10.0-beta", "0.9.3"));
        assert!(!is_newer("<script>", "0.9.3"));
    }
}
