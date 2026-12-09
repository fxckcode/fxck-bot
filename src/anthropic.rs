//! Anthropic Messages API adapter for the `Summarizer` port.

use std::time::Duration;

use async_trait::async_trait;
use serde::Deserialize;

use crate::ports::{PortError, PrInput, Summarizer, Summary};
use crate::prompt::{build_user_prompt, parse_summary, system_prompt};

pub struct AnthropicSummarizer {
    http: reqwest::Client,
    api_key: String,
    model: String,
    base: String,
}

// No `Debug` derive on purpose: it would print the API key.
impl AnthropicSummarizer {
    pub fn new(api_key: &str, model: &str, base: &str) -> Result<Self, PortError> {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(60))
            .build()
            .map_err(|e| PortError(e.to_string()))?;
        Ok(Self {
            http,
            api_key: api_key.to_owned(),
            model: model.to_owned(),
            base: base.trim_end_matches('/').to_owned(),
        })
    }
}

#[derive(Deserialize)]
struct MessageResponse {
    content: Vec<Block>,
}

#[derive(Deserialize)]
struct Block {
    #[serde(rename = "type")]
    kind: String,
    text: Option<String>,
}

#[async_trait]
impl Summarizer for AnthropicSummarizer {
    async fn summarize(&self, input: &PrInput) -> Result<Summary, PortError> {
        // No `tools` field: the model cannot act, only produce text.
        let body = serde_json::json!({
            "model": self.model,
            "max_tokens": 600,
            "system": system_prompt(),
            "messages": [{"role": "user", "content": build_user_prompt(input)}],
        });
        let res = self
            .http
            .post(format!("{}/v1/messages", self.base))
            .header("x-api-key", &self.api_key)
            .header("anthropic-version", "2023-06-01")
            .json(&body)
            .send()
            .await
            .map_err(|e| PortError(format!("anthropic request failed: {}", e.without_url())))?;
        let status = res.status();
        if !status.is_success() {
            return Err(PortError(format!("anthropic returned {status}")));
        }
        let msg: MessageResponse = res
            .json()
            .await
            .map_err(|_| PortError("anthropic response not understood".into()))?;
        let text = msg
            .content
            .into_iter()
            .find(|b| b.kind == "text")
            .and_then(|b| b.text)
            .ok_or_else(|| PortError("anthropic response had no text".into()))?;
        parse_summary(&text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::mock;
    use axum::http::StatusCode;

    fn input() -> PrInput {
        PrInput {
            title: "Fix crash".into(),
            body: "b".into(),
            diff: "+x".into(),
        }
    }

    #[tokio::test]
    async fn sends_expected_request_and_parses_reply() {
        let reply = serde_json::json!({"content":[{"type":"text","text":"{\"summary\":\"Fixes crash.\",\"labels\":[\"bug\"]}"}]});
        let (base, log) = mock(move |_| (StatusCode::OK, reply.to_string())).await;
        let s = AnthropicSummarizer::new("k-123", "claude-haiku-5-5", &base).unwrap();
        let out = s.summarize(&input()).await.unwrap();
        assert_eq!(
            out,
            Summary {
                summary: "Fixes crash.".into(),
                labels: vec!["bug".into()]
            }
        );

        let req = log.lock().unwrap()[0].clone();
        assert_eq!(req.method, "POST");
        assert_eq!(req.path_and_query, "/v1/messages");
        assert_eq!(req.headers["x-api-key"], "k-123");
        assert_eq!(req.headers["anthropic-version"], "2023-06-01");
        let body: serde_json::Value = serde_json::from_str(&req.body).unwrap();
        assert_eq!(body["model"], "claude-haiku-5-5");
        assert!(body.get("tools").is_none(), "the model must not get tools");
        assert!(body["system"].as_str().unwrap().contains("untrusted"));
        let user = body["messages"][0]["content"].as_str().unwrap();
        assert!(user.contains("Fix crash") && user.starts_with("<pr_data>"));
        assert!(!body["system"].as_str().unwrap().contains("Fix crash"));
    }

    #[tokio::test]
    async fn api_errors_do_not_leak_the_key_or_body() {
        let (base, _) = mock(|_| (StatusCode::UNAUTHORIZED, "secret-detail".into())).await;
        let s = AnthropicSummarizer::new("k-123", "m", &base).unwrap();
        let err = s.summarize(&input()).await.unwrap_err().to_string();
        assert!(err.contains("401"));
        assert!(!err.contains("k-123") && !err.contains("secret-detail"));
    }

    #[tokio::test]
    async fn reply_without_text_block_is_an_error() {
        let (base, _) = mock(|_| {
            (
                StatusCode::OK,
                r#"{"content":[{"type":"tool_use"}]}"#.into(),
            )
        })
        .await;
        let s = AnthropicSummarizer::new("k", "m", &base).unwrap();
        assert!(s.summarize(&input()).await.is_err());
    }
}
