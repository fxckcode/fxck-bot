<p align="center">
  <img src="assets/brand/banner.svg" width="1280" height="344" alt="fxck-bot banner">
</p>

# fxck-bot

`fxck-bot` is a Rust GitHub App that summarizes and labels pull requests. It accepts signed GitHub webhooks, deduplicates deliveries, and processes jobs asynchronously.

## How it works

The bot runs automatically on `pull_request` events with action `opened`, `synchronize` (a push to the PR branch), or `reopened` and a human sender (`sender.type == "User"`). There are no slash commands or comment triggers. Editing only the PR title or body does not trigger a run.

The bot posts or updates a single `## Summary` comment and applies any matching labels from its allow-list: `bug`, `feature`, `docs`, `refactor`, `tests`, `chore`, and `dependencies`. A successful run can apply no labels.

## Privacy and data handling

**The bot sends the PR title, body, and diff to Anthropic's Messages API** (`${ANTHROPIC_API_URL}/v1/messages`). It truncates the diff at a 60,000 UTF-8 byte cutoff, before adding a truncation marker. It does not automatically redact secrets from any of these fields. Review what the team is allowed to share with Anthropic before installing the app.

Redis stores raw webhook payloads in the job queue and retains payloads for dead-lettered jobs in `fxckbot:dead`. Restrict access to Redis and don't share raw queue dumps. Use non-sensitive sandbox repositories for the pilot. If you use Smee in development, its relay also receives the webhook payloads. Smee channels are unauthenticated: use them only with non-sensitive sandbox repositories, and do not share the channel URL.

## Requirements

- Docker Engine with the Compose plugin
- A GitHub account or organization that can register a GitHub App and approve installation on the pilot repositories
- An Anthropic API key
- A public HTTPS endpoint for the shared-pilot reverse proxy (or Node.js with `npx` for development-only Smee testing)

## Register a GitHub App

1. Choose the public webhook URL before registering:
   - **Direct HTTPS reverse proxy (supported for shared pilots):** Use `https://<host>/webhook` with your public hostname.
   - **Smee (development only):** Start a new channel at [Smee.io](https://smee.io/) and use its full HTTPS channel URL as the webhook URL, without appending `/webhook`.
2. In GitHub, open **Settings → Developer settings → GitHub Apps → New GitHub App** (use the organization's settings for an organization-owned app). Enter a unique app name and a homepage URL. See [GitHub's registration guide](https://docs.github.com/en/apps/creating-github-apps/registering-a-github-app/registering-a-github-app) for the full form.
3. Under **Webhook**, leave **Active** checked, enter the URL from step 1, and set a strong random webhook secret. Save that same value as `GITHUB_WEBHOOK_SECRET` on the bot host.
4. Under **Repository permissions**, grant only:
   - **Metadata: Read-only** (automatically granted by GitHub)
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
| `ANTHROPIC_API_KEY` | Yes | API key used for summaries |
| `ANTHROPIC_MODEL` | No | Model name; defaults to `claude-haiku-5-5` |
| `ANTHROPIC_API_URL` | No | Anthropic API base URL; defaults to `https://api.anthropic.com` |
| `GITHUB_API_URL` | No | GitHub API base URL; defaults to `https://api.github.com` |
| `PORT` | No | Bot listener port, or host loopback port with Compose; defaults to `3000` |
| `REDIS_URL` | No | Compose sets `redis://redis:6379`. For a local process, use e.g. `redis://127.0.0.1:6390`. Unset, the bot uses an in-memory queue and dedupe store that are lost on restart. |
| `RUST_LOG` | No | Log filter; defaults to `info` |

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
- **`503 Service Unavailable`:** Check Redis health with `docker compose exec redis redis-cli PING` (expect `PONG`) and verify the bot can connect to Redis using its configured `REDIS_URL`. `GET /health` can still return `200` while Redis is down. Look for `webhook intake failed` in the delivery's bot logs, or `delivery store failed` or `enqueue failed` on older builds. If the ID filter finds nothing, check unfiltered `docker compose logs --since 30m bot` around the delivery timestamp.

After correcting the signature problem or restoring Redis connectivity, open the original delivery in **Advanced → Recent Deliveries** and click **Redeliver**. Check for `202`, then trace downstream processing for a qualifying PR event.

### After `202 Accepted`

`202` from the bot means the signature and required headers passed validation and the delivery was queued or ignored as a duplicate or unsupported event (including `ping`). It does not mean that GitHub or Anthropic API calls or the PR update succeeded. If testing with Smee in development, GitHub shows the relay's response; use the Smee client output to check the status returned by the bot.

1. Use the log result to decide what to do:
   - **`job done`**: check for `Posted` versus `Skipped`. An unsupported PR action or non-user sender is skipped even though the delivery was queued.
   - **`job failed, will retry`**: check `err` and `attempt`. The worker tries up to three times, waiting 5 seconds after the first failure and 30 seconds after the second. Let those retries finish.
   - **`job dead-lettered`**: the attempts ran out. Check the logged error and fix the cause (for example, installation permissions or Anthropic credentials). Exhausted jobs go to Redis list `fxckbot:dead`, which contains raw payloads.
   - **`duplicate delivery ignored`**: no new job was queued. Redis normally keeps `fxckbot:delivery:<id>` for seven days; the worker releases it after dead-lettering so a manual redelivery can run again. If the logs show `could not release dedupe mark` or `retry scheduling failed`, investigate the Redis error before redelivering.
   - **`job dropped: unusable payload`**: the worker did not retry. Check the webhook source and use a fresh qualifying event once the payload issue is resolved.

   If there is no matching line, widen the time window and check unfiltered logs around the delivery time; not all Redis errors carry a delivery ID.
2. After correcting the cause of a dead-lettered job, open the original delivery in **Recent Deliveries** and click **Redeliver**. GitHub reuses the delivery ID, so trace it again and confirm `job done` with `Posted` and the resulting PR comment. Redelivery while the dedupe mark still exists can return another `202` without reprocessing.

## Local development and tests

```sh
docker compose up -d redis
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test
REDIS_URL=redis://127.0.0.1:6390 cargo test redis_adapters -- --ignored
docker compose down
```

The Redis integration tests use a dedicated `fxckbot-test` key prefix. Run them only against a disposable local Redis instance.

## License

[MIT](LICENSE)
