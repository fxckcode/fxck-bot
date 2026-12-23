//! In-memory adapters: fine for tests and single-process development.
//! Nothing here survives a restart.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use tokio::sync::mpsc;

use crate::ports::{
    DeliveryStore, Job, JobQueue, Lease, PortError, QueueAdmin, QueueCounts, Requeued, RetryOutcome,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Place {
    Queued,
    InFlight,
    Delayed,
}

pub struct InMemoryQueue {
    tx: mpsc::UnboundedSender<(Job, u32)>,
    rx: tokio::sync::Mutex<mpsc::UnboundedReceiver<(Job, u32)>>,
    max_attempts: u32,
    dead: Mutex<Vec<Job>>,
    seen: Mutex<HashSet<String>>,
    places: Arc<Mutex<HashMap<String, Place>>>,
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
            places: Arc::default(),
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

    fn put(&self, id: &str, place: Place) {
        self.places.lock().unwrap().insert(id.to_owned(), place);
    }

    fn send(&self, job: Job) -> Result<(), PortError> {
        self.put(&job.delivery_id, Place::Queued);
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
            Ok(Some((job, attempt))) => {
                self.put(&job.delivery_id, Place::InFlight);
                Ok(Some(Lease {
                    job,
                    attempt,
                    token: String::new(),
                }))
            }
            _ => Ok(None),
        }
    }

    async fn ack(&self, lease: &Lease) -> Result<(), PortError> {
        self.places.lock().unwrap().remove(&lease.job.delivery_id);
        Ok(())
    }

    async fn retry(&self, lease: &Lease, delay: Duration) -> Result<RetryOutcome, PortError> {
        if lease.attempt >= self.max_attempts {
            self.places.lock().unwrap().remove(&lease.job.delivery_id);
            self.dead.lock().unwrap().push(lease.job.clone());
            return Ok(RetryOutcome::DeadLettered);
        }
        self.put(&lease.job.delivery_id, Place::Delayed);
        let (tx, job, next) = (self.tx.clone(), lease.job.clone(), lease.attempt + 1);
        let places = self.places.clone();
        tokio::spawn(async move {
            tokio::time::sleep(delay).await;
            places
                .lock()
                .unwrap()
                .insert(job.delivery_id.clone(), Place::Queued);
            let _ = tx.send((job, next));
        });
        Ok(RetryOutcome::Retried)
    }
}

#[async_trait]
impl QueueAdmin for InMemoryQueue {
    async fn counts(&self) -> Result<QueueCounts, PortError> {
        let places = self.places.lock().unwrap();
        let count = |place| places.values().filter(|p| **p == place).count() as u64;
        Ok(QueueCounts {
            queued: count(Place::Queued),
            in_flight: count(Place::InFlight),
            delayed: count(Place::Delayed),
            dead: self.dead.lock().unwrap().len() as u64,
        })
    }

    async fn requeue_dead(&self, id: &str) -> Result<Requeued, PortError> {
        let mut dead = self.dead.lock().unwrap();
        if self.places.lock().unwrap().contains_key(id) {
            return Ok(Requeued::InFlight);
        }
        let Some(at) = dead.iter().position(|job| job.delivery_id == id) else {
            return Ok(Requeued::NotFound);
        };
        self.send(dead.remove(at))?;
        self.seen.lock().unwrap().insert(id.to_owned());
        Ok(Requeued::Queued)
    }

    async fn dead_jobs(&self) -> Result<Vec<Job>, PortError> {
        Ok(self.dead_letters())
    }
}
