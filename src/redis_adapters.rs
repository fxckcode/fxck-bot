//! Redis adapters for `DeliveryStore` and `JobQueue`.
//!
//! Queue layout (all keys share a prefix):
//! - `queue`      list   jobs waiting to run
//! - `processing` list   jobs reserved by a consumer (in flight)
//! - `delayed`    zset   jobs waiting out a retry backoff, scored by due time (Redis clock)
//! - `dead`       list   jobs that exhausted their attempts
//!
//! Reserving moves a job `queue -> processing` (LMOVE), so a crashed consumer never
//! loses it: call [`RedisQueue::recover_in_flight`] once at startup to put such jobs
//! back. That call is only safe while a single consumer process runs.
//!
//! Retries live in Redis (`delayed`), so unlike the in-memory adapter they survive
//! a restart.

use std::time::Duration;

use async_trait::async_trait;
use redis::{AsyncCommands, Script, aio::ConnectionManager};
use serde::{Deserialize, Serialize};
use tokio::time::Instant;

use crate::ports::{
    DeliveryStore, Job, JobQueue, Lease, PortError, QueueAdmin, QueueCounts, Requeued, RetryOutcome,
};

/// How often an idle `reserve` looks again. Polling avoids tying a blocking command's
/// timeout to the connection's response timeout.
const POLL: Duration = Duration::from_millis(200);

/// Delivery ids are remembered for a week (GitHub only allows redelivery for 3 days).
pub const DELIVERY_TTL_SECS: u64 = 7 * 24 * 3600;

// Lua scripts don't roll back earlier writes on a command error.
const ENQUEUE_ONCE: &str = r#"
if not redis.call('SET', KEYS[1], 1, 'NX', 'EX', ARGV[1]) then
  return 0
end
local pushed = redis.pcall('RPUSH', KEYS[2], ARGV[2])
if type(pushed) == 'table' and pushed.err then
  redis.call('DEL', KEYS[1])
  return pushed
end
return 1
"#;

const PROMOTE_DUE: &str = r#"
local t = redis.call('TIME')
local now = t[1] * 1000 + math.floor(t[2] / 1000)
local due = redis.call('ZRANGEBYSCORE', KEYS[1], '-inf', now, 'LIMIT', 0, 100)
for _, m in ipairs(due) do
  if redis.call('ZREM', KEYS[1], m) == 1 then redis.call('RPUSH', KEYS[2], m) end
end
return #due
"#;

// KEYS: processing, delayed, dead   ARGV: token, next envelope, delay ms, give_up (0|1)
// Returns 2 when dead-lettered, 1 when scheduled.
const RETRY: &str = r#"
redis.call('LREM', KEYS[1], 1, ARGV[1])
if ARGV[4] == '1' then
  redis.call('RPUSH', KEYS[3], ARGV[1])
  return 2
end
local t = redis.call('TIME')
local now = t[1] * 1000 + math.floor(t[2] / 1000)
redis.call('ZADD', KEYS[2], now + tonumber(ARGV[3]), ARGV[2])
return 1
"#;

// KEYS: processing, queue. Moves every in-flight job back to the front of the queue.
const RECOVER: &str = r#"
local n = 0
while redis.call('LMOVE', KEYS[1], KEYS[2], 'RIGHT', 'LEFT') do n = n + 1 end
return n
"#;

// KEYS: dead, queue, processing, delayed, delivery mark
// ARGV: how the job's envelope starts, seconds to remember the delivery
// Returns 1 when queued, 2 when it is already in flight, 0 when it is not dead.
// An envelope starts with its ID and ends with its attempt, so the payload between them,
// which is untrusted, is never searched.
const REQUEUE_DEAD: &str = r#"
local function is(raw) return string.sub(raw, 1, #ARGV[1]) == ARGV[1] end
for _, key in ipairs({KEYS[2], KEYS[3]}) do
  for _, raw in ipairs(redis.call('LRANGE', key, 0, -1)) do
    if is(raw) then return 2 end
  end
end
for _, raw in ipairs(redis.call('ZRANGE', KEYS[4], 0, -1)) do
  if is(raw) then return 2 end
end
local found
for _, raw in ipairs(redis.call('LRANGE', KEYS[1], 0, -1)) do
  if is(raw) then found = raw end
end
if not found then return 0 end
local fresh, replaced = string.gsub(found, '"attempt":%d+}$', '"attempt":1}')
if replaced ~= 1 then return 0 end
redis.call('LREM', KEYS[1], 0, found)
redis.call('RPUSH', KEYS[2], fresh)
redis.call('SET', KEYS[5], 1, 'EX', ARGV[2])
return 1
"#;

fn err(e: redis::RedisError) -> PortError {
    PortError(format!("redis: {e}"))
}

pub async fn connect(url: &str) -> Result<ConnectionManager, PortError> {
    let client = redis::Client::open(url).map_err(err)?;
    ConnectionManager::new(client).await.map_err(err)
}

#[derive(Serialize, Deserialize)]
struct Envelope {
    delivery_id: String,
    event: String,
    payload: String,
    attempt: u32,
}

impl Envelope {
    fn from_job(job: &Job, attempt: u32) -> Result<Self, PortError> {
        let payload = String::from_utf8(job.payload.clone())
            .map_err(|_| PortError("payload is not valid UTF-8".into()))?;
        Ok(Self {
            delivery_id: job.delivery_id.clone(),
            event: job.event.clone(),
            payload,
            attempt,
        })
    }

    fn into_job(self) -> (Job, u32) {
        let job = Job {
            delivery_id: self.delivery_id,
            event: self.event,
            payload: self.payload.into_bytes(),
        };
        (job, self.attempt)
    }

    fn to_json(&self) -> String {
        serde_json::to_string(self).expect("envelope serializes")
    }
}

pub struct RedisQueue {
    conn: ConnectionManager,
    prefix: String,
    max_attempts: u32,
}

impl RedisQueue {
    pub fn new(conn: ConnectionManager, prefix: &str, max_attempts: u32) -> Self {
        Self {
            conn,
            prefix: prefix.to_owned(),
            max_attempts,
        }
    }

    fn key(&self, name: &str) -> String {
        format!("{}:{name}", self.prefix)
    }

    fn delivery_key(&self, id: &str) -> String {
        format!("{}:delivery:{id}", self.prefix)
    }

    /// Puts jobs left in flight by a crashed consumer back on the queue. Returns how many.
    /// Only safe when this is the single consumer process.
    pub async fn recover_in_flight(&self) -> Result<u64, PortError> {
        let mut conn = self.conn.clone();
        Script::new(RECOVER)
            .key(self.key("processing"))
            .key(self.key("queue"))
            .invoke_async(&mut conn)
            .await
            .map_err(err)
    }

    /// Jobs that exhausted their attempts, oldest first.
    pub async fn dead_letters(&self) -> Result<Vec<Job>, PortError> {
        let mut conn = self.conn.clone();
        let raw: Vec<String> = conn.lrange(self.key("dead"), 0, -1).await.map_err(err)?;
        Ok(raw
            .iter()
            .filter_map(|r| serde_json::from_str::<Envelope>(r).ok())
            .map(|e| e.into_job().0)
            .collect())
    }

    async fn promote_due(&self) -> Result<(), PortError> {
        let mut conn = self.conn.clone();
        let _: u64 = Script::new(PROMOTE_DUE)
            .key(self.key("delayed"))
            .key(self.key("queue"))
            .invoke_async(&mut conn)
            .await
            .map_err(err)?;
        Ok(())
    }

    /// An entry we cannot parse would block the queue forever: park it for inspection.
    async fn quarantine(&self, raw: &str) -> Result<(), PortError> {
        let mut conn = self.conn.clone();
        redis::pipe()
            .atomic()
            .lrem(self.key("processing"), 1, raw)
            .ignore()
            .rpush(self.key("dead"), raw)
            .ignore()
            .query_async::<()>(&mut conn)
            .await
            .map_err(err)
    }
}

#[async_trait]
impl JobQueue for RedisQueue {
    async fn enqueue(&self, job: Job) -> Result<(), PortError> {
        let json = Envelope::from_job(&job, 1)?.to_json();
        let mut conn = self.conn.clone();
        let _: u64 = conn.rpush(self.key("queue"), json).await.map_err(err)?;
        Ok(())
    }

    async fn reserve(&self, wait: Duration) -> Result<Option<Lease>, PortError> {
        let deadline = Instant::now() + wait;
        loop {
            self.promote_due().await?;
            let mut conn = self.conn.clone();
            let raw: Option<String> = redis::cmd("LMOVE")
                .arg(self.key("queue"))
                .arg(self.key("processing"))
                .arg("LEFT")
                .arg("RIGHT")
                .query_async(&mut conn)
                .await
                .map_err(err)?;
            match raw {
                Some(raw) => match serde_json::from_str::<Envelope>(&raw) {
                    Ok(env) => {
                        let (job, attempt) = env.into_job();
                        return Ok(Some(Lease {
                            job,
                            attempt,
                            token: raw,
                        }));
                    }
                    Err(e) => {
                        tracing::error!(error = %e, "unparseable queue entry moved to the dead-letter list");
                        self.quarantine(&raw).await?;
                    }
                },
                None => {
                    let left = deadline.saturating_duration_since(Instant::now());
                    if left.is_zero() {
                        return Ok(None);
                    }
                    tokio::time::sleep(left.min(POLL)).await;
                }
            }
        }
    }

    async fn ack(&self, lease: &Lease) -> Result<(), PortError> {
        let mut conn = self.conn.clone();
        let _: u64 = conn
            .lrem(self.key("processing"), 1, &lease.token)
            .await
            .map_err(err)?;
        Ok(())
    }

    async fn retry(&self, lease: &Lease, delay: Duration) -> Result<RetryOutcome, PortError> {
        let give_up = lease.attempt >= self.max_attempts;
        let next = Envelope::from_job(&lease.job, lease.attempt + 1)?.to_json();
        let mut conn = self.conn.clone();
        let outcome: i64 = Script::new(RETRY)
            .key(self.key("processing"))
            .key(self.key("delayed"))
            .key(self.key("dead"))
            .arg(&lease.token)
            .arg(next)
            .arg(delay.as_millis() as u64)
            .arg(if give_up { 1 } else { 0 })
            .invoke_async(&mut conn)
            .await
            .map_err(err)?;
        Ok(if outcome == 2 {
            RetryOutcome::DeadLettered
        } else {
            RetryOutcome::Retried
        })
    }
}

#[async_trait]
impl DeliveryStore for RedisQueue {
    async fn enqueue_once(&self, job: Job) -> Result<bool, PortError> {
        let json = Envelope::from_job(&job, 1)?.to_json();
        let mut conn = self.conn.clone();
        Script::new(ENQUEUE_ONCE)
            .key(self.delivery_key(&job.delivery_id))
            .key(self.key("queue"))
            .arg(DELIVERY_TTL_SECS)
            .arg(json)
            .invoke_async(&mut conn)
            .await
            .map_err(err)
    }

    async fn release(&self, id: &str) -> Result<(), PortError> {
        let mut conn = self.conn.clone();
        let _: u64 = conn.del(self.delivery_key(id)).await.map_err(err)?;
        Ok(())
    }

    async fn ready(&self) -> Result<(), PortError> {
        let mut conn = self.conn.clone();
        let _: String = redis::cmd("PING")
            .query_async(&mut conn)
            .await
            .map_err(err)?;
        Ok(())
    }
}

#[async_trait]
impl QueueAdmin for RedisQueue {
    async fn counts(&self) -> Result<QueueCounts, PortError> {
        let mut conn = self.conn.clone();
        let (queued, in_flight, delayed, dead) = redis::pipe()
            .llen(self.key("queue"))
            .llen(self.key("processing"))
            .zcard(self.key("delayed"))
            .llen(self.key("dead"))
            .query_async(&mut conn)
            .await
            .map_err(err)?;
        Ok(QueueCounts {
            queued,
            in_flight,
            delayed,
            dead,
        })
    }

    async fn requeue_dead(&self, id: &str) -> Result<Requeued, PortError> {
        let start = format!("{{\"delivery_id\":{},", serde_json::Value::from(id));
        let mut conn = self.conn.clone();
        let outcome: i64 = Script::new(REQUEUE_DEAD)
            .key(self.key("dead"))
            .key(self.key("queue"))
            .key(self.key("processing"))
            .key(self.key("delayed"))
            .key(self.delivery_key(id))
            .arg(start)
            .arg(DELIVERY_TTL_SECS)
            .invoke_async(&mut conn)
            .await
            .map_err(err)?;
        Ok(match outcome {
            1 => Requeued::Queued,
            2 => Requeued::InFlight,
            _ => Requeued::NotFound,
        })
    }

    async fn dead_jobs(&self) -> Result<Vec<Job>, PortError> {
        self.dead_letters().await
    }
}

#[cfg(test)]
mod tests {
    //! Integration tests against a real Redis. They are `#[ignore]`d so a plain
    //! `cargo test` stays hermetic; run them with:
    //! `REDIS_URL=redis://127.0.0.1:6390 cargo test redis_adapters -- --ignored`

    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    async fn conn() -> ConnectionManager {
        let url = std::env::var("REDIS_URL").expect("set REDIS_URL to run the Redis tests");
        connect(&url).await.unwrap()
    }

    /// Unique prefix per test so tests never see each other's keys.
    fn prefix(test: &str) -> String {
        let n = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        format!("fxckbot-test:{test}:{n}")
    }

    async fn queue(test: &str, max_attempts: u32) -> (RedisQueue, String) {
        let p = prefix(test);
        (RedisQueue::new(conn().await, &p, max_attempts), p)
    }

    async fn len(q: &RedisQueue, name: &str) -> usize {
        let mut c = q.conn.clone();
        redis::cmd("LLEN")
            .arg(q.key(name))
            .query_async(&mut c)
            .await
            .unwrap()
    }

    async fn zlen(q: &RedisQueue) -> usize {
        let mut c = q.conn.clone();
        redis::cmd("ZCARD")
            .arg(q.key("delayed"))
            .query_async(&mut c)
            .await
            .unwrap()
    }

    async fn cleanup(q: &RedisQueue) {
        let mut c = q.conn.clone();
        for name in ["queue", "processing", "delayed", "dead"] {
            let _: u64 = redis::cmd("DEL")
                .arg(q.key(name))
                .query_async(&mut c)
                .await
                .unwrap();
        }
    }

    fn job(id: &str) -> Job {
        Job {
            delivery_id: id.into(),
            event: "pull_request".into(),
            payload: br#"{"a":  1}"#.to_vec(),
        }
    }

    const SHORT: Duration = Duration::from_millis(300);

    #[tokio::test]
    #[ignore = "needs REDIS_URL"]
    async fn a_connected_queue_is_ready() {
        let (q, _) = queue("ready", 3).await;
        q.ready().await.unwrap();
    }

    #[tokio::test]
    #[ignore = "needs REDIS_URL"]
    async fn enqueue_reserve_ack_roundtrip_keeps_raw_payload() {
        let (q, _) = queue("roundtrip", 3).await;
        q.enqueue(job("d1")).await.unwrap();
        let lease = q.reserve(SHORT).await.unwrap().expect("job");
        assert_eq!(lease.job, job("d1"));
        assert_eq!(lease.attempt, 1);
        assert_eq!(
            (len(&q, "queue").await, len(&q, "processing").await),
            (0, 1)
        );
        q.ack(&lease).await.unwrap();
        assert_eq!(len(&q, "processing").await, 0);
        cleanup(&q).await;
    }

    #[tokio::test]
    #[ignore = "needs REDIS_URL"]
    async fn reserve_on_an_empty_queue_times_out_with_none() {
        let (q, _) = queue("empty", 3).await;
        let started = Instant::now();
        assert!(q.reserve(SHORT).await.unwrap().is_none());
        assert!(started.elapsed() >= SHORT);
        cleanup(&q).await;
    }

    #[tokio::test]
    #[ignore = "needs REDIS_URL"]
    async fn queue_is_fifo() {
        let (q, _) = queue("fifo", 3).await;
        for id in ["a", "b", "c"] {
            q.enqueue(job(id)).await.unwrap();
        }
        let mut order = vec![];
        for _ in 0..3 {
            order.push(q.reserve(SHORT).await.unwrap().unwrap().job.delivery_id);
        }
        assert_eq!(order, ["a", "b", "c"]);
        cleanup(&q).await;
    }

    #[tokio::test]
    #[ignore = "needs REDIS_URL"]
    async fn retry_hides_the_job_until_the_delay_has_passed() {
        let (q, _) = queue("retry", 3).await;
        q.enqueue(job("d1")).await.unwrap();
        let lease = q.reserve(SHORT).await.unwrap().unwrap();
        let out = q.retry(&lease, Duration::from_millis(800)).await.unwrap();
        assert_eq!(out, RetryOutcome::Retried);
        assert_eq!((len(&q, "processing").await, zlen(&q).await), (0, 1));
        assert!(
            q.reserve(Duration::from_millis(200))
                .await
                .unwrap()
                .is_none(),
            "too early"
        );
        let again = q
            .reserve(Duration::from_secs(3))
            .await
            .unwrap()
            .expect("due now");
        assert_eq!((again.job.delivery_id.as_str(), again.attempt), ("d1", 2));
        cleanup(&q).await;
    }

    #[tokio::test]
    #[ignore = "needs REDIS_URL"]
    async fn exhausted_attempts_are_dead_lettered() {
        let (q, _) = queue("dead", 2).await;
        q.enqueue(job("d1")).await.unwrap();
        let first = q.reserve(SHORT).await.unwrap().unwrap();
        assert_eq!(
            q.retry(&first, Duration::ZERO).await.unwrap(),
            RetryOutcome::Retried
        );
        let second = q.reserve(Duration::from_secs(2)).await.unwrap().unwrap();
        assert_eq!(second.attempt, 2);
        assert_eq!(
            q.retry(&second, Duration::ZERO).await.unwrap(),
            RetryOutcome::DeadLettered
        );
        assert_eq!(q.dead_letters().await.unwrap(), vec![job("d1")]);
        assert_eq!(
            (
                len(&q, "queue").await,
                len(&q, "processing").await,
                zlen(&q).await
            ),
            (0, 0, 0)
        );
        cleanup(&q).await;
    }

    #[tokio::test]
    #[ignore = "needs REDIS_URL"]
    async fn crashed_consumer_jobs_come_back_after_recovery() {
        let (q, p) = queue("crash", 3).await;
        q.enqueue(job("d1")).await.unwrap();
        let _lost = q.reserve(SHORT).await.unwrap().unwrap(); // consumer "crashes": no ack
        let restarted = RedisQueue::new(conn().await, &p, 3);
        assert_eq!(restarted.recover_in_flight().await.unwrap(), 1);
        let lease = restarted.reserve(SHORT).await.unwrap().expect("recovered");
        assert_eq!(lease.job.delivery_id, "d1");
        cleanup(&q).await;
    }

    #[tokio::test]
    #[ignore = "needs REDIS_URL"]
    async fn pending_retries_survive_a_restart() {
        let (q, p) = queue("restart", 3).await;
        q.enqueue(job("d1")).await.unwrap();
        let lease = q.reserve(SHORT).await.unwrap().unwrap();
        q.retry(&lease, Duration::from_millis(500)).await.unwrap();
        drop(q); // process "restarts"
        let fresh = RedisQueue::new(conn().await, &p, 3);
        let again = fresh
            .reserve(Duration::from_secs(3))
            .await
            .unwrap()
            .expect("retry kept");
        assert_eq!(again.attempt, 2);
        cleanup(&fresh).await;
    }

    #[tokio::test]
    #[ignore = "needs REDIS_URL"]
    async fn unparseable_entries_are_quarantined_not_blocking() {
        let (q, _) = queue("poison", 3).await;
        let mut c = q.conn.clone();
        let _: u64 = redis::cmd("RPUSH")
            .arg(q.key("queue"))
            .arg("not json")
            .query_async(&mut c)
            .await
            .unwrap();
        q.enqueue(job("good")).await.unwrap();
        let lease = q
            .reserve(SHORT)
            .await
            .unwrap()
            .expect("good job still served");
        assert_eq!(lease.job.delivery_id, "good");
        assert_eq!(len(&q, "dead").await, 1);
        assert_eq!(
            len(&q, "processing").await,
            1,
            "only the good job is in flight"
        );
        cleanup(&q).await;
    }

    #[tokio::test]
    #[ignore = "needs REDIS_URL"]
    async fn intake_dedupes_releases_and_sets_expiry() {
        let (q, _) = queue("store", 3).await;
        assert!(q.enqueue_once(job("x")).await.unwrap());
        assert!(
            !q.enqueue_once(job("x")).await.unwrap(),
            "second sighting is a duplicate"
        );
        assert_eq!(len(&q, "queue").await, 1);
        let lease = q.reserve(SHORT).await.unwrap().expect("job enqueued");
        assert_eq!(lease.job, job("x"));
        assert_eq!(lease.attempt, 1);
        q.ack(&lease).await.unwrap();
        let mut c = conn().await;
        let ttl: i64 = redis::cmd("TTL")
            .arg(q.delivery_key("x"))
            .query_async(&mut c)
            .await
            .unwrap();
        assert!(ttl > 0 && ttl <= DELIVERY_TTL_SECS as i64, "ttl was {ttl}");
        q.release("x").await.unwrap();
        assert!(
            q.enqueue_once(job("x")).await.unwrap(),
            "released id is accepted again"
        );
        q.release("x").await.unwrap();
        cleanup(&q).await;
    }

    #[tokio::test]
    #[ignore = "needs REDIS_URL"]
    async fn concurrent_intake_enqueues_exactly_one_job() {
        let (q, _) = queue("race", 3).await;
        let results = futures::future::join_all((0..20).map(|_| q.enqueue_once(job("same")))).await;
        let results: Vec<_> = results.into_iter().map(Result::unwrap).collect();
        assert_eq!(results.iter().filter(|r| **r).count(), 1);
        assert_eq!(len(&q, "queue").await, 1);
        q.release("same").await.unwrap();
        cleanup(&q).await;
    }

    #[tokio::test]
    #[ignore = "needs REDIS_URL"]
    async fn enqueue_failure_leaves_no_dedupe_mark_and_allows_redelivery() {
        let (q, _) = queue("intake-error", 3).await;
        let mut c = q.conn.clone();
        let (): () = c.set(q.key("queue"), "not a list").await.unwrap();

        let error = q.enqueue_once(job("x")).await.unwrap_err();
        assert!(error.0.contains("WRONGTYPE"), "{error}");
        let marked: bool = c.exists(q.delivery_key("x")).await.unwrap();
        assert!(!marked);

        let _: u64 = c.del(q.key("queue")).await.unwrap();
        assert!(q.enqueue_once(job("x")).await.unwrap());
        assert_eq!(len(&q, "queue").await, 1);
        q.release("x").await.unwrap();
        cleanup(&q).await;
    }

    /// Leaves `id` in the dead-letter list.
    async fn kill(q: &RedisQueue, id: &str) {
        q.enqueue(job(id)).await.unwrap();
        let lease = q.reserve(SHORT).await.unwrap().unwrap();
        let outcome = q.retry(&lease, Duration::ZERO).await.unwrap();
        assert_eq!(outcome, RetryOutcome::DeadLettered);
    }

    #[tokio::test]
    #[ignore = "needs REDIS_URL"]
    async fn a_dead_job_goes_back_to_the_queue_with_new_attempts() {
        let (q, _) = queue("requeue", 1).await;
        kill(&q, "d1").await;
        kill(&q, "d2").await;
        assert_eq!(q.requeue_dead("d").await.unwrap(), Requeued::NotFound);
        assert_eq!(q.requeue_dead("d1").await.unwrap(), Requeued::Queued);
        assert_eq!(q.requeue_dead("d1").await.unwrap(), Requeued::InFlight);
        let counts = q.counts().await.unwrap();
        assert_eq!((counts.queued, counts.dead), (1, 1));
        let lease = q.reserve(SHORT).await.unwrap().unwrap();
        assert_eq!((lease.job.clone(), lease.attempt), (job("d1"), 1));
        assert_eq!(q.requeue_dead("d1").await.unwrap(), Requeued::InFlight);
        assert!(
            !q.enqueue_once(job("d1")).await.unwrap(),
            "still deduplicated"
        );
        q.release("d1").await.unwrap();
        cleanup(&q).await;
    }

    #[tokio::test]
    #[ignore = "needs REDIS_URL"]
    async fn concurrent_retries_queue_one_job() {
        let (q, _) = queue("requeue-race", 1).await;
        kill(&q, "same").await;
        let results = futures::future::join_all((0..10).map(|_| q.requeue_dead("same"))).await;
        let queued = results.into_iter().map(Result::unwrap);
        assert_eq!(queued.filter(|r| *r == Requeued::Queued).count(), 1);
        assert_eq!(len(&q, "queue").await, 1);
        q.release("same").await.unwrap();
        cleanup(&q).await;
    }

    #[tokio::test]
    #[ignore = "needs REDIS_URL"]
    async fn a_payload_cannot_pass_for_another_job() {
        let (q, _) = queue("requeue-spoof", 1).await;
        let mut spoof = job("real");
        spoof.payload = br#"{"delivery_id":"other","attempt":9}"#.to_vec();
        q.enqueue(spoof.clone()).await.unwrap();
        let lease = q.reserve(SHORT).await.unwrap().unwrap();
        q.retry(&lease, Duration::ZERO).await.unwrap();
        assert_eq!(q.requeue_dead("other").await.unwrap(), Requeued::NotFound);
        assert_eq!(q.requeue_dead("real").await.unwrap(), Requeued::Queued);
        assert_eq!(q.reserve(SHORT).await.unwrap().unwrap().job, spoof);
        q.release("real").await.unwrap();
        cleanup(&q).await;
    }
}
