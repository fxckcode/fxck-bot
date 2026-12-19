//! Discord channel: slash commands over the gateway (outbound connection only).

use std::collections::HashSet;
use std::env::VarError;
use std::sync::Arc;

use anyhow::{Context as _, Result};
use serenity::all::{
    Client, CommandInteraction, Context, CreateAllowedMentions, CreateCommand,
    CreateInteractionResponse, CreateInteractionResponseMessage, EditInteractionResponse,
    EventHandler, GatewayIntents, GuildId, HttpError, Interaction, Ready,
};

use crate::{open_prs, ports::OpenPrSource};

const PRS: &str = "prs";

#[derive(Debug, PartialEq, Eq)]
pub struct Access {
    guild: u64,
    users: HashSet<u64>,
}

impl Access {
    fn allows(&self, guild: Option<u64>, user: u64) -> bool {
        guild == Some(self.guild) && self.users.contains(&user)
    }
}

pub struct Config {
    token: String,
    access: Access,
}

impl Config {
    /// `None` when Discord is not configured.
    pub fn from_env(env: impl Fn(&str) -> Result<String, VarError>) -> Result<Option<Self>> {
        let get = |name: &str| match env(name) {
            Ok(value) => Ok(value.trim().to_owned()),
            Err(VarError::NotPresent) => Ok(String::new()),
            Err(VarError::NotUnicode(_)) => anyhow::bail!("{name} must be valid Unicode"),
        };
        let token = get("DISCORD_TOKEN")?;
        if token.is_empty() {
            return Ok(None);
        }
        // Discord IDs are never zero.
        let id = |s: &str| s.trim().parse().ok().filter(|id: &u64| *id != 0);
        let guild =
            id(&get("DISCORD_GUILD_ID")?).context("DISCORD_GUILD_ID must be a server ID")?;
        let users = get("DISCORD_ALLOWED_USER_IDS")?
            .split(',')
            .filter(|s| !s.trim().is_empty())
            .map(id)
            .collect::<Option<HashSet<u64>>>()
            .filter(|users| !users.is_empty())
            .context("DISCORD_ALLOWED_USER_IDS must be a comma-separated list of user IDs")?;
        Ok(Some(Self {
            token,
            access: Access { guild, users },
        }))
    }
}

/// Interaction URLs carry a temporary token, so request errors are logged without theirs.
fn log_text(err: serenity::Error) -> String {
    match err {
        serenity::Error::Http(HttpError::Request(err)) => err.without_url().to_string(),
        err => err.to_string(),
    }
}

struct Handler {
    access: Access,
    prs: Arc<dyn OpenPrSource>,
}

/// Only the requester sees replies: they can name private repositories.
async fn reply(ctx: &Context, command: &CommandInteraction, text: &str) -> serenity::Result<()> {
    let message = CreateInteractionResponseMessage::new()
        .ephemeral(true)
        .content(text);
    let response = CreateInteractionResponse::Message(message);
    command.create_response(&ctx.http, response).await
}

impl Handler {
    async fn run(&self, ctx: &Context, command: &CommandInteraction) -> serenity::Result<()> {
        let user = command.user.id.get();
        if !self.access.allows(command.guild_id.map(|g| g.get()), user) {
            tracing::warn!(user, "discord command refused");
            return reply(ctx, command, "You are not allowed to use this bot.").await;
        }
        if command.data.name != PRS {
            return reply(ctx, command, "Unknown command.").await;
        }
        // Discord wants an answer within 3 seconds; GitHub may take longer.
        command.defer_ephemeral(&ctx.http).await?;
        let text = match self.prs.open_prs().await {
            Ok(repos) => open_prs::render(&repos),
            Err(err) => {
                tracing::error!(%err, "listing open pull requests failed");
                "Could not read pull requests from GitHub. Check the bot logs.".into()
            }
        };
        let edit = EditInteractionResponse::new()
            .content(text)
            .allowed_mentions(CreateAllowedMentions::new());
        command.edit_response(&ctx.http, edit).await.map(drop)
    }
}

#[serenity::async_trait]
impl EventHandler for Handler {
    async fn ready(&self, ctx: Context, ready: Ready) {
        tracing::info!(bot = %ready.user.name, "connected to Discord");
        let commands = vec![
            CreateCommand::new(PRS).description("List open pull requests in your repositories"),
        ];
        let guild = GuildId::new(self.access.guild);
        if let Err(err) = guild.set_commands(&ctx.http, commands).await {
            tracing::error!(%err, "registering Discord commands failed; is the bot in the server?");
        }
    }

    async fn interaction_create(&self, ctx: Context, interaction: Interaction) {
        if let Interaction::Command(command) = interaction
            && let Err(err) = self.run(&ctx, &command).await
        {
            tracing::error!(err = log_text(err), "answering a Discord command failed");
        }
    }
}

/// Runs until `shutdown` completes. Serenity reconnects by itself once connected.
pub async fn run(
    config: Config,
    prs: Arc<dyn OpenPrSource>,
    shutdown: impl Future<Output = ()>,
) -> Result<()> {
    // Slash commands need no gateway intents.
    let mut client = Client::builder(&config.token, GatewayIntents::empty())
        .event_handler(Handler {
            access: config.access,
            prs,
        })
        .await
        .context("creating the Discord client")?;
    let shards = client.shard_manager.clone();
    tokio::select! {
        result = client.start() => result.context("running the Discord client"),
        () = shutdown => {
            shards.shutdown_all().await;
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(entries: &[(&str, &str)]) -> Result<Option<Config>> {
        Config::from_env(|key| {
            let found = entries.iter().find(|(name, _)| *name == key);
            found.map(|(_, v)| (*v).into()).ok_or(VarError::NotPresent)
        })
    }

    fn error(entries: &[(&str, &str)]) -> String {
        config(entries).err().unwrap().to_string()
    }

    const TOKEN: (&str, &str) = ("DISCORD_TOKEN", "secret-token");
    const GUILD: (&str, &str) = ("DISCORD_GUILD_ID", "10");

    #[test]
    fn discord_is_off_without_a_token() {
        assert!(config(&[]).unwrap().is_none());
        assert!(config(&[("DISCORD_TOKEN", " ")]).unwrap().is_none());
    }

    #[test]
    fn a_missing_or_empty_allow_list_is_an_error_not_everyone() {
        let expected = "DISCORD_ALLOWED_USER_IDS must be a comma-separated list of user IDs";
        assert_eq!(error(&[TOKEN, GUILD]), expected);
        for users in ["", " , ", "1,ana", "0"] {
            let entries = [TOKEN, GUILD, ("DISCORD_ALLOWED_USER_IDS", users)];
            assert_eq!(error(&entries), expected, "{users:?}");
        }
    }

    #[test]
    fn the_server_id_is_required() {
        let users = ("DISCORD_ALLOWED_USER_IDS", "1");
        assert_eq!(
            error(&[TOKEN, users]),
            "DISCORD_GUILD_ID must be a server ID"
        );
    }

    #[test]
    fn only_listed_users_in_the_configured_server_are_allowed() {
        let users = ("DISCORD_ALLOWED_USER_IDS", "1, 2");
        let access = config(&[TOKEN, GUILD, users]).unwrap().unwrap().access;
        assert!(access.allows(Some(10), 1) && access.allows(Some(10), 2));
        assert!(!access.allows(Some(10), 3), "unlisted user");
        assert!(!access.allows(Some(11), 1), "another server");
        assert!(!access.allows(None, 1), "direct message");
    }
}
