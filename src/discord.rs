//! Discord channel: slash commands over the gateway (outbound connection only).

use std::collections::HashSet;
use std::env::VarError;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context as _, Result};
use async_trait::async_trait;
use serenity::all::{
    AutocompleteChoice, ButtonStyle, ChannelId, Client, CommandInteraction, CommandOptionType,
    ComponentInteraction, Context, CreateActionRow, CreateAllowedMentions,
    CreateAutocompleteResponse, CreateButton, CreateCommand, CreateCommandOption, CreateEmbed,
    CreateEmbedFooter, CreateInteractionResponse, CreateInteractionResponseMessage, CreateMessage,
    EditInteractionResponse, EventHandler, GatewayIntents, GuildId, Http, HttpError, Interaction,
    Ready, ResolvedValue, ShardStageUpdateEvent,
};
use serenity::gateway::ConnectionStage;
use tokio::sync::{Mutex, watch};
use tokio::time::{Instant, timeout_at};

use crate::activity::{Activity, Stage, unix_now};
use crate::card::{Button, Card, Tone};
use crate::lang::{Lang, SPANISH_LOCALES};
use crate::open_prs;
use crate::ports::{Channel, OpenPrSource, PortError, RepoPrs};
use crate::releases::Announcer;
use crate::review::{PrRef, Reviews, failed_card, progress_card};
use crate::triage::{Announcer as TriageAnnouncer, Notice, Triage};

const PRS: &str = "prs";
const REVIEW: &str = "review";
const STATUS: &str = "status";
const REFRESH_STATUS: &str = "status:refresh";
/// Suggestions and pages ask for PRs often, so GitHub is read at most this often for them.
const PRS_TTL: Duration = Duration::from_secs(60);
/// Open pull requests the app could read, and how many installations it could not.
/// `None` when the app is not installed anywhere.
type Listing = Option<(Vec<RepoPrs>, usize)>;
/// Discord lets a reply be edited for 15 minutes.
const LIVE_FOR: Duration = Duration::from_secs(14 * 60);

async fn next_status_change(
    changes: &mut watch::Receiver<crate::activity::Snapshot>,
    until: Instant,
) -> bool {
    // A change queued during the edit can be ready even after the deadline.
    matches!(timeout_at(until, changes.changed()).await, Ok(Ok(()))) && Instant::now() < until
}

#[derive(Debug, PartialEq, Eq)]
pub struct Access {
    guild: u64,
    users: HashSet<u64>,
}

impl Access {
    fn approver(
        &self,
        guild: Option<u64>,
        user: u64,
        channel: u64,
        configured: u64,
    ) -> Option<Approver> {
        (channel == configured && self.allows(guild, user)).then_some(Approver(user))
    }
    fn allows(&self, guild: Option<u64>, user: u64) -> bool {
        guild == Some(self.guild) && self.users.contains(&user)
    }
}

pub(crate) struct Approver(u64);

impl Approver {
    pub(crate) fn id(&self) -> u64 {
        self.0
    }
}

#[cfg(test)]
pub(crate) fn test_approver(id: u64) -> Approver {
    Approver(id)
}

pub struct Config {
    token: String,
    access: Access,
    release_channel: Option<u64>,
}

impl Config {
    pub fn announcements(&self, channel: u64) -> Arc<dyn TriageAnnouncer> {
        Arc::new(Announcements {
            http: Http::new(&self.token),
            channel: ChannelId::new(channel),
            guild: self.guild(),
        })
    }
    pub fn guild(&self) -> u64 {
        self.access.guild
    }

    /// Where new releases are announced. `None` when nobody asked for it.
    pub fn release_channel(&self) -> Option<u64> {
        self.release_channel
    }

    /// IDs of the people who can use the commands.
    pub fn users(&self) -> Vec<u64> {
        let mut users: Vec<_> = self.access.users.iter().copied().collect();
        users.sort_unstable();
        users
    }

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
        let release_channel = match get("DISCORD_RELEASE_CHANNEL_ID")?.as_str() {
            "" => None,
            text => Some(id(text).context("DISCORD_RELEASE_CHANNEL_ID must be a channel ID")?),
        };
        Ok(Some(Self {
            token,
            access: Access { guild, users },
            release_channel,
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

struct Announcements {
    http: Http,
    channel: ChannelId,
    guild: u64,
}

#[async_trait::async_trait]
impl TriageAnnouncer for Announcements {
    async fn send(&self, notice: Notice) -> Result<()> {
        let guild = self
            .http
            .get_channel(self.channel)
            .await?
            .guild()
            .map(|c| c.guild_id.get());
        anyhow::ensure!(guild == Some(self.guild), "wrong triage guild");
        self.channel
            .send_message(&self.http, announcement(notice))
            .await?;
        Ok(())
    }
}

fn announcement(notice: Notice) -> CreateMessage {
    let mut message = CreateMessage::new()
        .content(notice.text)
        .allowed_mentions(CreateAllowedMentions::new());
    for (id, caption) in notice.buttons {
        let style = if id.ends_with(":close") {
            ButtonStyle::Danger
        } else {
            ButtonStyle::Secondary
        };
        message = message.button(CreateButton::new(id).label(caption).style(style));
    }
    message
}

pub struct Features {
    pub triage: Option<(u64, Arc<Triage>)>,
    pub prs: Arc<dyn OpenPrSource>,
    /// `None` when no review agents are configured.
    pub reviews: Option<Arc<dyn Reviews>>,
    pub activity: Arc<Activity>,
    /// Turns true while the gateway is connected.
    pub connected: watch::Sender<bool>,
}

struct Handler {
    access: Access,
    features: Features,
    cached_prs: Mutex<Option<(Instant, Listing)>>,
}

/// Enough of an ID to tell people apart, without revealing it.
pub fn mask(id: &str) -> String {
    match (
        id.get(..4),
        id.len().checked_sub(4).and_then(|i| id.get(i..)),
    ) {
        (Some(start), Some(end)) if id.len() > 8 => format!("{start}…{end}"),
        _ => "…".into(),
    }
}

/// Page number in a `prs:<button>:<page>` button ID, and whether to read GitHub again.
fn prs_button(id: &str) -> Option<(usize, bool)> {
    let (button, page) = id.strip_prefix("prs:")?.split_once(':')?;
    Some((page.parse().ok()?, button == "refresh"))
}

fn parts(card: Card) -> (CreateEmbed, Vec<CreateButton>) {
    let mut embed = CreateEmbed::new()
        .color(card.tone.color())
        .title(card.title)
        .description(card.text);
    if !card.footer.is_empty() {
        embed = embed.footer(CreateEmbedFooter::new(card.footer));
    }
    let buttons: Vec<_> = card
        .buttons
        .into_iter()
        .map(|button| match button {
            Button::Link { label, url } => CreateButton::new_link(url).label(label),
            Button::Press { label, id, enabled } => CreateButton::new(id)
                .label(label)
                .style(ButtonStyle::Secondary)
                .disabled(!enabled),
        })
        .collect();
    (embed, buttons)
}

fn message(card: Card) -> EditInteractionResponse {
    let (embed, buttons) = parts(card);
    let rows = if buttons.is_empty() {
        vec![]
    } else {
        vec![CreateActionRow::Buttons(buttons)]
    };
    EditInteractionResponse::new()
        .embed(embed)
        .components(rows)
        .allowed_mentions(CreateAllowedMentions::new())
}

async fn edit(ctx: &Context, command: &CommandInteraction, card: Card) -> serenity::Result<()> {
    let sent = command.edit_response(&ctx.http, message(card)).await;
    sent.map(drop)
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

/// A slash command described in English, and in Spanish for Discord users who use it.
fn command(name: &str, en: &str, es: &str) -> CreateCommand {
    SPANISH_LOCALES
        .iter()
        .fold(CreateCommand::new(name).description(en), |c, locale| {
            c.description_localized(*locale, es)
        })
}

/// A required text option, described like [`command`].
fn text_option(name: &str, en: &str, es: &str) -> CreateCommandOption {
    let option = CreateCommandOption::new(CommandOptionType::String, name, en).required(true);
    SPANISH_LOCALES
        .iter()
        .fold(option, |o, locale| o.description_localized(*locale, es))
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
        let lang = Lang::of(&command.locale);
        if !self.access.allows(command.guild_id.map(|g| g.get()), user) {
            tracing::warn!(user, "discord command refused");
            let text = lang.pick(
                "You are not allowed to use this bot.",
                "No tienes permiso para usar este bot.",
            );
            return reply(ctx, command, text).await;
        }
        match (command.data.name.as_str(), &self.features.reviews) {
            (PRS, _) => {
                // Discord wants an answer within 3 seconds; GitHub may take longer.
                command.defer_ephemeral(&ctx.http).await?;
                edit(ctx, command, self.prs_card(0, true, lang).await).await
            }
            (STATUS, _) => self.follow_status(ctx, command, lang).await,
            (REVIEW, Some(reviews)) => self.review(ctx, command, reviews.as_ref(), lang).await,
            _ => {
                let text = lang.pick("Unknown command.", "Comando desconocido.");
                reply(ctx, command, text).await
            }
        }
    }

    /// A button of one of the bot's own cards.
    async fn press(&self, ctx: &Context, press: &ComponentInteraction) -> serenity::Result<()> {
        if press.data.custom_id.starts_with("triage:") {
            press.defer_ephemeral(&ctx.http).await?;
            let result = if let Some((channel, service)) = &self.features.triage
                && let Some(actor) = self.access.approver(
                    press.guild_id.map(|g| g.get()),
                    press.user.id.get(),
                    press.channel_id.get(),
                    *channel,
                ) {
                service.approve(&press.data.custom_id, actor).await
            } else {
                Ok(false)
            };
            let text = match result {
                Ok(true) => "Applied on GitHub.",
                Ok(false) => "Not allowed, expired or already approved.",
                Err(_) => "Could not confirm the action. Check GitHub and the approval log.",
            };
            return press
                .edit_response(&ctx.http, EditInteractionResponse::new().content(text))
                .await
                .map(drop);
        }
        press.defer(&ctx.http).await?;
        let guild = press.guild_id.map(|g| g.get());
        if !self.access.allows(guild, press.user.id.get()) {
            return Ok(());
        }
        let id = press.data.custom_id.as_str();
        // Whoever presses reads the answer, in their own language.
        let lang = Lang::of(&press.locale);
        let card = match prs_button(id) {
            Some((page, fresh)) => self.prs_card(page, fresh, lang).await,
            None if id == REFRESH_STATUS => self.status_card(lang),
            None => return Ok(()),
        };
        let sent = press.edit_response(&ctx.http, message(card)).await;
        sent.map(drop)
    }

    async fn prs_card(&self, page: usize, fresh: bool, lang: Lang) -> Card {
        let t = |en, es| lang.pick(en, es);
        match self.read_prs(fresh).await {
            Ok(Some((repos, unreadable))) => open_prs::card(
                &repos,
                page,
                &self.features.activity.snapshot(),
                unreadable,
                lang,
            ),
            Ok(None) => {
                let text = t(
                    "The GitHub App is not installed on any account. Install it on a repository first.",
                    "La GitHub App no está instalada en ninguna cuenta. Instálala primero en un repositorio.",
                );
                let retry = format!("prs:refresh:{page}");
                let title = t("Open pull requests", "Pull requests abiertos");
                Card::new(Tone::Notice, title, text).press(
                    t("Try again", "Reintentar"),
                    retry,
                    true,
                )
            }
            Err(err) => {
                tracing::error!(%err, "listing open pull requests failed");
                let text = t(
                    "Could not read them from GitHub. Check the bot logs.",
                    "No se pudieron leer de GitHub. Revisa los logs del bot.",
                );
                let retry = format!("prs:refresh:{page}");
                let title = t("Open pull requests", "Pull requests abiertos");
                Card::new(Tone::Bad, title, text).press(t("Try again", "Reintentar"), retry, true)
            }
        }
    }

    fn status_card(&self, lang: Lang) -> Card {
        let agents = self.features.reviews.as_ref().map(|r| r.agents());
        let card = self
            .features
            .activity
            .card(&agents.unwrap_or_default(), lang);
        card.press(
            lang.pick("Refresh", "Actualizar"),
            REFRESH_STATUS.into(),
            true,
        )
    }

    /// Shows the status and keeps it up to date while Discord allows it.
    async fn follow_status(
        &self,
        ctx: &Context,
        command: &CommandInteraction,
        lang: Lang,
    ) -> serenity::Result<()> {
        let t = |en, es| lang.pick(en, es);
        let until = Instant::now() + LIVE_FOR;
        let mut changes = self.features.activity.watch();
        command.defer_ephemeral(&ctx.http).await?;
        loop {
            changes.mark_unchanged();
            let live = self.status_card(lang).footer(t(
                "Updates by itself for 14 minutes",
                "Se actualiza solo durante 14 minutos",
            ));
            edit(ctx, command, live).await?;
            if !next_status_change(&mut changes, until).await {
                break;
            }
        }
        let over = t("No longer live", "Ya no se actualiza");
        edit(ctx, command, self.status_card(lang).footer(over)).await
    }

    async fn suggest(&self, ctx: &Context, command: &CommandInteraction) -> serenity::Result<()> {
        let mut response = CreateAutocompleteResponse::new();
        let guild = command.guild_id.map(|g| g.get());
        if self.access.allows(guild, command.user.id.get())
            && let Some(typed) = command.data.autocomplete()
        {
            match self.read_prs(false).await {
                Ok(listing) => {
                    let repos = listing.map(|(repos, _)| repos).unwrap_or_default();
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

    async fn read_prs(&self, fresh: bool) -> Result<Listing, PortError> {
        // Held while reading, so quick keystrokes share one request.
        let mut cached = self.cached_prs.lock().await;
        if let Some((read_at, repos)) = &*cached
            && !fresh
            && read_at.elapsed() < PRS_TTL
        {
            return Ok(repos.clone());
        }
        let repos = self.features.prs.readable_prs().await?;
        *cached = Some((Instant::now(), repos.clone()));
        Ok(repos)
    }

    /// Edits one message as the review advances.
    async fn review(
        &self,
        ctx: &Context,
        command: &CommandInteraction,
        reviews: &dyn Reviews,
        lang: Lang,
    ) -> serenity::Result<()> {
        let agent = option(command, "agent");
        let Some(pr) = PrRef::parse(option(command, "pr")) else {
            let help = lang.pick(
                "Pick a suggested pull request, or paste its URL or `owner/repo#number`.",
                "Elige un pull request sugerido, o pega su URL o `owner/repo#número`.",
            );
            return reply(ctx, command, help).await;
        };
        if self
            .features
            .triage
            .as_ref()
            .is_some_and(|(_, t)| t.manages(&pr.repo))
        {
            return reply(
                ctx,
                command,
                lang.pick(
                    "Reviews are disabled for this repository.",
                    "Las revisiones están desactivadas para este repositorio.",
                ),
            )
            .await;
        }
        command.defer_ephemeral(&ctx.http).await?;
        let started = unix_now();
        let by = mask(&command.user.id.to_string());
        let (stages, mut stage) = watch::channel(Stage::Reading);
        let work = reviews.review(agent, &pr, &by, &stages);
        tokio::pin!(work);
        let result = loop {
            let card = progress_card(agent, &pr, *stage.borrow_and_update(), started, lang);
            // The review goes on even if its message was dismissed.
            if let Err(err) = edit(ctx, command, card).await {
                tracing::warn!(err = log_text(err), "showing review progress failed");
            }
            tokio::select! {
                result = &mut work => break result,
                Ok(()) = stage.changed() => {}
            }
        };
        let card = match result {
            Ok(done) => {
                // The next list shows this review.
                *self.cached_prs.lock().await = None;
                done.card(agent, &pr, unix_now() - started, lang)
            }
            Err(err) => {
                tracing::error!(?err, agent, repo = pr.repo, pr = pr.number, "review failed");
                failed_card(&pr, &err, lang)
            }
        };
        edit(ctx, command, card).await
    }
}

#[serenity::async_trait]
impl EventHandler for Handler {
    async fn ready(&self, ctx: Context, ready: Ready) {
        tracing::info!(bot = %ready.user.name, "connected to Discord");
        self.features.connected.send_replace(true);
        let mut commands = vec![
            command(
                PRS,
                "List open pull requests and their review status",
                "Lista los pull requests abiertos y su estado de review",
            ),
            command(
                STATUS,
                "Show what the bot is doing, live",
                "Muestra qué está haciendo el bot, en vivo",
            ),
        ];
        if let Some(reviews) = &self.features.reviews {
            let pr = text_option(
                "pr",
                "Pick one, or paste its URL",
                "Elige uno, o pega su URL",
            )
            .set_autocomplete(true);
            let mut agent = text_option("agent", "Who reviews it", "Quién lo revisa");
            for name in reviews.agents() {
                agent = agent.add_string_choice(&name, &name);
            }
            commands.push(
                command(
                    REVIEW,
                    "Review a pull request and comment on GitHub",
                    "Revisa un pull request y comenta en GitHub",
                )
                .add_option(pr)
                .add_option(agent),
            );
        }
        let guild = GuildId::new(self.access.guild);
        if let Err(err) = guild.set_commands(&ctx.http, commands).await {
            tracing::error!(%err, "registering Discord commands failed; is the bot in the server?");
        }
    }

    async fn shard_stage_update(&self, _: Context, event: ShardStageUpdateEvent) {
        self.features
            .connected
            .send_replace(event.new == ConnectionStage::Connected);
    }

    async fn interaction_create(&self, ctx: Context, interaction: Interaction) {
        let result = match interaction {
            Interaction::Command(command) => self.run(&ctx, &command).await,
            Interaction::Autocomplete(command) => self.suggest(&ctx, &command).await,
            Interaction::Component(press) => self.press(&ctx, &press).await,
            _ => Ok(()),
        };
        if let Err(err) = result {
            tracing::error!(err = log_text(err), "answering a Discord command failed");
        }
    }
}

/// The channel new releases are announced in.
struct ReleaseChannel {
    http: Arc<Http>,
    id: ChannelId,
}

#[async_trait]
impl Channel for ReleaseChannel {
    async fn post(&self, card: Card) -> Result<(), PortError> {
        let (embed, buttons) = parts(card);
        let mut notice = CreateMessage::new().embed(embed);
        if !buttons.is_empty() {
            notice = notice.components(vec![CreateActionRow::Buttons(buttons)]);
        }
        let sent = self.id.send_message(&self.http, notice).await;
        sent.map(drop).map_err(|err| PortError(log_text(err)))
    }
}

/// Runs until `shutdown` completes. Serenity reconnects by itself once connected.
pub async fn run(
    config: Config,
    features: Features,
    shutdown: impl Future<Output = ()>,
    announcer: Announcer,
) -> Result<()> {
    // Slash commands need no gateway intents.
    let mut client = Client::builder(&config.token, GatewayIntents::empty())
        .event_handler(Handler {
            access: config.access,
            features,
            cached_prs: Mutex::new(None),
        })
        .await
        .context("creating the Discord client")?;
    let shards = client.shard_manager.clone();
    let releases = config.release_channel.map(|id| ReleaseChannel {
        http: client.http.clone(),
        id: ChannelId::new(id),
    });
    let announce = async {
        match &releases {
            Some(channel) => announcer.watch(channel).await,
            None => std::future::pending().await,
        }
    };
    tokio::select! {
        () = announce => Ok(()),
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

    #[test]
    fn triage_checks_current_access_and_suppresses_mentions() {
        let mut access = Access {
            guild: 1,
            users: [2].into(),
        };
        assert!(access.approver(None, 2, 3, 3).is_none());
        assert!(access.approver(Some(4), 2, 3, 3).is_none());
        assert!(access.approver(Some(1), 2, 4, 3).is_none());
        assert_eq!(access.approver(Some(1), 2, 3, 3).unwrap().id(), 2);
        access.users.clear();
        assert!(access.approver(Some(1), 2, 3, 3).is_none());
        let message = announcement(Notice {
            text: "@everyone <@2>".into(),
            buttons: vec![("triage:id:close".into(), "Close".into())],
        });
        let data = serde_json::to_value(message).unwrap();
        assert_eq!(data["allowed_mentions"]["parse"], serde_json::json!([]));
        assert_eq!(
            data["components"][0]["components"][0]["custom_id"],
            "triage:id:close"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn status_stops_at_fourteen_minutes_even_with_pending_activity() {
        let activity = Activity::new();
        let mut changes = activity.watch();
        let until = Instant::now() + LIVE_FOR;
        tokio::time::advance(Duration::from_secs(839)).await;
        changes.mark_changed();
        assert!(next_status_change(&mut changes, until).await);
        tokio::time::advance(Duration::from_secs(1)).await;
        changes.mark_changed();
        assert!(!next_status_change(&mut changes, until).await);
        assert!(!next_status_change(&mut changes, until).await);
    }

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

    #[test]
    fn releases_are_announced_only_in_a_chosen_channel() {
        let users = ("DISCORD_ALLOWED_USER_IDS", "1");
        let off = config(&[TOKEN, GUILD, users]).unwrap().unwrap();
        assert_eq!(off.release_channel(), None);
        let channel = ("DISCORD_RELEASE_CHANNEL_ID", "77");
        let on = config(&[TOKEN, GUILD, users, channel]).unwrap().unwrap();
        assert_eq!(on.release_channel(), Some(77));
        let wrong = ("DISCORD_RELEASE_CHANNEL_ID", "#news");
        assert_eq!(
            error(&[TOKEN, GUILD, users, wrong]),
            "DISCORD_RELEASE_CHANNEL_ID must be a channel ID"
        );
    }

    #[tokio::test]
    async fn a_release_notice_is_a_message_in_the_chosen_channel() {
        let (base, log) =
            crate::testutil::mock(|_| (axum::http::StatusCode::FORBIDDEN, String::new())).await;
        let http = serenity::all::HttpBuilder::new("secret-token")
            .proxy(base)
            .ratelimiter_disabled(true)
            .build();
        let channel = ReleaseChannel {
            http: Arc::new(http),
            id: ChannelId::new(77),
        };
        let card = Card::new(Tone::Notice, "fxck-bot 0.2.0 is out", "Read the notes.")
            .link("Release notes", "https://example.com/v0.2.0");
        assert!(channel.post(card).await.is_err(), "a refusal is reported");

        let sent = log.lock().unwrap();
        assert!(sent[0].path_and_query.ends_with("/channels/77/messages"));
        assert!(sent[0].body.contains("fxck-bot 0.2.0 is out"));
        assert!(sent[0].body.contains("https://example.com/v0.2.0"));
    }

    #[test]
    fn people_are_told_apart_without_revealing_their_id() {
        assert_eq!(mask("118400000000000932"), "1184…0932");
        assert_eq!(mask("12345678"), "…");
    }

    #[test]
    fn button_ids_carry_the_page() {
        assert_eq!(prs_button("prs:next:2"), Some((2, false)));
        assert_eq!(prs_button("prs:refresh:0"), Some((0, true)));
        for other in ["prs:next:x", "prs:", "status:refresh", ""] {
            assert_eq!(prs_button(other), None, "{other}");
        }
    }
}
