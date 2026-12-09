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

Queue and delivery store are in-memory for now: a restart loses queued jobs and forgets seen deliveries
(Redis adapters are the next task).
