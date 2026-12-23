# Contributing

Thanks for helping improve `fxck-bot`.

## Where to start

- **Found a bug?** Open a [bug report](https://github.com/fxckcode/fxck-bot/issues/new?template=bug.yml) with the version, environment, expected and actual behavior, and sanitized logs.
- **Want a change?** Open a [feature request](https://github.com/fxckcode/fxck-bot/issues/new?template=feature.yml) first, so the scope is agreed before you write code.
- **First contribution?** Pick a [good first issue](https://github.com/fxckcode/fxck-bot/issues?q=is%3Aopen+label%3A%22good+first+issue%22). Each one says how to check it is done.
- **Security problem?** Do not open an issue; follow [SECURITY.md](SECURITY.md).

Pull requests use the [template](.github/PULL_REQUEST_TEMPLATE.md): scope, related issue, security and privacy, verification and limitations.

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
