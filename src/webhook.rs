//! Public webhook receiver: verify, deduplicate, enqueue, answer fast.

use std::sync::Arc;
use std::time::Duration;

use axum::{
    Router,
    body::Bytes,
    extract::{DefaultBodyLimit, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
};

use crate::{
    ports::{DeliveryStore, Event, Job, Recorder},
    signature,
};

/// GitHub delivers payloads up to 25 MB; axum's default limit is 2 MB.
const MAX_BODY_BYTES: usize = 25 * 1024 * 1024;
/// How long `/ready` waits for the delivery store before saying it is not ready.
const READY_PATIENCE: Duration = Duration::from_secs(2);

#[derive(Clone)]
pub struct AppState {
    pub triage: Arc<std::collections::HashSet<String>>,
    pub secret: Arc<[u8]>,
    pub store: Arc<dyn DeliveryStore>,
    pub history: Arc<dyn Recorder>,
}

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/health", get(|| async { (StatusCode::OK, "ok") }))
        .route("/ready", get(ready))
        .route("/webhook", post(handle))
        .layer(DefaultBodyLimit::max(MAX_BODY_BYTES))
        .with_state(state)
}

/// Liveness is `/health`; this says whether a webhook would be queued now.
/// The answer never says why, so it is safe to expose with `/webhook`.
async fn ready(State(state): State<AppState>) -> (StatusCode, &'static str) {
    match tokio::time::timeout(READY_PATIENCE, state.store.ready()).await {
        Ok(Ok(())) => (StatusCode::OK, "ready"),
        Ok(Err(err)) => {
            tracing::warn!(%err, "not ready: the delivery store does not answer");
            (StatusCode::SERVICE_UNAVAILABLE, "not ready")
        }
        Err(_) => {
            tracing::warn!("not ready: the delivery store took too long to answer");
            (StatusCode::SERVICE_UNAVAILABLE, "not ready")
        }
    }
}

fn header<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name)?.to_str().ok()
}

async fn handle(State(state): State<AppState>, headers: HeaderMap, body: Bytes) -> StatusCode {
    // 1. Authenticate over the raw bytes, before looking at anything else.
    let Some(sig) = header(&headers, "x-hub-signature-256") else {
        return StatusCode::UNAUTHORIZED;
    };
    if !signature::verify(&state.secret, &body, sig) {
        return StatusCode::UNAUTHORIZED;
    }

    let (Some(event), Some(delivery_id)) = (
        header(&headers, "x-github-event"),
        header(&headers, "x-github-delivery"),
    ) else {
        return StatusCode::BAD_REQUEST;
    };

    // 2. Ack events we do not process (ping, push, ...) without queueing.
    // Redis jobs can outlive a mode change. Never replay a proposal as an automatic review.
    let managed = !state.triage.is_empty()
        && matches!(event, "issues" | "pull_request")
        && crate::triage::repository(&body).is_some_and(|repo| state.triage.contains(&repo));
    let event = match (managed, event) {
        (true, "issues" | "pull_request") => format!("triage:{event}"),
        (false, "pull_request") => event.to_owned(),
        _ => return StatusCode::ACCEPTED,
    };

    let job = Job {
        delivery_id: delivery_id.to_owned(),
        event,
        payload: body.to_vec(),
    };
    match state.store.enqueue_once(job.clone()).await {
        Ok(true) => {
            state.history.record(Event::Received(job));
            StatusCode::ACCEPTED
        }
        Ok(false) => {
            tracing::info!(delivery_id, "duplicate delivery ignored");
            state.history.record(Event::Duplicate {
                id: job.delivery_id,
            });
            StatusCode::ACCEPTED
        }
        Err(err) => {
            tracing::error!(%err, delivery_id, "webhook intake failed");
            state.history.record(Event::Refused);
            StatusCode::SERVICE_UNAVAILABLE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        memory::InMemoryQueue,
        ports::{NoHistory, PortError},
    };
    use async_trait::async_trait;
    use axum::{body::Body, http::Request};
    use hmac::{Hmac, KeyInit, Mac};
    use sha2::Sha256;
    use tower::ServiceExt;

    const SECRET: &[u8] = b"test-secret";

    #[tokio::test]
    async fn health_is_public_and_returns_ok() {
        let (app, rx) = app();
        let res = app
            .oneshot(Request::get("/health").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        let body = http_body_util::BodyExt::collect(res.into_body())
            .await
            .unwrap()
            .to_bytes();
        assert_eq!(body.as_ref(), b"ok");
        assert!(rx.try_reserve().is_none());
    }

    async fn get_text(app: Router, path: &str) -> (StatusCode, String) {
        let res = app
            .oneshot(Request::get(path).body(Body::empty()).unwrap())
            .await
            .unwrap();
        let status = res.status();
        let body = http_body_util::BodyExt::collect(res.into_body())
            .await
            .unwrap()
            .to_bytes();
        (status, String::from_utf8(body.to_vec()).unwrap())
    }

    #[tokio::test]
    async fn the_in_memory_queue_is_ready_without_redis() {
        let (app, _rx) = app();
        let answer = get_text(app, "/ready").await;
        assert_eq!(answer, (StatusCode::OK, "ready".into()));
    }

    struct Down {
        hangs: bool,
    }

    #[async_trait]
    impl DeliveryStore for Down {
        async fn enqueue_once(&self, _: Job) -> Result<bool, PortError> {
            Err(PortError("redis: private-host:6379 refused".into()))
        }

        async fn release(&self, _: &str) -> Result<(), PortError> {
            Ok(())
        }

        async fn ready(&self) -> Result<(), PortError> {
            if self.hangs {
                std::future::pending::<()>().await;
            }
            Err(PortError("redis: private-host:6379 refused".into()))
        }
    }

    fn down(hangs: bool) -> Router {
        router(AppState {
            triage: Default::default(),
            secret: Arc::from(SECRET),
            store: Arc::new(Down { hangs }),
            history: Arc::new(NoHistory),
        })
    }

    #[tokio::test]
    async fn a_store_that_fails_is_not_ready_but_still_alive_and_says_nothing_more() {
        let not_ready = (StatusCode::SERVICE_UNAVAILABLE, "not ready".to_string());
        assert_eq!(get_text(down(false), "/ready").await, not_ready);
        assert_eq!(
            get_text(down(false), "/health").await,
            (StatusCode::OK, "ok".into())
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_store_that_hangs_is_not_ready_after_a_short_wait() {
        let answer = get_text(down(true), "/ready").await;
        assert_eq!(
            answer,
            (StatusCode::SERVICE_UNAVAILABLE, "not ready".into())
        );
    }

    fn app() -> (Router, Arc<InMemoryQueue>) {
        configured(false)
    }
    fn configured(triage: bool) -> (Router, Arc<InMemoryQueue>) {
        let queue = Arc::new(InMemoryQueue::new(3));
        let state = AppState {
            triage: if triage {
                Arc::new(["a/b".to_string()].into())
            } else {
                Default::default()
            },
            secret: Arc::from(SECRET),
            store: queue.clone(),
            history: Arc::new(NoHistory),
        };
        (router(state), queue)
    }

    fn sign(body: &[u8]) -> String {
        let mut mac = Hmac::<Sha256>::new_from_slice(SECRET).unwrap();
        mac.update(body);
        format!("sha256={}", hex::encode(mac.finalize().into_bytes()))
    }

    fn request(event: &str, delivery: &str, body: &[u8], sig: Option<String>) -> Request<Body> {
        let mut b = Request::post("/webhook")
            .header("x-github-event", event)
            .header("x-github-delivery", delivery);
        if let Some(s) = sig {
            b = b.header("x-hub-signature-256", s);
        }
        b.body(Body::from(body.to_vec())).unwrap()
    }

    #[tokio::test]
    async fn signed_issues_reach_triage() {
        let (app, rx) = configured(true);
        let body = br#"{"action":"opened","repository":{"full_name":"A/B"}}"#;
        let res = app
            .oneshot(request("issues", "i", body, Some(sign(body))))
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::ACCEPTED);
        assert_eq!(
            rx.try_reserve().expect("issue enqueued").job.event,
            "triage:issues"
        );
    }

    #[tokio::test]
    async fn triage_only_routes_configured_repositories() {
        let (app, rx) = configured(true);
        for (repo, expected) in [("a/b", "triage:pull_request"), ("a/c", "pull_request")] {
            let payload = serde_json::json!({"repository":{"full_name":repo}}).to_string();
            let body = payload.as_bytes();
            let response = app
                .clone()
                .oneshot(request("pull_request", repo, body, Some(sign(body))))
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::ACCEPTED);
            assert_eq!(rx.try_reserve().unwrap().job.event, expected);
        }
    }

    #[tokio::test]
    async fn valid_pull_request_is_accepted_and_enqueued_with_raw_bytes() {
        let (app, rx) = app();
        let body = br#"{"action":  "opened"}"#; // odd spacing on purpose
        let res = app
            .oneshot(request("pull_request", "d1", body, Some(sign(body))))
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::ACCEPTED);
        let job = rx.try_reserve().expect("job enqueued").job;
        assert_eq!(job.delivery_id, "d1");
        assert_eq!(job.event, "pull_request");
        assert_eq!(job.payload, body.to_vec());
    }

    #[tokio::test]
    async fn bad_or_missing_signature_is_401_and_nothing_is_enqueued() {
        let (app, rx) = app();
        let body = b"{}";
        let bad = app
            .clone()
            .oneshot(request(
                "pull_request",
                "d1",
                body,
                Some("sha256=00".into()),
            ))
            .await
            .unwrap();
        let missing = app
            .oneshot(request("pull_request", "d2", body, None))
            .await
            .unwrap();
        assert_eq!(bad.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(missing.status(), StatusCode::UNAUTHORIZED);
        assert!(rx.try_reserve().is_none());
    }

    #[tokio::test]
    async fn duplicate_delivery_is_accepted_but_enqueued_once() {
        let (app, rx) = app();
        let body = b"{}";
        for _ in 0..2 {
            let res = app
                .clone()
                .oneshot(request("pull_request", "same", body, Some(sign(body))))
                .await
                .unwrap();
            assert_eq!(res.status(), StatusCode::ACCEPTED);
        }
        assert!(rx.try_reserve().is_some());
        assert!(rx.try_reserve().is_none());
    }

    #[tokio::test]
    async fn intake_failure_is_503_without_releasing_a_delivery_mark() {
        struct Unavailable;

        #[async_trait]
        impl DeliveryStore for Unavailable {
            async fn enqueue_once(&self, _: Job) -> Result<bool, PortError> {
                Err(PortError("intake unavailable".into()))
            }

            async fn release(&self, _: &str) -> Result<(), PortError> {
                panic!("the handler cannot tell whether intake committed")
            }
        }

        let app = router(AppState {
            triage: Default::default(),
            secret: Arc::from(SECRET),
            store: Arc::new(Unavailable),
            history: Arc::new(NoHistory),
        });
        let body = b"{}";
        let res = app
            .oneshot(request("pull_request", "d1", body, Some(sign(body))))
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::SERVICE_UNAVAILABLE);
    }

    #[tokio::test]
    async fn ping_and_unhandled_events_are_acknowledged_without_enqueueing() {
        let (app, rx) = app();
        let body = b"{}";
        for (i, ev) in ["ping", "push", "issues"].iter().enumerate() {
            let res = app
                .clone()
                .oneshot(request(ev, &format!("d{i}"), body, Some(sign(body))))
                .await
                .unwrap();
            assert_eq!(res.status(), StatusCode::ACCEPTED);
        }
        assert!(rx.try_reserve().is_none());
    }

    #[tokio::test]
    async fn missing_event_or_delivery_header_is_400() {
        let (app, _rx) = app();
        let body = b"{}";
        let req = Request::post("/webhook")
            .header("x-hub-signature-256", sign(body))
            .body(Body::from(body.to_vec()))
            .unwrap();
        assert_eq!(
            app.oneshot(req).await.unwrap().status(),
            StatusCode::BAD_REQUEST
        );
    }

    #[tokio::test]
    async fn payload_larger_than_axum_default_2mb_is_accepted() {
        let (app, rx) = app();
        let body = vec![b' '; 3 * 1024 * 1024];
        let res = app
            .oneshot(request("pull_request", "big", &body, Some(sign(&body))))
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::ACCEPTED);
        assert!(rx.try_reserve().is_some());
    }
}
