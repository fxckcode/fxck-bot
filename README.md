<p align="center">
  <img src="assets/brand/banner.svg" width="1280" height="344" alt="fxck-bot banner">
</p>

# fxck-bot

[![CI](https://github.com/fxckcode/fxck-bot/actions/workflows/ci.yml/badge.svg)](https://github.com/fxckcode/fxck-bot/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/License-MIT-yellow.svg)](LICENSE)
[![Rust 1.89+](https://img.shields.io/badge/rust-1.89%2B-orange.svg)](https://www.rust-lang.org/)

`fxck-bot` is a self-hosted Rust bot that summarizes and labels GitHub pull requests, and lists and reviews them from Discord. It accepts signed GitHub webhooks, deduplicates deliveries, and processes jobs asynchronously.

> **Project status:** early development. Configuration and behavior may change before `v1.0.0`.

## Install on your computer

No Docker, Redis, public address or `.env` file needed.

1. Check [Releases](https://github.com/fxckcode/fxck-bot/releases) for a [verified download](docs/releases.md#binaries). Until the first release, build with `cargo install --locked --git https://github.com/fxckcode/fxck-bot`.
2. Run it from a terminal. On macOS and Linux, run `chmod +x` on the file first. The downloads are not code-signed, so Windows and macOS may warn before the first run.
3. Open the setup link it prints. Only that link works, and only on this computer.
4. Choose the Anthropic API or a signed-in ACP agent, set a dashboard password, then create the GitHub App with one click and install it on your repositories.

The bot then asks GitHub for new pull requests and commits every minute. Pull requests that are already open the first time are left alone. It works only while the program is running, and jobs still waiting when it stops are lost.

Settings are saved in `%APPDATA%\fxck-bot` (Windows) or `~/.config/fxck-bot` (macOS and Linux), together with the App's private key and the history. Keep that folder private: it holds your secrets. Environment variables override the saved values. Delete `config.json` to set up again.

## Run it on a server

1. Register a GitHub App using the permissions in [Register a GitHub App](#register-a-github-app).
2. For a published version, [download just the Compose and environment files](docs/releases.md#install-from-the-image). Until the first release, use a source checkout. Fill in `.env` and place the app key at `./github-app.pem` (readable by container UID 10001).
3. Run `docker compose pull && docker compose up -d --no-build --pull never --wait` for the image, or `docker compose up -d --build` from source. Check `curl -fsS http://127.0.0.1:3000/ready`.
4. Put an HTTPS reverse proxy in front of `127.0.0.1:3000` and configure the app webhook as `https://<host>/webhook`.
5. Install the app on a sandbox repository and open a test pull request.

For production guidance, see [Deployment](docs/deployment.md). For internals and trust boundaries, see [Architecture](docs/architecture.md).

## How it works

The bot runs automatically on `pull_request` events with action `opened`, `synchronize` (a push to the PR branch), or `reopened` and a human sender (`sender.type == "User"`). There are no comment triggers. `/prs`, `/review`, and `/status` run from [Discord](#connect-discord-optional). Editing only the PR title or body does not trigger a run.

The bot posts or updates a single `## Summary` comment and applies any matching labels from its allow-list: `bug`, `feature`, `docs`, `refactor`, `tests`, `chore`, and `dependencies`. A successful run can apply no labels.

## Privacy and data handling

**The bot sends the PR title, body, and diff to the selected review backend**: Anthropic's Messages API (`${ANTHROPIC_API_URL}/v1/messages`) by default, or a local ACP agent that can send the prompt to its own model provider and store it in local session files. The bot truncates the diff at a 60,000 UTF-8 byte cutoff, before adding a truncation marker. It does not automatically redact secrets from any of these fields. Review what the team is allowed to share with the selected provider before installing the app.

Redis stores raw webhook payloads in the job queue and retains payloads for dead-lettered jobs in `fxckbot:dead`. Restrict access to Redis and don't share raw queue dumps. Use non-sensitive sandbox repositories for the pilot. If you use Smee in development, its relay also receives the webhook payloads. Smee channels are unauthenticated: use them only with non-sensitive sandbox repositories, and do not share the channel URL.

## Requirements

- Docker Engine with the Compose plugin
- A GitHub account or organization that can register a GitHub App and approve installation on the pilot repositories
- An Anthropic API key (default), or a preinstalled and signed-in ACP agent
- A public HTTPS endpoint for the shared-pilot reverse proxy (or Node.js with `npx` for development-only Smee testing)
- To build from source on Linux, the OpenSSL development headers and `pkg-config` (`libssl-dev` and `pkg-config` on Debian/Ubuntu)

## Register a GitHub App

1. Choose the public webhook URL before registering:
   - **Direct HTTPS reverse proxy (supported for shared pilots):** Use `https://<host>/webhook` with your public hostname.
   - **Smee (development only):** Start a new channel at [Smee.io](https://smee.io/) and use its full HTTPS channel URL as the webhook URL, without appending `/webhook`.
2. In GitHub, open **Settings → Developer settings → GitHub Apps → New GitHub App** (use the organization's settings for an organization-owned app). Enter a unique app name and a homepage URL. See [GitHub's registration guide](https://docs.github.com/en/apps/creating-github-apps/registering-a-github-app/registering-a-github-app) for the full form.
3. Under **Webhook**, leave **Active** checked, enter the URL from step 1, and set a strong random webhook secret. Save that same value as `GITHUB_WEBHOOK_SECRET` on the bot host.
4. Under **Repository permissions**, grant only:
   - **Metadata: Read-only** (automatically granted by GitHub)
   - **Contents: Read-only** (required to fetch PR diffs from private repositories)
   - **Pull requests: Read and write**
   - **Issues: Read and write**
5. Under **Subscribe to events**, select **Pull request**. If the pilot repositories are all under the app owner's account, select **Only on this account** for installation scope, then click **Create GitHub App**. Choose **Any account** only if the pilot needs an installation on another account.
6. On the app's settings page, note its numeric **App ID** (not its Client ID) and use its URL slug to form the bot login, `<app-slug>[bot]`. Under **Private keys**, click **Generate a private key** and save the downloaded `.pem` securely on the bot host.

## Configuration

Copy [`.env.example`](.env.example) to `.env` and set the required values. Keep `.env` and the private key out of version control.

| Variable | Required | Purpose |
| --- | --- | --- |
| `GITHUB_WEBHOOK_SECRET` | Yes | Secret configured for the GitHub App webhook |
| `GITHUB_APP_ID` | Yes | Numeric GitHub App ID |
| `GITHUB_PRIVATE_KEY_PATH` | Yes outside Compose | Path the bot reads; Compose sets `/run/secrets/github-app.pem` |
| `GITHUB_PRIVATE_KEY_HOST_PATH` | No (Compose only) | Host path to the private key; defaults to `./github-app.pem` |
| `GITHUB_BOT_LOGIN` | Yes | App bot login, such as `my-app[bot]` |
| `REVIEW_BACKEND` | No | `api` (default) or `acp`; applies to all reviews for this bot process |
| `ANTHROPIC_API_KEY` | In API mode | API key used for summaries |
| `ANTHROPIC_MODEL` | No (API only) | Model name; defaults to `claude-haiku-5-5` |
| `ANTHROPIC_API_URL` | No (API only) | Anthropic API base URL; defaults to `https://api.anthropic.com` |
| `ACP_AGENT` | No (ACP only) | Preset: `claude`, `codex`, `opencode`, or `agy` |
| `ACP_COMMAND` | In ACP mode without a preset | ACP v1 stdio executable or wrapper on `PATH`, or an absolute path. Overrides the preset executable. |
| `ACP_ARGS` | No (ACP only) | JSON array of strings replacing the preset arguments. Defaults to `[]` without a preset. No shell expansion. |
| `GITHUB_EVENTS` | No | `webhook` (default) waits for GitHub. `poll` asks GitHub every minute and listens only on localhost |
| `FXCKBOT_CONFIG` | No | Settings file to read; defaults to `config.json` in the folder above |
| `GITHUB_API_URL` | No | GitHub API base URL; defaults to `https://api.github.com` |
| `PORT` | No | Bot listener port, or host loopback port with Compose; defaults to `3000` |
| `REDIS_URL` | No | Compose sets `redis://redis:6379`. For a local process, use e.g. `redis://127.0.0.1:6390`. Unset, the bot uses an in-memory queue and dedupe store that are lost on restart. |
| `DISCORD_TOKEN` | No | Discord bot token. Unset, Discord is off |
| `DISCORD_GUILD_ID` | With Discord | ID of the only server where commands work |
| `DISCORD_ALLOWED_USER_IDS` | With Discord | Comma-separated IDs of the users who may use commands |
| `DISCORD_RELEASE_CHANNEL_ID` | No | Channel where the bot says once that a newer release exists. It never installs it |
| `REVIEW_AGENTS` | No | JSON object with the agents offered by `/review` in Discord. See [Review from Discord](#review-from-discord) |
| `RUST_LOG` | No | Log filter; defaults to `info` |
| `DASHBOARD_PASSWORD` | With Compose | Password for the [dashboard](#open-the-dashboard), 12 characters or more. Optional only when it listens on localhost |
| `DASHBOARD_ENABLED` | No | `false` turns the dashboard off |
| `DASHBOARD_PORT` | No | Dashboard port, or host loopback port with Compose; defaults to `3001` |
| `DASHBOARD_BIND` | No | IP address the dashboard listens on; defaults to `127.0.0.1`. Compose sets it |
| `DASHBOARD_SESSION_HOURS` | No | How long a sign-in lasts; defaults to `12` |
| `DASHBOARD_HISTORY_DAYS` | No | How long the history is kept; defaults to `30` |
| `DASHBOARD_DB_PATH` | No | SQLite history file; defaults to `fxck-bot.sqlite`. Compose sets `/data/fxck-bot.sqlite` |
| `DASHBOARD_UPDATE_CHECK` | No | `true` asks GitHub twice a day whether there is a new version. It never updates by itself |

### Use a local agent over ACP

Set `REVIEW_BACKEND=acp` and choose one of these `ACP_AGENT` presets. Install the executable in the agent runtime and sign in there as its runtime user before starting the bot.

| `ACP_AGENT` | Default command | Sign in ahead of time |
| --- | --- | --- |
| `claude` | [`claude-agent-acp`](https://github.com/agentclientprotocol/claude-agent-acp) | `claude auth login` |
| `codex` | [`codex-acp`](https://github.com/agentclientprotocol/codex-acp) | `codex login` |
| `opencode` | [`opencode acp`](https://opencode.ai/docs/cli/acp/) | `opencode auth login`; configure your provider and model in OpenCode |
| `agy` | [`agy acp --process-per-session`](https://antigravity.google/docs/cli/acp/) | Start `agy` interactively or use `agy acp --login` for a personal Google Account |

Claude and Codex require their separate ACP adapters; their regular CLIs alone do not serve ACP. `ANTHROPIC_API_KEY` is not needed in ACP mode, and the bot does not fall back to the API.

Use a dedicated, isolated agent runtime: allow access only to its own credentials, config, scratch files, and model provider. Do not give it access to the bot's GitHub App private key, Redis, or other host credentials or checkouts. Disable native tools or configure the agent to ask or deny rather than auto-approve tool actions. Use `ACP_COMMAND` to point to an isolation wrapper if necessary; the preset arguments are still passed unless you replace them with `ACP_ARGS`. The stock Docker image does **not** include the agents or host CLI logins. Run the bot as a service on the host with an isolated ACP wrapper, or use a custom container deployment with the agent and its own login available.

The bot starts a fresh ACP session in an empty directory for every review attempt, supplies no MCP servers, and does not offer filesystem or terminal methods. It denies permission requests with `reject_once` when available, otherwise cancels the request. It asks the Claude adapter to disable tools and sets Codex to read-only with shell and web search disabled. The child gets a limited environment (including `PATH`, `HOME`, and supported CLI home and executable overrides), not the bot's API keys or webhook secret. These precautions do not sandbox an arbitrary adapter or its native tools; only run a trusted adapter in an isolated runtime.

ACP attempts time out after three minutes. If a prompt is in flight, the bot sends `session/cancel`, answers remaining permission requests with `cancelled`, and forcibly stops the agent if the prompt does not finish within 500 ms. The bot reports fixed messages for known errors (including authentication, rate limits, and quota) without logging raw provider error details. ACP uses the same job retry handling as the API.

### Connect Discord (optional)

| Command | What it does |
| --- | --- |
| `/prs` | Lists the open pull requests of every repository where the GitHub App is installed, in pages, with author, age, CI state, and whether the bot reviewed the latest commit |
| `/review` | Reviews one pull request and shows each step as it happens. See [Review from Discord](#review-from-discord) |
| `/status` | Shows running and latest reviews. It updates by itself for 14 minutes |

Only `/review` uses a model. The bot connects out to Discord, so it needs no public URL.

1. In the [Discord Developer Portal](https://discord.com/developers/applications), create an application. Under **Bot**, reset the token and save it as `DISCORD_TOKEN`. Keep it as private as a password. No privileged intents are needed.
2. Under **Installation**, use a guild install with the `bot` and `applications.commands` scopes and no permissions, then open the install link to add the bot to your server. Only [release notices](docs/releases.md) need more: **View Channel**, **Send Messages** and **Embed Links** in their channel.
3. In Discord, turn on **Settings → Advanced → Developer Mode**. Right-click your server and your user to copy their IDs into `DISCORD_GUILD_ID` and `DISCORD_ALLOWED_USER_IDS`.

**Anyone in the allow-list sees every repository of every installation of the app**, including private ones, even without access on GitHub. Replies are visible only to the person who ran the command. Use a GitHub App that is installed only on your own accounts.

CI labels are optional. For a combined result, `/prs` requires both **Checks: Read-only** and **Commit statuses: Read-only** on the GitHub App installation. The one-click setup does not request them. With either permission missing, the bot still lists the pull request but omits the CI label rather than showing a partial result as passing. A missing or unreadable CI result also has no label. Permission changes may take up to 55 minutes to appear while the bot reuses an installation token.

#### Triage issues and pull requests (optional, webhooks only)

Use a private channel whose members may see the configured repositories. Give the bot
View Channel and Send Messages there. In the GitHub App, subscribe to **Issues**
and **Pull request** events and grant read access to both for a read-only pilot.
Keep the normal server settings, including the review backend for other repos.

```dotenv
TRIAGE_CHANNEL_ID=123456789012345678
TRIAGE_REPOS='{"owner/project":"announce","owner/paused":"off"}'
TRIAGE_DB_PATH=/data/triage.sqlite
```

Restart after configuration changes. Use lowercase names. **Unlisted repositories
keep automatic PR comments and labels.** Listed repositories skip automatic and
`/review` writes. Use `off` to silence one, not removal from the map.
Roll out one repository at a time:

1. `announce`: check signed opens and reopens in the channel. Only the repo, kind and
   number are shown, not contributor text or links.
2. `suggest`: adds title-keyword type and priority hints, matching normalized titles
   among tracked open items and description or reproduction reminders. Once a day
   after 09:00 UTC, the bot lists up to ten open items, high priority first.
   It tracks webhook changes, not a backfill; missed close events can leave stale entries.
3. `approve`: only after verifying read-only delivery, grant Issues and Pull requests
   write permissions. New announcements offer separate buttons for the displayed
   label, fixed reply and close. Each click checks the configured guild, channel,
   user allow-list and repository stage. The bot checks the GitHub item is still open.

Keep the SQLite file private and persistent (Compose: `/data/triage.sqlite`; native
default: `triage.sqlite` in the working directory). Run one worker instance.
It stores item identifiers, title hashes, hints and approval records, not raw bodies.
The queue still holds raw deliveries. Inspect `SELECT * FROM approvals;` for the
Discord user ID, action, Unix time and result. Each action is claimed once per
repository and number before contacting GitHub. For pending or uncertain outcomes,
check GitHub manually: the bot won't retry a possibly successful write.

#### Review from Discord

`/review` sends the title, description, and diff of one pull request to the agent you choose, then publishes its findings as a GitHub review with comments on the changed lines. It only comments: it never approves or requests changes. The `pr` option suggests open pull requests and also accepts a URL or `owner/repo#number`.

Set `REVIEW_AGENTS` to a JSON object with a name and an ACP command for each agent:

```sh
REVIEW_AGENTS={"claude":["claude-agent-acp"],"codex":["codex-acp"],"agy":["agy","acp","--process-per-session"]}
```

Install each agent and sign in first, and follow the isolation advice in [Use a local agent over ACP](#use-a-local-agent-over-acp). These agents are independent of `REVIEW_BACKEND`, which is only used for automatic summaries. On Windows, npm installs commands as scripts that cannot be started directly: use `["node", "C:/path/to/the/package/dist/index.js"]`.

Agents must prove what they report:

1. Each finding quotes the code that causes it. The bot looks for that code in the diff, discards the finding if it is not there, and comments on the line where it is.
2. The same agent then tries to refute each finding. Refuted ones are not published.

The rules are in [`.agents/skills`](.agents/skills), and you can use them without the bot. Claude Code, Codex, and Antigravity read [AGENTS.md](AGENTS.md) when they work in this repository. To use the skills in another project, copy the three folders to its `.agents/skills` (Codex and Antigravity) or `.claude/skills` (Claude Code).

At most two reviews run at once, and each step has three minutes. Diffs over 60,000 bytes are cut, and the review says so. Reviews in progress are lost if the bot restarts, and the list of latest reviews in `/status` starts empty.

**Anyone in the allow-list can publish reviews as the bot and spend your agents' quota.** Treat findings as suggestions: agents can be wrong or be misled by the pull request's own text.

## Start the services and connect the webhook

1. Place the app's private key at `./github-app.pem` or set `GITHUB_PRIVATE_KEY_HOST_PATH` to its location. Make it readable by container UID/GID `10001:10001` and not by other users:

   ```sh
   sudo chown 10001:10001 /path/to/github-app.pem
   sudo chmod 600 /path/to/github-app.pem
   ```

2. Start Redis and the bot with `docker compose up -d`. Compose binds both services to loopback, persists Redis data in the `redis_data` volume, and runs the bot as non-root with a read-only root filesystem and private key mount. **Run only one bot process per Redis queue**; startup recovery assumes a single consumer. Even with one process, a delayed retry from an older delivery can run after a newer delivery and overwrite its summary.
3. Use the direct HTTPS reverse proxy for a shared pilot. Use Smee only for development. If you change `PORT`, use the configured host port instead of `3000` in these examples.

### Option A: Direct HTTPS reverse proxy (shared pilot)

Point your public hostname at the server and configure an HTTPS reverse proxy on that host. For example, use [Caddy](https://caddyserver.com/docs/quick-starts/reverse-proxy) with a public DNS name and TLS:

```caddyfile
bot.example.com {
    reverse_proxy 127.0.0.1:3000
}
```

Use `https://bot.example.com/webhook` in the app's webhook settings (replace `bot.example.com` with your hostname). Forward the request body and GitHub headers unchanged so the bot can validate the signature.

### Option B: Smee (development only)

`smee-client` re-serializes the JSON request body before forwarding it. If formatting changes, even just whitespace, the original `X-Hub-Signature-256` HMAC won't match the forwarded bytes and the bot returns `401`. Use the direct HTTPS reverse proxy for the shared pilot; do not disable signature verification.

Run the client on the bot host, replacing `<smee-url>` with the full sandbox channel URL you set as the app's webhook URL:

```sh
npx smee-client -u <smee-url> -t http://127.0.0.1:3000/webhook
```

Keep the client running while testing. GitHub sends to the channel; the client forwards to the bot's local `/webhook`.

## Open the dashboard

The bot serves a private dashboard on its own port. Set `DASHBOARD_PASSWORD` in `.env`, start the bot and open <http://localhost:3001>.

It shows the health of each connection, the queue, every webhook and review step by step, the open pull requests, the errors and the settings. You can retry a job that gave up, and each retry is written to an audit log. Settings are read-only, and secrets only say whether they are set.

The dashboard never leaves your machine unless you publish its port. To open it on a server, use an SSH tunnel: `ssh -L 3001:localhost:3001 you@server`. If a reverse proxy publishes it, use HTTPS and never the public address of `/webhook`.

## Install the app on pilot repositories

1. In the GitHub App settings, select **Install App** and click **Install** next to the pilot account or organization.
2. Choose **Only select repositories**, select the approved sandbox repositories, and finish installation. For an organization, have an owner approve the installation if GitHub requires it.

## First-success checklist

Use the direct HTTPS reverse proxy for this shared-pilot checklist.

- [ ] Run `curl -i http://127.0.0.1:3000/health` and check `https://<host>/health` through the proxy: expect HTTP `200` and body `ok` from both.
- [ ] In the GitHub App settings, open **Advanced → Recent Deliveries** and confirm a `ping` shows `202`. If it arrived before the proxy was ready, open the delivery and click **Redeliver**.
- [ ] As a human user, open a test PR with a small, non-sensitive diff. Confirm `202` for the corresponding `pull_request` delivery in GitHub and look for the bot's `## Summary` comment on the PR.
- [ ] Push a new commit to that PR. Confirm the `synchronize` event updates the same comment rather than creating a second one.

## Trace or redeliver a webhook

In the app settings, open **Advanced → Recent Deliveries** and select the delivery. Note its HTTP status and time, and copy `X-GitHub-Delivery` from the request headers. Replace `<delivery-id>` with that value to find matching bot logs:

```sh
docker compose logs --since 30m bot | grep -F '<delivery-id>'
```

### Before queueing: `401` or `503`

GitHub does not retry these failed deliveries automatically.

- **`401 Unauthorized`:** The bot rejected a missing or invalid signature. Confirm that the running bot's `GITHUB_WEBHOOK_SECRET` matches the GitHub App webhook secret. Check that the reverse proxy forwards the raw request body and `X-Hub-Signature-256` unchanged. If a development relay re-serializes JSON, switch to the direct HTTPS proxy.
- **`503 Service Unavailable`:** Check Redis health with `docker compose exec redis redis-cli PING` (expect `PONG`) and verify the bot can connect to Redis using its configured `REDIS_URL`. `GET /health` can still return `200` while Redis is down; `GET /ready` returns `503` in that case. See [Liveness and readiness](docs/deployment.md#liveness-and-readiness). Look for `webhook intake failed` in the delivery's bot logs, or `delivery store failed` or `enqueue failed` on older builds. If the ID filter finds nothing, check unfiltered `docker compose logs --since 30m bot` around the delivery timestamp.

After correcting the signature problem or restoring Redis connectivity, open the original delivery in **Advanced → Recent Deliveries** and click **Redeliver**. Check for `202`, then trace downstream processing for a qualifying PR event.

### After `202 Accepted`

`202` from the bot means the signature and required headers passed validation and the delivery was queued or ignored as a duplicate or unsupported event (including `ping`). It does not mean that the review backend, GitHub API calls, or the PR update succeeded. If testing with Smee in development, GitHub shows the relay's response; use the Smee client output to check the status returned by the bot.

1. Use the log result to decide what to do:
   - **`job done`**: check for `Posted` versus `Skipped`. An unsupported PR action or non-user sender is skipped even though the delivery was queued.
   - **`job failed, will retry`**: check `err` and `attempt`. The worker tries up to three times, waiting 5 seconds after the first failure and 30 seconds after the second. Let those retries finish.
   - **`job dead-lettered`**: the attempts ran out. Check the logged error and fix the cause (for example, installation permissions, Anthropic credentials, or the ACP agent's login). Exhausted jobs go to Redis list `fxckbot:dead`, which contains raw payloads.
   - **`duplicate delivery ignored`**: no new job was queued. Redis normally keeps `fxckbot:delivery:<id>` for seven days; the worker releases it after dead-lettering so a manual redelivery can run again. If the logs show `could not release dedupe mark` or `retry scheduling failed`, investigate the Redis error before redelivering.
   - **`job dropped: unusable payload`**: the worker did not retry. Check the webhook source and use a fresh qualifying event once the payload issue is resolved.

   If there is no matching line, widen the time window and check unfiltered logs around the delivery time; not all Redis errors carry a delivery ID.
2. After correcting the cause of a dead-lettered job, open the original delivery in **Recent Deliveries** and click **Redeliver**. GitHub reuses the delivery ID, so trace it again and confirm `job done` with `Posted` and the resulting PR comment. Redelivery while the dedupe mark still exists can return another `202` without reprocessing.

## Local development and tests

The ACP tests use a local fake agent and require `python3` on `PATH`. No model credentials are needed.

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
docker compose up -d --wait redis
REDIS_URL=redis://127.0.0.1:6390 cargo test --locked redis_adapters -- --ignored
docker compose down
docker build .
```

The Redis integration tests use a dedicated `fxckbot-test` key prefix. Run them only against a disposable local Redis instance.

## License

[MIT](LICENSE)

## Community

- [Discord community and support](docs/community.md) (invite pending)
- [Report a bug](https://github.com/fxckcode/fxck-bot/issues/new?template=bug.yml) or [request a feature](https://github.com/fxckcode/fxck-bot/issues/new?template=feature.yml)
- [Good first issues](https://github.com/fxckcode/fxck-bot/issues?q=is%3Aopen+label%3A%22good+first+issue%22)
- [Contributing](CONTRIBUTING.md) · [Open your first pull request](CONTRIBUTING.md#your-first-pull-request)
- [Keep the bot running on a server](docs/running-as-a-service.md)
- [Support](SUPPORT.md)
- [Security policy](SECURITY.md)
- [Code of Conduct](CODE_OF_CONDUCT.md)
- [Changelog](CHANGELOG.md)
