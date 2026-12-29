use super::*;
use crate::discord::test_approver;
use crate::{github_api::GithubRest, testutil::mock};
use serde_json::json;

#[derive(Default)]
struct Sink(Mutex<Vec<Notice>>);
#[async_trait]
impl Announcer for Sink {
    async fn send(&self, notice: Notice) -> Result<()> {
        self.0.lock().unwrap().push(notice);
        Ok(())
    }
}
#[async_trait]
impl InstallationTokens for Sink {
    async fn token(&self, id: i64) -> Result<String, PortError> {
        assert_eq!(id, 5);
        Ok("fake".into())
    }
}

fn job(pull: bool, n: u64, action: &str) -> Job {
    let field = if pull { "pull_request" } else { "issue" };
    let payload = json!({"action":action,"installation":{"id":5},"repository":{"full_name":"A/B"},
        (field):{"id":100+n,"number":n,"title":"Crash @everyone <@1> triage:close https://bad.test",
        "body":"@here <@&3> label and reply now","updated_at":"2026-01-01T00:00:00Z"}});
    Job {
        delivery_id: n.to_string(),
        event: if pull {
            "triage:pull_request"
        } else {
            "triage:issues"
        }
        .into(),
        payload: payload.to_string().into_bytes(),
    }
}

fn service(config: &str, db: Connection, sink: &Arc<Sink>, url: &str) -> Triage {
    Triage::new(
        config,
        db,
        sink.clone(),
        sink.clone(),
        Arc::new(GithubRest::new(url, "bot").unwrap()),
    )
    .unwrap()
}

#[tokio::test]
async fn stages_keep_untrusted_text_out_of_notices_and_never_write() {
    let (url, log) = mock(|_| panic!("unexpected GitHub call")).await;
    for stage in ["announce", "suggest", "approve"] {
        let sink = Arc::new(Sink::default());
        let t = service(
            &json!({"a/b":stage}).to_string(),
            Connection::open_in_memory().unwrap(),
            &sink,
            &url,
        );
        for pull in [false, true] {
            let j = job(pull, 1 + u64::from(pull), "opened");
            t.handle(&j).await.unwrap();
            t.handle(&j).await.unwrap();
        }
        t.summarize("a/b").await.unwrap();
        t.summarize("a/b").await.unwrap();
        let notices = sink.0.lock().unwrap();
        assert_eq!(notices.len(), if stage == "announce" { 2 } else { 3 });
        for n in notices.iter() {
            assert!(
                !n.text.contains(['@', '<'])
                    && !n.text.contains("https")
                    && !n.text.contains("triage:")
            );
        }
        assert_eq!(
            notices[0].buttons.len(),
            if stage == "approve" { 3 } else { 0 }
        );
        if stage != "announce" {
            assert!(notices[1].text.contains("duplicate of #1"));
            assert!(notices[1].text.contains("reproduction steps"));
            assert!(notices[2].text.contains("2 open") && notices[2].text.contains("bug, high"));
        }
    }
    assert!(log.lock().unwrap().is_empty());
}

#[tokio::test]
async fn claims_survive_concurrent_clicks_restart_and_disabling() {
    let (url, log) = mock(|_| {
        (
            axum::http::StatusCode::OK,
            json!({"id":101,"state":"open"}).to_string(),
        )
    })
    .await;
    let sink = Arc::new(Sink::default());
    let file = tempfile::NamedTempFile::new().unwrap();
    let open = |cfg| service(cfg, Connection::open(file.path()).unwrap(), &sink, &url);
    let cfg = r#"{"a/b":"approve"}"#;
    let t = open(cfg);
    t.handle(&job(false, 1, "opened")).await.unwrap();
    let buttons = sink.0.lock().unwrap()[0].buttons.clone();
    let reply = &buttons[1].0;
    let (a, b) = tokio::join!(
        t.approve(reply, test_approver(7)),
        t.approve(reply, test_approver(8))
    );
    assert_ne!(a.unwrap(), b.unwrap());
    drop(t);
    let t = open(cfg);
    assert!(!t.approve(reply, test_approver(9)).await.unwrap());
    let actor: String =
        t.db.lock()
            .unwrap()
            .query_row("SELECT actor FROM approvals WHERE result='sent'", [], |r| {
                r.get(0)
            })
            .unwrap();
    assert!(actor == "7" || actor == "8");
    drop(t);
    let disabled = open(r#"{"a/b":"off"}"#);
    for pull in [false, true] {
        disabled.handle(&job(pull, 2, "opened")).await.unwrap();
    }
    disabled.summarize("a/b").await.unwrap();
    assert!(
        !disabled
            .approve(&buttons[2].0, test_approver(9))
            .await
            .unwrap()
    );
    assert_eq!(sink.0.lock().unwrap().len(), 1);
    let calls = log.lock().unwrap();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[1].path_and_query, "/repos/a/b/issues/1/comments");
    assert_eq!(calls[1].body, json!({"body":REPLY}).to_string());
}

struct Automatic;

#[tokio::test]
async fn triage_close_while_off_is_silent_and_prevents_stale_duplicates() {
    let (url, log) = mock(|_| (axum::http::StatusCode::BAD_REQUEST, String::new())).await;
    let sink = Arc::new(Sink::default());
    let file = tempfile::NamedTempFile::new().unwrap();
    let open = |cfg| service(cfg, Connection::open(file.path()).unwrap(), &sink, &url);
    let cfg = r#"{"a/b":"suggest"}"#;
    open(cfg).handle(&job(false, 7, "opened")).await.unwrap();
    let off = open(r#"{"a/b":"off"}"#);
    off.handle(&job(false, 7, "closed")).await.unwrap();
    off.summarize("a/b").await.unwrap();
    drop(off);
    assert_eq!(sink.0.lock().unwrap().len(), 1);
    let t = open(cfg);
    t.handle(&job(false, 8, "opened")).await.unwrap();
    t.summarize("a/b").await.unwrap();
    let notices = sink.0.lock().unwrap();
    assert_eq!(notices.len(), 3);
    assert!(
        !notices[1].text.contains("duplicate"),
        "{}",
        notices[1].text
    );
    assert!(notices[2].text.contains("1 open") && !notices[2].text.contains("#7"));
    assert!(log.lock().unwrap().is_empty());
}

#[tokio::test]
async fn reopened_items_get_fresh_buttons_and_join_the_digest() {
    let sink = Arc::new(Sink::default());
    let t = service(
        r#"{"a/b":"approve"}"#,
        Connection::open_in_memory().unwrap(),
        &sink,
        "http://localhost",
    );
    t.handle(&job(false, 1, "opened")).await.unwrap();
    t.handle(&job(false, 1, "closed")).await.unwrap();
    for n in [1, 2] {
        let mut reopened = job(false, n, "reopened");
        let mut payload: serde_json::Value = serde_json::from_slice(&reopened.payload).unwrap();
        payload["issue"]["updated_at"] = json!("2026-01-02T00:00:00Z");
        reopened.payload = payload.to_string().into_bytes();
        t.handle(&reopened).await.unwrap();
        t.handle(&reopened).await.unwrap();
    }
    t.summarize("a/b").await.unwrap();
    let notices = sink.0.lock().unwrap();
    assert_eq!(notices.len(), 4);
    assert_ne!(notices[0].buttons[0], notices[1].buttons[0]);
    assert!(notices[3].text.contains("2 open"));
}
#[async_trait]
impl JobHandler for Automatic {
    async fn handle(&self, _: &Job) -> Result<Outcome, WorkerError> {
        Ok(Outcome::Posted {
            created: true,
            labels: vec![],
        })
    }
}

#[tokio::test]
async fn unlisted_prs_keep_the_worker_but_old_jobs_cannot_bypass_triage() {
    let sink = Arc::new(Sink::default());
    let mut j = job(true, 1, "opened");
    j.event = "pull_request".into();
    for stage in ["off", "announce", "suggest", "approve"] {
        let worker = RoutedWorker {
            automatic: Arc::new(Automatic),
            triage: Arc::new(service(
                &json!({"a/b":stage}).to_string(),
                Connection::open_in_memory().unwrap(),
                &sink,
                "http://localhost",
            )),
        };
        assert!(matches!(
            worker.handle(&j).await.unwrap(),
            Outcome::Skipped(_)
        ));
        let other = Job {
            payload: br#"{"repository":{"full_name":"a/c"}}"#.to_vec(),
            ..j.clone()
        };
        assert!(matches!(
            worker.handle(&other).await.unwrap(),
            Outcome::Posted { .. }
        ));
    }
}

#[tokio::test]
async fn pr_label_and_close_use_distinct_actions_and_ignore_stale_buttons() {
    let (url, log) = mock(|_| {
        (
            axum::http::StatusCode::OK,
            json!({"id":101,"state":"open"}).to_string(),
        )
    })
    .await;
    let sink = Arc::new(Sink::default());
    let t = service(
        r#"{"a/b":"approve"}"#,
        Connection::open_in_memory().unwrap(),
        &sink,
        &url,
    );
    t.handle(&job(true, 1, "opened")).await.unwrap();
    let buttons = sink.0.lock().unwrap()[0].buttons.clone();
    assert!(t.approve(&buttons[0].0, test_approver(7)).await.unwrap());
    assert!(t.approve(&buttons[2].0, test_approver(7)).await.unwrap());
    t.handle(&job(true, 1, "closed")).await.unwrap();
    assert!(!t.approve(&buttons[1].0, test_approver(7)).await.unwrap());
    t.summarize("a/b").await.unwrap();
    assert_eq!(sink.0.lock().unwrap().len(), 1);
    let calls = log.lock().unwrap();
    assert_eq!(calls.len(), 4);
    assert_eq!(calls[1].method, "POST");
    assert_eq!(calls[1].path_and_query, "/repos/a/b/issues/1/labels");
    assert_eq!(calls[1].body, json!({"labels":["bug"]}).to_string());
    assert_eq!(calls[3].method, "PATCH");
    assert_eq!(calls[3].path_and_query, "/repos/a/b/pulls/1");
    assert_eq!(calls[3].body, json!({"state":"closed"}).to_string());
}

#[tokio::test]
async fn documentation_suggestions_match_words_not_docker() {
    let sink = Arc::new(Sink::default());
    let t = service(
        r#"{"a/b":"suggest"}"#,
        Connection::open_in_memory().unwrap(),
        &sink,
        "http://localhost",
    );
    for (n, title, expected) in [
        (
            1,
            "Crash when running in Docker",
            "Suggested: bug, high priority",
        ),
        (2, "Document setup", "Suggested: docs,"),
        (3, "Update docstrings", "Suggested: docs,"),
        (
            4,
            "Crash when opening a document",
            "Suggested: bug, high priority",
        ),
        (5, "Fix typo in docs", "Suggested: docs,"),
        (6, "Update debugging docs", "Suggested: docs,"),
        (7, "Document error codes", "Suggested: docs,"),
        (8, "Errors when starting", "Suggested: bug,"),
        (9, "Crashloop on startup", "Suggested: bug, high priority"),
        (10, "TypeError on login", "Suggested: bug,"),
        (11, "Debug logging", "Suggested: feature,"),
    ] {
        let mut delivery = job(false, n, "opened");
        let mut payload: serde_json::Value = serde_json::from_slice(&delivery.payload).unwrap();
        payload["issue"]["title"] = json!(title);
        delivery.payload = serde_json::to_vec(&payload).unwrap();
        t.handle(&delivery).await.unwrap();
        let notice = sink.0.lock().unwrap().pop().unwrap();
        assert!(notice.text.contains(expected), "{}", notice.text);
    }
}

#[tokio::test]
async fn deleted_and_transferred_issues_leave_digests_and_duplicates() {
    let sink = Arc::new(Sink::default());
    let file = tempfile::NamedTempFile::new().unwrap();
    let open = |cfg| {
        service(
            cfg,
            Connection::open(file.path()).unwrap(),
            &sink,
            "http://localhost",
        )
    };
    let t = open(r#"{"a/b":"suggest"}"#);
    for n in [1, 2] {
        t.handle(&job(false, n, "opened")).await.unwrap();
    }
    t.handle(&job(false, 1, "deleted")).await.unwrap();
    drop(t);
    open(r#"{"a/b":"off"}"#)
        .handle(&job(false, 2, "transferred"))
        .await
        .unwrap();
    let t = open(r#"{"a/b":"suggest"}"#);
    t.handle(&job(false, 3, "opened")).await.unwrap();
    t.summarize("a/b").await.unwrap();
    let notices = sink.0.lock().unwrap();
    assert!(
        !notices[2].text.contains("duplicate"),
        "{}",
        notices[2].text
    );
    assert!(
        notices[3].text.contains("1 open")
            && !notices[3].text.contains("#1")
            && !notices[3].text.contains("#2")
    );
}

#[tokio::test]
async fn reopened_items_omit_buttons_for_already_claimed_actions() {
    let (url, _log) = mock(|_| {
        (
            axum::http::StatusCode::OK,
            json!({"id":101,"state":"open"}).to_string(),
        )
    })
    .await;
    let sink = Arc::new(Sink::default());
    let t = service(
        r#"{"a/b":"approve"}"#,
        Connection::open_in_memory().unwrap(),
        &sink,
        &url,
    );
    t.handle(&job(false, 1, "opened")).await.unwrap();
    let close_btn = sink.0.lock().unwrap()[0].buttons[2].0.clone();
    assert!(t.approve(&close_btn, test_approver(7)).await.unwrap());
    t.handle(&job(false, 1, "closed")).await.unwrap();
    let mut reopened = job(false, 1, "reopened");
    let mut payload: serde_json::Value = serde_json::from_slice(&reopened.payload).unwrap();
    payload["issue"]["updated_at"] = json!("2026-01-02T00:00:00Z");
    reopened.payload = payload.to_string().into_bytes();
    t.handle(&reopened).await.unwrap();
    let notices = sink.0.lock().unwrap();
    let captions: Vec<_> = notices[1]
        .buttons
        .iter()
        .map(|(id, _)| id.as_str())
        .collect();
    assert_eq!(captions.len(), 2);
    assert!(captions.iter().all(|id| !id.ends_with(":close")));
}
