# Keep the bot running on a server

This guide is for an always-on install with `/review`. It adds what [Deployment](deployment.md) and the README leave out: restarting by itself, a webhook URL that does not change, agents next to the bot, and backups.

Run **one** bot process per Redis queue. Startup recovery assumes a single consumer, so do not run a second copy for high availability.

Pick one of the two setups:

| Setup | Review backend | When |
| --- | --- | --- |
| [A. Docker Compose](#a-docker-compose-with-the-api-backend) | `REVIEW_BACKEND=api` (Anthropic) | Simplest. The image has no ACP agents. |
| [B. Host service](#b-host-service-with-an-isolated-acp-agent) | `REVIEW_BACKEND=acp` | You review with Claude Code, Codex, OpenCode or Antigravity signed in on the server. |

## A. Docker Compose with the API backend

`docker-compose.yml` already sets `restart: unless-stopped` on Redis and the bot, so both come back after a crash or a reboot as long as Docker itself starts on boot:

```sh
sudo systemctl enable --now docker
docker compose up -d
```

`/review` from Discord needs `REVIEW_AGENTS`, whose commands run inside the container. The stock image does not include them, so with this setup use the automatic summaries only, or build your own image with the agent and its login (setup B is usually simpler).

## B. Host service with an isolated ACP agent

The bot runs as a service on the host, Redis stays in Docker, and the agent runs as a second user that cannot read the bot's secrets.

1. Build the binary and create the two users:

   ```sh
   cargo build --release --locked
   sudo install -m 755 target/release/fxck-bot /usr/local/bin/fxck-bot
   sudo useradd --system --home /var/lib/fxck-bot --create-home fxck-bot
   sudo useradd --system --home /var/lib/fxck-agent --create-home fxck-agent
   ```

2. Start only Redis from Compose. It listens on `127.0.0.1:6390` without a password, so on this setup any local user, the agent included, could read the queued webhooks. Give it a password with a `docker-compose.override.yml` next to `docker-compose.yml`:

   ```yaml
   services:
     redis:
       command: ["sh", "-c", "umask 077 && printf 'appendonly yes\\nrequirepass %s\\n' \"$$REDIS_PASSWORD\" > /tmp/redis.conf && exec redis-server /tmp/redis.conf"]
       environment:
         REDIS_PASSWORD: ${REDIS_PASSWORD:?set REDIS_PASSWORD}
       healthcheck:
         test: ["CMD-SHELL", "REDISCLI_AUTH=\"$$REDIS_PASSWORD\" redis-cli ping"]
   ```

   ```sh
   touch .env && chmod 600 .env
   echo "REDIS_PASSWORD=$(openssl rand -hex 32)" >> .env
   docker compose up -d redis
   ```

   Compose reads `.env` next to `docker-compose.yml` for the password. Redis reads it from a file inside its container, so it does not show up in the process list.

3. Install the agent and sign in **as `fxck-agent`** (for example `sudo -iu fxck-agent claude` and log in). See [Use a local agent over ACP](../README.md#use-a-local-agent-over-acp) for the commands each preset expects.

4. Let the bot start the agent as `fxck-agent` and nothing else. `/etc/sudoers.d/fxck-agent`:

   ```text
   fxck-bot ALL=(fxck-agent) NOPASSWD: /usr/local/bin/claude-agent-acp
   ```

   and a wrapper `/usr/local/bin/fxck-agent-acp` (mode `755`):

   ```sh
   #!/bin/sh
   cd /var/lib/fxck-agent || exit 1
   exec sudo -n -u fxck-agent -- /usr/local/bin/claude-agent-acp "$@"
   ```

   Then set `ACP_COMMAND=/usr/local/bin/fxck-agent-acp` (and use the same wrapper in `REVIEW_AGENTS`). Adjust the agent path to the one `which` shows for `fxck-agent`.

5. Put the configuration in `/etc/fxck-bot/env` (owner `fxck-bot`, mode `600`) in `NAME=value` form, like `.env`, with `REDIS_URL=redis://:<REDIS_PASSWORD>@127.0.0.1:6390` and `GITHUB_PRIVATE_KEY_PATH=/etc/fxck-bot/github-app.pem` (owner `fxck-bot`, mode `600`). The binary does not read `.env` by itself; systemd loads the file.

6. `/etc/systemd/system/fxck-bot.service`:

   ```ini
   [Unit]
   Description=fxck-bot
   After=network-online.target docker.service
   Wants=network-online.target

   [Service]
   User=fxck-bot
   WorkingDirectory=/var/lib/fxck-bot
   EnvironmentFile=/etc/fxck-bot/env
   ExecStart=/usr/local/bin/fxck-bot
   Restart=always
   RestartSec=5

   [Install]
   WantedBy=multi-user.target
   ```

   ```sh
   sudo systemctl daemon-reload
   sudo systemctl enable --now fxck-bot
   journalctl -u fxck-bot -f
   ```

   Check that it restarts by itself: `sudo systemctl kill fxck-bot`, wait five seconds and run `curl -fsS http://127.0.0.1:3000/health`.

### Windows

Windows ACP support is not verified yet: the fake-agent tests fail on native Windows ([#22](https://github.com/fxckcode/fxck-bot/issues/22)). If you try it, run Redis in Docker Desktop, set the variables for the service account, and register `fxck-bot.exe` as a service with a tool such as [NSSM](https://nssm.cc/) or Task Scheduler ("At startup", "Restart on failure"). Report what works in #22.

## A webhook URL that does not change

GitHub sends every event to the URL saved in the GitHub App. Quick tunnels and Smee change or lose it when they restart, and events are dropped until you update the app. Use one of:

- A domain pointing to the server and an HTTPS reverse proxy that only exposes `/webhook` (see [Option A](../README.md#option-a-direct-https-reverse-proxy-shared-pilot)).
- A named tunnel with a fixed hostname, such as a Cloudflare named tunnel, started as its own service.

After changing the URL, redeliver a recent event from the app's **Advanced** page to confirm it.

## What `/health` tells you

`/health` answers `200` while the process serves HTTP. It does not check Redis, Discord, GitHub or the agents, so a restart policy based on it only covers a stuck or crashed process.

- **Redis down:** webhooks get `503`; run `docker compose exec redis redis-cli PING` and check the bot's `REDIS_URL`.
- **Discord down or misconfigured:** webhooks and summaries keep working, only the slash commands stop. Look for `Discord stopped` in `journalctl -u fxck-bot` or `docker compose logs bot`, then restart the bot to reconnect.

## Backups and restore

Back up these together, and keep them private:

- The Redis data (`redis_data` volume). See [Redis backup and retention](deployment.md#redis-backup-and-retention).
- The configuration (`.env` or `/etc/fxck-bot/env`) and the GitHub App private key.
- The dashboard database (`bot_data` volume, or `DASHBOARD_DB_PATH`).

To restore, stop the bot, restore the files and the Redis volume, start Redis, then the bot, and check `/health` and a redelivered webhook. Practice it once outside production.

## Credentials

Rotate them as described in [Credential rotation](deployment.md#credential-rotation), then restart the service (`sudo systemctl restart fxck-bot` or `docker compose up -d`). Agent logins live in the `fxck-agent` home; sign in again there.
