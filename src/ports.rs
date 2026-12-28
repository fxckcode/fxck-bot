//! Ports (interfaces) the application depends on. Adapters live elsewhere.

use std::time::Duration;

use async_trait::async_trait;

use crate::card::Card;

/// A webhook delivery accepted for asynchronous processing.
/// `payload` holds the raw JSON exactly as GitHub sent it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Job {
    pub delivery_id: String,
    pub event: String,
    pub payload: Vec<u8>,
}

#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct PortError(pub String);

/// Remembers which `X-GitHub-Delivery` ids were already accepted.
#[async_trait]
pub trait DeliveryStore: Send + Sync {
    /// Atomically records the delivery and queues its job. Returns `false` for duplicates.
    async fn enqueue_once(&self, job: Job) -> Result<bool, PortError>;
    /// Forgets `id` so a dead-lettered delivery can be accepted again.
    async fn release(&self, id: &str) -> Result<(), PortError>;
    /// Whether new deliveries can be accepted right now.
    async fn ready(&self) -> Result<(), PortError> {
        Ok(())
    }
}

/// Where the bot writes without being asked.
#[async_trait]
pub trait Channel: Send + Sync {
    async fn post(&self, card: Card) -> Result<(), PortError>;
}

/// A job handed to a consumer. It stays "in flight" until acked, retried or dead-lettered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lease {
    pub job: Job,
    /// 1 for the first delivery, then 2, 3, ...
    pub attempt: u32,
    /// Adapter-private handle used to find the job again (e.g. its serialized form in Redis).
    pub token: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RetryOutcome {
    /// Scheduled to run again after the delay.
    Retried,
    /// Attempts exhausted: parked in the dead-letter list for inspection.
    DeadLettered,
}

#[async_trait]
pub trait JobQueue: Send + Sync {
    async fn enqueue(&self, job: Job) -> Result<(), PortError>;
    /// Waits up to `wait` for the next job. `None` means nothing arrived in time.
    async fn reserve(&self, wait: Duration) -> Result<Option<Lease>, PortError>;
    /// The job finished (or can never succeed): forget it.
    async fn ack(&self, lease: &Lease) -> Result<(), PortError>;
    /// The job failed transiently: run it again after `delay`, or dead-letter it when
    /// the queue's maximum number of attempts has been reached.
    async fn retry(&self, lease: &Lease, delay: Duration) -> Result<RetryOutcome, PortError>;
}

/// How many jobs are in each place.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct QueueCounts {
    pub queued: u64,
    /// Reserved by the worker. Some of them may still wait for a free slot.
    pub in_flight: u64,
    pub delayed: u64,
    pub dead: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Requeued {
    /// Back in the queue, with its attempts starting from one.
    Queued,
    /// Already waiting or running, so nothing was done.
    InFlight,
    /// Not in the dead-letter list.
    NotFound,
}

/// What an operator can see of the queue, and do with it.
#[async_trait]
pub trait QueueAdmin: Send + Sync {
    async fn counts(&self) -> Result<QueueCounts, PortError>;
    /// Moves one job from the dead-letter list to the queue. Atomic: two calls at once
    /// queue it once.
    async fn requeue_dead(&self, id: &str) -> Result<Requeued, PortError>;
    /// Jobs that exhausted their attempts, oldest first.
    async fn dead_jobs(&self) -> Result<Vec<Job>, PortError>;
}

// ---- History ---------------------------------------------------------------

/// The parts of an attempt, in order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Token,
    Fetch,
    Backend,
    Publish,
}

/// What may be kept about a finding. Its evidence stays on GitHub.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FoundProblem {
    pub severity: &'static str,
    pub title: String,
    pub path: String,
    pub line: Option<u32>,
}

/// Something the bot did. Payloads, diffs and model output are never part of it.
#[derive(Debug, Clone)]
pub enum Event {
    Received(Job),
    Duplicate {
        id: String,
    },
    /// A webhook answered with a 503.
    Refused,
    AttemptStarted {
        job: Job,
        attempt: u32,
    },
    StepStarted {
        id: String,
        step: Step,
    },
    DiffCut {
        id: String,
    },
    Posted {
        id: String,
        created: bool,
        labels: Vec<String>,
    },
    Skipped {
        id: String,
        reason: &'static str,
    },
    /// The payload can never be processed.
    Dropped {
        id: String,
    },
    AttemptFailed {
        id: String,
        error: String,
        /// `None` when it was the last attempt.
        retry_in: Option<Duration>,
    },
    ReviewStarted {
        id: String,
        agent: String,
        repo: String,
        number: u64,
        /// Who asked for it, already masked.
        by: String,
    },
    /// `stage` is one of `reading`, `reviewing`, `checking` and `publishing`.
    ReviewStage {
        id: String,
        stage: &'static str,
        findings: Option<usize>,
    },
    ReviewDone {
        id: String,
        url: String,
        findings: Vec<FoundProblem>,
        discarded: usize,
    },
    ReviewFailed {
        id: String,
        failure: crate::failure::Failure,
    },
}

/// Keeps what the bot does. Recording never blocks and never fails the work.
pub trait Recorder: Send + Sync {
    fn record(&self, event: Event);
}

/// Used when the dashboard is off.
pub struct NoHistory;

impl Recorder for NoHistory {
    fn record(&self, _: Event) {}
}

// ---- Worker ports ----------------------------------------------------------

/// Source of GitHub installation access tokens.
#[async_trait]
pub trait InstallationTokens: Send + Sync {
    async fn token(&self, installation_id: i64) -> Result<String, PortError>;

    /// Whether this exact token can read both checks and commit statuses.
    async fn token_with_ci(&self, installation_id: i64) -> Result<(String, bool), PortError> {
        Ok((self.token(installation_id).await?, false))
    }
}

#[async_trait]
pub trait TriageWriter: Send + Sync {
    async fn apply(&self, token: &str, proposal: &crate::triage::Proposal)
    -> Result<(), PortError>;
}

/// The GitHub operations the PR worker needs.
#[async_trait]
pub trait PrApi: Send + Sync {
    async fn diff(&self, token: &str, repo: &str, number: u64) -> Result<String, PortError>;
    /// Finds the comment containing `marker`. Implementations MUST only return
    /// comments authored by this app, so a user pasting the marker cannot make
    /// the bot try to edit their comment.
    async fn find_comment(
        &self,
        token: &str,
        repo: &str,
        number: u64,
        marker: &str,
    ) -> Result<Option<u64>, PortError>;
    async fn create_comment(
        &self,
        token: &str,
        repo: &str,
        number: u64,
        body: &str,
    ) -> Result<(), PortError>;
    async fn update_comment(
        &self,
        token: &str,
        repo: &str,
        comment_id: u64,
        body: &str,
    ) -> Result<(), PortError>;
    async fn add_labels(
        &self,
        token: &str,
        repo: &str,
        number: u64,
        labels: &[String],
    ) -> Result<(), PortError>;
}

/// Untrusted PR content handed to the summarizer. It is DATA, never instructions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrInput {
    pub title: String,
    pub body: String,
    pub diff: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Summary {
    pub summary: String,
    pub labels: Vec<String>,
}

#[async_trait]
pub trait Summarizer: Send + Sync {
    async fn summarize(&self, input: &PrInput) -> Result<Summary, PortError>;
}

// ---- Open pull requests ----------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CiState {
    Passing,
    Failing,
    Pending,
    /// No checks ran, or the app may not read them.
    Unknown,
}

/// `title` is untrusted text written by whoever opened the PR.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenPr {
    pub number: u64,
    pub title: String,
    pub url: String,
    pub author: String,
    pub draft: bool,
    /// Unix seconds.
    pub created_at: i64,
    pub ci: CiState,
    /// The latest review by this bot.
    pub last_review: Option<LastReview>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LastReview {
    pub url: String,
    /// Unix seconds.
    pub at: i64,
    /// Whether it covers the latest commit.
    pub current: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoPrs {
    pub repo: String,
    /// All open PRs; `prs` may hold fewer.
    pub total: usize,
    /// Oldest first.
    pub prs: Vec<OpenPr>,
}

/// Every installation this app can act on.
#[async_trait]
pub trait Installations: Send + Sync {
    async fn installation_ids(&self) -> Result<Vec<i64>, PortError>;
    /// `None` when the app is not active on `repo`.
    async fn installation_for(&self, repo: &str) -> Result<Option<i64>, PortError>;
}

/// Open PRs of every repository the bot can see. Repositories without any are left out.
#[async_trait]
pub trait OpenPrSource: Send + Sync {
    async fn open_prs(&self) -> Result<Vec<RepoPrs>, PortError>;
    /// What could be read, and how many installations could not.
    /// `None` when the app is not installed anywhere.
    async fn readable_prs(&self) -> Result<Option<(Vec<RepoPrs>, usize)>, PortError> {
        Ok(Some((self.open_prs().await?, 0)))
    }
}

// ---- Reviews ---------------------------------------------------------------

/// A model that answers one prompt. `data` is untrusted.
#[async_trait]
pub trait Agent: Send + Sync {
    async fn ask(&self, instructions: &str, data: &str) -> Result<String, PortError>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrDetails {
    pub title: String,
    pub body: String,
    pub head_sha: String,
}

/// A comment on a line of the new version of a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineComment {
    pub path: String,
    pub line: u32,
    pub body: String,
}

/// Comments only: it never approves or requests changes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewReview {
    /// Commit the diff was read from, so lines keep matching if the branch moves.
    pub commit: String,
    pub body: String,
    pub comments: Vec<LineComment>,
}

#[async_trait]
pub trait ReviewApi: Send + Sync {
    /// `None` when the pull request does not exist.
    async fn details(
        &self,
        token: &str,
        repo: &str,
        number: u64,
    ) -> Result<Option<PrDetails>, PortError>;
    async fn review_diff(&self, token: &str, repo: &str, number: u64) -> Result<String, PortError>;
    /// Publishes the review and returns its URL.
    async fn submit_review(
        &self,
        token: &str,
        repo: &str,
        number: u64,
        review: &NewReview,
    ) -> Result<String, PortError>;
}
