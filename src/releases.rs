//! Finds out whether a newer release exists, and says so once in Discord.
//! Nothing is installed: that is left to whoever runs the bot.

use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::card::{Card, Tone};
use crate::config::write_private;
use crate::ports::Channel;

pub const LATEST: &str = "https://api.github.com/repos/fxckcode/fxck-bot/releases/latest";
const PAGE: &str = "https://github.com/fxckcode/fxck-bot/releases/tag";
const PATIENCE: Duration = Duration::from_secs(9);
pub const EVERY: Duration = Duration::from_secs(12 * 3600);

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum VersionCheck {
    #[default]
    Pending,
    Unavailable,
    UpToDate,
    UpdateAvailable(String),
}

pub async fn check_version(http: &reqwest::Client, url: &str, current: &str) -> VersionCheck {
    #[derive(serde::Deserialize)]
    struct Release {
        tag_name: String,
    }
    let reply = http
        .get(url)
        .header("user-agent", "fxck-bot")
        .timeout(PATIENCE)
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

/// Remembers in a file the last version it announced, so a restart does not repeat it.
pub struct Announcer {
    file: PathBuf,
    current: &'static str,
}

// Shutdown can drop the post future before it returns a result.
struct PendingNotice<'a> {
    file: &'a Path,
    previous: &'a str,
    delivered: bool,
}

impl Drop for PendingNotice<'_> {
    fn drop(&mut self) {
        if !self.delivered
            && let Err(err) = write_private(self.file, self.previous.as_bytes())
        {
            tracing::error!("this release will not be announced: {err:#}");
        }
    }
}

impl Announcer {
    pub fn new(file: PathBuf, current: &'static str) -> Self {
        Self { file, current }
    }

    pub async fn announce(&mut self, found: VersionCheck, channel: &dyn Channel) {
        let VersionCheck::UpdateAvailable(latest) = found else {
            return;
        };
        let before = match std::fs::read_to_string(&self.file) {
            Ok(text) => text,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(err) => {
                tracing::warn!(%err, "new release not announced: what was announced is unknown");
                return;
            }
        };
        if !before.is_empty() && is_newer(&latest, before.trim()) != Some(true) {
            return;
        }
        // Saved first: a notice that cannot be remembered would be posted again and again.
        if let Err(err) = write_private(&self.file, latest.as_bytes()) {
            tracing::warn!("new release not announced, it could not be remembered: {err:#}");
            return;
        }
        let mut notice = PendingNotice {
            file: &self.file,
            previous: &before,
            delivered: false,
        };
        match channel.post(self.card(&latest)).await {
            Ok(()) => notice.delivered = true,
            Err(err) => tracing::warn!(%err, "new release not announced, it will be tried again"),
        }
    }

    /// `latest` was parsed as numbers, so it is safe to show and to put in a link.
    fn card(&self, latest: &str) -> Card {
        let text = format!(
            "This bot runs {}. It does not update itself: read the notes, then update it.",
            self.current
        );
        Card::new(Tone::Notice, format!("fxck-bot {latest} is out"), text)
            .link("Release notes", &format!("{PAGE}/v{latest}"))
    }

    /// Looks for a release now and twice a day after that. It never returns.
    pub async fn watch(mut self, channel: &dyn Channel) {
        let http = reqwest::Client::new();
        loop {
            let found = check_version(&http, LATEST, self.current).await;
            self.announce(found, channel).await;
            tokio::time::sleep(EVERY).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use axum::Router;
    use axum::http::StatusCode;
    use axum::routing::get;
    use tokio::net::TcpListener;

    use std::sync::Mutex;

    use async_trait::async_trait;

    use super::*;
    use crate::card::Button;
    use crate::ports::PortError;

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

    #[derive(Default)]
    struct FakeChannel {
        posted: Mutex<Vec<Card>>,
        down: bool,
    }

    #[async_trait]
    impl Channel for FakeChannel {
        async fn post(&self, card: Card) -> Result<(), PortError> {
            if self.down {
                return Err(PortError("discord is down".into()));
            }
            self.posted.lock().unwrap().push(card);
            Ok(())
        }
    }

    fn found(version: &str) -> VersionCheck {
        VersionCheck::UpdateAvailable(version.into())
    }

    fn announcer(file: &Path) -> Announcer {
        Announcer::new(file.into(), "0.1.0")
    }

    #[tokio::test]
    async fn a_new_version_is_announced_once_even_after_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("announced-release");
        let channel = FakeChannel::default();
        let mut first = announcer(&file);
        first.announce(found("0.2.0"), &channel).await;
        first.announce(found("0.2.0"), &channel).await;
        announcer(&file).announce(found("0.2.0"), &channel).await;
        assert_eq!(channel.posted.lock().unwrap().len(), 1);

        announcer(&file).announce(found("0.3.0"), &channel).await;
        // A withdrawn release leaves an older one as the latest.
        announcer(&file).announce(found("0.2.0"), &channel).await;
        let posted = channel.posted.lock().unwrap();
        assert_eq!(posted.len(), 2);
        assert_eq!(posted[1].title, "fxck-bot 0.3.0 is out");
        assert!(posted[1].text.contains("This bot runs 0.1.0"));
        assert_eq!(
            posted[1].buttons,
            [Button::Link {
                label: "Release notes".into(),
                url: "https://github.com/fxckcode/fxck-bot/releases/tag/v0.3.0".into(),
            }]
        );
    }

    #[tokio::test]
    async fn nothing_is_said_without_a_newer_version() {
        let dir = tempfile::tempdir().unwrap();
        let channel = FakeChannel::default();
        let mut announcer = announcer(&dir.path().join("announced-release"));
        for check in [VersionCheck::UpToDate, VersionCheck::Unavailable] {
            announcer.announce(check, &channel).await;
        }
        assert!(channel.posted.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_notice_that_was_not_delivered_is_tried_again() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("announced-release");
        let down = FakeChannel {
            down: true,
            ..FakeChannel::default()
        };
        let up = FakeChannel::default();
        let mut announcer = announcer(&file);
        announcer.announce(found("0.2.0"), &down).await;
        announcer.announce(found("0.2.0"), &up).await;
        assert_eq!(up.posted.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn shutdown_during_a_post_allows_retry_after_restart() {
        struct PendingChannel;

        #[async_trait]
        impl Channel for PendingChannel {
            async fn post(&self, _: Card) -> Result<(), PortError> {
                std::future::pending().await
            }
        }

        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("announced-release");
        let channel = FakeChannel::default();
        let mut first = announcer(&file);
        first.announce(found("0.2.0"), &channel).await;
        {
            let post = first.announce(found("0.3.0"), &PendingChannel);
            tokio::pin!(post);
            assert!(futures_util::poll!(post).is_pending());
        }

        let mut restarted = announcer(&file);
        restarted.announce(found("0.2.0"), &channel).await;
        restarted.announce(found("0.3.0"), &channel).await;
        let posted = channel.posted.lock().unwrap();
        assert_eq!(posted.len(), 2);
        assert_eq!(posted[1].title, "fxck-bot 0.3.0 is out");
    }

    #[tokio::test]
    async fn nothing_is_posted_when_it_cannot_be_remembered() {
        let dir = tempfile::tempdir().unwrap();
        // A folder where the file should be cannot be written.
        let channel = FakeChannel::default();
        announcer(dir.path())
            .announce(found("0.2.0"), &channel)
            .await;
        assert!(channel.posted.lock().unwrap().is_empty());
    }
}
