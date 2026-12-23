//! Finds new commits by asking GitHub, for a machine that cannot receive webhooks.
//!
//! What it finds is queued as the same job a webhook would have made.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use reqwest::Method;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::config::write_private;
use crate::github_api::{GithubRest, JSON, PER_PAGE};
use crate::ports::{
    DeliveryStore, Event, InstallationTokens, Installations, Job, PortError, Recorder,
};

pub const EVERY: Duration = Duration::from_secs(60);

#[derive(Deserialize, Serialize)]
pub struct Pull {
    number: u64,
    title: String,
    body: Option<String>,
    head: Head,
    user: User,
}

#[derive(Deserialize, Serialize)]
struct Head {
    sha: String,
}

#[derive(Deserialize, Serialize)]
struct User {
    #[serde(rename = "type")]
    kind: String,
}

#[derive(Deserialize)]
struct Repositories {
    repositories: Vec<Repository>,
}

#[derive(Deserialize)]
struct Repository {
    full_name: String,
}

/// Latest commit seen for each open pull request of each repository.
type Seen = BTreeMap<String, BTreeMap<u64, String>>;

/// The pull requests with work to do, and what each one would be called by a webhook.
/// A repository seen for the first time only sets the starting point.
fn changes<'a>(
    known: Option<&BTreeMap<u64, String>>,
    open: &'a [Pull],
) -> Vec<(&'a Pull, &'static str)> {
    let Some(known) = known else {
        return Vec::new();
    };
    open.iter()
        .filter_map(|pull| match known.get(&pull.number) {
            None => Some((pull, "opened")),
            Some(sha) if *sha != pull.head.sha => Some((pull, "synchronize")),
            Some(_) => None,
        })
        .collect()
}

fn job(installation: i64, repo: &str, pull: &Pull, action: &str) -> Job {
    let payload = json!({
        "action": action,
        "installation": { "id": installation },
        "sender": { "type": pull.user.kind },
        "repository": { "full_name": repo },
        "pull_request": { "number": pull.number, "title": pull.title, "body": pull.body },
    });
    Job {
        // The same commit is never worked on twice.
        delivery_id: format!(
            "poll-{}-{}-{}",
            repo.replace('/', "-"),
            pull.number,
            pull.head.sha
        ),
        event: "pull_request".into(),
        payload: payload.to_string().into_bytes(),
    }
}

pub struct Poller<A> {
    pub app: Arc<A>,
    pub api: Arc<GithubRest>,
    pub store: Arc<dyn DeliveryStore>,
    pub history: Arc<dyn Recorder>,
    /// Where the starting point survives a restart.
    pub seen: PathBuf,
}

impl<A: Installations + InstallationTokens> Poller<A> {
    async fn get<T: serde::de::DeserializeOwned>(
        &self,
        token: &str,
        path: &str,
    ) -> Result<T, PortError> {
        GithubRest::send(self.api.request(Method::GET, path, token, JSON))
            .await?
            .json()
            .await
            .map_err(|_| PortError("github answer not understood".into()))
    }

    async fn repositories(&self, token: &str) -> Result<Vec<String>, PortError> {
        let mut names = Vec::new();
        for page in 1.. {
            let path = format!("/installation/repositories?per_page={PER_PAGE}&page={page}");
            let found: Repositories = self.get(token, &path).await?;
            let count = found.repositories.len();
            names.extend(found.repositories.into_iter().map(|r| r.full_name));
            if count < PER_PAGE {
                break;
            }
        }
        Ok(names)
    }

    async fn open_pulls(&self, token: &str, repo: &str) -> Result<Vec<Pull>, PortError> {
        let mut pulls = Vec::new();
        for page in 1.. {
            let path = format!("/repos/{repo}/pulls?state=open&per_page={PER_PAGE}&page={page}");
            let found: Vec<Pull> = self.get(token, &path).await?;
            let count = found.len();
            pulls.extend(found);
            if count < PER_PAGE {
                break;
            }
        }
        Ok(pulls)
    }

    async fn queue(&self, job: Job) -> Result<(), PortError> {
        if self.store.enqueue_once(job.clone()).await? {
            self.history.record(Event::Received(job));
        }
        Ok(())
    }

    /// One look at every repository. A repository that fails is tried again next time.
    pub async fn check(&self) -> Result<(), PortError> {
        let mut seen: Seen = std::fs::read(&self.seen)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        for installation in self.app.installation_ids().await? {
            let token = self.app.token(installation).await?;
            for repo in self.repositories(&token).await? {
                let open = match self.open_pulls(&token, &repo).await {
                    Ok(open) => open,
                    Err(err) => {
                        tracing::warn!(repo, %err, "could not list pull requests");
                        continue;
                    }
                };
                for (pull, action) in changes(seen.get(&repo), &open) {
                    self.queue(job(installation, &repo, pull, action)).await?;
                }
                let now = open.iter().map(|p| (p.number, p.head.sha.clone()));
                seen.insert(repo, now.collect());
            }
        }
        let bytes = serde_json::to_vec(&seen).map_err(|e| PortError(e.to_string()))?;
        write_private(&self.seen, &bytes).map_err(|e| PortError(format!("{e:#}")))
    }

    pub async fn run(self, stop: impl Future<Output = ()>) {
        let mut every = tokio::time::interval(EVERY);
        tokio::pin!(stop);
        loop {
            tokio::select! {
                () = &mut stop => return,
                _ = every.tick() => {
                    if let Err(err) = self.check().await {
                        tracing::warn!(%err, "could not ask GitHub for new pull requests");
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pull(number: u64, sha: &str) -> Pull {
        Pull {
            number,
            title: "title".into(),
            body: None,
            head: Head { sha: sha.into() },
            user: User {
                kind: "User".into(),
            },
        }
    }

    #[test]
    fn what_was_open_at_the_first_look_is_left_alone() {
        assert!(changes(None, &[pull(1, "a")]).is_empty());
    }

    #[test]
    fn new_pulls_and_new_commits_are_work() {
        let known = BTreeMap::from([(1, "a".into()), (2, "a".into())]);
        let open = [pull(1, "a"), pull(2, "b"), pull(3, "a")];
        let found: Vec<_> = changes(Some(&known), &open)
            .into_iter()
            .map(|(p, action)| (p.number, action))
            .collect();
        assert_eq!(found, [(2, "synchronize"), (3, "opened")]);
    }

    #[test]
    fn a_commit_is_one_job_with_the_payload_of_a_webhook() {
        let job = job(7, "acme/api", &pull(3, "abc"), "opened");
        assert_eq!(job.delivery_id, "poll-acme-api-3-abc");
        let payload: serde_json::Value = serde_json::from_slice(&job.payload).unwrap();
        assert_eq!(payload["installation"]["id"], 7);
        assert_eq!(payload["repository"]["full_name"], "acme/api");
        assert_eq!(payload["sender"]["type"], "User");
    }
}
