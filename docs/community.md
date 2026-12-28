# fxck-bot community

The public Discord is not open yet. Until a verified invite is listed here,
use [Support](../SUPPORT.md), [GitHub Releases](https://github.com/fxckcode/fxck-bot/releases)
and the [issue forms](https://github.com/fxckcode/fxck-bot/issues/new/choose).
There is no need to join a development server.

## Where to go

| Channel | Purpose | Who can post |
| --- | --- | --- |
| #rules | Welcome, rules and how to report abuse | Moderators |
| #announcements | Project news | Maintainers |
| #changelog | A link to each published GitHub release | Release bot only after setup |
| #help | Setup questions and troubleshooting | Members |
| #ideas | Suggestions and discussion | Members |

Follow the [Code of Conduct](../CODE_OF_CONDUCT.md). No harassment, spam,
unsolicited DMs or sharing others' private information. Redact logs; never
post credentials, webhook payloads or private code. Use the issue forms for
reproducible bugs and feature requests, and [private disclosure](../SECURITY.md)
for vulnerabilities.

**Abuse:** report the message in Discord and send the message link privately
to a moderator or use the [private reporting route](../CODE_OF_CONDUCT.md#enforcement).
Do not repost the content in public.

## Launch checklist for maintainers

- [ ] Create a **separate server**, not a category on a development server.
  Create the channels above; deny members posting and thread creation in the
  read-only channels. Pin the rules and support routes.
- [ ] Confirm moderators' consent and coverage. List their handles in #rules,
  enable AutoMod spam protection and grant moderators message removal and
  timeout permissions, not Administrator. Review reports privately, remove
  harmful content and escalate repeated abuse to the server owner.
- [ ] Test the announcement flow below in a sandbox first.
- [ ] Use a fresh non-staff account to accept an invite to #rules. Verify the
  server ID differs from the development server, no private channels are
  visible or accessible by direct link, #help works and #changelog is read-only.
- [ ] Only then add the verified public invite here, in the README Community
  section and on the [project site](https://github.com/fxckcode/fxck-bot/issues/17).

## Release announcements

This is independent of any self-hosted installation. Leave the channel variable
unset to disable it. After approval:

1. Use a dedicated Discord bot that can only view #changelog, read its history
   and send messages there. No administrator or privileged intents needed.
   Seed the channel with a permanent welcome message before locking it down:
   Discord also returns an empty history if the bot lacks read access.
2. Set the repository [Actions secret](https://github.com/fxckcode/fxck-bot/settings/secrets/actions)
   `COMMUNITY_BOT_TOKEN`, then [variable](https://github.com/fxckcode/fxck-bot/settings/variables/actions)
   `COMMUNITY_CHANGELOG_CHANNEL_ID` to the target channel ID.
3. With a sandbox channel selected and publication authorized, publish a sandbox
   prerelease. Record the Discord message ID, rerun the Community changelog job
   after several minutes and confirm the same single message remains. Verify
   the next authorized tag build also announces once before signing off.

Manual publications use `release: published`. The [tag workflow](../.github/workflows/release.yml)
calls the [same job](../.github/workflows/community.yml) directly because
`GITHUB_TOKEN` does not trigger a second release workflow. Drafts are ignored.
Jobs serialize by release ID, check the bot's own messages across history and
use Discord's nonce check for short overlapping retries. Keep the same bot,
channel and announcement history: deleting messages or switching destinations
removes that replay protection. If the release ID lookup or Discord request
fails after publication, check permissions or wait for rate limits to clear.
Choose **Re-run failed jobs** in Actions, not **Re-run all jobs**: the lookup
and announcement run separately from asset uploads and publication.

Offline replay test (no credentials or network):

```sh
PYTHONPATH=.github python3 -B -m unittest discover -s tests -p test_community.py -v
```
