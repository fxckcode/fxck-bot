//! In-memory adapters: fine for tests and single-process development.

use std::collections::HashSet;
use std::sync::Mutex;

use async_trait::async_trait;
use tokio::sync::mpsc;

use crate::ports::{DeliveryStore, Job, JobQueue, PortError};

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
    tx: mpsc::UnboundedSender<Job>,
}

impl InMemoryQueue {
    pub fn new() -> (Self, mpsc::UnboundedReceiver<Job>) {
        let (tx, rx) = mpsc::unbounded_channel();
        (Self { tx }, rx)
    }
}

#[async_trait]
impl JobQueue for InMemoryQueue {
    async fn enqueue(&self, job: Job) -> Result<(), PortError> {
        self.tx
            .send(job)
            .map_err(|_| PortError("queue receiver dropped".into()))
    }
}
