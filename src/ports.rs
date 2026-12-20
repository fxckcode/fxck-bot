//! Ports (interfaces) the application depends on. Adapters live elsewhere.

use std::time::Duration;

use async_trait::async_trait;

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

// ---- Worker ports ----------------------------------------------------------

/// Source of GitHub installation access tokens.
#[async_trait]
pub trait InstallationTokens: Send + Sync {
    async fn token(&self, installation_id: i64) -> Result<String, PortError>;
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
