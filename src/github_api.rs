//! GitHub REST adapter for the `PrApi` port.

use std::time::Duration;

use async_trait::async_trait;
use reqwest::{Method, RequestBuilder, Response};
use serde::Deserialize;

use crate::ports::{NewReview, PortError, PrApi, PrDetails, ReviewApi};

/// Comment pages scanned for the bot comment (100 per page). Hitting this is an error, never a guess.
const MAX_COMMENT_PAGES: u32 = 30;
pub(crate) const PER_PAGE: usize = 100;

pub struct GithubRest {
    http: reqwest::Client,
    base: String,
    /// Login of this app's bot user, e.g. `my-app[bot]`. Only its comments are ever edited.
    bot_login: String,
}

impl GithubRest {
    pub fn new(base: &str, bot_login: &str) -> Result<Self, PortError> {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(30))
            .build()
            .map_err(|e| PortError(e.to_string()))?;
        Ok(Self {
            http,
            base: base.trim_end_matches('/').to_owned(),
            bot_login: bot_login.to_owned(),
        })
    }

    pub(crate) fn bot_login(&self) -> &str {
        &self.bot_login
    }

    pub(crate) fn request(
        &self,
        method: Method,
        path: &str,
        token: &str,
        accept: &str,
    ) -> RequestBuilder {
        self.http
            .request(method, format!("{}{path}", self.base))
            .bearer_auth(token)
            .header("accept", accept)
            .header("x-github-api-version", "2022-11-28")
            .header("user-agent", "fxck-bot")
    }

    /// GitHub Enterprise serves REST under `/api/v3` but GraphQL under `/api/graphql`.
    pub(crate) fn graphql(&self, token: &str, body: &serde_json::Value) -> RequestBuilder {
        let root = self.base.strip_suffix("/v3").unwrap_or(&self.base);
        self.http
            .post(format!("{root}/graphql"))
            .bearer_auth(token)
            .header("user-agent", "fxck-bot")
            .json(body)
    }

    pub(crate) async fn send(rb: RequestBuilder) -> Result<Response, PortError> {
        let res = rb
            .send()
            .await
            .map_err(|e| PortError(format!("github request failed: {}", e.without_url())))?;
        let status = res.status();
        if status.is_success() {
            Ok(res)
        } else {
            Err(PortError(format!("github returned {status}")))
        }
    }
}

/// `owner/name` with only characters GitHub allows, so it is safe inside a URL path.
fn valid_repo(repo: &str) -> bool {
    let ok = |s: &str| {
        !s.is_empty()
            && s != "."
            && s != ".."
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    };
    matches!(repo.split_once('/'), Some((o, n)) if ok(o) && ok(n))
}

pub(crate) fn check_repo(repo: &str) -> Result<(), PortError> {
    if valid_repo(repo) {
        Ok(())
    } else {
        Err(PortError("invalid repository name".into()))
    }
}

pub(crate) const JSON: &str = "application/vnd.github+json";

#[derive(Deserialize)]
struct Comment {
    id: u64,
    body: Option<String>,
    user: Option<CommentUser>,
}

#[derive(Deserialize)]
struct CommentUser {
    login: String,
}

#[async_trait]
impl PrApi for GithubRest {
    async fn diff(&self, token: &str, repo: &str, number: u64) -> Result<String, PortError> {
        check_repo(repo)?;
        let rb = self.request(
            Method::GET,
            &format!("/repos/{repo}/pulls/{number}"),
            token,
            "application/vnd.github.diff",
        );
        Self::send(rb)
            .await?
            .text()
            .await
            .map_err(|e| PortError(e.without_url().to_string()))
    }

    async fn find_comment(
        &self,
        token: &str,
        repo: &str,
        number: u64,
        marker: &str,
    ) -> Result<Option<u64>, PortError> {
        check_repo(repo)?;
        for page in 1..=MAX_COMMENT_PAGES {
            let path =
                format!("/repos/{repo}/issues/{number}/comments?per_page={PER_PAGE}&page={page}");
            let comments: Vec<Comment> = Self::send(self.request(Method::GET, &path, token, JSON))
                .await?
                .json()
                .await
                .map_err(|_| PortError("github comments not understood".into()))?;
            let found = comments.iter().find(|c| {
                c.body.as_deref().is_some_and(|b| b.contains(marker))
                    && c.user.as_ref().is_some_and(|u| u.login == self.bot_login)
            });
            if let Some(c) = found {
                return Ok(Some(c.id));
            }
            if comments.len() < PER_PAGE {
                return Ok(None);
            }
        }
        // Not finding the marker here would make the caller post a duplicate comment.
        Err(PortError(format!(
            "too many comments to search (more than {} on #{number})",
            MAX_COMMENT_PAGES as usize * PER_PAGE
        )))
    }

    async fn create_comment(
        &self,
        token: &str,
        repo: &str,
        number: u64,
        body: &str,
    ) -> Result<(), PortError> {
        check_repo(repo)?;
        let rb = self
            .request(
                Method::POST,
                &format!("/repos/{repo}/issues/{number}/comments"),
                token,
                JSON,
            )
            .json(&serde_json::json!({ "body": body }));
        Self::send(rb).await.map(drop)
    }

    async fn update_comment(
        &self,
        token: &str,
        repo: &str,
        comment_id: u64,
        body: &str,
    ) -> Result<(), PortError> {
        check_repo(repo)?;
        // Defense in depth: never edit a comment unless this app wrote it, whatever id we were given.
        let path = format!("/repos/{repo}/issues/comments/{comment_id}");
        let existing: Comment = Self::send(self.request(Method::GET, &path, token, JSON))
            .await?
            .json()
            .await
            .map_err(|_| PortError("github comment not understood".into()))?;
        if existing.user.as_ref().map(|u| u.login.as_str()) != Some(self.bot_login.as_str()) {
            return Err(PortError(format!(
                "comment {comment_id} is not authored by this app"
            )));
        }
        let rb = self
            .request(
                Method::PATCH,
                &format!("/repos/{repo}/issues/comments/{comment_id}"),
                token,
                JSON,
            )
            .json(&serde_json::json!({ "body": body }));
        Self::send(rb).await.map(drop)
    }

    async fn add_labels(
        &self,
        token: &str,
        repo: &str,
        number: u64,
        labels: &[String],
    ) -> Result<(), PortError> {
        check_repo(repo)?;
        let rb = self
            .request(
                Method::POST,
                &format!("/repos/{repo}/issues/{number}/labels"),
                token,
                JSON,
            )
            .json(&serde_json::json!({ "labels": labels }));
        Self::send(rb).await.map(drop)
    }
}

#[derive(Deserialize)]
struct Pull {
    title: String,
    body: Option<String>,
    head: Head,
}

#[derive(Deserialize)]
struct Head {
    sha: String,
}

#[derive(Deserialize)]
struct CreatedReview {
    html_url: String,
}

#[async_trait]
impl ReviewApi for GithubRest {
    async fn details(
        &self,
        token: &str,
        repo: &str,
        number: u64,
    ) -> Result<Option<PrDetails>, PortError> {
        check_repo(repo)?;
        let path = format!("/repos/{repo}/pulls/{number}");
        let res = self
            .request(Method::GET, &path, token, JSON)
            .send()
            .await
            .map_err(|e| PortError(format!("github request failed: {}", e.without_url())))?;
        if res.status() == reqwest::StatusCode::NOT_FOUND {
            return Ok(None);
        }
        if !res.status().is_success() {
            return Err(PortError(format!("github returned {}", res.status())));
        }
        let pull: Pull = res
            .json()
            .await
            .map_err(|_| PortError("github pull request not understood".into()))?;
        Ok(Some(PrDetails {
            title: pull.title,
            body: pull.body.unwrap_or_default(),
            head_sha: pull.head.sha,
        }))
    }

    async fn review_diff(&self, token: &str, repo: &str, number: u64) -> Result<String, PortError> {
        self.diff(token, repo, number).await
    }

    async fn submit_review(
        &self,
        token: &str,
        repo: &str,
        number: u64,
        review: &NewReview,
    ) -> Result<String, PortError> {
        check_repo(repo)?;
        let comments: Vec<_> = review
            .comments
            .iter()
            .map(|c| {
                serde_json::json!({
                    "path": c.path, "line": c.line, "side": "RIGHT", "body": c.body
                })
            })
            .collect();
        let path = format!("/repos/{repo}/pulls/{number}/reviews");
        let rb = self
            .request(Method::POST, &path, token, JSON)
            .json(&serde_json::json!({
                "commit_id": review.commit,
                "event": "COMMENT",
                "body": review.body,
                "comments": comments,
            }));
        let created: CreatedReview = Self::send(rb)
            .await?
            .json()
            .await
            .map_err(|_| PortError("github review not understood".into()))?;
        Ok(created.html_url)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ports::LineComment;

    #[tokio::test]
    async fn details_are_none_for_a_missing_pr_and_an_error_otherwise() {
        let (base, _) = mock(|r| match r.path_and_query.as_str() {
            "/repos/o/r/pulls/1" => (
                StatusCode::OK,
                r#"{"title": "T", "body": null, "head": {"sha": "abc"}}"#.into(),
            ),
            "/repos/o/r/pulls/2" => (StatusCode::NOT_FOUND, "{}".into()),
            _ => (StatusCode::FORBIDDEN, "{}".into()),
        })
        .await;
        let api = api(&base);
        let expected = PrDetails {
            title: "T".into(),
            body: String::new(),
            head_sha: "abc".into(),
        };
        assert_eq!(api.details("t", "o/r", 1).await.unwrap(), Some(expected));
        assert_eq!(api.details("t", "o/r", 2).await.unwrap(), None);
        assert!(api.details("t", "o/r", 3).await.is_err());
    }

    #[tokio::test]
    async fn a_review_only_comments_and_is_pinned_to_the_commit() {
        let (base, log) =
            mock(|_| (StatusCode::OK, r#"{"html_url": "https://x/review"}"#.into())).await;
        let review = NewReview {
            commit: "abc".into(),
            body: "B".into(),
            comments: vec![LineComment {
                path: "src/a.rs".into(),
                line: 3,
                body: "C".into(),
            }],
        };
        let url = api(&base)
            .submit_review("t", "o/r", 7, &review)
            .await
            .unwrap();
        assert_eq!(url, "https://x/review");
        let r = log.lock().unwrap()[0].clone();
        assert_eq!(
            (r.method.as_str(), r.path_and_query.as_str()),
            ("POST", "/repos/o/r/pulls/7/reviews")
        );
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&r.body).unwrap(),
            serde_json::json!({"commit_id": "abc", "event": "COMMENT", "body": "B",
                "comments": [{"path": "src/a.rs", "line": 3, "side": "RIGHT", "body": "C"}]})
        );
    }
    use crate::testutil::mock;
    use axum::http::StatusCode;

    const MARKER: &str = "<!-- m -->";

    fn api(base: &str) -> GithubRest {
        GithubRest::new(base, "my-app[bot]").unwrap()
    }

    fn comment(id: u64, body: &str, login: &str) -> serde_json::Value {
        serde_json::json!({"id": id, "body": body, "user": {"login": login}})
    }

    #[tokio::test]
    async fn diff_asks_for_diff_media_type_with_bearer_token() {
        let (base, log) = mock(|_| (StatusCode::OK, "diff --git".into())).await;
        let out = api(&base).diff("tok", "octo/repo", 7).await.unwrap();
        assert_eq!(out, "diff --git");
        let r = log.lock().unwrap()[0].clone();
        assert_eq!(
            (r.method.as_str(), r.path_and_query.as_str()),
            ("GET", "/repos/octo/repo/pulls/7")
        );
        assert_eq!(r.headers["accept"], "application/vnd.github.diff");
        assert_eq!(r.headers["authorization"], "Bearer tok");
        assert_eq!(r.headers["x-github-api-version"], "2022-11-28");
    }

    #[tokio::test]
    async fn find_comment_ignores_markers_posted_by_other_users_or_apps() {
        let page = serde_json::json!([
            comment(1, MARKER, "mallory"),
            comment(2, MARKER, "evil-app[bot]"),
            comment(3, "unrelated", "my-app[bot]"),
            comment(4, &format!("{MARKER} real"), "my-app[bot]"),
        ]);
        let (base, _) = mock(move |_| (StatusCode::OK, page.to_string())).await;
        assert_eq!(
            api(&base)
                .find_comment("t", "o/r", 1, MARKER)
                .await
                .unwrap(),
            Some(4)
        );
    }

    #[tokio::test]
    async fn find_comment_returns_none_when_absent() {
        let (base, _) = mock(|_| (StatusCode::OK, "[]".into())).await;
        assert_eq!(
            api(&base)
                .find_comment("t", "o/r", 1, MARKER)
                .await
                .unwrap(),
            None
        );
    }

    #[tokio::test]
    async fn find_comment_walks_pages() {
        let full: Vec<_> = (0..100).map(|i| comment(i, "x", "someone")).collect();
        let full = serde_json::Value::Array(full).to_string();
        let second = serde_json::json!([comment(500, MARKER, "my-app[bot]")]).to_string();
        let (base, log) = mock(move |c| {
            if c.path_and_query.ends_with("&page=1") {
                (StatusCode::OK, full.clone())
            } else {
                (StatusCode::OK, second.clone())
            }
        })
        .await;
        assert_eq!(
            api(&base)
                .find_comment("t", "o/r", 1, MARKER)
                .await
                .unwrap(),
            Some(500)
        );
        assert_eq!(log.lock().unwrap().len(), 2);
    }

    /// Mock where GET of a comment returns one authored by `author`, everything else is `{}`.
    fn comment_owner_mock(
        author: &'static str,
    ) -> impl Fn(&crate::testutil::Captured) -> (StatusCode, String) {
        move |c| {
            if c.method == "GET" {
                (StatusCode::OK, comment(55, "body", author).to_string())
            } else {
                (StatusCode::OK, "{}".into())
            }
        }
    }

    #[tokio::test]
    async fn create_update_and_label_use_the_right_verbs_paths_and_bodies() {
        let (base, log) = mock(comment_owner_mock("my-app[bot]")).await;
        let a = api(&base);
        a.create_comment("t", "o/r", 7, "hi").await.unwrap();
        a.update_comment("t", "o/r", 55, "yo").await.unwrap();
        a.add_labels("t", "o/r", 7, &["bug".into(), "tests".into()])
            .await
            .unwrap();
        let l = log.lock().unwrap().clone();
        let seen: Vec<_> = l
            .iter()
            .map(|r| (r.method.as_str(), r.path_and_query.as_str()))
            .collect();
        assert_eq!(
            seen,
            [
                ("POST", "/repos/o/r/issues/7/comments"),
                ("GET", "/repos/o/r/issues/comments/55"),
                ("PATCH", "/repos/o/r/issues/comments/55"),
                ("POST", "/repos/o/r/issues/7/labels"),
            ]
        );
        assert_eq!(l[0].body, r#"{"body":"hi"}"#);
        assert_eq!(l[2].body, r#"{"body":"yo"}"#);
        assert_eq!(l[3].body, r#"{"labels":["bug","tests"]}"#);
    }

    #[tokio::test]
    async fn update_comment_refuses_comments_authored_by_someone_else() {
        let (base, log) = mock(comment_owner_mock("mallory")).await;
        let err = api(&base)
            .update_comment("t", "o/r", 55, "x")
            .await
            .unwrap_err()
            .to_string();
        assert!(err.contains("not authored by this app"), "{err}");
        let methods: Vec<_> = log
            .lock()
            .unwrap()
            .iter()
            .map(|r| r.method.clone())
            .collect();
        assert_eq!(methods, ["GET"], "must not PATCH a foreign comment");
    }

    #[tokio::test]
    async fn update_comment_fails_when_the_comment_cannot_be_read() {
        let (base, log) = mock(|_| (StatusCode::NOT_FOUND, "{}".into())).await;
        assert!(
            api(&base)
                .update_comment("t", "o/r", 55, "x")
                .await
                .is_err()
        );
        assert_eq!(log.lock().unwrap().len(), 1, "no PATCH after a failed read");
    }

    fn full_page_without_marker() -> String {
        let page: Vec<_> = (0..100).map(|i| comment(i, "x", "someone")).collect();
        serde_json::Value::Array(page).to_string()
    }

    #[tokio::test]
    async fn find_comment_finds_the_marker_on_a_late_page() {
        let (full, late) = (
            full_page_without_marker(),
            serde_json::json!([comment(900, MARKER, "my-app[bot]")]).to_string(),
        );
        let (base, _) = mock(move |c| {
            if c.path_and_query.ends_with("&page=25") {
                (StatusCode::OK, late.clone())
            } else {
                (StatusCode::OK, full.clone())
            }
        })
        .await;
        assert_eq!(
            api(&base)
                .find_comment("t", "o/r", 1, MARKER)
                .await
                .unwrap(),
            Some(900)
        );
    }

    #[tokio::test]
    async fn find_comment_errors_instead_of_hiding_the_marker_behind_the_page_cap() {
        let full = full_page_without_marker();
        let (base, log) = mock(move |_| (StatusCode::OK, full.clone())).await;
        let err = api(&base)
            .find_comment("t", "o/r", 1, MARKER)
            .await
            .unwrap_err()
            .to_string();
        assert!(err.contains("too many comments"), "{err}");
        assert_eq!(log.lock().unwrap().len(), MAX_COMMENT_PAGES as usize);
    }

    #[tokio::test]
    async fn errors_report_status_only_and_never_the_token() {
        let (base, _) = mock(|_| (StatusCode::FORBIDDEN, "token-leak".into())).await;
        let err = api(&base)
            .create_comment("super-secret", "o/r", 1, "x")
            .await
            .unwrap_err()
            .to_string();
        assert!(err.contains("403"));
        assert!(!err.contains("super-secret") && !err.contains("token-leak"));
    }

    #[tokio::test]
    async fn malformed_repo_names_never_reach_the_network() {
        let (base, log) = mock(|_| (StatusCode::OK, "{}".into())).await;
        let a = api(&base);
        for bad in [
            "", "noslash", "a/b/c", "../x", "a/..", "a/b c", "a/b?x=1", "/b", "a/",
        ] {
            assert!(
                a.add_labels("t", bad, 1, &[]).await.is_err(),
                "{bad:?} should be rejected"
            );
        }
        assert!(log.lock().unwrap().is_empty());
    }
}
