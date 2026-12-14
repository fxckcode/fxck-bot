//! In-memory adapters: fine for tests and single-process development.
//! Nothing here survives a restart.

use std::collections::HashSet;
use std::sync::Mutex;
use std::time::Duration;

use async_trait::async_trait;
use tokio::sync::mpsc;

use crate::ports::{DeliveryStore, Job, JobQueue, Lease, PortError, RetryOutcome};

pub struct InMemoryQueue {
    tx: mpsc::UnboundedSender<(Job, u32)>,
    rx: tokio::sync::Mutex<mpsc::UnboundedReceiver<(Job, u32)>>,
    max_attempts: u32,
    dead: Mutex<Vec<Job>>,
    seen: Mutex<HashSet<String>>,
}

impl InMemoryQueue {
    pub fn new(max_attempts: u32) -> Self {
        let (tx, rx) = mpsc::unbounded_channel();
        Self {
            tx,
            rx: tokio::sync::Mutex::new(rx),
            max_attempts,
            dead: Mutex::default(),
            seen: Mutex::default(),
        }
    }

    /// Jobs that exhausted their attempts.
    pub fn dead_letters(&self) -> Vec<Job> {
        self.dead.lock().unwrap().clone()
    }

    /// Non-blocking reserve, handy in tests.
    pub fn try_reserve(&self) -> Option<Lease> {
        let (job, attempt) = self.rx.try_lock().ok()?.try_recv().ok()?;
        Some(Lease {
            job,
            attempt,
            token: String::new(),
        })
    }

    fn send(&self, job: Job) -> Result<(), PortError> {
        self.tx
            .send((job, 1))
            .map_err(|_| PortError("queue closed".into()))
    }
}

#[async_trait]
impl DeliveryStore for InMemoryQueue {
    async fn enqueue_once(&self, job: Job) -> Result<bool, PortError> {
        let mut seen = self.seen.lock().unwrap();
        if seen.contains(&job.delivery_id) {
            return Ok(false);
        }
        let id = job.delivery_id.clone();
        self.send(job)?;
        seen.insert(id);
        Ok(true)
    }

    async fn release(&self, id: &str) -> Result<(), PortError> {
        self.seen.lock().unwrap().remove(id);
        Ok(())
    }
}

#[async_trait]
impl JobQueue for InMemoryQueue {
    async fn enqueue(&self, job: Job) -> Result<(), PortError> {
        self.send(job)
    }

    async fn reserve(&self, wait: Duration) -> Result<Option<Lease>, PortError> {
        let mut rx = self.rx.lock().await;
        match tokio::time::timeout(wait, rx.recv()).await {
            Ok(Some((job, attempt))) => Ok(Some(Lease {
                job,
                attempt,
                token: String::new(),
            })),
            _ => Ok(None),
        }
    }

    async fn ack(&self, _lease: &Lease) -> Result<(), PortError> {
        Ok(())
    }

    async fn retry(&self, lease: &Lease, delay: Duration) -> Result<RetryOutcome, PortError> {
        if lease.attempt >= self.max_attempts {
            self.dead.lock().unwrap().push(lease.job.clone());
            return Ok(RetryOutcome::DeadLettered);
        }
        let (tx, job, next) = (self.tx.clone(), lease.job.clone(), lease.attempt + 1);
        tokio::spawn(async move {
            tokio::time::sleep(delay).await;
            let _ = tx.send((job, next));
        });
        Ok(RetryOutcome::Retried)
    }
}
