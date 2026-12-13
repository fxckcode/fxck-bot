<p align="center">
  <img src="assets/brand/banner.svg" width="1280" height="344" alt="fxck-bot banner">
</p>

# fxck-bot

`fxck-bot` is a Rust GitHub App that summarizes and labels pull requests. It accepts signed GitHub webhooks, deduplicates deliveries, and processes jobs asynchronously. Redis persists queued work, retries, and delivery deduplication.

## Requirements

- Docker Engine with the Compose plugin
- A GitHub App and an Anthropic API key
- The GitHub App private key file stored on the server

## Configuration

Copy `.env.example` to `.env` and set the required values. Keep `.env` and the private key out of version control.

| Variable | Required | Purpose |
| --- | --- | --- |
| `GITHUB_WEBHOOK_SECRET` | Yes | Secret configured for the GitHub App webhook |
| `GITHUB_APP_ID` | Yes | Numeric GitHub App ID |
| `GITHUB_PRIVATE_KEY_PATH` | Yes | Container path to the mounted App private key |
| `GITHUB_PRIVATE_KEY_HOST_PATH` | Yes for Compose | Host path to the private key; defaults to `./github-app.pem` |
| `GITHUB_BOT_LOGIN` | Yes | App bot login, such as `my-app[bot]` |
| `ANTHROPIC_API_KEY` | Yes | API key used for summaries |
| `ANTHROPIC_MODEL` | No | Model name; defaults to `claude-haiku-5-5` |
| `ANTHROPIC_API_URL` | No | Anthropic API base URL |
| `GITHUB_API_URL` | No | GitHub API base URL |
| `PORT` | No | Host port exposed on loopback; defaults to `3000` |

The bot uses `REDIS_URL=redis://redis:6379` inside Compose. For a local process, set it to your Redis URL, for example `redis://127.0.0.1:6390`.

## GitHub App setup

Grant only these repository permissions:

- Metadata: read
- Pull requests: read and write
- Issues: read and write

Subscribe to the **Pull request** event. Set the webhook URL to `https://bot.example.com/webhook` and use the same webhook secret as `GITHUB_WEBHOOK_SECRET`.

## Run on a server

1. Copy `.env.example` to `.env` and fill in the values.
2. Put the App private key at the path in `GITHUB_PRIVATE_KEY_HOST_PATH`. The container reads it as UID/GID `10001:10001`, so make the host file readable by that identity and by no other users: `sudo chown 10001:10001 /path/to/github-app.pem && sudo chmod 600 /path/to/github-app.pem`. Set the path in `.env` if different. The container must remain non-root.
3. Start the services with `docker compose up -d --build`.
4. Point an HTTPS reverse proxy at `127.0.0.1:3000`. For example, Caddy can use:

   ```caddyfile
   bot.example.com {
       reverse_proxy 127.0.0.1:3000
   }
   ```

The Compose file binds both services to loopback. Redis data is kept in the `redis_data` volume. The bot container runs as a non-root user with a read-only root filesystem. The private key mount is read-only.

Check health with `curl -fsS https://bot.example.com/health`. To inspect exhausted jobs, run `docker compose exec redis redis-cli LRANGE fxckbot:dead 0 -1`. Use `docker compose logs -f bot` to inspect sanitized application logs.

To verify the integration with real GitHub deliveries, open or update a test pull request in a repository installed for the App, then check the webhook delivery page and the bot's PR comment. Do not use a production repository for experiments.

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
