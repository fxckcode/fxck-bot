use std::time::Duration;

use reqwest::StatusCode;
use serde_json::{Value, json};
use tokio::net::TcpListener;

use super::settings::{Running, sections};
use super::*;
use crate::memory::InMemoryQueue;
use crate::ports::{
    CiState, DeliveryStore, Event, FoundProblem, Job, JobQueue, LastReview, OpenPr, PortError,
    QueueCounts, Recorder, Requeued, Step,
};

const PASSWORD: &str = "correct horse battery";
const SECRET: &str = "CANARY";

struct FakeGithub;

#[async_trait::async_trait]
impl Installations for FakeGithub {
    async fn installation_ids(&self) -> Result<Vec<i64>, PortError> {
        Ok(vec![1])
    }
    async fn installation_for(&self, _: &str) -> Result<Option<i64>, PortError> {
        Ok(Some(1))
    }
}

#[async_trait::async_trait]
impl OpenPrSource for FakeGithub {
    async fn open_prs(&self) -> Result<Vec<RepoPrs>, PortError> {
        let pr = OpenPr {
            number: 9,
            title: "<img src=x onerror=alert(1)>".into(),
            url: "https://github.com/o/r/pull/9".into(),
            author: "ana".into(),
            draft: false,
            created_at: 1_700_000_000,
            ci: CiState::Passing,
            last_review: Some(LastReview {
                url: "https://github.com/o/r/pull/9#pullrequestreview-1".into(),
                at: 1_700_000_100,
                current: false,
            }),
        };
        Ok(vec![RepoPrs {
            repo: "o/r".into(),
            total: 1,
            prs: vec![pr],
        }])
    }
}

/// A queue whose server is gone.
struct NoQueue;

#[async_trait::async_trait]
impl QueueAdmin for NoQueue {
    async fn counts(&self) -> Result<QueueCounts, PortError> {
        Err(PortError(format!("redis: {SECRET}")))
    }
    async fn requeue_dead(&self, _: &str) -> Result<Requeued, PortError> {
        Err(PortError(format!("redis: {SECRET}")))
    }
    async fn dead_jobs(&self) -> Result<Vec<Job>, PortError> {
        Err(PortError(format!("redis: {SECRET}")))
    }
}

struct Site {
    url: String,
    http: reqwest::Client,
    history: Arc<History>,
    stop: watch::Sender<bool>,
    task: tokio::task::JoinHandle<Result<()>>,
}

impl Site {
    async fn open(password: Option<&str>, queue: Arc<dyn QueueAdmin>) -> Self {
        let config = Config {
            address: "127.0.0.1:0".parse().unwrap(),
            password: password.map(String::from),
            session: Duration::from_secs(3600),
            history_days: 30,
            database: "history.sqlite".into(),
            checks_updates: false,
        };
        let backend = Backend {
            kind: "api",
            name: "a-model".into(),
            api_url: "https://api.anthropic.com".into(),
            command: String::new(),
        };
        let agents = BTreeMap::from([("codex".into(), "codex-acp".into())]);
        let history = Arc::new(History::open(None).unwrap());
        let sources = Sources {
            settings: sections(&Running {
                app_id: "123",
                bot_login: "app[bot]",
                github_api: &format!("https://{SECRET}:x@github.example/{SECRET}"),
                port: 3000,
                backend: &backend,
                agents: &agents,
                discord: None,
                redis: Some("redis:6379"),
                log_filter: "info",
                dashboard: &config,
            }),
            history: history.clone(),
            queue,
            installations: Arc::new(FakeGithub),
            prs: Arc::new(FakeGithub),
            discord: None,
            discord_people: 0,
            redis: Some("redis:6379".into()),
            webhook_port: 3000,
            bot_login: "app[bot]".into(),
            backend,
            agents,
        };
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let (stop, stopped) = watch::channel(false);
        let task = tokio::spawn(server::serve_on(
            Dashboard::new(config, sources),
            listener,
            stopped,
        ));
        Self {
            url,
            http: reqwest::Client::builder().no_proxy().build().unwrap(),
            history,
            stop,
            task,
        }
    }

    fn get(&self, path: &str) -> reqwest::RequestBuilder {
        self.http.get(format!("{}{path}", self.url))
    }

    fn post(&self, path: &str) -> reqwest::RequestBuilder {
        self.http.post(format!("{}{path}", self.url))
    }

    async fn json(&self, path: &str) -> Value {
        self.history.flush();
        let reply = self.get(path).send().await.unwrap();
        assert_eq!(reply.status(), StatusCode::OK, "{path}");
        reply.json().await.unwrap()
    }

    async fn sign_in(&self, password: &str) -> reqwest::Response {
        let body = json!({ "password": password });
        self.post("/api/login").json(&body).send().await.unwrap()
    }
}

fn job(id: &str) -> Job {
    let payload = json!({
        "action": "opened",
        "sender": {"login": "ana"},
        "repository": {"full_name": "o/r", "private_note": SECRET},
        "pull_request": {"number": 7, "title": "A title", "body": SECRET}
    });
    Job {
        delivery_id: id.into(),
        event: "pull_request".into(),
        payload: payload.to_string().into_bytes(),
    }
}

/// A queue with one job that gave up, and its history.
async fn dead_job(
    site: impl AsyncFnOnce(Arc<InMemoryQueue>) -> Site,
) -> (Site, Arc<InMemoryQueue>) {
    let queue = Arc::new(InMemoryQueue::new(1));
    let site = site(queue.clone()).await;
    queue.enqueue_once(job("d1")).await.unwrap();
    let lease = queue.reserve(Duration::ZERO).await.unwrap().unwrap();
    queue.retry(&lease, Duration::ZERO).await.unwrap();
    site.history.record(Event::Received(job("d1")));
    site.history.record(Event::AttemptStarted {
        job: job("d1"),
        attempt: 1,
    });
    site.history.record(Event::StepStarted {
        id: "d1".into(),
        step: Step::Backend,
    });
    site.history.record(Event::AttemptFailed {
        id: "d1".into(),
        error: format!("anthropic returned 401 Unauthorized {SECRET}"),
        retry_in: None,
    });
    site.history.flush();
    (site, queue)
}

async fn status(request: reqwest::RequestBuilder) -> StatusCode {
    request.send().await.unwrap().status()
}

#[tokio::test]
async fn a_dead_job_is_retried_once_and_audited() {
    let (site, queue) = dead_job(async |queue| Site::open(None, queue).await).await;
    let errors = site.json("/api/errors").await;
    assert_eq!(errors["counts"]["dead"], 1);
    assert_eq!(errors["items"][0]["error"]["kind"], "anthropic_auth");

    let retry = "/api/deliveries/d1/retry";
    assert_eq!(status(site.post(retry)).await, StatusCode::ACCEPTED);
    assert_eq!(status(site.post(retry)).await, StatusCode::CONFLICT);
    assert_eq!(
        status(site.post("/api/deliveries/other/retry")).await,
        StatusCode::NOT_FOUND
    );
    let lease = queue.reserve(Duration::ZERO).await.unwrap().unwrap();
    assert_eq!((lease.job, lease.attempt), (job("d1"), 1));

    let trace = site.json("/api/deliveries/d1").await;
    assert_eq!(
        (&trace["status"], &trace["round"]),
        (&json!("queued"), &json!(2))
    );
    assert_eq!(trace["retries"][0]["by"], "local");
    let audit = site.json("/api/audit?action=retry").await;
    let results: Vec<_> = audit["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| &a["result"])
        .collect();
    assert_eq!(results, ["refused", "already_running", "queued"]);
    assert_eq!(audit["items"][0]["ip"], "127.0.0.1");
}

#[tokio::test]
async fn it_keeps_working_without_its_queue() {
    let site = Site::open(None, Arc::new(NoQueue)).await;
    let queue = site.json("/api/queue").await;
    assert_eq!(
        (&queue["available"], &queue["queue"]),
        (&json!(false), &Value::Null)
    );
    assert_eq!(site.json("/api/health").await["status"], "down");
    let retry = site.post("/api/deliveries/d1/retry");
    assert_eq!(status(retry).await, StatusCode::SERVICE_UNAVAILABLE);
}

#[tokio::test]
async fn nothing_private_reaches_the_browser() {
    let (site, _) = dead_job(async |queue| Site::open(None, queue).await).await;
    site.history.record(Event::ReviewStarted {
        id: "r1".into(),
        agent: "codex".into(),
        repo: "o/r".into(),
        number: 7,
        by: "1184…0932".into(),
    });
    site.history.record(Event::ReviewDone {
        id: "r1".into(),
        url: "https://github.com/x".into(),
        discarded: 0,
        findings: vec![FoundProblem {
            severity: "major",
            title: "T".into(),
            path: "a.rs".into(),
            line: None,
        }],
    });
    for path in [
        "health",
        "queue",
        "activity",
        "deliveries/d1",
        "reviews/r1",
        "reviews/running",
        "prs",
        "errors",
        "errors?tab=system",
        "errors?tab=reviews",
        "agents",
        "settings",
        "audit",
        "version",
        "session",
    ] {
        let text = site.json(&format!("/api/{path}")).await.to_string();
        assert!(!text.contains(SECRET), "{path}: {text}");
    }
    let settings = site.json("/api/settings").await.to_string();
    assert!(settings.contains(
        r#""configured":true,"env":"ANTHROPIC_API_KEY","name":"API key","redacted":true"#
    ));
}

#[tokio::test]
async fn activity_filters_and_pages() {
    let (site, _) = dead_job(async |queue| Site::open(None, queue).await).await;
    for i in 0..3 {
        site.history.record(Event::Received(job(&format!("w{i}"))));
    }
    for (query, expected) in [
        ("", 4),
        ("status=dead", 1),
        ("status=running,dead", 4),
        ("type=review", 0),
        ("repo=O/R", 4),
        ("q=O/r%237", 4),
        ("q=o/r%238", 0),
        ("q=TITLE", 4),
        ("q=w1", 1),
        ("range=1h", 4),
        ("until=5", 0),
        ("as_of=5", 0),
    ] {
        let found = site.json(&format!("/api/activity?{query}")).await;
        assert_eq!(found["total"], expected, "{query}");
    }
    let page = site.json("/api/activity?limit=3&page=2").await;
    assert_eq!(page["items"].as_array().unwrap().len(), 1);
    assert_eq!(page["pages"], 2);
    let bad = site.get("/api/activity?page=x");
    assert_eq!(status(bad).await, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn pull_requests_say_whether_their_review_is_current() {
    let site = Site::open(None, Arc::new(InMemoryQueue::new(1))).await;
    let item = &site.json("/api/prs").await["groups"][0]["items"][0];
    assert_eq!(item["review"]["state"], "outdated");
    assert_eq!(item["created_at"], 1_700_000_000_000_i64);
    assert_eq!(
        item["title"], "<img src=x onerror=alert(1)>",
        "sent as text"
    );
}

#[tokio::test]
async fn a_password_protects_everything_private() {
    let (site, _) = dead_job(async |queue| Site::open(Some(PASSWORD), queue).await).await;
    for path in ["health", "settings", "stream", "deliveries/d1"] {
        let path = format!("/api/{path}");
        assert_eq!(
            status(site.get(&path)).await,
            StatusCode::UNAUTHORIZED,
            "{path}"
        );
    }
    let retry = "/api/deliveries/d1/retry";
    assert_eq!(status(site.post(retry)).await, StatusCode::UNAUTHORIZED);
    assert_eq!(
        site.sign_in("wrong").await.status(),
        StatusCode::UNAUTHORIZED
    );

    let reply = site.sign_in(PASSWORD).await;
    let cookie = reply.headers()["set-cookie"].to_str().unwrap().to_owned();
    assert!(cookie.contains("HttpOnly; SameSite=Strict") && !cookie.contains("Secure"));
    let cookie = cookie.split(';').next().unwrap().to_owned();
    let with = |request: reqwest::RequestBuilder| request.header("cookie", &cookie);
    assert_eq!(status(with(site.get("/api/health"))).await, StatusCode::OK);

    // The connection that was open ends with the session.
    let mut stream = with(site.get("/api/stream")).send().await.unwrap();
    assert!(stream.chunk().await.unwrap().is_some());
    assert_eq!(status(with(site.post("/api/logout"))).await, StatusCode::OK);
    let rest = async { while let Ok(Some(_)) = stream.chunk().await {} };
    tokio::time::timeout(Duration::from_secs(5), rest)
        .await
        .unwrap();
    assert_eq!(
        status(with(site.get("/api/health"))).await,
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn too_many_wrong_passwords_wait() {
    let site = Site::open(Some(PASSWORD), Arc::new(InMemoryQueue::new(1))).await;
    for _ in 0..5 {
        site.sign_in("wrong").await;
    }
    let reply = site.sign_in(PASSWORD).await;
    assert_eq!(reply.status(), StatusCode::TOO_MANY_REQUESTS);
    let body: Value = reply.json().await.unwrap();
    assert!(body["error"]["until"].as_i64().unwrap() > crate::history::now_ms());
}

#[tokio::test]
async fn other_sites_can_neither_read_nor_act() {
    let site = Site::open(None, Arc::new(InMemoryQueue::new(1))).await;
    let rebound = site.get("/api/health").header("host", "evil.example:3001");
    assert_eq!(status(rebound).await, StatusCode::FORBIDDEN);
    let retry = || site.post("/api/deliveries/d1/retry");
    let foreign = retry().header("origin", "https://evil.example");
    assert_eq!(status(foreign).await, StatusCode::FORBIDDEN);
    let foreign = retry().header("sec-fetch-site", "cross-site");
    assert_eq!(status(foreign).await, StatusCode::FORBIDDEN);
    let own = retry().header("origin", &site.url);
    assert_eq!(
        status(own).await,
        StatusCode::NOT_FOUND,
        "accepted, but there is no such job"
    );
}

#[tokio::test]
async fn every_file_of_the_page_is_served_with_strict_headers() {
    let site = Site::open(Some(PASSWORD), Arc::new(InMemoryQueue::new(1))).await;
    let page = site.get("/").send().await.unwrap();
    let policy = page.headers()["content-security-policy"]
        .to_str()
        .unwrap()
        .to_owned();
    assert!(policy.starts_with("default-src 'none'") && !policy.contains("unsafe"));
    let html = page.text().await.unwrap();
    let files: Vec<_> = html
        .split(['"'])
        .filter(|text| text.ends_with(".js") || text.ends_with(".css") || text.ends_with(".svg"))
        .collect();
    assert!(files.len() > 8);
    for file in files {
        assert_eq!(
            status(site.get(&format!("/{file}"))).await,
            StatusCode::OK,
            "{file}"
        );
    }
    assert_eq!(
        status(site.get("/../Cargo.toml")).await,
        StatusCode::NOT_FOUND
    );
    assert_eq!(status(site.get("/api/nope")).await, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn the_page_hears_about_changes_and_the_bot_can_stop() {
    let site = Site::open(None, Arc::new(InMemoryQueue::new(1))).await;
    let mut stream = site.get("/api/stream").send().await.unwrap();
    let first = stream.chunk().await.unwrap().unwrap();
    assert!(String::from_utf8_lossy(&first).contains("event: change"));
    site.history.record(Event::Received(job("d1")));
    let next = tokio::time::timeout(Duration::from_secs(5), stream.chunk())
        .await
        .unwrap();
    assert!(next.unwrap().is_some());
    // An open page must not keep the bot from stopping.
    site.stop.send(true).unwrap();
    tokio::time::timeout(Duration::from_secs(5), site.task)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
}

fn config(entries: &[(&str, &str)]) -> Result<Option<Config>> {
    let get = |key: &str| {
        let found = entries.iter().find(|(name, _)| *name == key);
        found
            .map(|(_, value)| (*value).into())
            .ok_or(VarError::NotPresent)
    };
    Config::from_env(get, 3000)
}

#[test]
fn it_only_answers_to_this_machine_unless_there_is_a_password() {
    let default = config(&[]).unwrap().unwrap();
    assert_eq!(default.address.to_string(), "127.0.0.1:3001");
    assert!(!default.is_exposed());
    let bind = ("DASHBOARD_BIND", "0.0.0.0");
    assert!(config(&[bind]).unwrap().unwrap().is_exposed());
    let safe = config(&[bind, ("DASHBOARD_PASSWORD", PASSWORD)]);
    assert!(!safe.unwrap().unwrap().is_exposed());
    assert!(config(&[("DASHBOARD_ENABLED", "false")]).unwrap().is_none());
}

#[test]
fn wrong_settings_are_refused_without_repeating_them() {
    for (name, value) in [
        ("DASHBOARD_ENABLED", "CANARY"),
        ("DASHBOARD_PORT", "3000"),
        ("DASHBOARD_PORT", "0"),
        ("DASHBOARD_BIND", "CANARY"),
        ("DASHBOARD_PASSWORD", "CANARY"),
        ("DASHBOARD_SESSION_HOURS", "0"),
        ("DASHBOARD_HISTORY_DAYS", "CANARY"),
    ] {
        let err = format!("{:#}", config(&[(name, value)]).unwrap_err());
        assert!(err.contains(name) && !err.contains(SECRET), "{err}");
    }
}
