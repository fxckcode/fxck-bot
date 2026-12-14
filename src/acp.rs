//! Stdio Agent Client Protocol (v1) adapter for the `Summarizer` port.

use std::process::Stdio;
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{ChildStdin, ChildStdout, Command};
use tokio::time::timeout;

use crate::ports::{PortError, PrInput, Summarizer, Summary};
use crate::prompt::{build_user_prompt, parse_summary, system_prompt};

const REVIEW_TIMEOUT: Duration = Duration::from_secs(180);
const MAX_FRAME_BYTES: usize = 1024 * 1024;
const MAX_REPLY_BYTES: usize = 64 * 1024;

pub struct AcpSummarizer {
    command: String,
    args: Vec<String>,
}

impl AcpSummarizer {
    pub fn new(command: String, args: Vec<String>) -> Self {
        Self { command, args }
    }
}

#[async_trait]
impl Summarizer for AcpSummarizer {
    async fn summarize(&self, input: &PrInput) -> Result<Summary, PortError> {
        let workspace =
            tempfile::tempdir().map_err(|_| PortError("could not create ACP workspace".into()))?;
        let cwd = workspace
            .path()
            .canonicalize()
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
        };
        let review = timeout(REVIEW_TIMEOUT, client.review(&cwd, input)).await;
        drop(client);
        if timeout(Duration::from_secs(1), child.wait()).await.is_err() {
            let _ = child.kill().await;
        }
        review.map_err(|_| PortError("ACP review timed out".into()))?
    }
}

struct Client {
    input: ChildStdin,
    output: BufReader<ChildStdout>,
}

impl Client {
    async fn review(
        &mut self,
        cwd: &std::path::Path,
        input: &PrInput,
    ) -> Result<Summary, PortError> {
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
        let result = self
            .request(
                3,
                "session/prompt",
                json!({
                    "sessionId": session_id,
                    "prompt": [{
                        "type": "text",
                        "text": format!("{}\nDo not use tools. Use only the PR data below.\n\n{}", system_prompt(), build_user_prompt(input))
                    }]
                }),
                Some(session_id),
                &mut text,
            )
            .await?;
        if result["stopReason"] != "end_turn" {
            return Err(PortError("ACP agent did not complete its turn".into()));
        }
        parse_summary(&text)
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
        let mut frame = Vec::new();
        loop {
            frame.clear();
            (&mut self.output)
                .take((MAX_FRAME_BYTES + 1) as u64)
                .read_until(b'\n', &mut frame)
                .await
                .map_err(|_| PortError("could not read from ACP agent".into()))?;
            if frame.is_empty() {
                return Err(PortError(format!("ACP agent disconnected during {method}")));
            }
            if frame.len() > MAX_FRAME_BYTES {
                return Err(PortError("ACP agent message exceeded size limit".into()));
            }
            let message: Value = serde_json::from_slice(&frame)
                .map_err(|_| PortError("ACP agent sent invalid JSON".into()))?;
            if message["jsonrpc"] != "2.0" {
                return Err(PortError(
                    "ACP agent sent an invalid JSON-RPC message".into(),
                ));
            }
            if let Some(callback) = message["method"].as_str() {
                let params = &message["params"];
                if let Some(callback_id) = message.get("id") {
                    let reply = if callback == "session/request_permission" {
                        json!({"jsonrpc": "2.0", "id": callback_id, "result": {
                            "outcome": deny_permission(params)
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
        (_, Some(402), _) | (_, _, Some("provider.free-limit")) => {
            "ACP provider quota exhausted; check the provider account or select another model"
        }
        (_, Some(403), _) => "ACP provider access denied; check the account's model access",
        (_, Some(429), _) => "ACP provider rate limited the request; retry later",
        (_, Some(500..=599), _) => "ACP provider unavailable; retry later",
        _ => return PortError(format!("ACP {method} failed")),
    };
    PortError(message.into())
}
