//! PR worker: summarize a pull request and label it. One comment per PR.

use std::sync::Arc;

use serde::Deserialize;

use crate::ports::{
    Event, InstallationTokens, Job, PortError, PrApi, PrInput, Recorder, Step, Summarizer,
};

/// Hidden marker that identifies the bot's single summary comment.
pub const MARKER: &str = "<!-- fxck-bot:summary -->";
/// Only these labels can ever be applied, whatever the model returns.
pub const ALLOWED_LABELS: &[&str] = &[
    "bug",
    "feature",
    "docs",
    "refactor",
    "tests",
    "chore",
    "dependencies",
];
pub const MAX_DIFF_CHARS: usize = 60_000;
const HANDLED_ACTIONS: &[&str] = &["opened", "synchronize", "reopened"];

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Skipped(&'static str),
    Posted { created: bool, labels: Vec<String> },
}

#[derive(Debug, thiserror::Error)]
pub enum WorkerError {
    #[error("invalid payload: {0}")]
    Payload(String),
    #[error(transparent)]
    Port(#[from] PortError),
}

pub struct Worker {
    pub tokens: Arc<dyn InstallationTokens>,
    pub api: Arc<dyn PrApi>,
    pub summarizer: Arc<dyn Summarizer>,
    pub history: Arc<dyn Recorder>,
}

#[derive(Deserialize)]
struct PullRequestEvent {
    action: String,
    installation: Option<Installation>,
    sender: Sender,
    repository: Repository,
    pull_request: PullRequest,
}

#[derive(Deserialize)]
struct Installation {
    id: i64,
}

#[derive(Deserialize)]
struct Sender {
    #[serde(rename = "type")]
    kind: String,
}

#[derive(Deserialize)]
struct Repository {
    full_name: String,
}

#[derive(Deserialize)]
struct PullRequest {
    number: u64,
    title: String,
    body: Option<String>,
}

impl Worker {
    pub async fn handle(&self, job: &Job) -> Result<Outcome, WorkerError> {
        if job.event != "pull_request" {
            return Ok(Outcome::Skipped("not an automatic review"));
        }
        let ev: PullRequestEvent = serde_json::from_slice(&job.payload)
            .map_err(|e| WorkerError::Payload(e.to_string()))?;

        if !HANDLED_ACTIONS.contains(&ev.action.as_str()) {
            return Ok(Outcome::Skipped("action not handled"));
        }
        // Bots (including other GitHub Apps) can be created by anyone: never act on them.
        if ev.sender.kind != "User" {
            return Ok(Outcome::Skipped("sender is not a User"));
        }
        let installation = ev
            .installation
            .ok_or_else(|| WorkerError::Payload("missing installation".into()))?;

        let repo = &ev.repository.full_name;
        let number = ev.pull_request.number;
        let id = &job.delivery_id;
        let step = |step| {
            self.history.record(Event::StepStarted {
                id: id.clone(),
                step,
            });
        };
        step(Step::Token);
        let token = self.tokens.token(installation.id).await?;

        step(Step::Fetch);
        let full = self.api.diff(&token, repo, number).await?;
        if full.len() > MAX_DIFF_CHARS {
            self.history.record(Event::DiffCut { id: id.clone() });
        }
        let diff = truncate_diff(&full, MAX_DIFF_CHARS);
        let input = PrInput {
            title: ev.pull_request.title,
            body: ev.pull_request.body.unwrap_or_default(),
            diff,
        };
        step(Step::Backend);
        let result = self.summarizer.summarize(&input).await?;
        let labels = filter_labels(&result.labels);

        let body = format!("{MARKER}\n## Summary\n\n{}\n", result.summary.trim());
        step(Step::Publish);
        let created = match self.api.find_comment(&token, repo, number, MARKER).await? {
            Some(id) => {
                self.api.update_comment(&token, repo, id, &body).await?;
                false
            }
            None => {
                self.api.create_comment(&token, repo, number, &body).await?;
                true
            }
        };
        if !labels.is_empty() {
            self.api.add_labels(&token, repo, number, &labels).await?;
        }
        Ok(Outcome::Posted { created, labels })
    }
}

/// Keeps only exact allow-listed labels, in first-seen order, without duplicates.
fn filter_labels(requested: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for l in requested {
        if ALLOWED_LABELS.contains(&l.as_str()) && !out.contains(l) {
            out.push(l.clone());
        }
    }
    out
}

/// Cuts `diff` to at most `max` chars on a line boundary and flags the cut.
pub fn truncate_diff(diff: &str, max: usize) -> String {
    if diff.len() <= max {
        return diff.to_owned();
    }
    let mut cut = max;
    while !diff.is_char_boundary(cut) {
        cut -= 1;
    }
    let mut head = &diff[..cut];
    if let Some(i) = head.rfind('\n') {
        head = &head[..=i];
    }
    format!("{head}[diff truncated]\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use std::sync::Mutex;
    use std::time::Duration;

    use crate::acp::AcpAgent;
    use crate::memory::InMemoryQueue;
    use crate::ports::{JobQueue, NoHistory};
    use crate::runner::{Runner, default_backoff};

    #[derive(Default)]
    struct FakeApi {
        existing_comment: Option<u64>,
        persist_comments: bool,
        calls: Mutex<Vec<String>>,
        bodies: Mutex<Vec<String>>,
    }

    #[async_trait]
    impl PrApi for FakeApi {
        async fn diff(&self, _t: &str, _r: &str, _n: u64) -> Result<String, PortError> {
            self.calls.lock().unwrap().push("diff".into());
            Ok("diff --git a/x b/x\n+hello\n".into())
        }
        async fn find_comment(
            &self,
            _t: &str,
            _r: &str,
            _n: u64,
            m: &str,
        ) -> Result<Option<u64>, PortError> {
            assert_eq!(m, MARKER);
            self.calls.lock().unwrap().push("find".into());
            let existing = if self.persist_comments {
                let existing = (!self.bodies.lock().unwrap().is_empty()).then_some(555);
                tokio::time::sleep(Duration::from_secs(1)).await;
                existing
            } else {
                self.existing_comment
            };
            Ok(existing)
        }
        async fn create_comment(
            &self,
            _t: &str,
            _r: &str,
            _n: u64,
            b: &str,
        ) -> Result<(), PortError> {
            self.calls.lock().unwrap().push("create".into());
            self.bodies.lock().unwrap().push(b.into());
            Ok(())
        }
        async fn update_comment(
            &self,
            _t: &str,
            _r: &str,
            id: u64,
            b: &str,
        ) -> Result<(), PortError> {
            self.calls.lock().unwrap().push(format!("update:{id}"));
            self.bodies.lock().unwrap().push(b.into());
            Ok(())
        }
        async fn add_labels(
            &self,
            _t: &str,
            _r: &str,
            _n: u64,
            l: &[String],
        ) -> Result<(), PortError> {
            self.calls
                .lock()
                .unwrap()
                .push(format!("labels:{}", l.join(",")));
            Ok(())
        }
    }

    struct FakeTokens;
    #[async_trait]
    impl InstallationTokens for FakeTokens {
        async fn token(&self, id: i64) -> Result<String, PortError> {
            assert_eq!(id, 99);
            Ok("tok".into())
        }
    }

    struct FakeSummarizer {
        labels: Vec<String>,
        seen: Mutex<Option<PrInput>>,
    }
    #[async_trait]
    impl Summarizer for FakeSummarizer {
        async fn summarize(&self, input: &PrInput) -> Result<crate::ports::Summary, PortError> {
            *self.seen.lock().unwrap() = Some(input.clone());
            Ok(crate::ports::Summary {
                summary: "Adds hello.".into(),
                labels: self.labels.clone(),
            })
        }
    }

    fn worker(api: Arc<FakeApi>, labels: &[&str]) -> (Worker, Arc<FakeSummarizer>) {
        let s = Arc::new(FakeSummarizer {
            labels: labels.iter().map(|l| l.to_string()).collect(),
            seen: Mutex::new(None),
        });
        (
            Worker {
                tokens: Arc::new(FakeTokens),
                api,
                summarizer: s.clone(),
                history: Arc::new(NoHistory),
            },
            s,
        )
    }

    fn job(action: &str, sender_type: &str) -> Job {
        let payload = serde_json::json!({
            "action": action,
            "installation": {"id": 99},
            "sender": {"type": sender_type},
            "repository": {"full_name": "octo/repo"},
            "pull_request": {"number": 7, "title": "Add hello", "body": null}
        });
        Job {
            delivery_id: "d".into(),
            event: "pull_request".into(),
            payload: payload.to_string().into_bytes(),
        }
    }

    #[tokio::test]
    async fn acp_review_posts_streamed_summary_and_filters_labels() {
        let api = Arc::new(FakeApi::default());
        let w = worker_with_acp_fixture(api.clone(), "review");
        let out = w.handle(&job("opened", "User")).await.unwrap();
        assert_eq!(
            out,
            Outcome::Posted {
                created: true,
                labels: vec!["feature".into()]
            }
        );
        assert_eq!(
            *api.bodies.lock().unwrap(),
            vec![format!("{MARKER}\n## Summary\n\nAdds hello via ACP.\n")]
        );
        assert_eq!(
            *api.calls.lock().unwrap(),
            ["diff", "find", "create", "labels:feature"]
        );
    }

    #[tokio::test]
    async fn acp_auth_required_does_not_post_or_echo_agent_details() {
        let api = Arc::new(FakeApi::default());
        let w = worker_with_acp_fixture(api.clone(), "auth required");
        let err = w.handle(&job("opened", "User")).await.unwrap_err();
        assert_eq!(
            err.to_string(),
            "ACP authentication required; sign in as the agent's runtime user"
        );
        assert_eq!(*api.calls.lock().unwrap(), ["diff"]);
    }

    #[tokio::test]
    async fn acp_provider_errors_use_fixed_messages_and_do_not_post() {
        for (scenario, expected) in [
            (
                "provider quota",
                "ACP provider quota exhausted; check the provider account or select another model",
            ),
            (
                "provider rate",
                "ACP provider rate limited the request; retry later",
            ),
            (
                "provider auth",
                "ACP authentication required; sign in as the agent's runtime user",
            ),
            ("provider unknown", "ACP session/prompt failed"),
        ] {
            let api = Arc::new(FakeApi::default());
            let w = worker_with_acp_fixture(api.clone(), scenario);
            let err = w.handle(&job("opened", "User")).await.unwrap_err();
            assert_eq!(err.to_string(), expected, "{scenario}");
            assert_eq!(*api.calls.lock().unwrap(), ["diff"]);
        }
    }

    fn worker_with_acp_fixture(api: Arc<FakeApi>, scenario: &str) -> Worker {
        Worker {
            tokens: Arc::new(FakeTokens),
            api,
            summarizer: Arc::new(AcpAgent::new(
                crate::acp::PYTHON.into(),
                vec![
                    concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fake_acp_agent.py").into(),
                    scenario.into(),
                ],
            )),
            history: Arc::new(NoHistory),
        }
    }

    #[tokio::test]
    async fn opened_pr_gets_one_comment_and_allowed_labels() {
        let api = Arc::new(FakeApi::default());
        let (w, _) = worker(api.clone(), &["feature", "tests"]);
        let out = w.handle(&job("opened", "User")).await.unwrap();
        assert_eq!(
            out,
            Outcome::Posted {
                created: true,
                labels: vec!["feature".into(), "tests".into()]
            }
        );
        let calls = api.calls.lock().unwrap().clone();
        assert_eq!(
            calls,
            vec!["diff", "find", "create", "labels:feature,tests"]
        );
        let body = api.bodies.lock().unwrap()[0].clone();
        assert!(body.starts_with(MARKER));
        assert!(body.contains("Adds hello."));
    }

    #[tokio::test]
    async fn synchronize_updates_existing_comment_instead_of_creating_another() {
        let api = Arc::new(FakeApi {
            existing_comment: Some(555),
            ..Default::default()
        });
        let (w, _) = worker(api.clone(), &["bug"]);
        let out = w.handle(&job("synchronize", "User")).await.unwrap();
        assert_eq!(
            out,
            Outcome::Posted {
                created: false,
                labels: vec!["bug".into()]
            }
        );
        let calls = api.calls.lock().unwrap().clone();
        assert!(calls.contains(&"update:555".to_string()));
        assert!(!calls.contains(&"create".to_string()));
    }

    #[tokio::test(start_paused = true)]
    async fn distinct_deliveries_for_one_pr_create_only_one_comment() {
        let api = Arc::new(FakeApi {
            persist_comments: true,
            ..Default::default()
        });
        let (worker, _) = worker(api.clone(), &[]);
        let queue = Arc::new(InMemoryQueue::new(3));
        queue.enqueue(job("opened", "User")).await.unwrap();
        let mut update = job("synchronize", "User");
        update.delivery_id = "another-delivery".into();
        queue.enqueue(update).await.unwrap();

        let runner = Runner {
            queue: queue.clone(),
            store: queue,
            history: Arc::new(NoHistory),
            handler: Arc::new(worker),
            concurrency: 2,
            backoff: default_backoff,
            poll: Duration::from_millis(100),
        };
        runner.run(tokio::time::sleep(Duration::from_secs(5))).await;

        assert_eq!(
            *api.calls.lock().unwrap(),
            ["diff", "find", "create", "diff", "find", "update:555"]
        );
    }

    #[tokio::test]
    async fn non_user_senders_are_ignored_without_any_api_call() {
        let api = Arc::new(FakeApi::default());
        let (w, s) = worker(api.clone(), &["bug"]);
        let out = w.handle(&job("opened", "Bot")).await.unwrap();
        assert_eq!(out, Outcome::Skipped("sender is not a User"));
        assert!(api.calls.lock().unwrap().is_empty());
        assert!(s.seen.lock().unwrap().is_none());
    }

    #[tokio::test]
    async fn unhandled_actions_are_ignored() {
        let api = Arc::new(FakeApi::default());
        let (w, _) = worker(api.clone(), &["bug"]);
        for action in ["closed", "edited", "labeled"] {
            let out = w.handle(&job(action, "User")).await.unwrap();
            assert_eq!(out, Outcome::Skipped("action not handled"));
        }
        assert!(api.calls.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn labels_outside_the_allow_list_and_duplicates_are_dropped() {
        let api = Arc::new(FakeApi::default());
        let (w, _) = worker(
            api.clone(),
            &["admin", "bug", "bug", "Bug", "security-override"],
        );
        let out = w.handle(&job("opened", "User")).await.unwrap();
        assert_eq!(
            out,
            Outcome::Posted {
                created: true,
                labels: vec!["bug".into()]
            }
        );
    }

    #[tokio::test]
    async fn no_valid_labels_means_no_label_call() {
        let api = Arc::new(FakeApi::default());
        let (w, _) = worker(api.clone(), &["admin"]);
        w.handle(&job("opened", "User")).await.unwrap();
        assert!(
            !api.calls
                .lock()
                .unwrap()
                .iter()
                .any(|c| c.starts_with("labels"))
        );
    }

    #[tokio::test]
    async fn summarizer_receives_title_empty_body_and_diff() {
        let api = Arc::new(FakeApi::default());
        let (w, s) = worker(api, &[]);
        w.handle(&job("opened", "User")).await.unwrap();
        let seen = s.seen.lock().unwrap().clone().unwrap();
        assert_eq!(seen.title, "Add hello");
        assert_eq!(seen.body, "");
        assert!(seen.diff.contains("+hello"));
    }

    #[tokio::test]
    async fn malformed_payload_is_a_payload_error() {
        let api = Arc::new(FakeApi::default());
        let (w, _) = worker(api, &[]);
        let bad = Job {
            delivery_id: "d".into(),
            event: "pull_request".into(),
            payload: b"{nope".to_vec(),
        };
        assert!(matches!(w.handle(&bad).await, Err(WorkerError::Payload(_))));
    }

    #[test]
    fn truncate_keeps_short_diffs_untouched() {
        assert_eq!(truncate_diff("a\nb\n", 100), "a\nb\n");
    }

    #[test]
    fn truncate_cuts_on_line_boundary_and_flags_it() {
        let out = truncate_diff("aaaa\nbbbb\ncccc\n", 10);
        assert!(out.starts_with("aaaa\nbbbb\n"));
        assert!(!out.contains("cccc"));
        assert!(out.ends_with("[diff truncated]\n"));
    }

    #[test]
    fn truncate_never_splits_a_multibyte_char() {
        let out = truncate_diff(&"é".repeat(50), 11);
        assert!(out.ends_with("[diff truncated]\n"));
    }
}
