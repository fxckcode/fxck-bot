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
    pub(super) version_check: VersionCheck,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) enum VersionCheck {
    #[default]
    Pending,
    Unavailable,
    UpToDate,
    UpdateAvailable(String),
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
        let result = check_version(http, LATEST, env!("CARGO_PKG_VERSION")).await;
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

async fn check_version(http: &reqwest::Client, url: &str, current: &str) -> VersionCheck {
    #[derive(serde::Deserialize)]
    struct Release {
        tag_name: String,
    }
    let reply = http
        .get(url)
        .header("user-agent", "fxck-bot")
        .timeout(PATIENCE * 3)
        .send()
        .await;
    let Ok(reply) = reply else {
        return VersionCheck::Unavailable;
    };
    if !reply.status().is_success() {
        return VersionCheck::Unavailable;
    }
    let Ok(release) = reply.json::<Release>().await else {
        return VersionCheck::Unavailable;
    };
    let latest = release.tag_name.trim_start_matches('v');
    match is_newer(latest, current) {
        Some(true) => VersionCheck::UpdateAvailable(latest.to_owned()),
        Some(false) => VersionCheck::UpToDate,
        None => VersionCheck::Unavailable,
    }
}

fn is_newer(latest: &str, current: &str) -> Option<bool> {
    let parts = |text: &str| -> Option<[u64; 3]> {
        let mut parts = text.splitn(3, '.');
        let mut next = || {
            let part = parts.next()?;
            if !part.bytes().all(|byte| byte.is_ascii_digit()) {
                return None;
            }
            part.parse().ok()
        };
        Some([next()?, next()?, next()?])
    };
    Some(parts(latest)? > parts(current)?)
}

#[cfg(test)]
mod tests {
    use axum::Router;
    use axum::http::StatusCode;
    use axum::routing::get;
    use tokio::net::TcpListener;

    use super::{VersionCheck, check_version, is_newer};

    #[test]
    fn only_a_higher_release_is_newer() {
        assert_eq!(is_newer("0.10.0", "0.9.3"), Some(true));
        assert_eq!(is_newer("0.9.3", "0.9.3"), Some(false));
        assert_eq!(is_newer("0.10.0-beta", "0.9.3"), None);
        assert_eq!(is_newer("<script>", "0.9.3"), None);
    }

    #[test]
    fn both_versions_need_three_numeric_parts() {
        for invalid in ["0.1", "0.1.0.0", "0.1.", "0.1.+0"] {
            assert_eq!(is_newer(invalid, "0.1.0"), None, "{invalid}");
            assert_eq!(is_newer("0.1.0", invalid), None, "{invalid}");
        }
    }

    #[tokio::test]
    async fn version_check_distinguishes_errors_from_success() {
        let router = Router::new()
            .route("/current", get(|| async { r#"{"tag_name":"v0.9.3"}"# }))
            .route("/new", get(|| async { r#"{"tag_name":"v0.10.0"}"# }))
            .route("/empty", get(|| async { "{}" }))
            .route("/malformed", get(|| async { r#"{"tag_name":"unknown"}"# }))
            .route(
                "/error",
                get(|| async { (StatusCode::SERVICE_UNAVAILABLE, r#"{"tag_name":"v0.9.3"}"#) }),
            );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let http = reqwest::Client::builder().no_proxy().build().unwrap();
        for (path, expected) in [
            ("/current", VersionCheck::UpToDate),
            ("/new", VersionCheck::UpdateAvailable("0.10.0".into())),
            ("/empty", VersionCheck::Unavailable),
            ("/malformed", VersionCheck::Unavailable),
            ("/error", VersionCheck::Unavailable),
        ] {
            assert_eq!(
                check_version(&http, &format!("{base}{path}"), "0.9.3").await,
                expected,
                "{path}"
            );
        }
        server.abort();
    }
}
