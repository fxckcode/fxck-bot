//! GitHub App authentication: app JWT -> installation access token, cached.
//!
//! Installation tokens live for 1 hour. We refresh after 55 minutes and make
//! concurrent callers of the same installation share a single refresh.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use tokio::time::Instant;

/// Refresh this long after issue (tokens are valid for 60 minutes).
pub const REFRESH_AFTER: Duration = Duration::from_secs(55 * 60);

#[derive(Debug, thiserror::Error)]
pub enum AuthError {
    #[error("jwt: {0}")]
    Jwt(String),
    #[error("github: {0}")]
    Http(String),
}

/// Where fresh installation tokens come from (GitHub in production, a fake in tests).
#[async_trait]
pub trait TokenSource: Send + Sync {
    async fn fetch(&self, installation_id: i64) -> Result<AccessTokenResponse, AuthError>;
}

struct Cached {
    token: AccessTokenResponse,
    refresh_at: Instant,
}

type Slot = Arc<tokio::sync::Mutex<Option<Cached>>>;

pub struct TokenCache<S> {
    source: S,
    slots: Mutex<HashMap<i64, Slot>>,
}

impl<S: TokenSource> TokenCache<S> {
    pub fn new(source: S) -> Self {
        Self {
            source,
            slots: Mutex::new(HashMap::new()),
        }
    }

    pub async fn get(&self, installation_id: i64) -> Result<String, AuthError> {
        Ok(self.access(installation_id).await?.token)
    }

    async fn access(&self, installation_id: i64) -> Result<AccessTokenResponse, AuthError> {
        // One async mutex per installation: callers of the same installation
        // queue on it, so after the first refresh the rest find a fresh token.
        // The std mutex only guards the map and is never held across an await.
        let slot = self
            .slots
            .lock()
            .unwrap()
            .entry(installation_id)
            .or_default()
            .clone();
        let mut guard = slot.lock().await;

        if let Some(cached) = guard.as_ref()
            && Instant::now() < cached.refresh_at
        {
            return Ok(cached.token.clone());
        }

        let token = self.source.fetch(installation_id).await?;
        *guard = Some(Cached {
            token: token.clone(),
            refresh_at: Instant::now() + REFRESH_AFTER,
        });
        Ok(token)
    }
}

// ---- App JWT ---------------------------------------------------------------

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct JwtClaims {
    pub iat: u64,
    pub exp: u64,
    pub iss: String,
}

/// Claims for the GitHub App JWT. `iat` is backdated 60 s to tolerate clock
/// drift; `exp` is 9 minutes ahead (GitHub's maximum is 10).
pub fn jwt_claims(app_id: &str, now_unix: u64) -> JwtClaims {
    JwtClaims {
        iat: now_unix - 60,
        exp: now_unix + 9 * 60,
        iss: app_id.to_owned(),
    }
}

// ---- Real source (GitHub REST) --------------------------------------------

pub struct GithubAppSource {
    app_id: String,
    key: jsonwebtoken::EncodingKey,
    http: reqwest::Client,
    api_base: String,
}

impl GithubAppSource {
    pub fn new(app_id: &str, private_key_pem: &[u8], api_base: &str) -> Result<Self, AuthError> {
        let key = jsonwebtoken::EncodingKey::from_rsa_pem(private_key_pem)
            .map_err(|e| AuthError::Jwt(e.to_string()))?;
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(10))
            .build()
            .map_err(|e| AuthError::Http(e.to_string()))?;
        Ok(Self {
            app_id: app_id.to_owned(),
            key,
            http,
            api_base: api_base.trim_end_matches('/').to_owned(),
        })
    }

    fn app_jwt(&self) -> Result<String, AuthError> {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|e| AuthError::Jwt(e.to_string()))?
            .as_secs();
        jsonwebtoken::encode(
            &jsonwebtoken::Header::new(jsonwebtoken::Algorithm::RS256),
            &jwt_claims(&self.app_id, now),
            &self.key,
        )
        .map_err(|e| AuthError::Jwt(e.to_string()))
    }
}

#[derive(Clone, Deserialize)]
pub struct AccessTokenResponse {
    token: String,
    permissions: Option<CiPermissions>,
}

#[derive(Clone, Deserialize)]
struct CiPermissions {
    checks: Option<String>,
    statuses: Option<String>,
}

impl AccessTokenResponse {
    fn can_read_ci(&self) -> bool {
        let readable = |level: &Option<String>| matches!(level.as_deref(), Some("read" | "write"));
        self.permissions
            .as_ref()
            .is_some_and(|p| readable(&p.checks) && readable(&p.statuses))
    }
}

#[async_trait]
impl TokenSource for GithubAppSource {
    async fn fetch(&self, installation_id: i64) -> Result<AccessTokenResponse, AuthError> {
        let url = format!(
            "{}/app/installations/{installation_id}/access_tokens",
            self.api_base
        );
        let res = self
            .http
            .post(url)
            .bearer_auth(self.app_jwt()?)
            .header("accept", "application/vnd.github+json")
            .header("x-github-api-version", "2022-11-28")
            .header("user-agent", "fxck-bot")
            .send()
            .await
            .map_err(|e| AuthError::Http(e.to_string()))?;
        let status = res.status();
        if !status.is_success() {
            return Err(AuthError::Http(format!("access_tokens returned {status}")));
        }
        res.json().await.map_err(|e| AuthError::Http(e.to_string()))
    }
}

#[derive(Deserialize)]
struct Installation {
    id: i64,
    suspended_at: Option<String>,
}

/// IDs of the app's active installations. Suspended ones cannot issue tokens.
async fn list_installations(
    http: &reqwest::Client,
    api_base: &str,
    jwt: &str,
) -> Result<Vec<i64>, AuthError> {
    const PER_PAGE: usize = 100;
    let mut ids = Vec::new();
    for page in 1.. {
        let res = http
            .get(format!(
                "{api_base}/app/installations?per_page={PER_PAGE}&page={page}"
            ))
            .bearer_auth(jwt)
            .header("accept", "application/vnd.github+json")
            .header("x-github-api-version", "2022-11-28")
            .header("user-agent", "fxck-bot")
            .send()
            .await
            .map_err(|e| AuthError::Http(e.to_string()))?;
        let status = res.status();
        if !status.is_success() {
            return Err(AuthError::Http(format!("installations returned {status}")));
        }
        let found: Vec<Installation> = res
            .json()
            .await
            .map_err(|e| AuthError::Http(e.to_string()))?;
        let count = found.len();
        let active = found.into_iter().filter(|i| i.suspended_at.is_none());
        ids.extend(active.map(|i| i.id));
        if count < PER_PAGE {
            break;
        }
    }
    Ok(ids)
}

/// `repo` must already be validated: it goes into the URL path.
async fn find_installation(
    http: &reqwest::Client,
    api_base: &str,
    jwt: &str,
    repo: &str,
) -> Result<Option<i64>, AuthError> {
    let res = http
        .get(format!("{api_base}/repos/{repo}/installation"))
        .bearer_auth(jwt)
        .header("accept", "application/vnd.github+json")
        .header("x-github-api-version", "2022-11-28")
        .header("user-agent", "fxck-bot")
        .send()
        .await
        .map_err(|e| AuthError::Http(e.to_string()))?;
    let status = res.status();
    if status == reqwest::StatusCode::NOT_FOUND {
        return Ok(None);
    }
    if !status.is_success() {
        return Err(AuthError::Http(format!("installation returned {status}")));
    }
    let found: Installation = res
        .json()
        .await
        .map_err(|e| AuthError::Http(e.to_string()))?;
    Ok(found.suspended_at.is_none().then_some(found.id))
}

#[async_trait]
impl crate::ports::Installations for TokenCache<GithubAppSource> {
    async fn installation_ids(&self) -> Result<Vec<i64>, crate::ports::PortError> {
        let fail = |e: AuthError| crate::ports::PortError(e.to_string());
        let jwt = self.source.app_jwt().map_err(fail)?;
        list_installations(&self.source.http, &self.source.api_base, &jwt)
            .await
            .map_err(fail)
    }

    async fn installation_for(&self, repo: &str) -> Result<Option<i64>, crate::ports::PortError> {
        crate::github_api::check_repo(repo)?;
        let fail = |e: AuthError| crate::ports::PortError(e.to_string());
        let jwt = self.source.app_jwt().map_err(fail)?;
        find_installation(&self.source.http, &self.source.api_base, &jwt, repo)
            .await
            .map_err(fail)
    }
}

#[async_trait]
impl<S: TokenSource> crate::ports::InstallationTokens for TokenCache<S> {
    async fn token_with_ci(
        &self,
        installation_id: i64,
    ) -> Result<(String, bool), crate::ports::PortError> {
        let access = self
            .access(installation_id)
            .await
            .map_err(|e| crate::ports::PortError(e.to_string()))?;
        let ci = access.can_read_ci();
        Ok((access.token, ci))
    }

    async fn token(&self, installation_id: i64) -> Result<String, crate::ports::PortError> {
        self.get(installation_id)
            .await
            .map_err(|e| crate::ports::PortError(e.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[derive(Default)]
    struct FakeSource {
        calls: AtomicUsize,
        fail_first: bool,
        delay: Duration,
    }

    #[async_trait]
    impl TokenSource for FakeSource {
        async fn fetch(&self, installation_id: i64) -> Result<AccessTokenResponse, AuthError> {
            let n = self.calls.fetch_add(1, Ordering::SeqCst);
            tokio::time::sleep(self.delay).await;
            if self.fail_first && n == 0 {
                return Err(AuthError::Http("boom".into()));
            }
            Ok(AccessTokenResponse {
                token: format!("tok-{installation_id}-{n}"),
                permissions: None,
            })
        }
    }

    fn calls(c: &TokenCache<FakeSource>) -> usize {
        c.source.calls.load(Ordering::SeqCst)
    }

    #[tokio::test(start_paused = true)]
    async fn reuses_token_within_refresh_window() {
        let c = TokenCache::new(FakeSource::default());
        let a = c.get(1).await.unwrap();
        tokio::time::advance(Duration::from_secs(54 * 60)).await;
        let b = c.get(1).await.unwrap();
        assert_eq!(a, b);
        assert_eq!(calls(&c), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn refreshes_after_55_minutes() {
        let c = TokenCache::new(FakeSource::default());
        let a = c.get(1).await.unwrap();
        tokio::time::advance(Duration::from_secs(55 * 60 + 1)).await;
        let b = c.get(1).await.unwrap();
        assert_ne!(a, b);
        assert_eq!(calls(&c), 2);
    }

    #[tokio::test(start_paused = true)]
    async fn installations_are_cached_independently() {
        let c = TokenCache::new(FakeSource::default());
        let a = c.get(1).await.unwrap();
        let b = c.get(2).await.unwrap();
        assert_ne!(a, b);
        assert_eq!(c.get(1).await.unwrap(), a);
        assert_eq!(calls(&c), 2);
    }

    #[tokio::test(start_paused = true)]
    async fn concurrent_callers_share_one_refresh() {
        let src = FakeSource {
            delay: Duration::from_secs(1),
            ..Default::default()
        };
        let c = TokenCache::new(src);
        let results = futures::future::join_all((0..10).map(|_| c.get(7))).await;
        assert!(results.iter().all(|r| r.as_ref().unwrap() == "tok-7-0"));
        assert_eq!(calls(&c), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn failures_are_not_cached() {
        let c = TokenCache::new(FakeSource {
            fail_first: true,
            ..Default::default()
        });
        assert!(c.get(1).await.is_err());
        assert_eq!(c.get(1).await.unwrap(), "tok-1-1");
    }

    #[tokio::test]
    async fn lists_active_installations_across_pages() {
        let (base, log) = crate::testutil::mock(|r| {
            let page = if r.path_and_query.ends_with("&page=1") {
                vec![serde_json::json!({"id": 1, "suspended_at": null}); 100]
            } else {
                vec![
                    serde_json::json!({"id": 2, "suspended_at": "2026-01-01T00:00:00Z"}),
                    serde_json::json!({"id": 3}),
                ]
            };
            (
                axum::http::StatusCode::OK,
                serde_json::json!(page).to_string(),
            )
        })
        .await;
        let ids = list_installations(&reqwest::Client::new(), &base, "jwt")
            .await
            .unwrap();
        assert_eq!((ids.len(), ids[100]), (101, 3));
        assert_eq!(
            log.lock().unwrap()[0].headers["authorization"],
            "Bearer jwt"
        );
    }

    #[tokio::test]
    async fn finds_the_installation_of_a_repository() {
        use axum::http::StatusCode;
        let (base, _) = crate::testutil::mock(|r| match r.path_and_query.as_str() {
            "/repos/o/active/installation" => (StatusCode::OK, r#"{"id": 7}"#.into()),
            "/repos/o/suspended/installation" => (
                StatusCode::OK,
                r#"{"id": 8, "suspended_at": "2026-01-01T00:00:00Z"}"#.into(),
            ),
            "/repos/o/none/installation" => (StatusCode::NOT_FOUND, "{}".into()),
            _ => (StatusCode::BAD_GATEWAY, "{}".into()),
        })
        .await;
        for (repo, expected) in [
            ("o/active", Some(Some(7))),
            ("o/suspended", Some(None)),
            ("o/none", Some(None)),
            ("o/broken", None),
        ] {
            let found = find_installation(&reqwest::Client::new(), &base, "jwt", repo).await;
            assert_eq!(found.ok(), expected, "{repo}");
        }
    }

    #[test]
    fn jwt_claims_are_backdated_and_short_lived() {
        let c = jwt_claims("12345", 1_000_000);
        assert_eq!(
            c,
            JwtClaims {
                iat: 999_940,
                exp: 1_000_540,
                iss: "12345".into()
            }
        );
        assert!(
            c.exp - c.iat <= 10 * 60,
            "GitHub rejects JWTs valid for more than 10 minutes"
        );
    }
}
