//! Stdio Agent Client Protocol (v1) adapter for the `Agent` and `Summarizer` ports.

use std::process::Stdio;
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{ChildStdin, ChildStdout, Command};
use tokio::time::timeout;

use crate::ports::{Agent, PortError, PrInput, Summarizer, Summary};
use crate::prompt::{build_user_prompt, parse_summary, system_prompt};

const REVIEW_TIMEOUT: Duration = Duration::from_secs(180);
pub(crate) const QUOTA_EXHAUSTED: &str =
    "ACP provider quota exhausted; check the provider account or select another model";
const CANCEL_GRACE: Duration = Duration::from_millis(500);
const MAX_FRAME_BYTES: usize = 1024 * 1024;
const MAX_REPLY_BYTES: usize = 64 * 1024;

pub struct AcpAgent {
    command: String,
    args: Vec<String>,
}

impl AcpAgent {
    pub fn new(command: String, args: Vec<String>) -> Self {
        Self { command, args }
    }

    async fn ask_with_timeout(
        &self,
        prompt: &str,
        review_timeout: Duration,
    ) -> Result<String, PortError> {
        let workspace =
            tempfile::tempdir().map_err(|_| PortError("could not create ACP workspace".into()))?;
        // Plain `canonicalize` gives `\\?\C:\...` on Windows, which agents do not see as their cwd.
        let cwd = dunce::canonicalize(workspace.path())
            .map_err(|_| PortError("could not resolve ACP workspace".into()))?;
        let mut command = Command::new(&self.command);
        command
            .args(&self.args)
            .current_dir(&cwd)
            .env_clear()
            .env("INITIAL_AGENT_MODE", "read-only")
            .env("CODEX_CONFIG", r#"{"web_search":"disabled","features":{"shell_tool":false,"unified_exec":false,"multi_agent":false}}"#)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        #[cfg(test)]
        command.stderr(Stdio::inherit());
        for name in [
            "PATH",
            "HOME",
            "USERPROFILE",
            "SYSTEMROOT",
            "XDG_CONFIG_HOME",
            "XDG_DATA_HOME",
            "XDG_CACHE_HOME",
            "CODEX_HOME",
            "CODEX_PATH",
            "CLAUDE_CONFIG_DIR",
            "CLAUDE_CODE_EXECUTABLE",
        ] {
            if let Some(value) = std::env::var_os(name) {
                command.env(name, value);
            }
        }
        let mut child = command
            .spawn()
            .map_err(|e| PortError(format!("could not start ACP agent ({:?})", e.kind())))?;
        let mut client = Client {
            input: child.stdin.take().expect("piped stdin"),
            output: BufReader::new(child.stdout.take().expect("piped stdout")),
            pending_prompt: None,
            cancelling: false,
            frame: Vec::new(),
        };
        let review = timeout(review_timeout, client.ask(&cwd, prompt)).await;
        let force_kill = if review.is_err()
            && let Some(session_id) = client.pending_prompt.take()
        {
            !matches!(
                timeout(CANCEL_GRACE, client.cancel_prompt(&session_id)).await,
                Ok(Ok(()))
            )
        } else {
            false
        };
        drop(client);
        if force_kill || timeout(Duration::from_secs(1), child.wait()).await.is_err() {
            let _ = child.kill().await;
        }
        review.map_err(|_| PortError("ACP review timed out".into()))?
    }
}

#[async_trait]
impl Summarizer for AcpAgent {
    async fn summarize(&self, input: &PrInput) -> Result<Summary, PortError> {
        let reply = self
            .ask(&system_prompt(), &build_user_prompt(input))
            .await?;
        parse_summary(&reply)
    }
}

#[async_trait]
impl Agent for AcpAgent {
    async fn ask(&self, instructions: &str, data: &str) -> Result<String, PortError> {
        let reply = self
            .ask_with_timeout(&agent_prompt(instructions, data), REVIEW_TIMEOUT)
            .await?;
        if is_quota_notice(&reply) {
            return Err(PortError(QUOTA_EXHAUSTED.into()));
        }
        Ok(reply)
    }
}

fn agent_prompt(instructions: &str, data: &str) -> String {
    format!("{instructions}\nDo not use tools. Use only the PR data below.\n\n{data}")
}

/// Some agents end a turn normally with a notice instead of reporting an error.
/// Every real answer is a JSON object, and a notice says the limit was hit,
/// so a plain answer that only mentions a quota is not one.
fn is_quota_notice(reply: &str) -> bool {
    const LIMITS: [&str; 3] = ["quota", "usage limit", "rate limit"];
    const HIT: [&str; 8] = [
        "reached",
        "exceeded",
        "exhausted",
        "resets in",
        "hit your",
        "hit the",
        "ran out",
        "out of quota",
    ];
    let text = reply.to_lowercase();
    !text.contains('{')
        && LIMITS.iter().any(|limit| text.contains(limit))
        && HIT.iter().any(|hit| text.contains(hit))
}

const PROMPT_ID: u64 = 3;
const PROMPT_METHOD: &str = "session/prompt";

struct Client {
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    pending_prompt: Option<String>,
    cancelling: bool,
    frame: Vec<u8>,
}

impl Client {
    async fn ask(&mut self, cwd: &std::path::Path, prompt: &str) -> Result<String, PortError> {
        let mut text = String::new();
        let init = self
            .request(
                1,
                "initialize",
                json!({"protocolVersion": 1, "clientCapabilities": {}}),
                None,
                &mut text,
            )
            .await?;
        if init["protocolVersion"].as_u64() != Some(1) {
            return Err(PortError("ACP agent does not support protocol v1".into()));
        }
        let session = self
            .request(
                2,
                "session/new",
                json!({
                    "cwd": cwd,
                    "mcpServers": [],
                    "_meta": {"disableBuiltInTools": true, "claudeCode": {"options": {
                        "tools": [],
                        "settingSources": [],
                        "persistSession": false,
                        "allowDangerouslySkipPermissions": false
                    }}}
                }),
                None,
                &mut text,
            )
            .await?;
        let session_id = session["sessionId"]
            .as_str()
            .filter(|id| !id.is_empty())
            .ok_or_else(|| PortError("ACP agent did not provide a session ID".into()))?;
        self.send(json!({
            "jsonrpc": "2.0",
            "id": PROMPT_ID,
            "method": PROMPT_METHOD,
            "params": {
                    "sessionId": session_id,
                    "prompt": [{
                        "type": "text",
                        "text": prompt
                    }]
            }
        }))
        .await?;
        self.pending_prompt = Some(session_id.to_owned());
        let result = self
            .read_response(PROMPT_ID, PROMPT_METHOD, Some(session_id), &mut text)
            .await?;
        if result["stopReason"] != "end_turn" {
            return Err(PortError("ACP agent did not complete its turn".into()));
        }
        Ok(text)
    }

    async fn cancel_prompt(&mut self, session_id: &str) -> Result<(), PortError> {
        self.send(json!({
            "jsonrpc": "2.0",
            "method": "session/cancel",
            "params": {"sessionId": session_id}
        }))
        .await?;
        self.cancelling = true;
        self.read_response(PROMPT_ID, PROMPT_METHOD, None, &mut String::new())
            .await?;
        Ok(())
    }

    async fn request(
        &mut self,
        id: u64,
        method: &str,
        params: Value,
        session: Option<&str>,
        text: &mut String,
    ) -> Result<Value, PortError> {
        self.send(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}))
            .await?;
        self.read_response(id, method, session, text).await
    }

    async fn read_response(
        &mut self,
        id: u64,
        method: &str,
        session: Option<&str>,
        text: &mut String,
    ) -> Result<Value, PortError> {
        loop {
            let read = (&mut self.output)
                .take((MAX_FRAME_BYTES + 1 - self.frame.len()) as u64)
                .read_until(b'\n', &mut self.frame)
                .await
                .map_err(|_| PortError("could not read from ACP agent".into()))?;
            if read == 0 {
                return Err(PortError(format!("ACP agent disconnected during {method}")));
            }
            if self.frame.len() > MAX_FRAME_BYTES {
                return Err(PortError("ACP agent message exceeded size limit".into()));
            }
            let message: Value = serde_json::from_slice(&self.frame)
                .map_err(|_| PortError("ACP agent sent invalid JSON".into()))?;
            self.frame.clear();
            if message["jsonrpc"] != "2.0" {
                return Err(PortError(
                    "ACP agent sent an invalid JSON-RPC message".into(),
                ));
            }
            if let Some(callback) = message["method"].as_str() {
                let params = &message["params"];
                if let Some(callback_id) = message.get("id") {
                    let reply = if callback == "session/request_permission" {
                        let outcome = if self.cancelling {
                            json!({"outcome": "cancelled"})
                        } else {
                            deny_permission(params)
                        };
                        json!({"jsonrpc": "2.0", "id": callback_id, "result": {
                            "outcome": outcome
                        }})
                    } else {
                        json!({"jsonrpc": "2.0", "id": callback_id, "error": {
                            "code": -32601, "message": "Method not available"
                        }})
                    };
                    self.send(reply).await?;
                } else if callback == "session/update"
                    && session.is_some()
                    && params["sessionId"].as_str() == session
                    && params["update"]["sessionUpdate"] == "agent_message_chunk"
                    && params["update"]["content"]["type"] == "text"
                    && let Some(chunk) = params["update"]["content"]["text"].as_str()
                {
                    if text.len() + chunk.len() > MAX_REPLY_BYTES {
                        return Err(PortError("ACP agent reply exceeded size limit".into()));
                    }
                    text.push_str(chunk);
                }
            } else if message["id"].as_u64() == Some(id) {
                if let Some(result) = message.get("result") {
                    return Ok(result.clone());
                }
                return Err(rpc_error(method, &message["error"]));
            }
        }
    }

    async fn send(&mut self, message: Value) -> Result<(), PortError> {
        let mut data = message.to_string().into_bytes();
        data.push(b'\n');
        self.input
            .write_all(&data)
            .await
            .map_err(|_| PortError("could not write to ACP agent".into()))
    }
}

fn deny_permission(params: &Value) -> Value {
    let reject_once = params["options"]
        .as_array()
        .into_iter()
        .flatten()
        .find_map(|option| {
            (option["kind"] == "reject_once")
                .then(|| option["optionId"].as_str())
                .flatten()
                .filter(|id| !id.trim().is_empty())
        });
    match reject_once {
        Some(id) => json!({"outcome": "selected", "optionId": id}),
        None => json!({"outcome": "cancelled"}),
    }
}

fn rpc_error(method: &str, error: &Value) -> PortError {
    let status = error["data"]["status"].as_u64();
    let message = match (
        error["code"].as_i64(),
        status,
        error["data"]["errorName"].as_str(),
    ) {
        (Some(-32000), _, _) | (_, Some(401), _) => {
            "ACP authentication required; sign in as the agent's runtime user"
        }
        (_, Some(402), _) | (_, _, Some("provider.free-limit")) => QUOTA_EXHAUSTED,
        (_, Some(403), _) => "ACP provider access denied; check the account's model access",
        (_, Some(429), _) => "ACP provider rate limited the request; retry later",
        (_, Some(500..=599), _) => "ACP provider unavailable; retry later",
        _ => return PortError(format!("ACP {method} failed")),
    };
    PortError(message.into())
}

/// The interpreter for the fake agent in tests. Windows has no `python3` outside the Store.
#[cfg(test)]
pub(crate) const PYTHON: &str = if cfg!(windows) { "python" } else { "python3" };

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quota_notices_are_told_apart_from_answers() {
        for notice in [
            "\n⚠ Individual quota reached. Resets in 12h4m57s.\n",
            "You've hit your usage limit.",
        ] {
            assert!(is_quota_notice(notice), "{notice}");
        }
        for answer in [
            r#"{"summary": "Adds a quota check"}"#,
            "Looks fine",
            "",
            "The quota check in this change looks correct.",
            "Adds a rate limit to the login endpoint.",
            "The white quota badge is out of scope here.",
        ] {
            assert!(!is_quota_notice(answer), "{answer}");
        }
    }

    #[tokio::test]
    async fn acp_prompt_timeout_cancels_then_kills_an_unresponsive_agent() {
        for (scenario, expected) in [
            ("cancel prompt", "clean exit"),
            ("ignore cancel", "cancel received"),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let marker = dir.path().join("status");
            let agent = AcpAgent::new(
                PYTHON.into(),
                vec![
                    concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fake_acp_agent.py").into(),
                    scenario.into(),
                    marker.to_str().unwrap().into(),
                ],
            );
            let input = PrInput {
                title: "Add hello".into(),
                body: String::new(),
                diff: "+hello\n".into(),
            };
            let prompt = agent_prompt(&system_prompt(), &build_user_prompt(&input));
            // The limit also covers starting the interpreter and the handshake, which
            // take more than a second on a busy Windows runner.
            let err = timeout(
                Duration::from_secs(15),
                agent.ask_with_timeout(&prompt, Duration::from_secs(5)),
            )
            .await
            .expect("agent must not outlive the cancellation grace")
            .unwrap_err();
            assert_eq!(err.to_string(), "ACP review timed out");
            assert_eq!(std::fs::read_to_string(marker).unwrap(), expected);
        }
    }
}
