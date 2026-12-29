//! Opt-in webhook worker. Only Discord interactions can reach the write port.
mod github;
#[cfg(test)]
mod tests;
use anyhow::{Result, ensure};
use async_trait::async_trait;
use rusqlite::{Connection, OptionalExtension, params};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Duration,
};

use crate::{
    ports::{InstallationTokens, Job, PortError, TriageWriter},
    runner::JobHandler,
    worker::{Outcome, WorkerError},
};

#[derive(Clone, Copy, PartialEq, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Stage {
    Off,
    Announce,
    Suggest,
    Approve,
}

#[derive(Deserialize)]
struct Delivery {
    repository: Repository,
    installation: Installation,
    action: String,
    issue: Option<Item>,
    pull_request: Option<Item>,
}
#[derive(Deserialize)]
struct Repository {
    full_name: String,
}
#[derive(Deserialize)]
struct Installation {
    id: i64,
}
#[derive(Deserialize)]
struct Item {
    id: i64,
    number: u32,
    title: String,
    body: Option<String>,
    updated_at: String,
}

pub const REPLY: &str = "Thanks for contributing! Could you share more context, including the expected behavior and how to verify it?";

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Action {
    Close,
    Reply,
    Label,
}

pub struct Proposal {
    pub repo: String,
    pub number: u32,
    pub pull: bool,
    pub github_id: i64,
    pub label: String,
    pub action: Action,
    installation: i64,
}

pub struct Notice {
    pub text: String,
    pub buttons: Vec<(String, String)>,
}

#[async_trait]
pub trait Announcer: Send + Sync {
    async fn send(&self, notice: Notice) -> Result<()>;
}

pub struct Triage {
    stages: HashMap<String, Stage>,
    db: Mutex<Connection>,
    discord: Arc<dyn Announcer>,
    tokens: Arc<dyn InstallationTokens>,
    writer: Arc<dyn TriageWriter>,
}

impl Triage {
    pub fn new(
        config: &str,
        db: Connection,
        discord: Arc<dyn Announcer>,
        tokens: Arc<dyn InstallationTokens>,
        writer: Arc<dyn TriageWriter>,
    ) -> Result<Self> {
        let stages: HashMap<String, Stage> = serde_json::from_str(config)?;
        for repo in stages.keys() {
            crate::github_api::check_repo(repo)?;
            ensure!(
                repo.len() <= 150 && repo == &repo.to_ascii_lowercase(),
                "use lowercase owner/repo in TRIAGE_REPOS"
            );
        }
        db.execute_batch("
          CREATE TABLE IF NOT EXISTS items(
            repo TEXT, number INTEGER, kind TEXT, github_id INTEGER, installation INTEGER,
            updated TEXT, open INTEGER, fingerprint TEXT, label TEXT, priority INTEGER,
            nonce TEXT UNIQUE, announced INTEGER DEFAULT 0, PRIMARY KEY(repo,number));
          CREATE INDEX IF NOT EXISTS similar ON items(repo,fingerprint,open);
          CREATE TABLE IF NOT EXISTS digests(repo TEXT PRIMARY KEY, day TEXT);
          CREATE TABLE IF NOT EXISTS approvals(
            repo TEXT, number INTEGER, action TEXT, actor TEXT, approved_at INTEGER DEFAULT (unixepoch()),
            result TEXT DEFAULT 'pending', PRIMARY KEY(repo,number,action));")?;
        Ok(Self {
            stages,
            db: Mutex::new(db),
            discord,
            tokens,
            writer,
        })
    }

    pub fn repositories(&self) -> std::collections::HashSet<String> {
        self.stages.keys().cloned().collect()
    }
    pub fn manages(&self, repo: &str) -> bool {
        self.stages.contains_key(&repo.to_ascii_lowercase())
    }

    async fn receive(&self, job: &Job) -> Result<&'static str> {
        let kind = match job.event.as_str() {
            "triage:issues" => "issue",
            "triage:pull_request" => "PR",
            _ => return Ok("not a triage delivery"),
        };
        let d: Delivery = serde_json::from_slice(&job.payload)?;
        let repo = d.repository.full_name.to_ascii_lowercase();
        let Some(&stage) = self.stages.get(&repo) else {
            return Ok("repository disabled");
        };
        let Some(item) = (if kind == "issue" {
            d.issue
        } else {
            d.pull_request
        }) else {
            return Ok("wrong event");
        };
        if stage == Stage::Off {
            // Retire existing proposals without collecting new items while muted.
            if matches!(d.action.as_str(), "closed" | "deleted" | "transferred") {
                self.db.lock().unwrap().execute(
                    "UPDATE items SET open=0, updated=?1
                     WHERE repo=?2 AND number=?3 AND github_id=?4 AND updated<=?1",
                    params![item.updated_at, repo, item.number, item.id],
                )?;
            }
            return Ok("repository disabled");
        }
        let number = item.number;
        let open = match d.action.as_str() {
            "opened" | "reopened" => true,
            "closed" | "deleted" | "transferred" => false,
            _ => return Ok("not an open or close"),
        };
        let title = item
            .title
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .to_lowercase();
        let fingerprint = hex::encode(Sha256::digest(title.as_bytes()));
        let body = item.body.as_deref().unwrap_or_default().trim();
        let words = || title.split(|c: char| !c.is_alphanumeric());
        let has_word = |candidates: &[&str]| words().any(|w| candidates.contains(&w));
        // Prefix and suffix, so "crashloop" and "typeerror" still count.
        let label = if words().any(|w| w.starts_with("crash")) {
            "bug"
        } else if has_word(&[
            "doc",
            "docs",
            "document",
            "documentation",
            "docstring",
            "docstrings",
        ]) {
            "docs"
        } else if has_word(&["bug", "bugs", "broken"])
            || words().any(|w| w.ends_with("error") || w.ends_with("errors"))
        {
            "bug"
        } else {
            "feature"
        };
        let high = ["crash", "data loss", "outage", "security"]
            .iter()
            .any(|w| title.contains(w));
        let mut text = format!("{repo} · {kind} #{number}");
        let mut buttons = vec![];
        let nonce: String = {
            let db = self.db.lock().unwrap();
            db.execute(
                "INSERT INTO items(repo,number,kind,github_id,installation,updated,open,fingerprint,label,priority,nonce)
                VALUES(?,?,?,?,?,?,?,?,?,?,lower(hex(randomblob(16))))
                ON CONFLICT(repo,number) DO UPDATE SET open=excluded.open, updated=excluded.updated,
                nonce=excluded.nonce, announced=0, installation=excluded.installation, label=excluded.label,
                fingerprint=excluded.fingerprint, priority=excluded.priority
                WHERE excluded.updated>items.updated OR (excluded.updated=items.updated AND NOT excluded.open)",
                params![repo, number, kind, item.id, d.installation.id, item.updated_at,
                        open, fingerprint, label, high],
            )?;
            if !open {
                return Ok("tracked state");
            };
            let nonce = db.query_row(
                "SELECT nonce FROM items WHERE repo=? AND number=? AND open AND NOT announced AND updated=?",
                params![repo, number, item.updated_at],
                |r| r.get::<_,String>(0),
            ).optional()?;
            let Some(nonce) = nonce else {
                return Ok("already tracked");
            };
            if stage != Stage::Announce {
                let priority = if high { "high" } else { "normal" };
                text.push_str(&format!(" · Suggested: {label}, {priority} priority"));
                if body.is_empty() {
                    text.push_str(" · Missing description")
                } else if label == "bug" && !body.to_ascii_lowercase().contains("steps") {
                    text.push_str(" · Check reproduction steps")
                }
                let duplicate = db.query_row(
                    "SELECT number FROM items WHERE repo=? AND fingerprint=? AND open AND number!=? LIMIT 1",
                    params![repo, fingerprint, number],
                    |r| r.get::<_,u32>(0),
                ).optional()?;
                if let Some(other) = duplicate {
                    text.push_str(&format!(" · Possible duplicate of #{other}"));
                }
            }
            if stage == Stage::Approve {
                let mut claimed_query =
                    db.prepare("SELECT action FROM approvals WHERE repo=? AND number=?")?;
                let claimed: std::collections::HashSet<String> = claimed_query
                    .query_map(params![repo, number], |r| r.get(0))?
                    .collect::<rusqlite::Result<_>>()?;
                text.push_str(&format!("\nProposed reply: {REPLY}"));
                for (key, caption) in [
                    ("label", format!("Add {label}")),
                    ("reply", "Send reply".into()),
                    ("close", format!("Close {kind}")),
                ] {
                    if !claimed.contains(key) {
                        buttons.push((format!("triage:{nonce}:{key}"), caption));
                    }
                }
            }
            nonce
        };
        self.discord.send(Notice { text, buttons }).await?;
        self.db
            .lock()
            .unwrap()
            .execute("UPDATE items SET announced=1 WHERE nonce=?", [nonce])?;
        Ok("announced on Discord")
    }

    fn digest(&self, repo: &str) -> Result<Option<(String, String)>> {
        let db = self.db.lock().unwrap();
        let day: String = db.query_row("SELECT date('now')", [], |r| r.get(0))?;
        if db
            .prepare("SELECT 1 FROM digests WHERE repo=? AND day=?")?
            .exists(params![repo, day])?
        {
            return Ok(None);
        }
        let count: u32 = db.query_row(
            "SELECT count(*) FROM items WHERE repo=? AND open AND announced",
            [repo],
            |r| r.get(0),
        )?;
        if count == 0 {
            return Ok(None);
        }
        let mut query = db.prepare(
            "SELECT kind,number,label,priority FROM items WHERE repo=? AND open AND announced
            ORDER BY priority DESC,updated,number LIMIT 10",
        )?;
        let mut text = format!("{repo} · {count} open · {day} UTC");
        for entry in query.query_map([repo], |r| {
            let (kind, n, label, high): (String, u32, String, bool) =
                (r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?);
            let priority = if high { "high" } else { "normal" };
            Ok(format!("\n{kind} #{n} · {label}, {priority}"))
        })? {
            text.push_str(&entry?)
        }
        Ok(Some((day, text)))
    }

    async fn summarize(&self, repo: &str) -> Result<()> {
        if !matches!(self.stages.get(repo), Some(Stage::Suggest | Stage::Approve)) {
            return Ok(());
        }
        if let Some((day, text)) = self.digest(repo)? {
            self.discord
                .send(Notice {
                    text,
                    buttons: vec![],
                })
                .await?;
            self.db.lock().unwrap().execute(
                "INSERT OR REPLACE INTO digests VALUES(?,?)",
                params![repo, day],
            )?;
        }
        Ok(())
    }

    pub async fn daily(self: Arc<Self>) {
        let mut tick = tokio::time::interval(Duration::from_secs(900));
        loop {
            tick.tick().await;
            if time::OffsetDateTime::now_utc().hour() < 9 {
                continue;
            }
            for repo in self.stages.keys() {
                if self.summarize(repo).await.is_err() {
                    tracing::warn!(repo, "triage digest failed")
                }
            }
        }
    }

    pub(crate) async fn approve(&self, id: &str, actor: crate::discord::Approver) -> Result<bool> {
        let Some((nonce, key)) = id.strip_prefix("triage:").and_then(|s| s.split_once(':')) else {
            return Ok(false);
        };
        let action = match key {
            "close" => Action::Close,
            "reply" => Action::Reply,
            "label" => Action::Label,
            _ => return Ok(false),
        };
        let proposal = {
            let db = self.db.lock().unwrap();
            let proposal = db
                .query_row(
                    "SELECT repo,number,kind,github_id,label,installation FROM items
                 WHERE nonce=? AND open AND announced",
                    [nonce],
                    |r| {
                        Ok(Proposal {
                            repo: r.get(0)?,
                            number: r.get(1)?,
                            pull: r.get::<_, String>(2)? == "PR",
                            github_id: r.get(3)?,
                            label: r.get(4)?,
                            installation: r.get(5)?,
                            action,
                        })
                    },
                )
                .optional()?;
            let Some(p) = proposal else { return Ok(false) };
            if self.stages.get(&p.repo) != Some(&Stage::Approve) {
                return Ok(false);
            }
            // Claim before I/O. Even a timeout may mean GitHub committed the write.
            if db.execute(
                "INSERT OR IGNORE INTO approvals(repo,number,action,actor) VALUES(?,?,?,?)",
                params![p.repo, p.number, key, actor.id().to_string()],
            )? == 0
            {
                return Ok(false);
            }
            p
        };
        let result = async {
            let token = self.tokens.token(proposal.installation).await?;
            self.writer.apply(&token, &proposal).await
        }
        .await;
        self.db.lock().unwrap().execute(
            "UPDATE approvals SET result=? WHERE repo=? AND number=? AND action=?",
            params![
                if result.is_ok() {
                    "sent"
                } else {
                    "check GitHub"
                },
                proposal.repo,
                proposal.number,
                key
            ],
        )?;
        result?;
        Ok(true)
    }
}

#[async_trait]
impl JobHandler for Triage {
    async fn handle(&self, job: &Job) -> Result<Outcome, WorkerError> {
        self.receive(job)
            .await
            .map(Outcome::Skipped)
            .map_err(|err| {
                tracing::warn!(%err, "triage delivery failed");
                PortError("triage delivery failed".into()).into()
            })
    }
}

pub struct RoutedWorker {
    pub automatic: Arc<dyn JobHandler>,
    pub triage: Arc<Triage>,
}

#[derive(Deserialize)]
struct Envelope {
    repository: Repository,
}
pub(crate) fn repository(payload: &[u8]) -> Option<String> {
    Some(
        serde_json::from_slice::<Envelope>(payload)
            .ok()?
            .repository
            .full_name
            .to_ascii_lowercase(),
    )
}

#[async_trait]
impl JobHandler for RoutedWorker {
    async fn handle(&self, job: &Job) -> Result<Outcome, WorkerError> {
        if job.event == "pull_request" {
            if repository(&job.payload).is_some_and(|repo| self.triage.manages(&repo)) {
                return Ok(Outcome::Skipped("automatic review disabled"));
            }
            return self.automatic.handle(job).await;
        }
        self.triage.handle(job).await
    }
}
