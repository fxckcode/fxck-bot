# gh-bot

GitHub App (Rust) that summarizes and labels pull requests. Phase 1: signed webhook receiver,
delivery dedupe, async worker.

## Run

Set these environment variables, then `cargo run`:

| Variable | Required | Notes |
| --- | --- | --- |
| `GITHUB_WEBHOOK_SECRET` | yes | Same secret configured on the GitHub App |
| `GITHUB_APP_ID` | yes | Numeric App ID |
| `GITHUB_PRIVATE_KEY_PATH` | yes | Path to the App's `.pem` (never commit it; `*.pem` is git-ignored) |
| `GITHUB_BOT_LOGIN` | yes | The app's bot user, e.g. `my-app[bot]`. Only its comments are ever edited |
| `ANTHROPIC_API_KEY` | yes | |
| `ANTHROPIC_MODEL` | no | Default `claude-haiku-5-5` |
| `REDIS_URL` | no | e.g. `redis://127.0.0.1:6379`. Enables the persistent queue and dedupe (see below) |
| `PORT` | no | Default `3000`; webhook endpoint is `POST /webhook` |
| `GITHUB_API_URL` / `ANTHROPIC_API_URL` | no | Override base URLs (tests, GHES) |

## GitHub App settings (Phase 1)

- Webhook URL: `https://<your-tunnel>/webhook` (use a tunnel such as Cloudflare Tunnel or smee.io locally;
  `gh webhook forward` does not support GitHub Apps).
- Repository permissions: Metadata (read), Pull requests (read & write), Issues (read & write). Nothing else.
- Subscribe to events: Pull request.

## Test

```
cargo test
cargo clippy --all-targets
```

## Queue and dedupe storage

- **Without `REDIS_URL`** the queue and the delivery-id store are in memory: a restart loses queued jobs,
  pending retries and the memory of seen deliveries. Fine for development only.
- **With `REDIS_URL`** both live in Redis (requires Redis >= 6.2 for `LMOVE`). Failed jobs are retried
  (3 attempts, backoff 5 s / 30 s), retries survive restarts, and jobs that exhaust their attempts are
  parked in `ghbot:dead` and their delivery id is released so GitHub's "Redeliver" works again.
- Run **one** bot process per Redis prefix: on startup it re-queues every job still marked in flight,
  which is only safe when no other consumer is alive.

Local Redis for development and for the integration tests:

```
docker compose up -d redis
REDIS_URL=redis://127.0.0.1:6390 cargo test redis_adapters -- --ignored
```

## License

[MIT](LICENSE)
