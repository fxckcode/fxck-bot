//! What the bot is running with. Secrets are replaced here, before anything is sent:
//! the browser only learns whether they are set.

use serde::Serialize;

use super::{Backend, Config};
use crate::discord::{self, mask};

/// What the bot is running with, gathered by whoever started it.
pub struct Running<'a> {
    pub app_id: &'a str,
    pub bot_login: &'a str,
    pub github_api: &'a str,
    pub port: u16,
    pub backend: &'a Backend,
    /// Each review agent and its public command.
    pub agents: &'a std::collections::BTreeMap<String, String>,
    pub discord: Option<&'a discord::Config>,
    pub redis: Option<&'a str>,
    pub log_filter: &'a str,
    pub dashboard: &'a Config,
}

pub fn sections(bot: &Running<'_>) -> Vec<Section> {
    let section = |title, rows| Section { title, rows };
    let summaries = if bot.backend.kind == "api" {
        vec![
            Row::value("Backend", "REVIEW_BACKEND", "api"),
            Row::secret("API key", "ANTHROPIC_API_KEY", true),
            Row::value("Model", "ANTHROPIC_MODEL", &bot.backend.name),
            Row::value("API address", "ANTHROPIC_API_URL", &bot.backend.api_url),
        ]
    } else {
        vec![
            Row::value("Backend", "REVIEW_BACKEND", "acp"),
            Row::value("Agent", "ACP_AGENT", &bot.backend.name),
            Row::value("Command", "ACP_COMMAND", &bot.backend.command)
                .note("Arguments are hidden, because they can hold keys"),
        ]
    };
    let agents = if bot.agents.is_empty() {
        Row::value("Agents", "REVIEW_AGENTS", "None")
    } else {
        let names: Vec<_> = bot.agents.keys().map(String::as_str).collect();
        let commands = bot.agents.iter().map(|(name, c)| format!("{name}: {c}"));
        Row::value("Agents", "REVIEW_AGENTS", names.join(", ")).details(commands.collect())
    };
    let discord = match bot.discord {
        None => {
            vec![Row::secret("Bot token", "DISCORD_TOKEN", false).note("Discord is turned off")]
        }
        Some(config) => {
            let people: Vec<_> = config
                .users()
                .iter()
                .map(|id| mask(&id.to_string()))
                .collect();
            let count = match people.len() {
                1 => "1 person".into(),
                n => format!("{n} people"),
            };
            vec![
                Row::secret("Bot token", "DISCORD_TOKEN", true),
                Row::value(
                    "Server",
                    "DISCORD_GUILD_ID",
                    mask(&config.guild().to_string()),
                ),
                Row::value("Allowed people", "DISCORD_ALLOWED_USER_IDS", count).details(people),
                Row::value(
                    "Release notices",
                    "DISCORD_RELEASE_CHANNEL_ID",
                    config
                        .release_channel()
                        .map_or_else(|| "Off".into(), |id| mask(&id.to_string())),
                ),
            ]
        }
    };
    let panel = bot.dashboard;
    let has_password = panel.password.is_some();
    let database = panel.database.file_name().unwrap_or_default();
    vec![
        section(
            "GitHub App",
            vec![
                Row::value("App ID", "GITHUB_APP_ID", bot.app_id),
                Row::value("Bot login", "GITHUB_BOT_LOGIN", bot.bot_login),
                Row::secret("Webhook secret", "GITHUB_WEBHOOK_SECRET", true),
                Row::secret("Private key", "GITHUB_PRIVATE_KEY_PATH", true),
                Row::value(
                    "API address",
                    "GITHUB_API_URL",
                    public_address(bot.github_api),
                ),
            ],
        ),
        section("Summaries", summaries),
        section("Review agents", vec![agents]),
        section("Discord", discord),
        section(
            "Storage",
            vec![
                match bot.redis {
                    Some(address) => Row::value("Redis", "REDIS_URL", address)
                        .note("Shown without its user and password"),
                    None => Row::value("Redis", "REDIS_URL", "Not set, jobs are kept in memory"),
                },
                Row::value(
                    "History file",
                    "DASHBOARD_DB_PATH",
                    database.to_string_lossy(),
                ),
                Row::value(
                    "History is kept for",
                    "DASHBOARD_HISTORY_DAYS",
                    format!("{} days", panel.history_days),
                ),
            ],
        ),
        section(
            "Webhook server",
            vec![Row::value("Port", "PORT", bot.port.to_string())],
        ),
        section(
            "Dashboard",
            vec![
                Row::value("Enabled", "DASHBOARD_ENABLED", "true"),
                Row::value("Port", "DASHBOARD_PORT", panel.address.port().to_string()),
                Row::value("Address", "DASHBOARD_BIND", panel.address.ip().to_string()),
                Row::secret("Password", "DASHBOARD_PASSWORD", has_password)
                    .note("Needed when others can reach the address"),
                Row::value(
                    "Session length",
                    "DASHBOARD_SESSION_HOURS",
                    format!("{} h", panel.session.as_secs() / 3600),
                ),
                Row::value(
                    "Check for updates",
                    "DASHBOARD_UPDATE_CHECK",
                    panel.checks_updates.to_string(),
                ),
            ],
        ),
        section(
            "Logs",
            vec![Row::value("Log filter", "RUST_LOG", bot.log_filter)],
        ),
        section(
            "Limits",
            vec![
                Row::fixed("Jobs at once", "4"),
                Row::fixed("Attempts per job", "3"),
                Row::fixed("Reviews at once", "2"),
                Row::fixed("Time per review step", "3 min"),
            ],
        ),
    ]
}

#[derive(Debug, Clone, Serialize)]
pub struct Section {
    pub title: &'static str,
    pub rows: Vec<Row>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Row {
    pub name: &'static str,
    pub env: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    value: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    details: Vec<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    redacted: bool,
    configured: bool,
    /// `restart`, or `fixed` when it is part of the bot.
    change: &'static str,
    #[serde(skip_serializing_if = "str::is_empty")]
    note: &'static str,
}

impl Row {
    pub fn value(name: &'static str, env: &'static str, value: impl Into<String>) -> Self {
        Self {
            name,
            env,
            value: Some(value.into()),
            details: Vec::new(),
            redacted: false,
            configured: true,
            change: "restart",
            note: "",
        }
    }

    /// The caller says whether it is set, and never passes the value.
    pub fn secret(name: &'static str, env: &'static str, configured: bool) -> Self {
        Self {
            value: None,
            redacted: true,
            configured,
            ..Self::value(name, env, "")
        }
    }

    pub fn fixed(name: &'static str, value: impl Into<String>) -> Self {
        Self {
            change: "fixed",
            ..Self::value(name, "", value)
        }
    }

    pub fn details(mut self, details: Vec<String>) -> Self {
        self.details = details;
        self
    }

    pub fn note(mut self, note: &'static str) -> Self {
        self.note = note;
        self
    }
}

/// An address without the user, password, path or query it may carry.
pub fn public_address(url: &str) -> String {
    let Ok(url) = reqwest::Url::parse(url) else {
        return "Set, but not understood".into();
    };
    let host = url.host_str().unwrap_or("unknown host");
    let port = url.port().map(|p| format!(":{p}")).unwrap_or_default();
    match url.scheme() {
        scheme @ ("http" | "https") => format!("{scheme}://{host}{port}"),
        _ => format!("{host}{port}"),
    }
}

/// The program of a command line. Its arguments may carry keys, so they are only counted.
pub fn public_command(command: &[String]) -> String {
    let program = command.first().map_or("", String::as_str);
    match command.len().saturating_sub(1) {
        0 => program.to_owned(),
        1 => format!("{program}, with 1 argument"),
        n => format!("{program}, with {n} arguments"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_and_commands_lose_their_secrets() {
        for (url, expected) in [
            ("redis://user:hunter2@redis:6379/0", "redis:6379"),
            (
                "https://key:hunter2@api.example.com/v1?token=hunter2",
                "https://api.example.com",
            ),
            ("hunter2", "Set, but not understood"),
        ] {
            assert_eq!(public_address(url), expected);
        }
        let command = ["env", "KEY=hunter2", "claude"].map(String::from);
        assert_eq!(public_command(&command), "env, with 2 arguments");
        assert_eq!(public_command(&command[2..]), "claude");
    }
}
