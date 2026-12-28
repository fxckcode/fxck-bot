# Keep the bot running on a server

This guide is for an always-on install with `/review`. It adds what [Deployment](deployment.md) and the README leave out: restarting by itself, a webhook URL that does not change, agents next to the bot, and backups.

Run **one** bot process per Redis queue. Startup recovery assumes a single consumer, so do not run a second copy for high availability.

Pick one of the two setups:

| Setup | Review backend | When |
| --- | --- | --- |
| [A. Docker Compose](#a-docker-compose-with-the-api-backend) | `REVIEW_BACKEND=api` (Anthropic) | Simplest. The image has no ACP agents. |
| [B. Host service](#b-host-service-with-an-isolated-acp-agent) | `REVIEW_BACKEND=acp` | You review with Claude Code, Codex, OpenCode or Antigravity signed in on the server. |

## A. Docker Compose with the API backend

Follow [Install from the image](releases.md#install-from-the-image) with an available version pinned in `.env`. Set `REVIEW_BACKEND=api`, `ANTHROPIC_API_KEY` and the [GitHub App settings](../README.md#configuration). On Linux with rootful Docker and no user remapping, give the mounted key to the container UID before starting:

```sh
chmod 600 .env github-app.pem
sudo chown 10001:10001 github-app.pem
```

`docker-compose.yml` already sets `restart: unless-stopped` on Redis and the bot, so both come back after a crash or a reboot as long as Docker itself starts on boot:

```sh
sudo systemctl enable --now docker
docker compose pull
docker compose up -d --no-build --wait
curl -fsS http://127.0.0.1:3000/ready
```

Until the first release is published, clone the repository and run `docker compose up -d --build --wait` instead of the `pull` and `--no-build` commands.

`/review` from Discord needs `REVIEW_AGENTS`, whose commands run inside the container. The stock image does not include them, so with this setup use the automatic summaries only, or build your own image with the agent and its login (setup B is usually simpler).

## B. Host service with an isolated ACP agent

The bot runs as a service on the host, Redis stays in Docker, and the agent runs as a second user that cannot read the bot's secrets.

1. [Verify the Linux release binary](releases.md#binaries) and install it as `/usr/local/bin/fxck-bot` (mode `755`), or build from a checkout with the first two commands below. Create both users. Firewall port 3000: webhook mode listens on all interfaces, so allow only the reverse proxy.

   ```sh
   cargo build --release --locked
   sudo install -m 755 target/release/fxck-bot /usr/local/bin/fxck-bot
   sudo useradd --system --home /var/lib/fxck-bot --create-home fxck-bot
   sudo useradd --system --home /var/lib/fxck-agent --create-home fxck-agent
   sudo chmod 700 /var/lib/fxck-bot /var/lib/fxck-agent
   ```

2. Start only Redis from Compose. It listens on `127.0.0.1:6390` without a password, so on this setup any local user, the agent included, could read the queued webhooks. Give it a password with a `docker-compose.override.yml` next to `docker-compose.yml`:

   ```yaml
   services:
     redis:
       command: ["sh", "-c", "umask 077 && printf 'appendonly yes\\nrequirepass %s\\n' \"$$REDIS_PASSWORD\" > /tmp/redis.conf && exec redis-server /tmp/redis.conf"]
       environment:
         REDIS_PASSWORD: ${REDIS_PASSWORD:?set REDIS_PASSWORD}
       healthcheck:
         test: ["CMD-SHELL", "REDISCLI_AUTH=\"$$REDIS_PASSWORD\" redis-cli ping | grep -qx PONG"]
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
   fxck-bot ALL=(fxck-agent) NOPASSWD: /usr/local/bin/claude-agent-acp ""
   ```

   and a wrapper `/usr/local/bin/fxck-agent-acp` (mode `755`):

   ```sh
   #!/bin/sh
   # Grant access only to the fresh ACP workspace, not the bot home.
   setfacl -m u:fxck-agent:rwx . || exit 1
   exec sudo -n -H -u fxck-agent -- /usr/local/bin/claude-agent-acp
   ```

   Install `acl` for `setfacl`. Use a trusted, root-owned adapter and wrapper. Keep the agent out of the Docker group, disable native tools and restrict outbound access to the provider. See [Discord setup](../README.md#connect-discord-optional) for the token, guild and allow-list. Add these lines to the service environment for Claude:

   ```text
   REVIEW_BACKEND=acp
   ACP_COMMAND=/usr/local/bin/fxck-agent-acp
   REVIEW_AGENTS={"claude":["/usr/local/bin/fxck-agent-acp"]}
   ```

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

   In a sandbox, record `systemctl show fxck-bot -p MainPID -p NRestarts`, run `sudo systemctl kill --signal=SIGKILL fxck-bot`, then check again after startup. Expect a new PID, one more restart and `ready` from `curl -fsS http://127.0.0.1:3000/ready`.

### Windows

Windows ACP is still [under verification (#22)](https://github.com/fxckcode/fxck-bot/issues/22). [Fake-agent CI with standard Python](https://github.com/fxckcode/fxck-bot/actions/runs/51458055800/job/159016029535) passed; it does not test Microsoft Store Python, real agent isolation or service startup.

For a sandbox, [verify the Windows binary](releases.md#binaries) (or build from a checkout with `cargo build --release --locked` until the first release is published), configure Redis to start without an interactive login and set the bot environment for a dedicated service account. In Task Scheduler:

1. Create **one** task that runs whether the user is logged on or not. Use **Start a program** with absolute paths to `fxck-bot.exe` and its working directory. Launch the binary directly, not through a command that returns while the bot runs.
2. Under **Settings**, select **Do not start a new instance** and disable the execution time limit. Remove idle and power conditions that would prevent unattended operation. Leave **Restart on failure** off: a forced exit can leave result `0xFFFFFFFF` without triggering a retry.
3. Add two enabled triggers to **that same task**: **At startup**, and **On a schedule → One time** starting one minute from now, with **Repeat task every** set to `1 minute` (type it in) **for a duration of** `Indefinitely`. Do not set an expiration. Save before the first scheduled run. The [repeating trigger](https://learn.microsoft.com/en-us/windows/win32/taskschd/repetitionpattern) launches a replacement after exit regardless of exit code; [IgnoreNew](https://learn.microsoft.com/en-us/windows/win32/taskschd/taskschedulerschema-multipleinstancespolicy-settingstype-element) skips ticks while the task is running.
4. In a sandbox, wait for the scheduled launch, check `/ready` and record the PID. Confirm it stays the only PID across another tick. Run `Stop-Process -Id <bot-pid> -Force` and wait for the next tick plus startup time. Without manually starting the task, verify a new single PID, HTTP 200 from `/ready` and a new launch in task history. Also test a reboot without an interactive login.

This detects exits, not hangs or dependency outages. Disable the task **before** stopping it for maintenance, then enable it after recovery. Never run a second copy outside the task. Do not assume Docker Desktop or an interactive CLI login is available at boot. Do not run an agent with the bot's privileges; use an isolated launcher or stay on the API backend.

## A webhook URL that does not change

GitHub sends every event to the URL saved in the GitHub App. Quick tunnels and Smee change or lose it when they restart, and events are dropped until you update the app. Use one of:

- A domain pointing to the server and an HTTPS reverse proxy that only exposes `/webhook` (see [Option A](../README.md#option-a-direct-https-reverse-proxy-shared-pilot)).
- A named tunnel with a fixed hostname, such as a Cloudflare named tunnel, started as its own service.

After changing the URL, redeliver a recent event from the app's **Advanced** page to confirm it.

## What `/health` tells you

- `/health` returning `200` means HTTP is serving, not that work can finish. Compose marks a failing health check unhealthy; its restart policy reacts to process exits, not that label.
- `/ready` checks Redis within two seconds. On `503`, check Redis logs, `REDIS_URL` and `docker compose exec redis redis-cli PING` (setup B: `docker compose exec redis sh -c 'REDISCLI_AUTH="$REDIS_PASSWORD" redis-cli PING'`). Expect `PONG`. Without `REDIS_URL`, the in-memory queue also returns ready but loses jobs on restart. Confirm the startup log says `using Redis`.
- Neither probe tests GitHub, providers, agents or Discord. If commands stop but webhooks work, check dashboard connection status, token, guild and allow-list. Look for `Discord stopped` in `journalctl -u fxck-bot` or `docker compose logs bot`, correct the configuration and restart to reconnect.

## Backups and restore

Practice with sandbox data first. Pause webhook traffic and drain work before stopping the bot. Treat backups like credentials: they contain keys and raw payloads. Encrypt them off-host and restrict access. Record the exact image versions and keep the originals stopped during recovery.

### Compose drill (Linux, setup A)

Use the stock Compose file, default key path and ports, and a pinned image. Run from the project directory. Replace `fxdrill` with the current project name from `docker compose ls`. In the sandbox, send a signed pull request delivery first and note its delivery ID.

```sh
set -eu
umask 077
project=fxdrill
backup=$(mktemp -d "$HOME/fxck-backup.XXXXXXXX")
docker compose -p "$project" stop bot
docker compose -p "$project" stop redis
sudo tar -cf - docker-compose.yml .env github-app.pem > "$backup/config.tar"
for name in redis_data bot_data; do
  docker volume inspect "${project}_$name" >/dev/null
  docker run --rm -v "${project}_$name:/source:ro" redis:7-alpine \
    tar -C /source -cf - . > "$backup/$name.tar"
done
(cd "$backup" && sha256sum *.tar > SHA256SUMS)
echo "$backup"
```

For a backup only, resume with `docker compose -p "$project" up -d --no-build --wait`. For a restore, leave the original stopped. Use a fresh directory and unused project name, the same images already pulled, and set `backup` to the absolute directory printed above. Restore only trusted archives. Never overlay an existing Redis append-only directory.

```sh
set -eu
(cd "$backup" && sha256sum -c SHA256SUMS)
mkdir -m 700 restored
cd restored
sudo tar -xpf "$backup/config.tar"
project=fxrestore
for name in redis_data bot_data; do
  volume="${project}_$name"
  if docker volume inspect "$volume" >/dev/null 2>&1; then exit 1; fi
done
docker compose -p "$project" create --no-build
for name in redis_data bot_data; do
  docker run --rm -i -v "${project}_$name:/dest" redis:7-alpine \
    tar -C /dest -xpf - < "$backup/$name.tar"
done
docker compose -p "$project" up --no-build -d --wait
curl -fsS http://127.0.0.1:3000/ready
```

Continue with [Verify the restore](#verify-the-restore).

### Host service (setup B)

Stop the service with `sudo systemctl stop fxck-bot` before stopping Redis. Archive only `redis_data` in the volume loop above. Separately back up the Compose files including the override and `.env`, `/etc/fxck-bot` (environment and PEM), the service unit, wrapper, sudoers rule and dashboard SQLite directory (including sidecars). Restore owners and modes on a clean host with the same users. Restore the Redis archive into a new volume as above, using `create --no-build redis` and `up -d --wait redis` **only**. Sign the agent in again, reload systemd, start the service and repeat the readiness and delivery checks.

### Verify the restore

Check the dashboard history. In the restored Compose directory, set `project` to the restored project name and `delivery_id` to the recent delivery ID. Run only the command for your setup:

```sh
# A: stock Compose
docker compose -p "$project" exec -T redis redis-cli EXISTS "fxckbot:delivery:$delivery_id"

# B: authenticated Redis (the password stays inside the container)
docker compose -p "$project" exec -T redis sh -c 'REDISCLI_AUTH="$REDIS_PASSWORD" redis-cli EXISTS "fxckbot:delivery:$1"' sh "$delivery_id"
```

Expect `1` before expiry. Redeliver it and check for `duplicate delivery ignored`, not just HTTP 202. Send a fresh sandbox event to check processing before resuming traffic. Keep using the restored project name for subsequent Compose commands.

## Credentials

Revoke compromised credentials immediately. For planned rotations:

1. Generate a replacement GitHub App key or Anthropic key. Replace the PEM (preserve ownership and mode) or update the protected environment. Coordinate webhook secret changes with the App during a traffic pause; reset the Discord token in the developer portal and update the service copy together. For Redis in setup B change both the Compose password and the bot URL, then recreate Redis while the bot is stopped.
2. Run `sudo systemctl restart fxck-bot` or `docker compose up -d --force-recreate --no-deps bot` (a plain Compose restart retains the old environment). Renew ACP logins as `fxck-agent`, not the bot.
3. Verify readiness, a new sandbox summary and, if configured, Discord commands and a sandbox review. Revoke superseded keys, refresh backups and redeliver missed events. Never reactivate revoked secrets from a backup.
