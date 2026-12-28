//! What the bot did, kept in SQLite so it survives restarts.
//!
//! It holds references, times and fixed texts only: no payloads, diffs, pull request
//! texts or model output. Titles are remembered in memory to show them, never on disk.
//!
//! Events go through a channel to one thread, so a slow disk never slows the bot.

use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, mpsc};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context as _, Result};
use rusqlite::{Connection, OptionalExtension as _, params};
use serde::Deserialize;
use tokio::sync::watch;

use crate::failure::{self, Failure};
use crate::ports::{Event, Job, Recorder, Step};

/// Kept longer than the rest, because it says who did what.
pub const AUDIT_DAYS: u32 = 180;
const DAY_MS: i64 = 86_400_000;
const MAX_TITLES: usize = 5_000;

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS deliveries(
  id TEXT PRIMARY KEY, event TEXT NOT NULL, action TEXT NOT NULL, repo TEXT NOT NULL,
  pr INTEGER NOT NULL, sender TEXT NOT NULL, received_at INTEGER NOT NULL,
  started_at INTEGER NOT NULL, status TEXT NOT NULL, reason TEXT, created INTEGER,
  labels TEXT NOT NULL DEFAULT '[]', round INTEGER NOT NULL DEFAULT 1, finished_at INTEGER);
CREATE INDEX IF NOT EXISTS deliveries_at ON deliveries(received_at);
CREATE TABLE IF NOT EXISTS duplicates(
  delivery TEXT NOT NULL REFERENCES deliveries(id) ON DELETE CASCADE, at INTEGER NOT NULL);
CREATE INDEX IF NOT EXISTS duplicates_of ON duplicates(delivery);
CREATE TABLE IF NOT EXISTS retries(
  delivery TEXT NOT NULL REFERENCES deliveries(id) ON DELETE CASCADE,
  round INTEGER NOT NULL, at INTEGER NOT NULL, by TEXT NOT NULL,
  PRIMARY KEY(delivery, round));
CREATE TABLE IF NOT EXISTS attempts(
  delivery TEXT NOT NULL REFERENCES deliveries(id) ON DELETE CASCADE,
  round INTEGER NOT NULL, n INTEGER NOT NULL, started_at INTEGER NOT NULL,
  finished_at INTEGER, error TEXT, next_retry_at INTEGER, cut INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY(delivery, round, n));
CREATE TABLE IF NOT EXISTS steps(
  delivery TEXT NOT NULL, round INTEGER NOT NULL, n INTEGER NOT NULL, key TEXT NOT NULL,
  at INTEGER NOT NULL, ms INTEGER, failed INTEGER NOT NULL DEFAULT 0,
  FOREIGN KEY(delivery, round, n) REFERENCES attempts(delivery, round, n) ON DELETE CASCADE);
CREATE INDEX IF NOT EXISTS steps_of ON steps(delivery, round, n);
CREATE TABLE IF NOT EXISTS reviews(
  id TEXT PRIMARY KEY, agent TEXT NOT NULL, repo TEXT NOT NULL, pr INTEGER NOT NULL,
  by TEXT NOT NULL, started_at INTEGER NOT NULL, finished_at INTEGER, status TEXT NOT NULL,
  critical INTEGER NOT NULL DEFAULT 0, major INTEGER NOT NULL DEFAULT 0,
  minor INTEGER NOT NULL DEFAULT 0, discarded INTEGER NOT NULL DEFAULT 0, url TEXT, error TEXT);
CREATE INDEX IF NOT EXISTS reviews_at ON reviews(started_at);
CREATE TABLE IF NOT EXISTS stages(
  review TEXT NOT NULL REFERENCES reviews(id) ON DELETE CASCADE, key TEXT NOT NULL,
  started_at INTEGER NOT NULL, finished_at INTEGER, failed INTEGER NOT NULL DEFAULT 0, n INTEGER);
CREATE INDEX IF NOT EXISTS stages_of ON stages(review);
CREATE TABLE IF NOT EXISTS findings(
  review TEXT NOT NULL REFERENCES reviews(id) ON DELETE CASCADE, severity TEXT NOT NULL,
  title TEXT NOT NULL, path TEXT NOT NULL, line INTEGER);
CREATE INDEX IF NOT EXISTS findings_of ON findings(review);
CREATE TABLE IF NOT EXISTS events(at INTEGER NOT NULL, kind TEXT NOT NULL, text TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS audit(
  at INTEGER NOT NULL, operator TEXT NOT NULL, action TEXT NOT NULL, target TEXT NOT NULL,
  result TEXT NOT NULL, ip TEXT NOT NULL);
PRAGMA user_version = 1;
";

pub fn now_ms() -> i64 {
    let elapsed = SystemTime::now().duration_since(UNIX_EPOCH);
    elapsed.map_or(0, |d| d.as_millis().try_into().unwrap_or(i64::MAX))
}

/// The references in a webhook that the history needs.
#[derive(Debug, Default)]
struct About {
    action: String,
    repo: String,
    number: u64,
    title: String,
    sender: String,
}

impl About {
    fn of(job: &Job) -> Self {
        #[derive(Deserialize)]
        struct Payload {
            #[serde(default)]
            action: String,
            repository: Repository,
            #[serde(rename = "pull_request", alias = "issue")]
            item: Item,
            sender: Option<Sender>,
        }
        #[derive(Deserialize)]
        struct Repository {
            full_name: String,
        }
        #[derive(Deserialize)]
        struct Item {
            number: u64,
            #[serde(default)]
            title: String,
        }
        #[derive(Deserialize)]
        struct Sender {
            #[serde(default)]
            login: String,
        }
        let Ok(p) = serde_json::from_slice::<Payload>(&job.payload) else {
            return Self {
                repo: "unknown".into(),
                ..Self::default()
            };
        };
        Self {
            action: p.action.chars().take(40).collect(),
            repo: p.repository.full_name.chars().take(200).collect(),
            number: p.item.number,
            title: if job.event == "triage:issues" {
                String::new()
            } else {
                p.item.title.chars().take(300).collect()
            },
            sender: p
                .sender
                .map_or_else(|| "ghost".into(), |s| s.login.chars().take(100).collect()),
        }
    }
}

enum Message {
    Event(i64, Event),
    Retried(i64, String, String),
    System(i64, &'static str, String),
    #[cfg(test)]
    Flush(mpsc::Sender<()>),
}

pub struct History {
    db: Arc<Mutex<Connection>>,
    inbox: mpsc::Sender<Message>,
    changes: Arc<watch::Sender<u64>>,
    titles: Arc<Mutex<HashMap<(String, u64), String>>>,
    refused: Arc<AtomicU64>,
    /// Whether it survives a restart.
    pub is_stored: bool,
}

fn lock<T>(value: &Mutex<T>) -> MutexGuard<'_, T> {
    // A panic elsewhere leaves the data usable: every write is a transaction.
    value
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl History {
    /// Opens the file, or keeps everything in memory when `path` is `None`.
    pub fn open(path: Option<&Path>) -> Result<Self> {
        let db = match path {
            Some(path) => Connection::open(path)
                .with_context(|| format!("opening the history at {}", path.display()))?,
            None => Connection::open_in_memory()?,
        };
        db.pragma_update(None, "foreign_keys", true)?;
        if path.is_some() {
            db.pragma_update(None, "journal_mode", "WAL")?;
            db.pragma_update(None, "synchronous", "NORMAL")?;
        }
        db.execute_batch(SCHEMA).context("preparing the history")?;
        close_interrupted(&db, now_ms())?;

        let db = Arc::new(Mutex::new(db));
        let changes = Arc::new(watch::Sender::new(0));
        let titles = Arc::<Mutex<HashMap<_, _>>>::default();
        let (inbox, messages) = mpsc::channel();
        std::thread::Builder::new().name("history".into()).spawn({
            let (db, changes, titles) = (db.clone(), changes.clone(), titles.clone());
            move || {
                for message in messages {
                    let result = write(&mut lock(&db), &titles, message);
                    if let Err(err) = result {
                        tracing::error!(%err, "the history could not be written");
                    }
                    changes.send_modify(|version| *version += 1);
                }
            }
        })?;
        Ok(Self {
            db,
            inbox,
            changes,
            titles,
            refused: Arc::default(),
            is_stored: path.is_some(),
        })
    }

    /// Wakes up after every change.
    pub fn changes(&self) -> watch::Receiver<u64> {
        self.changes.subscribe()
    }

    /// Tells the dashboard that something outside the history changed.
    pub fn touch(&self) {
        self.changes.send_modify(|version| *version += 1);
    }

    /// Webhooks refused with a 503 since the bot started.
    pub fn refused(&self) -> u64 {
        self.refused.load(Ordering::Relaxed)
    }

    pub fn read<T>(&self, query: impl FnOnce(&Connection) -> rusqlite::Result<T>) -> Result<T> {
        Ok(query(&lock(&self.db))?)
    }

    pub fn title(&self, repo: &str, number: u64) -> String {
        let key = (repo.to_ascii_lowercase(), number);
        lock(&self.titles).get(&key).cloned().unwrap_or_default()
    }

    pub fn remember_title(&self, repo: &str, number: u64, title: &str) {
        remember(&self.titles, repo, number, title);
    }

    fn send(&self, message: Message) {
        // Fails only when the thread is gone, and then there is nobody to tell.
        let _ = self.inbox.send(message);
    }

    pub fn system(&self, kind: &'static str, text: impl Into<String>) {
        self.send(Message::System(now_ms(), kind, text.into()));
    }

    /// Notes that `by` asked for a dead job to run again. `at` is the time just before it
    /// went back to the queue, because the worker may finish it before this arrives.
    pub fn retried(&self, at: i64, id: &str, by: &str) {
        self.send(Message::Retried(at, id.into(), by.into()));
    }

    /// Written before answering, so an action is never left without a trace.
    pub fn audit(&self, entry: &AuditEntry<'_>) -> Result<()> {
        lock(&self.db).execute(
            "INSERT INTO audit VALUES(?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                now_ms(),
                entry.operator,
                entry.action,
                entry.target,
                entry.result,
                entry.ip
            ],
        )?;
        self.touch();
        Ok(())
    }

    /// Makes the history agree with the queue after a restart. `dead` holds the jobs that
    /// can be retried. Without `keeps_jobs`, everything that was waiting is gone.
    pub fn reconcile(&self, dead: &[Job], keeps_jobs: bool) -> Result<()> {
        let mut db = lock(&self.db);
        let tx = db.transaction()?;
        let now = now_ms();
        if !keeps_jobs {
            tx.execute(
                "UPDATE deliveries SET status = 'failed', finished_at = ?1
                 WHERE status IN ('queued', 'retrying')",
                [now],
            )?;
        }
        let gone: Vec<String> = tx
            .prepare("SELECT id FROM deliveries WHERE status = 'dead'")?
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        for id in gone {
            if !dead.iter().any(|job| job.delivery_id == id) {
                set_status(&tx, &id, "failed")?;
            }
        }
        for job in dead {
            let known: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM deliveries WHERE id = ?1)",
                [&job.delivery_id],
                |r| r.get(0),
            )?;
            if known {
                continue;
            }
            receive(&tx, &self.titles, now, job)?;
            finish_delivery(&tx, &job.delivery_id, now, "dead")?;
            tx.execute(
                "INSERT INTO attempts(delivery, round, n, started_at, finished_at, error)
                 VALUES(?1, 1, 3, ?2, ?2, ?3)",
                params![job.delivery_id, now, failure::UNKNOWN.kind],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Forgets what is older than `days`. Dead jobs stay, because they can be retried.
    pub fn prune(&self, days: u32) -> Result<()> {
        let mut db = lock(&self.db);
        let limit = now_ms() - i64::from(days) * DAY_MS;
        let audit = now_ms() - i64::from(AUDIT_DAYS) * DAY_MS;
        let tx = db.transaction()?;
        tx.execute(
            "DELETE FROM deliveries WHERE received_at < ?1 AND finished_at < ?1 AND status <> 'dead'",
            [limit],
        )?;
        tx.execute("DELETE FROM reviews WHERE started_at < ?1", [limit])?;
        tx.execute("DELETE FROM events WHERE at < ?1", [limit])?;
        tx.execute("DELETE FROM audit WHERE at < ?1", [audit])?;
        tx.commit()?;
        Ok(())
    }

    /// Waits until everything recorded so far is written.
    #[cfg(test)]
    pub fn flush(&self) {
        let (done, wait) = mpsc::channel();
        self.send(Message::Flush(done));
        wait.recv().unwrap();
    }
}

impl Recorder for History {
    fn record(&self, event: Event) {
        if matches!(event, Event::Refused) {
            self.refused.fetch_add(1, Ordering::Relaxed);
            self.touch();
            return;
        }
        self.send(Message::Event(now_ms(), event));
    }
}

pub struct AuditEntry<'a> {
    pub operator: &'a str,
    pub action: &'a str,
    pub target: &'a str,
    pub result: &'a str,
    pub ip: &'a str,
}

fn remember(titles: &Mutex<HashMap<(String, u64), String>>, repo: &str, number: u64, title: &str) {
    let mut titles = lock(titles);
    if titles.len() >= MAX_TITLES {
        titles.clear();
    }
    titles.insert((repo.to_ascii_lowercase(), number), title.to_owned());
}

/// A review cannot continue after a restart. A job can: Redis gives it back.
fn close_interrupted(db: &Connection, now: i64) -> rusqlite::Result<()> {
    db.execute(
        "UPDATE stages SET finished_at = ?1, failed = 1 WHERE finished_at IS NULL",
        [now],
    )?;
    db.execute(
        "UPDATE reviews SET status = 'failed', finished_at = ?1, error = ?2 WHERE status = 'running'",
        params![now, failure::INTERRUPTED.kind],
    )?;
    db.execute(
        "UPDATE steps SET failed = 1, ms = MAX(0, ?1 - at) WHERE ms IS NULL",
        [now],
    )?;
    db.execute(
        "UPDATE attempts SET finished_at = ?1, error = ?2 WHERE finished_at IS NULL",
        params![now, failure::INTERRUPTED.kind],
    )?;
    db.execute(
        "UPDATE deliveries SET status = 'queued' WHERE status = 'processing'",
        [],
    )?;
    Ok(())
}

fn receive(
    db: &Connection,
    titles: &Mutex<HashMap<(String, u64), String>>,
    at: i64,
    job: &Job,
) -> rusqlite::Result<()> {
    let about = About::of(job);
    if !about.title.is_empty() {
        remember(titles, &about.repo, about.number, &about.title);
    }
    db.execute(
        "INSERT OR IGNORE INTO deliveries(id, event, action, repo, pr, sender, received_at, started_at, status)
         VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7, 'queued')",
        params![
            job.delivery_id,
            job.event,
            about.action,
            about.repo,
            about.number as i64,
            about.sender,
            at
        ],
    )?;
    Ok(())
}

/// Starts the attempts again from one, unless that already happened.
fn begin_round(db: &Connection, id: &str, at: i64) -> rusqlite::Result<()> {
    db.execute(
        "UPDATE deliveries SET round = round + 1, status = 'queued', started_at = ?2,
           finished_at = NULL, reason = NULL
         WHERE id = ?1 AND finished_at <= ?2",
        params![id, at],
    )?;
    Ok(())
}

fn finish_step(db: &Connection, id: &str, at: i64, failed: bool) -> rusqlite::Result<()> {
    db.execute(
        "UPDATE steps SET ms = MAX(0, ?2 - at), failed = ?3 WHERE delivery = ?1 AND ms IS NULL",
        params![id, at, failed],
    )?;
    Ok(())
}

fn finish_attempt(
    db: &Connection,
    id: &str,
    at: i64,
    error: Option<Failure>,
    next: Option<i64>,
) -> rusqlite::Result<()> {
    finish_step(db, id, at, error.is_some())?;
    db.execute(
        "UPDATE attempts SET finished_at = ?2, error = ?3, next_retry_at = ?4
         WHERE delivery = ?1 AND finished_at IS NULL",
        params![id, at, error.map(|e| e.kind), next],
    )?;
    Ok(())
}

fn set_status(db: &Connection, id: &str, status: &str) -> rusqlite::Result<()> {
    db.execute(
        "UPDATE deliveries SET status = ?2 WHERE id = ?1",
        [id, status],
    )?;
    Ok(())
}

fn finish_delivery(db: &Connection, id: &str, at: i64, status: &str) -> rusqlite::Result<()> {
    db.execute(
        "UPDATE deliveries SET status = ?2, finished_at = ?3 WHERE id = ?1",
        params![id, status, at],
    )?;
    Ok(())
}

fn step_key(step: Step) -> &'static str {
    match step {
        Step::Token => "token",
        Step::Fetch => "fetch",
        Step::Backend => "backend",
        Step::Publish => "publish",
    }
}

fn step_named(key: &str) -> Option<Step> {
    [Step::Token, Step::Fetch, Step::Backend, Step::Publish]
        .into_iter()
        .find(|step| step_key(*step) == key)
}

fn write(
    db: &mut Connection,
    titles: &Mutex<HashMap<(String, u64), String>>,
    message: Message,
) -> rusqlite::Result<()> {
    let tx = db.transaction()?;
    match message {
        Message::Event(at, event) => apply(&tx, titles, at, event)?,
        Message::Retried(at, id, by) => {
            begin_round(&tx, &id, at)?;
            tx.execute(
                "INSERT OR REPLACE INTO retries(delivery, round, at, by)
                 SELECT id, round, ?2, ?3 FROM deliveries WHERE id = ?1",
                params![id, at, by],
            )?;
        }
        Message::System(at, kind, text) => {
            tx.execute(
                "INSERT INTO events VALUES(?1, ?2, ?3)",
                params![at, kind, text],
            )?;
        }
        #[cfg(test)]
        Message::Flush(done) => {
            let _ = done.send(());
        }
    }
    tx.commit()
}

fn apply(
    db: &Connection,
    titles: &Mutex<HashMap<(String, u64), String>>,
    at: i64,
    event: Event,
) -> rusqlite::Result<()> {
    match event {
        Event::Received(job) => {
            receive(db, titles, at, &job)?;
            // The worker may have been faster than this message.
            let is_again: bool = db.query_row(
                "SELECT finished_at IS NOT NULL AND received_at < ?2 - 1000 FROM deliveries WHERE id = ?1",
                params![job.delivery_id, at],
                |r| r.get(0),
            )?;
            if is_again {
                begin_round(db, &job.delivery_id, at)?;
                db.execute(
                    "INSERT OR IGNORE INTO retries(delivery, round, at, by)
                     SELECT id, round, ?2, 'GitHub' FROM deliveries WHERE id = ?1",
                    params![job.delivery_id, at],
                )?;
            }
        }
        Event::Duplicate { id } => {
            db.execute(
                "INSERT INTO duplicates SELECT id, ?2 FROM deliveries WHERE id = ?1",
                params![id, at],
            )?;
        }
        Event::Refused => {}
        Event::AttemptStarted { job, attempt } => {
            let id = &job.delivery_id;
            receive(db, titles, at, &job)?;
            begin_round(db, id, at)?;
            db.execute(
                "UPDATE deliveries SET status = 'processing' WHERE id = ?1",
                [id],
            )?;
            db.execute(
                "INSERT OR REPLACE INTO attempts(delivery, round, n, started_at)
                 SELECT id, round, ?2, ?3 FROM deliveries WHERE id = ?1",
                params![id, attempt, at],
            )?;
        }
        Event::StepStarted { id, step } => {
            finish_step(db, &id, at, false)?;
            db.execute(
                "INSERT INTO steps(delivery, round, n, key, at)
                 SELECT delivery, round, n, ?2, ?3 FROM attempts
                 WHERE delivery = ?1 AND finished_at IS NULL",
                params![id, step_key(step), at],
            )?;
        }
        Event::DiffCut { id } => {
            db.execute(
                "UPDATE attempts SET cut = 1 WHERE delivery = ?1 AND finished_at IS NULL",
                [id],
            )?;
        }
        Event::Posted {
            id,
            created,
            labels,
        } => {
            finish_attempt(db, &id, at, None, None)?;
            finish_delivery(db, &id, at, "posted")?;
            db.execute(
                "UPDATE deliveries SET created = ?2, labels = ?3 WHERE id = ?1",
                params![id, created, serde_json::Value::from(labels).to_string()],
            )?;
        }
        Event::Skipped { id, reason } => {
            finish_attempt(db, &id, at, None, None)?;
            finish_delivery(db, &id, at, "skipped")?;
            db.execute(
                "UPDATE deliveries SET reason = ?2 WHERE id = ?1",
                params![id, reason],
            )?;
        }
        Event::Dropped { id } => {
            finish_attempt(db, &id, at, Some(failure::BAD_PAYLOAD), None)?;
            finish_delivery(db, &id, at, "failed")?;
        }
        Event::AttemptFailed {
            id,
            error,
            retry_in,
        } => {
            let step: Option<String> = db
                .query_row(
                    "SELECT key FROM steps WHERE delivery = ?1 AND ms IS NULL",
                    [&id],
                    |r| r.get(0),
                )
                .optional()?;
            let failure = Failure::of(step.as_deref().and_then(step_named), &error);
            let next = retry_in.map(|d| at + i64::try_from(d.as_millis()).unwrap_or(0));
            finish_attempt(db, &id, at, Some(failure), next)?;
            if next.is_some() {
                db.execute(
                    "UPDATE deliveries SET status = 'retrying' WHERE id = ?1",
                    [&id],
                )?;
            } else {
                finish_delivery(db, &id, at, "dead")?;
            }
        }
        Event::ReviewStarted {
            id,
            agent,
            repo,
            number,
            by,
        } => {
            db.execute(
                "INSERT OR IGNORE INTO reviews(id, agent, repo, pr, by, started_at, status)
                 VALUES(?1, ?2, ?3, ?4, ?5, ?6, 'running')",
                params![id, agent, repo, number as i64, by, at],
            )?;
            next_stage(db, &id, at, Some(("reading", None)))?;
        }
        Event::ReviewStage {
            id,
            stage,
            findings,
        } => next_stage(db, &id, at, Some((stage, findings)))?,
        Event::ReviewDone {
            id,
            url,
            findings,
            discarded,
        } => {
            next_stage(db, &id, at, None)?;
            let count = |s| findings.iter().filter(|f| f.severity == s).count() as i64;
            db.execute(
                "UPDATE reviews SET status = 'done', finished_at = ?2, url = ?3, discarded = ?4,
                   critical = ?5, major = ?6, minor = ?7 WHERE id = ?1",
                params![
                    id,
                    at,
                    url,
                    discarded as i64,
                    count("critical"),
                    count("major"),
                    count("minor")
                ],
            )?;
            for f in findings {
                db.execute(
                    "INSERT INTO findings VALUES(?1, ?2, ?3, ?4, ?5)",
                    params![id, f.severity, f.title, f.path, f.line],
                )?;
            }
        }
        Event::ReviewFailed { id, failure } => {
            db.execute(
                "UPDATE stages SET failed = 1, finished_at = ?2 WHERE review = ?1 AND finished_at IS NULL",
                params![id, at],
            )?;
            db.execute(
                "UPDATE reviews SET status = 'failed', finished_at = ?2, error = ?3 WHERE id = ?1",
                params![id, at, failure.kind],
            )?;
        }
    }
    Ok(())
}

/// Closes the current stage and opens the next one.
fn next_stage(
    db: &Connection,
    review: &str,
    at: i64,
    stage: Option<(&str, Option<usize>)>,
) -> rusqlite::Result<()> {
    db.execute(
        "UPDATE stages SET finished_at = ?2 WHERE review = ?1 AND finished_at IS NULL",
        params![review, at],
    )?;
    if let Some((key, findings)) = stage {
        db.execute(
            "INSERT INTO stages(review, key, started_at, n) VALUES(?1, ?2, ?3, ?4)",
            params![review, key, at, findings.map(|n| n as i64)],
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ports::FoundProblem;
    use std::time::Duration;

    fn job(id: &str) -> Job {
        let payload = serde_json::json!({
            "action": "opened",
            "sender": {"login": "ana", "type": "User"},
            "repository": {"full_name": "o/r"},
            "pull_request": {"number": 7, "title": "SECRET TITLE", "body": "SECRET BODY"}
        });
        Job {
            delivery_id: id.into(),
            event: "pull_request".into(),
            payload: payload.to_string().into_bytes(),
        }
    }

    fn column(history: &History, sql: &str) -> String {
        history.flush();
        let read = |db: &Connection| {
            db.query_row(sql, [], |r| {
                r.get::<_, rusqlite::types::Value>(0)
                    .map(|v| format!("{v:?}"))
            })
        };
        history.read(read).unwrap()
    }

    fn fail(history: &History, id: &str, attempt: u32, retry_in: Option<Duration>) {
        history.record(Event::AttemptStarted {
            job: job(id),
            attempt,
        });
        for step in [Step::Token, Step::Fetch, Step::Backend] {
            history.record(Event::StepStarted {
                id: id.into(),
                step,
            });
        }
        history.record(Event::AttemptFailed {
            id: id.into(),
            error: "anthropic returned 401 Unauthorized".into(),
            retry_in,
        });
    }

    #[test]
    fn attempts_keep_the_step_and_the_kind_of_failure() {
        let history = History::open(None).unwrap();
        history.record(Event::Received(job("d")));
        fail(&history, "d", 1, Some(Duration::from_secs(5)));
        assert_eq!(
            column(&history, "SELECT status FROM deliveries"),
            "Text(\"retrying\")"
        );
        fail(&history, "d", 2, None);
        assert_eq!(
            column(&history, "SELECT status FROM deliveries"),
            "Text(\"dead\")"
        );
        assert_eq!(
            column(&history, "SELECT group_concat(error) FROM attempts"),
            "Text(\"anthropic_auth,anthropic_auth\")"
        );
        assert_eq!(
            column(&history, "SELECT group_concat(key) FROM steps WHERE failed"),
            "Text(\"backend,backend\")"
        );
    }

    #[test]
    fn a_retry_starts_a_new_round_even_if_the_worker_is_faster() {
        for worker_first in [false, true] {
            let history = History::open(None).unwrap();
            fail(&history, "d", 1, None);
            let start = Event::AttemptStarted {
                job: job("d"),
                attempt: 1,
            };
            if worker_first {
                history.record(start);
                history.retried(now_ms(), "d", "local");
            } else {
                history.retried(now_ms(), "d", "local");
                history.record(start);
            }
            assert_eq!(
                column(&history, "SELECT round FROM deliveries"),
                "Integer(2)"
            );
            assert_eq!(column(&history, "SELECT round FROM retries"), "Integer(2)");
            assert_eq!(
                column(&history, "SELECT COUNT(*) FROM attempts"),
                "Integer(2)"
            );
        }
    }

    #[test]
    fn triage_issue_history_keeps_references_without_text() {
        let history = History::open(None).unwrap();
        for (id, number, action) in [("a", 7, "opened"), ("b", 7, "closed"), ("c", 8, "opened")] {
            let payload = serde_json::json!({"action":action,"repository":{"full_name":"o/r"},
                "issue":{"number":number,"title":"SECRET","body":"SECRET"}});
            history.record(Event::Received(Job {
                delivery_id: id.into(),
                event: "triage:issues".into(),
                payload: payload.to_string().into_bytes(),
            }));
        }
        assert_eq!(
            column(
                &history,
                "SELECT group_concat(repo||'#'||pr||':'||action,',' ORDER BY id) FROM deliveries"
            ),
            r#"Text("o/r#7:opened,o/r#7:closed,o/r#8:opened")"#
        );
        assert_eq!(history.title("o/r", 7), "");
    }

    #[test]
    fn it_survives_a_restart_and_never_stores_what_the_pull_request_says() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("history.sqlite");
        let history = History::open(Some(&path)).unwrap();
        history.record(Event::Received(job("d")));
        history.record(Event::AttemptStarted {
            job: job("d"),
            attempt: 1,
        });
        history.record(Event::ReviewStarted {
            id: "r".into(),
            agent: "codex".into(),
            repo: "o/r".into(),
            number: 7,
            by: "1184…0932".into(),
        });
        history.flush();
        assert_eq!(history.title("O/R", 7), "SECRET TITLE");
        drop(history);

        let again = History::open(Some(&path)).unwrap();
        assert_eq!(
            column(&again, "SELECT status FROM deliveries"),
            "Text(\"queued\")"
        );
        assert_eq!(
            column(&again, "SELECT error FROM reviews"),
            "Text(\"interrupted\")"
        );
        assert_eq!(again.title("o/r", 7), "", "titles are only in memory");
        for file in std::fs::read_dir(dir.path()).unwrap() {
            let bytes = std::fs::read(file.unwrap().path()).unwrap();
            let text = String::from_utf8_lossy(&bytes);
            assert!(!text.contains("SECRET"), "the payload reached the disk");
        }
    }

    #[test]
    fn reviews_keep_their_stages_and_counts() {
        let history = History::open(None).unwrap();
        history.record(Event::ReviewStarted {
            id: "r".into(),
            agent: "codex".into(),
            repo: "o/r".into(),
            number: 7,
            by: "x".into(),
        });
        for (stage, findings) in [
            ("reviewing", None),
            ("checking", Some(2)),
            ("publishing", None),
        ] {
            history.record(Event::ReviewStage {
                id: "r".into(),
                stage,
                findings,
            });
        }
        history.record(Event::ReviewDone {
            id: "r".into(),
            url: "https://x/1".into(),
            discarded: 1,
            findings: vec![FoundProblem {
                severity: "major",
                title: "T".into(),
                path: "a.rs".into(),
                line: Some(3),
            }],
        });
        assert_eq!(
            column(
                &history,
                "SELECT group_concat(key) FROM stages WHERE finished_at NOT NULL"
            ),
            "Text(\"reading,reviewing,checking,publishing\")"
        );
        assert_eq!(
            column(&history, "SELECT status || major || discarded FROM reviews"),
            "Text(\"done11\")"
        );
    }

    #[test]
    fn old_records_are_forgotten_except_dead_jobs() {
        let history = History::open(None).unwrap();
        for id in ["old", "dead", "new"] {
            history.record(Event::Received(job(id)));
        }
        history.flush();
        history
            .read(|db| {
                db.execute_batch(
                    "UPDATE deliveries SET received_at = 1, finished_at = 1, status = 'posted' WHERE id = 'old';
                     UPDATE deliveries SET received_at = 1, finished_at = 1, status = 'dead' WHERE id = 'dead';",
                )
            })
            .unwrap();
        history.prune(30).unwrap();
        assert_eq!(
            column(
                &history,
                "SELECT group_concat(id) FROM (SELECT id FROM deliveries ORDER BY id)"
            ),
            "Text(\"dead,new\")"
        );
    }

    #[test]
    fn jobs_that_died_before_this_history_can_be_seen() {
        let history = History::open(None).unwrap();
        history.reconcile(&[job("d")], true).unwrap();
        history.reconcile(&[job("d")], true).unwrap();
        assert_eq!(
            column(
                &history,
                "SELECT status || (SELECT error FROM attempts) FROM deliveries"
            ),
            "Text(\"deadunknown\")"
        );
    }

    #[test]
    fn jobs_the_queue_lost_cannot_be_retried() {
        let history = History::open(None).unwrap();
        history.record(Event::Received(job("waiting")));
        fail(&history, "dead", 1, None);
        history.flush();
        history.reconcile(&[], false).unwrap();
        assert_eq!(
            column(
                &history,
                "SELECT group_concat(DISTINCT status) FROM deliveries"
            ),
            "Text(\"failed\")"
        );
    }
}
