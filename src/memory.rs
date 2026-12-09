//! In-memory adapters: fine for tests and single-process development.
//! Nothing here survives a restart.

use std::collections::HashSet;
use std::sync::Mutex;
use std::time::Duration;

use async_trait::async_trait;
use tokio::sync::mpsc;

use crate::ports::{DeliveryStore, Job, JobQueue, Lease, PortError, RetryOutcome};

#[derive(Default)]
pub struct InMemoryDeliveryStore {
    seen: Mutex<HashSet<String>>,
}

#[async_trait]
impl DeliveryStore for InMemoryDeliveryStore {
    async fn first_seen(&self, id: &str) -> Result<bool, PortError> {
        Ok(self.seen.lock().unwrap().insert(id.to_owned()))
    }
    async fn release(&self, id: &str) -> Result<(), PortError> {
        self.seen.lock().unwrap().remove(id);
        Ok(())
    }
}

pub struct InMemoryQueue {
    tx: mpsc::UnboundedSender<(Job, u32)>,
    rx: tokio::sync::Mutex<mpsc::UnboundedReceiver<(Job, u32)>>,
    max_attempts: u32,
    dead: Mutex<Vec<Job>>,
}

impl InMemoryQueue {
    pub fn new(max_attempts: u32) -> Self {
        let (tx, rx) = mpsc::unbounded_channel();
        Self {
            tx,
            rx: tokio::sync::Mutex::new(rx),
            max_attempts,
            dead: Mutex::default(),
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
}

#[async_trait]
impl JobQueue for InMemoryQueue {
    async fn enqueue(&self, job: Job) -> Result<(), PortError> {
        self.tx
            .send((job, 1))
            .map_err(|_| PortError("queue closed".into()))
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
