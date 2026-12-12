# Contributing

Thanks for helping improve `fxck-bot`.

## Before opening a pull request

- Keep changes focused and explain the behavior they change.
- Add or update tests for changed behavior, including failure cases where useful.
- Never commit `.env` files, API keys, webhook secrets, or GitHub App private keys.
- Use a disposable local Redis instance for Redis integration tests.

Run these checks before submitting:

```sh
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test
docker compose up -d redis
REDIS_URL=redis://127.0.0.1:6390 cargo test redis_adapters -- --ignored
docker compose down
docker build .
```

Describe relevant checks and any limitations in the pull request.
