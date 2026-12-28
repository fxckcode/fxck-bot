# Contributing

Thanks for helping improve `fxck-bot`.

## Where to start

- **Found a bug?** Open a [bug report](https://github.com/fxckcode/fxck-bot/issues/new?template=bug.yml) with the version, environment, expected and actual behavior, and sanitized logs.
- **Want a change?** Open a [feature request](https://github.com/fxckcode/fxck-bot/issues/new?template=feature.yml) first, so the scope is agreed before you write code.
- **First contribution?** Pick a [good first issue](https://github.com/fxckcode/fxck-bot/issues?q=is%3Aopen+label%3A%22good+first+issue%22). Each one says how to check it is done.
- **Security problem?** Do not open an issue; follow [SECURITY.md](SECURITY.md).

## Your first pull request

1. Check the issue for an existing pull request or someone already working on it. Agree on how to verify the change before starting.
2. [Fork the repository](https://github.com/fxckcode/fxck-bot/fork), clone your fork and create a branch from the latest `main` with `git switch -c my-change`.
3. Make one focused change. For a bug, write a failing test first. Run the [checks below](#before-opening-a-pull-request). For documentation only, preview the Markdown and check the links and examples you changed.
4. Commit your changes and run `git push -u origin my-change`. On GitHub, select **Compare & pull request** and check that the base is `fxckcode/fxck-bot:main`.
5. Fill in the [pull request template](.github/PULL_REQUEST_TEMPLATE.md). Link the issue, explain the scope and any security or privacy impact, and include the actual results of your checks and anything you couldn't verify.

## Before opening a pull request

- Keep changes focused and explain the behavior they change.
- Add or update tests for changed behavior, including failure cases where useful.
- Never commit `.env` files, API keys, webhook secrets, or GitHub App private keys.
- Use a disposable local Redis instance for Redis integration tests.

For code changes, use the [pinned Rust toolchain](rust-toolchain.toml), Python 3 for the fake ACP agent, and Docker with Compose for Redis and the image build. No model credentials are needed for the tests.

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
docker compose up -d --wait redis
REDIS_URL=redis://127.0.0.1:6390 cargo test --locked redis_adapters -- --ignored
docker compose down
docker build .
```

Describe relevant checks and any limitations in the pull request.
