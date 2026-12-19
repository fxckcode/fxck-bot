//! Discord channel: slash commands over the gateway (outbound connection only).

use std::collections::HashSet;
use std::env::VarError;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result};
use serenity::all::{
    AutocompleteChoice, Client, CommandInteraction, CommandOptionType, Context,
    CreateAllowedMentions, CreateAutocompleteResponse, CreateCommand, CreateCommandOption,
    CreateInteractionResponse, CreateInteractionResponseMessage, EditInteractionResponse,
    EventHandler, GatewayIntents, GuildId, HttpError, Interaction, Ready, ResolvedValue,
};
use tokio::sync::Mutex;

use crate::open_prs;
use crate::ports::{OpenPrSource, PortError, RepoPrs};
use crate::review::{PrRef, Reviews};

const PRS: &str = "prs";
const REVIEW: &str = "review";
/// Suggestions are asked for on every keystroke, so GitHub is read at most this often.
const SUGGESTIONS_TTL: Duration = Duration::from_secs(60);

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
    reviews: Option<Arc<dyn Reviews>>,
    suggestions: Mutex<Option<(Instant, Vec<RepoPrs>)>>,
}

async fn edit(ctx: &Context, command: &CommandInteraction, text: String) -> serenity::Result<()> {
    let edit = EditInteractionResponse::new()
        .content(text)
        .allowed_mentions(CreateAllowedMentions::new());
    command.edit_response(&ctx.http, edit).await.map(drop)
}

/// The text typed or chosen for a command option.
fn option<'a>(command: &'a CommandInteraction, name: &str) -> &'a str {
    let options = command.data.options();
    let found = options.iter().find(|o| o.name == name).map(|o| &o.value);
    match found {
        Some(ResolvedValue::String(text)) => text,
        _ => "",
    }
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
        match (command.data.name.as_str(), &self.reviews) {
            (PRS, _) => self.list(ctx, command).await,
            (REVIEW, Some(reviews)) => review(ctx, command, reviews.as_ref()).await,
            _ => reply(ctx, command, "Unknown command.").await,
        }
    }

    async fn list(&self, ctx: &Context, command: &CommandInteraction) -> serenity::Result<()> {
        // Discord wants an answer within 3 seconds; GitHub may take longer.
        command.defer_ephemeral(&ctx.http).await?;
        let text = match self.prs.open_prs().await {
            Ok(repos) => open_prs::render(&repos),
            Err(err) => {
                tracing::error!(%err, "listing open pull requests failed");
                "Could not read pull requests from GitHub. Check the bot logs.".into()
            }
        };
        edit(ctx, command, text).await
    }

    async fn suggest(&self, ctx: &Context, command: &CommandInteraction) -> serenity::Result<()> {
        let mut response = CreateAutocompleteResponse::new();
        let guild = command.guild_id.map(|g| g.get());
        if self.access.allows(guild, command.user.id.get())
            && let Some(typed) = command.data.autocomplete()
        {
            match self.recent_prs().await {
                Ok(repos) => {
                    let choices = open_prs::suggest(&repos, typed.value)
                        .into_iter()
                        .map(|(label, value)| AutocompleteChoice::new(label, value));
                    response = response.set_choices(choices.collect());
                }
                Err(err) => tracing::error!(%err, "suggesting pull requests failed"),
            }
        }
        let response = CreateInteractionResponse::Autocomplete(response);
        command.create_response(&ctx.http, response).await
    }

    async fn recent_prs(&self) -> Result<Vec<RepoPrs>, PortError> {
        // Held while reading, so quick keystrokes share one request.
        let mut cached = self.suggestions.lock().await;
        if let Some((read_at, repos)) = &*cached
            && read_at.elapsed() < SUGGESTIONS_TTL
        {
            return Ok(repos.clone());
        }
        let repos = self.prs.open_prs().await?;
        *cached = Some((Instant::now(), repos.clone()));
        Ok(repos)
    }
}

async fn review(
    ctx: &Context,
    command: &CommandInteraction,
    reviews: &dyn Reviews,
) -> serenity::Result<()> {
    let agent = option(command, "agent");
    let Some(pr) = PrRef::parse(option(command, "pr")) else {
        let help = "Pick a suggested pull request, or paste its URL or `owner/repo#number`.";
        return reply(ctx, command, help).await;
    };
    command.defer_ephemeral(&ctx.http).await?;
    let progress = format!(
        "**{agent}** is reviewing {}#{}. This can take a few minutes.",
        pr.repo, pr.number
    );
    edit(ctx, command, progress).await?;
    let text = match reviews.review(agent, &pr).await {
        Ok(done) => done.render(agent, &pr),
        Err(err) => {
            tracing::error!(?err, agent, repo = pr.repo, pr = pr.number, "review failed");
            err.to_string()
        }
    };
    edit(ctx, command, text).await
}

#[serenity::async_trait]
impl EventHandler for Handler {
    async fn ready(&self, ctx: Context, ready: Ready) {
        tracing::info!(bot = %ready.user.name, "connected to Discord");
        let mut commands = vec![
            CreateCommand::new(PRS).description("List open pull requests in your repositories"),
        ];
        if let Some(reviews) = &self.reviews {
            let text = CommandOptionType::String;
            let pr = CreateCommandOption::new(text, "pr", "Pick one, or paste its URL")
                .required(true)
                .set_autocomplete(true);
            let mut agent =
                CreateCommandOption::new(text, "agent", "Who reviews it").required(true);
            for name in reviews.agents() {
                agent = agent.add_string_choice(&name, &name);
            }
            commands.push(
                CreateCommand::new(REVIEW)
                    .description("Review a pull request and comment on GitHub")
                    .add_option(pr)
                    .add_option(agent),
            );
        }
        let guild = GuildId::new(self.access.guild);
        if let Err(err) = guild.set_commands(&ctx.http, commands).await {
            tracing::error!(%err, "registering Discord commands failed; is the bot in the server?");
        }
    }

    async fn interaction_create(&self, ctx: Context, interaction: Interaction) {
        let result = match interaction {
            Interaction::Command(command) => self.run(&ctx, &command).await,
            Interaction::Autocomplete(command) => self.suggest(&ctx, &command).await,
            _ => Ok(()),
        };
        if let Err(err) = result {
            tracing::error!(err = log_text(err), "answering a Discord command failed");
        }
    }
}

/// Runs until `shutdown` completes. Serenity reconnects by itself once connected.
pub async fn run(
    config: Config,
    prs: Arc<dyn OpenPrSource>,
    reviews: Option<Arc<dyn Reviews>>,
    shutdown: impl Future<Output = ()>,
) -> Result<()> {
    // Slash commands need no gateway intents.
    let mut client = Client::builder(&config.token, GatewayIntents::empty())
        .event_handler(Handler {
            access: config.access,
            prs,
            reviews,
            suggestions: Mutex::new(None),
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
