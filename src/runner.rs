//! Consumes the job queue: bounded concurrency, retry with backoff, dead-lettering
//! and an orderly drain on shutdown.

use std::collections::HashMap;
use std::future::Future;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Weak};
use std::time::Duration;

use async_trait::async_trait;
use serde::Deserialize;
use tokio::sync::{Mutex, Semaphore};

use crate::ports::{DeliveryStore, Event, Job, JobQueue, Lease, Recorder, RetryOutcome};
use crate::worker::{Outcome, Worker, WorkerError};

#[async_trait]
pub trait JobHandler: Send + Sync {
    async fn handle(&self, job: &Job) -> Result<Outcome, WorkerError>;
}

#[async_trait]
impl JobHandler for Worker {
    async fn handle(&self, job: &Job) -> Result<Outcome, WorkerError> {
        Worker::handle(self, job).await
    }
}

/// Default backoff: 5 s after the first failure, 30 s after the second, then 3 min.
pub fn default_backoff(attempt: u32) -> Duration {
    match attempt {
        0 | 1 => Duration::from_secs(5),
        2 => Duration::from_secs(30),
        _ => Duration::from_secs(180),
    }
}

pub struct Runner {
    pub queue: Arc<dyn JobQueue>,
    pub store: Arc<dyn DeliveryStore>,
    pub handler: Arc<dyn JobHandler>,
    pub history: Arc<dyn Recorder>,
    pub concurrency: usize,
    pub backoff: fn(u32) -> Duration,
    /// How long one `reserve` call waits; also the worst-case shutdown latency.
    pub poll: Duration,
}

#[derive(Deserialize)]
struct PullRequestKey {
    repository: RepositoryKey,
    #[serde(alias = "issue")]
    pull_request: PullRequestNumber,
}

#[derive(Deserialize)]
struct RepositoryKey {
    full_name: String,
}

#[derive(Deserialize)]
struct PullRequestNumber {
    number: u64,
}

fn pull_request_key(job: &Job) -> Option<(String, u64)> {
    if !matches!(
        job.event.as_str(),
        "pull_request" | "triage:pull_request" | "triage:issues"
    ) {
        return None;
    }
    let key: PullRequestKey = serde_json::from_slice(&job.payload).ok()?;
    Some((
        key.repository.full_name.to_ascii_lowercase(),
        key.pull_request.number,
    ))
}

impl Runner {
    /// Runs until `shutdown` completes, then waits for in-flight jobs to finish.
    ///
    /// Shutdown is observed between `reserve` calls rather than by cancelling one:
    /// dropping a reserve mid-flight could strand a job we just took from the queue.
    pub async fn run(&self, shutdown: impl Future<Output = ()> + Send + 'static) {
        let stop = Arc::new(AtomicBool::new(false));
        tokio::spawn({
            let stop = stop.clone();
            async move {
                shutdown.await;
                stop.store(true, Ordering::SeqCst);
            }
        });

        let permits = Arc::new(Semaphore::new(self.concurrency));
        // Keep a bounded lookahead so waiting for a PR doesn't consume a worker slot.
        let lease_capacity = (self.concurrency * 2) as u32;
        let lease_slots = Arc::new(Semaphore::new(lease_capacity as usize));
        let mut pr_locks: HashMap<_, Weak<Mutex<()>>> = HashMap::new();
        while !stop.load(Ordering::SeqCst) {
            let Ok(lease_slot) = lease_slots.clone().acquire_owned().await else {
                break;
            };
            if stop.load(Ordering::SeqCst) {
                break;
            }
            let lease = match self.queue.reserve(self.poll).await {
                Ok(Some(lease)) => lease,
                Ok(None) => continue,
                Err(err) => {
                    tracing::error!(%err, "reserve failed");
                    tokio::time::sleep(self.poll).await;
                    continue;
                }
            };
            let pr_lock = pull_request_key(&lease.job).map(|key| {
                pr_locks.retain(|_, lock| lock.strong_count() != 0);
                let entry = pr_locks.entry(key).or_default();
                entry.upgrade().unwrap_or_else(|| {
                    let lock = Arc::new(Mutex::new(()));
                    *entry = Arc::downgrade(&lock);
                    lock
                })
            });
            let ctx = Ctx {
                queue: self.queue.clone(),
                store: self.store.clone(),
                handler: self.handler.clone(),
                history: self.history.clone(),
                backoff: self.backoff,
            };
            let permits = permits.clone();
            tokio::spawn(async move {
                let _lease_slot = lease_slot;
                let _pr_guard = match pr_lock {
                    Some(lock) => Some(lock.lock_owned().await),
                    None => None,
                };
                let Ok(_permit) = permits.acquire_owned().await else {
                    return;
                };
                ctx.process(lease).await;
            });
        }

        tracing::info!("draining in-flight jobs");
        let _ = lease_slots.acquire_many(lease_capacity).await;
    }
}

struct Ctx {
    queue: Arc<dyn JobQueue>,
    store: Arc<dyn DeliveryStore>,
    handler: Arc<dyn JobHandler>,
    history: Arc<dyn Recorder>,
    backoff: fn(u32) -> Duration,
}

impl Ctx {
    async fn process(&self, lease: Lease) {
        let id = lease.job.delivery_id.clone();
        self.history.record(Event::AttemptStarted {
            job: lease.job.clone(),
            attempt: lease.attempt,
        });
        match self.handler.handle(&lease.job).await {
            Ok(outcome) => {
                tracing::info!(delivery_id = %id, ?outcome, "job done");
                self.ack(&lease).await;
                self.history.record(match outcome {
                    Outcome::Skipped(reason) => Event::Skipped { id, reason },
                    Outcome::Posted { created, labels } => Event::Posted {
                        id,
                        created,
                        labels,
                    },
                });
            }
            // A payload that cannot be understood will not improve on retry.
            Err(WorkerError::Payload(err)) => {
                tracing::error!(delivery_id = %id, %err, "job dropped: unusable payload");
                self.ack(&lease).await;
                self.history.record(Event::Dropped { id });
            }
            Err(WorkerError::Port(err)) => {
                let delay = (self.backoff)(lease.attempt);
                let failed = |retry_in| Event::AttemptFailed {
                    id: id.clone(),
                    error: err.to_string(),
                    retry_in,
                };
                match self.queue.retry(&lease, delay).await {
                    Ok(RetryOutcome::Retried) => {
                        self.history.record(failed(Some(delay)));
                        tracing::warn!(delivery_id = %id, attempt = lease.attempt, %err, "job failed, will retry");
                    }
                    Ok(RetryOutcome::DeadLettered) => {
                        self.history.record(failed(None));
                        tracing::error!(delivery_id = %id, attempt = lease.attempt, %err, "job dead-lettered");
                        // Let a manual redelivery from GitHub be accepted again.
                        if let Err(e) = self.store.release(&id).await {
                            tracing::error!(delivery_id = %id, err = %e, "could not release dedupe mark");
                        }
                    }
                    Err(e) => {
                        tracing::error!(delivery_id = %id, err = %e, "retry scheduling failed")
                    }
                }
            }
        }
    }

    async fn ack(&self, lease: &Lease) {
        if let Err(err) = self.queue.ack(lease).await {
            tracing::error!(delivery_id = %lease.job.delivery_id, %err, "ack failed");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::InMemoryQueue;
    use std::collections::VecDeque;
    use std::sync::Mutex;
    use std::sync::atomic::AtomicUsize;
    use tokio::time::Instant;

    #[derive(Clone, Copy)]
    enum Step {
        Ok,
        Transient,
        Permanent,
    }

    struct Scripted {
        script: Mutex<VecDeque<Step>>,
        calls: AtomicUsize,
        times: Mutex<Vec<Instant>>,
        running: AtomicUsize,
        max_running: AtomicUsize,
        work: Duration,
        finished: AtomicUsize,
    }

    impl Scripted {
        fn new(steps: &[Step], work: Duration) -> Arc<Self> {
            Arc::new(Self {
                script: Mutex::new(steps.iter().copied().collect()),
                calls: AtomicUsize::new(0),
                times: Mutex::default(),
                running: AtomicUsize::new(0),
                max_running: AtomicUsize::new(0),
                work,
                finished: AtomicUsize::new(0),
            })
        }
    }

    #[async_trait]
    impl JobHandler for Scripted {
        async fn handle(&self, _job: &Job) -> Result<Outcome, WorkerError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            self.times.lock().unwrap().push(Instant::now());
            let now = self.running.fetch_add(1, Ordering::SeqCst) + 1;
            self.max_running.fetch_max(now, Ordering::SeqCst);
            tokio::time::sleep(self.work).await;
            self.running.fetch_sub(1, Ordering::SeqCst);
            self.finished.fetch_add(1, Ordering::SeqCst);
            match self.script.lock().unwrap().pop_front().unwrap_or(Step::Ok) {
                Step::Ok => Ok(Outcome::Skipped("test")),
                Step::Transient => Err(WorkerError::Port(crate::ports::PortError("503".into()))),
                Step::Permanent => Err(WorkerError::Payload("bad".into())),
            }
        }
    }

    fn job(id: &str) -> Job {
        Job {
            delivery_id: id.into(),
            event: "pull_request".into(),
            payload: b"{}".to_vec(),
        }
    }

    fn backoff10(_: u32) -> Duration {
        Duration::from_secs(10)
    }

    struct Rig {
        queue: Arc<InMemoryQueue>,
        handler: Arc<Scripted>,
        stop: tokio::sync::oneshot::Sender<()>,
        task: tokio::task::JoinHandle<()>,
    }

    fn start(handler: Arc<Scripted>, concurrency: usize, max_attempts: u32) -> Rig {
        let queue = Arc::new(InMemoryQueue::new(max_attempts));
        let runner = Runner {
            queue: queue.clone(),
            store: queue.clone(),
            handler: handler.clone(),
            history: Arc::new(crate::ports::NoHistory),
            concurrency,
            backoff: backoff10,
            poll: Duration::from_secs(1),
        };
        let (stop, rx) = tokio::sync::oneshot::channel::<()>();
        let task = tokio::spawn(async move {
            runner
                .run(async move {
                    let _ = rx.await;
                })
                .await;
        });
        Rig {
            queue,
            handler,
            stop,
            task,
        }
    }

    impl Rig {
        async fn finish(self) {
            let _ = self.stop.send(());
            self.task.await.unwrap();
        }
    }

    #[tokio::test(start_paused = true)]
    async fn successful_job_is_handled_once() {
        let rig = start(Scripted::new(&[Step::Ok], Duration::ZERO), 2, 3);
        rig.queue.enqueue(job("a")).await.unwrap();
        tokio::time::sleep(Duration::from_secs(60)).await;
        assert_eq!(rig.handler.calls.load(Ordering::SeqCst), 1);
        assert!(rig.queue.dead_letters().is_empty());
        rig.finish().await;
    }

    #[tokio::test(start_paused = true)]
    async fn transient_failure_is_retried_after_the_backoff() {
        let rig = start(
            Scripted::new(&[Step::Transient, Step::Ok], Duration::ZERO),
            2,
            3,
        );
        rig.queue.enqueue(job("a")).await.unwrap();
        tokio::time::sleep(Duration::from_secs(60)).await;
        assert_eq!(rig.handler.calls.load(Ordering::SeqCst), 2);
        let t = rig.handler.times.lock().unwrap().clone();
        assert!(
            t[1] - t[0] >= Duration::from_secs(10),
            "retry came too early"
        );
        assert!(rig.queue.dead_letters().is_empty());
        rig.finish().await;
    }

    #[tokio::test(start_paused = true)]
    async fn exhausted_attempts_dead_letter_and_release_the_dedupe_mark() {
        let rig = start(
            Scripted::new(
                &[Step::Transient, Step::Transient, Step::Transient],
                Duration::ZERO,
            ),
            2,
            3,
        );
        assert!(
            rig.queue.enqueue_once(job("a")).await.unwrap(),
            "webhook accepts the delivery"
        );
        tokio::time::sleep(Duration::from_secs(120)).await;
        assert_eq!(rig.handler.calls.load(Ordering::SeqCst), 3);
        assert_eq!(rig.queue.dead_letters().len(), 1);
        assert!(
            rig.queue.enqueue_once(job("a")).await.unwrap(),
            "mark released so a manual GitHub redelivery is accepted again"
        );
        rig.finish().await;
    }

    #[tokio::test(start_paused = true)]
    async fn permanent_errors_are_dropped_without_retry() {
        let rig = start(Scripted::new(&[Step::Permanent], Duration::ZERO), 2, 3);
        rig.queue.enqueue(job("a")).await.unwrap();
        tokio::time::sleep(Duration::from_secs(120)).await;
        assert_eq!(rig.handler.calls.load(Ordering::SeqCst), 1);
        assert!(rig.queue.dead_letters().is_empty());
        rig.finish().await;
    }

    #[tokio::test(start_paused = true)]
    async fn concurrency_never_exceeds_the_limit_but_uses_it() {
        let rig = start(Scripted::new(&[], Duration::from_secs(5)), 2, 3);
        for i in 0..8 {
            rig.queue.enqueue(job(&format!("j{i}"))).await.unwrap();
        }
        tokio::time::sleep(Duration::from_secs(120)).await;
        assert_eq!(rig.handler.calls.load(Ordering::SeqCst), 8);
        assert_eq!(rig.handler.max_running.load(Ordering::SeqCst), 2);
        rig.finish().await;
    }

    #[tokio::test(start_paused = true)]
    async fn distinct_pr_keys_can_run_concurrently() {
        let rig = start(Scripted::new(&[], Duration::from_secs(5)), 3, 3);
        for (id, repo, number) in [
            ("a", "octo/repo", 7),
            ("b", "octo/repo", 8),
            ("c", "octo/other", 7),
        ] {
            let mut delivery = job(id);
            delivery.payload = serde_json::to_vec(&serde_json::json!({
                "repository": {"full_name": repo},
                "pull_request": {"number": number}
            }))
            .unwrap();
            rig.queue.enqueue(delivery).await.unwrap();
        }
        tokio::time::sleep(Duration::from_secs(10)).await;
        assert_eq!(rig.handler.finished.load(Ordering::SeqCst), 3);
        assert_eq!(rig.handler.max_running.load(Ordering::SeqCst), 3);
        rig.finish().await;
    }

    #[tokio::test(start_paused = true)]
    async fn same_pr_burst_does_not_use_all_worker_slots() {
        let rig = start(Scripted::new(&[], Duration::from_secs(5)), 4, 3);
        for (id, number) in [("a1", 7), ("a2", 7), ("a3", 7), ("a4", 7), ("b", 8)] {
            let mut delivery = job(id);
            delivery.payload = serde_json::to_vec(&serde_json::json!({
                "repository": {"full_name": "octo/repo"},
                "pull_request": {"number": number}
            }))
            .unwrap();
            rig.queue.enqueue(delivery).await.unwrap();
        }
        tokio::time::sleep(Duration::from_secs(6)).await;
        assert_eq!(rig.handler.finished.load(Ordering::SeqCst), 2);
        assert_eq!(rig.handler.max_running.load(Ordering::SeqCst), 2);
        let handler = rig.handler.clone();
        rig.finish().await;
        assert_eq!(handler.finished.load(Ordering::SeqCst), 5);
    }

    #[tokio::test(start_paused = true)]
    async fn shutdown_waits_for_in_flight_jobs() {
        let rig = start(Scripted::new(&[], Duration::from_secs(30)), 2, 3);
        rig.queue.enqueue(job("a")).await.unwrap();
        tokio::time::sleep(Duration::from_secs(5)).await; // job is mid-flight
        assert_eq!(rig.handler.running.load(Ordering::SeqCst), 1);
        let handler = rig.handler.clone();
        rig.finish().await; // returns only after the drain
        assert_eq!(
            handler.finished.load(Ordering::SeqCst),
            1,
            "in-flight job must complete"
        );
    }
}
