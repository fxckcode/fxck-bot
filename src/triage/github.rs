use super::{Action, Proposal, REPLY};
use crate::{
    github_api::{GithubRest, JSON, check_repo},
    ports::{PortError, PrApi, TriageWriter},
};
use async_trait::async_trait;
use reqwest::Method;
use serde::Deserialize;

#[derive(Deserialize)]
struct Current {
    id: i64,
    state: String,
}

#[async_trait]
impl TriageWriter for GithubRest {
    async fn apply(&self, token: &str, p: &Proposal) -> Result<(), PortError> {
        check_repo(&p.repo)?;
        let resource = if p.pull { "pulls" } else { "issues" };
        let path = format!("/repos/{}/{resource}/{}", p.repo, p.number);
        let item: Current = Self::send(self.request(Method::GET, &path, token, JSON))
            .await?
            .json()
            .await
            .map_err(|_| PortError("invalid GitHub item".into()))?;
        if item.id != p.github_id || item.state != "open" {
            return Err(PortError("item changed or closed".into()));
        }
        match p.action {
            Action::Close => Self::send(
                self.request(Method::PATCH, &path, token, JSON)
                    .json(&serde_json::json!({"state":"closed"})),
            )
            .await
            .map(drop),
            Action::Reply => {
                self.create_comment(token, &p.repo, p.number.into(), REPLY)
                    .await
            }
            Action::Label => {
                self.add_labels(
                    token,
                    &p.repo,
                    p.number.into(),
                    std::slice::from_ref(&p.label),
                )
                .await
            }
        }
    }
}
