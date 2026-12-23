//! Lists open pull requests across every installation of the GitHub App.

use std::sync::Arc;

use async_trait::async_trait;
use reqwest::Method;
use serde::Deserialize;
use serde_json::json;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

use crate::github_api::{GithubRest, JSON, PER_PAGE};
use crate::ports::{
    CiState, InstallationTokens, Installations, LastReview, OpenPr, OpenPrSource, PortError,
    RepoPrs,
};

/// Repositories asked for in one GraphQL call.
const REPOS_PER_QUERY: usize = 50;

const QUERY: &str = "query($ids:[ID!]!,$bot:String!){nodes(ids:$ids){... on Repository{nameWithOwner \
    pullRequests(states:OPEN,first:50,orderBy:{field:CREATED_AT,direction:ASC}){totalCount \
    nodes{number title url isDraft createdAt author{login} statusCheckRollup{state} \
    headRefOid reviews(last:1,author:$bot){nodes{url submittedAt commit{oid}}}}}}}}";

pub struct GithubOpenPrs<A> {
    app: Arc<A>,
    api: Arc<GithubRest>,
}

impl<A: Installations + InstallationTokens> GithubOpenPrs<A> {
    pub fn new(app: Arc<A>, api: Arc<GithubRest>) -> Self {
        Self { app, api }
    }

    async fn repository_ids(&self, token: &str) -> Result<Vec<String>, PortError> {
        let mut ids = Vec::new();
        for page in 1.. {
            let path = format!("/installation/repositories?per_page={PER_PAGE}&page={page}");
            let rb = self.api.request(Method::GET, &path, token, JSON);
            let found: Repositories = GithubRest::send(rb)
                .await?
                .json()
                .await
                .map_err(|_| PortError("github repositories not understood".into()))?;
            let count = found.repositories.len();
            ids.extend(found.repositories.into_iter().map(|r| r.node_id));
            if count < PER_PAGE {
                break;
            }
        }
        Ok(ids)
    }

    async fn query(&self, token: &str, ids: &[String]) -> Result<Vec<RepoPrs>, PortError> {
        let body = json!({"query": QUERY, "variables": {"ids": ids, "bot": self.api.bot_login()}});
        let reply: GraphqlReply = GithubRest::send(self.api.graphql(token, &body))
            .await?
            .json()
            .await
            .map_err(|_| PortError("github pull requests not understood".into()))?;
        // Reading CI results needs its own permission. Without it the PRs are still useful.
        let only_ci_denied = reply
            .errors
            .iter()
            .all(|e| e.path.iter().any(|p| p == "statusCheckRollup"));
        match reply.data {
            Some(data) if only_ci_denied => {
                data.nodes.into_iter().flatten().map(repo_prs).collect()
            }
            _ => Err(PortError("github graphql query failed".into())),
        }
    }
}

impl<A: Installations + InstallationTokens> GithubOpenPrs<A> {
    async fn installation_prs(&self, installation: i64) -> Result<Vec<RepoPrs>, PortError> {
        let token = self.app.token(installation).await?;
        let mut repos = Vec::new();
        for ids in self.repository_ids(&token).await?.chunks(REPOS_PER_QUERY) {
            repos.extend(self.query(&token, ids).await?);
        }
        Ok(repos)
    }
}

fn tidy(mut repos: Vec<RepoPrs>) -> Vec<RepoPrs> {
    repos.retain(|r| r.total > 0);
    repos.sort_by(|a, b| a.repo.cmp(&b.repo));
    repos
}

#[async_trait]
impl<A: Installations + InstallationTokens> OpenPrSource for GithubOpenPrs<A> {
    async fn open_prs(&self) -> Result<Vec<RepoPrs>, PortError> {
        let mut repos = Vec::new();
        for installation in self.app.installation_ids().await? {
            repos.extend(self.installation_prs(installation).await?);
        }
        Ok(tidy(repos))
    }

    async fn readable_prs(&self) -> Result<Option<(Vec<RepoPrs>, usize)>, PortError> {
        let installations = self.app.installation_ids().await?;
        if installations.is_empty() {
            return Ok(None);
        }
        let (mut repos, mut failed, mut last) = (Vec::new(), 0, None);
        for installation in &installations {
            match self.installation_prs(*installation).await {
                Ok(found) => repos.extend(found),
                Err(err) => {
                    tracing::warn!(installation, %err, "open pull requests not read");
                    failed += 1;
                    last = Some(err);
                }
            }
        }
        match last {
            Some(err) if failed == installations.len() => Err(err),
            _ => Ok(Some((tidy(repos), failed))),
        }
    }
}

#[derive(Deserialize)]
struct Repositories {
    repositories: Vec<RepositoryId>,
}

#[derive(Deserialize)]
struct RepositoryId {
    node_id: String,
}

#[derive(Deserialize)]
struct GraphqlReply {
    data: Option<Data>,
    #[serde(default)]
    errors: Vec<GraphqlError>,
}

#[derive(Deserialize)]
struct GraphqlError {
    #[serde(default)]
    path: Vec<serde_json::Value>,
}

#[derive(Deserialize)]
struct Data {
    nodes: Vec<Option<Repository>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Repository {
    name_with_owner: String,
    pull_requests: PullRequests,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PullRequests {
    total_count: usize,
    nodes: Vec<PullRequest>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PullRequest {
    number: u64,
    title: String,
    url: String,
    is_draft: bool,
    created_at: String,
    author: Option<Author>,
    status_check_rollup: Option<Rollup>,
    head_ref_oid: String,
    reviews: ReviewNodes,
}

#[derive(Deserialize)]
struct ReviewNodes {
    nodes: Vec<ReviewNode>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReviewNode {
    url: String,
    submitted_at: Option<String>,
    commit: Option<Commit>,
}

#[derive(Deserialize)]
struct Commit {
    oid: String,
}

#[derive(Deserialize)]
struct Author {
    login: String,
}

#[derive(Deserialize)]
struct Rollup {
    state: String,
}

fn repo_prs(repo: Repository) -> Result<RepoPrs, PortError> {
    let prs = repo.pull_requests.nodes.into_iter().map(open_pr);
    Ok(RepoPrs {
        repo: repo.name_with_owner,
        total: repo.pull_requests.total_count,
        prs: prs.collect::<Result<_, _>>()?,
    })
}

fn open_pr(pr: PullRequest) -> Result<OpenPr, PortError> {
    let unix = |date: &str| {
        OffsetDateTime::parse(date, &Rfc3339)
            .map(OffsetDateTime::unix_timestamp)
            .map_err(|_| PortError("github date not understood".into()))
    };
    let last_review = match pr.reviews.nodes.into_iter().next_back() {
        Some(ReviewNode {
            url,
            submitted_at: Some(at),
            commit,
        }) => Some(LastReview {
            url,
            at: unix(&at)?,
            current: commit.is_some_and(|c| c.oid == pr.head_ref_oid),
        }),
        _ => None,
    };
    Ok(OpenPr {
        number: pr.number,
        title: pr.title,
        url: pr.url,
        // GitHub shows deleted accounts as "ghost".
        author: pr.author.map_or_else(|| "ghost".into(), |a| a.login),
        draft: pr.is_draft,
        created_at: unix(&pr.created_at)?,
        last_review,
        ci: match pr.status_check_rollup.as_ref().map(|r| r.state.as_str()) {
            Some("SUCCESS") => CiState::Passing,
            Some("FAILURE" | "ERROR") => CiState::Failing,
            Some("PENDING" | "EXPECTED") => CiState::Pending,
            _ => CiState::Unknown,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{Captured, Log, mock};
    use axum::http::StatusCode;

    struct FakeApp(Vec<i64>);

    #[async_trait]
    impl Installations for FakeApp {
        async fn installation_ids(&self) -> Result<Vec<i64>, PortError> {
            Ok(self.0.clone())
        }
        async fn installation_for(&self, _repo: &str) -> Result<Option<i64>, PortError> {
            unreachable!()
        }
    }

    #[async_trait]
    impl InstallationTokens for FakeApp {
        async fn token(&self, id: i64) -> Result<String, PortError> {
            Ok(format!("tok-{id}"))
        }
    }

    fn pr(number: u64, rollup: serde_json::Value) -> serde_json::Value {
        json!({"number": number, "title": "t", "url": format!("https://x/{number}"),
            "isDraft": number == 2, "createdAt": "1970-01-02T00:00:00Z",
            "author": {"login": "ana"}, "statusCheckRollup": rollup,
            "headRefOid": "new", "reviews": {"nodes": []}})
    }

    fn repo(name: &str, prs: Vec<serde_json::Value>) -> serde_json::Value {
        json!({"nameWithOwner": name, "pullRequests": {"totalCount": prs.len(), "nodes": prs}})
    }

    async fn run(
        installations: Vec<i64>,
        handler: impl Fn(&Captured) -> (StatusCode, String) + Send + Sync + 'static,
    ) -> (Result<Vec<RepoPrs>, PortError>, Log) {
        let (base, log) = mock(handler).await;
        let api = Arc::new(GithubRest::new(&base, "b[bot]").unwrap());
        let out = GithubOpenPrs::new(Arc::new(FakeApp(installations)), api)
            .open_prs()
            .await;
        (out, log)
    }

    fn one_repo(graphql: serde_json::Value) -> impl Fn(&Captured) -> (StatusCode, String) {
        move |r| {
            let body = if r.path_and_query == "/graphql" {
                graphql.clone()
            } else {
                json!({"repositories": [{"node_id": "R1"}]})
            };
            (StatusCode::OK, body.to_string())
        }
    }

    #[tokio::test]
    async fn maps_prs_and_ci_states() {
        let states = [
            (json!({"state": "SUCCESS"}), CiState::Passing),
            (json!({"state": "FAILURE"}), CiState::Failing),
            (json!({"state": "ERROR"}), CiState::Failing),
            (json!({"state": "PENDING"}), CiState::Pending),
            (json!({"state": "EXPECTED"}), CiState::Pending),
            (json!(null), CiState::Unknown),
        ];
        let prs = (1..)
            .zip(&states)
            .map(|(n, s)| pr(n, s.0.clone()))
            .collect();
        let (out, _) = run(
            vec![1],
            one_repo(json!({"data": {"nodes": [repo("o/r", prs)]}})),
        )
        .await;
        let out = out.unwrap();
        assert_eq!((out[0].repo.as_str(), out[0].total), ("o/r", 6));
        assert_eq!(
            out[0].prs[1],
            OpenPr {
                number: 2,
                title: "t".into(),
                url: "https://x/2".into(),
                author: "ana".into(),
                draft: true,
                created_at: 86_400,
                ci: CiState::Failing,
                last_review: None,
            }
        );
        let got: Vec<_> = out[0].prs.iter().map(|p| p.ci).collect();
        assert_eq!(got, states.map(|s| s.1));
    }

    #[tokio::test]
    async fn reads_every_installation_with_its_own_token_and_sorts_repos() {
        let (out, log) = run(vec![1, 2], |r| {
            let second = r.headers["authorization"] == "Bearer tok-2";
            let body = if r.path_and_query == "/graphql" {
                let name = if second { "a/a" } else { "z/z" };
                json!({"data": {"nodes": [repo(name, vec![pr(1, json!(null))]), repo("e/e", vec![])]}})
            } else {
                json!({"repositories": [{"node_id": if second { "R2" } else { "R1" }}]})
            };
            (StatusCode::OK, body.to_string())
        })
        .await;
        let names: Vec<_> = out.unwrap().into_iter().map(|r| r.repo).collect();
        assert_eq!(names, ["a/a", "z/z"], "repos without open PRs are left out");
        assert!(log.lock().unwrap()[1].body.contains("R1"));
    }

    #[tokio::test]
    async fn one_unreadable_installation_leaves_the_others_and_is_counted() {
        let (base, _) = mock(|r| {
            if r.headers["authorization"] == "Bearer tok-2" {
                return (StatusCode::INTERNAL_SERVER_ERROR, String::new());
            }
            let body = if r.path_and_query == "/graphql" {
                json!({"data": {"nodes": [repo("o/r", vec![pr(1, json!(null))])]}})
            } else {
                json!({"repositories": [{"node_id": "R1"}]})
            };
            (StatusCode::OK, body.to_string())
        })
        .await;
        let api = Arc::new(GithubRest::new(&base, "b[bot]").unwrap());
        let read = |ids| GithubOpenPrs::new(Arc::new(FakeApp(ids)), api.clone());

        let (repos, unreadable) = read(vec![1, 2]).readable_prs().await.unwrap().unwrap();
        assert_eq!((repos.len(), unreadable), (1, 1));
        assert!(read(vec![2]).readable_prs().await.is_err(), "nothing read");
        assert!(read(vec![]).readable_prs().await.unwrap().is_none());
    }

    #[tokio::test]
    async fn follows_repository_pages_and_splits_queries() {
        let (out, log) = run(vec![1], |r| {
            let body = if r.path_and_query == "/graphql" {
                json!({"data": {"nodes": []}})
            } else {
                let n = if r.path_and_query.ends_with("&page=1") {
                    100
                } else {
                    1
                };
                json!({"repositories": vec![json!({"node_id": "R"}); n]})
            };
            (StatusCode::OK, body.to_string())
        })
        .await;
        assert!(out.unwrap().is_empty());
        let log = log.lock().unwrap();
        let graphql = log.iter().filter(|r| r.path_and_query == "/graphql");
        assert_eq!((log.len(), graphql.count()), (5, 3));
    }

    #[tokio::test]
    async fn a_denied_ci_field_is_unknown_but_any_other_graphql_error_fails() {
        let nodes = json!([repo("o/r", vec![pr(1, json!(null))])]);
        let reply = |path: serde_json::Value| {
            json!({"data": {"nodes": nodes.clone()},
                "errors": [{"message": "secret detail", "path": path}]})
        };
        let ci = reply(json!([
            "nodes",
            0,
            "pullRequests",
            "nodes",
            0,
            "statusCheckRollup"
        ]));
        let (out, _) = run(vec![1], one_repo(ci)).await;
        assert_eq!(out.unwrap()[0].prs[0].ci, CiState::Unknown);

        let (out, _) = run(vec![1], one_repo(reply(json!(["nodes", 0])))).await;
        assert_eq!(out.unwrap_err().to_string(), "github graphql query failed");
    }

    #[tokio::test]
    async fn tells_whether_the_bot_review_covers_the_latest_commit() {
        let reviewed = |oid: &str| {
            let mut p = pr(1, json!(null));
            p["reviews"] = json!({"nodes": [{"url": "https://x/review",
                "submittedAt": "1970-01-02T00:00:00Z", "commit": {"oid": oid}}]});
            p
        };
        let prs = vec![reviewed("new"), reviewed("old"), pr(3, json!(null))];
        let data = json!({"data": {"nodes": [repo("o/r", prs)]}});
        let (out, log) = run(vec![1], one_repo(data)).await;
        let expected = |current| LastReview {
            url: "https://x/review".into(),
            at: 86_400,
            current,
        };
        let got = out
            .unwrap()
            .remove(0)
            .prs
            .into_iter()
            .map(|p| p.last_review);
        assert_eq!(
            got.collect::<Vec<_>>(),
            [Some(expected(true)), Some(expected(false)), None]
        );
        let asked = &log.lock().unwrap()[1].body;
        assert!(
            asked.contains(r#""bot":"b[bot]""#),
            "only this bot's reviews"
        );
    }

    #[tokio::test]
    async fn a_deleted_author_is_shown_as_ghost() {
        let mut p = pr(1, json!(null));
        p["author"] = json!(null);
        let data = json!({"data": {"nodes": [repo("o/r", vec![p])]}});
        let (out, _) = run(vec![1], one_repo(data)).await;
        assert_eq!(out.unwrap()[0].prs[0].author, "ghost");
    }
}
