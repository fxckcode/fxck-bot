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

## Fake ACP agent on Windows

Use standard CPython 3.12 on `PATH` as `python`. The [native Windows job](https://github.com/fxckcode/fxck-bot/actions/runs/51458055800/job/159016029535) passed all four fake-agent tests with 3.12.10. Microsoft Store Python is still unverified ([#22](https://github.com/fxckcode/fxck-bot/issues/22)). Python is for the test fixture, not a requirement of the bot.

Run in PowerShell from the repository root, outside WSL:

```powershell
where.exe python
python --version
cargo test --locked --lib acp_
```

To compare installations, repeat on the same commit with each interpreter first on `PATH`. For the Store run, confirm the installed package with `Get-AppxPackage PythonSoftwareFoundation.Python.*`; a WindowsApps alias alone is not proof. Check the **Fake ACP agent** lines for the interpreter actually launched, its temporary working directory and the path sent in `session/new`. The two paths should match. Report the versions, sanitized paths and test results in #22, not the environment.
