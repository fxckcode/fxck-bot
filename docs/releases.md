# Releases and updates

Each version tag (`v0.1.0`, `v0.2.0`, …) publishes:

- A Docker image: `ghcr.io/fxckcode/fxck-bot:<version>` and `:latest`.
- Binaries named `fxck-bot-<target>` for Linux (`x86_64-unknown-linux-gnu`), macOS (`aarch64-apple-darwin`, `x86_64-apple-darwin`) and Windows (`x86_64-pc-windows-msvc`, with `.exe`), each with a `.sha256` file.
- `SHA256SUMS` with the checksums of every binary.
- Release notes taken from that version's section in [CHANGELOG.md](../CHANGELOG.md).

The bot never updates itself. With `DASHBOARD_UPDATE_CHECK=true` the dashboard says when a newer release exists.

To be told in Discord, set `DISCORD_RELEASE_CHANNEL_ID` to a channel of your server and let the bot **View Channel**, **Send Messages** and **Embed Links** there. It checks when it starts and twice a day, and posts each new version once, with a link to its release notes. It remembers the last one in the file `announced-release`, next to the dashboard database.

## Install from the image

You need `docker-compose.yml`, `.env.example` and the GitHub App key, not the source code.

```sh
mkdir fxck-bot && cd fxck-bot
curl -fsSLO https://raw.githubusercontent.com/fxckcode/fxck-bot/main/docker-compose.yml
curl -fsSLO https://raw.githubusercontent.com/fxckcode/fxck-bot/main/.env.example
cp .env.example .env   # fill it in, and place the key at ./github-app.pem
docker compose pull
docker compose up -d
```

To stay on one version, set it in `.env`: `FXCK_BOT_VERSION=0.1.0`. Without it Compose uses `latest`.

## Update

Read the release notes first, then:

```sh
docker compose pull
docker compose up -d
```

Configuration stays in `.env` and the key file. Redis data stays in the `redis_data` volume and the dashboard history in `bot_data`: `docker compose up -d` replaces the container, not the volumes. Never run `docker compose down -v`, which deletes them.

## Roll back

Set the previous version and start it again:

```sh
echo "FXCK_BOT_VERSION=0.1.0" >> .env
docker compose up -d
```

Releases before `v1.0.0` can change the queue or history format. The release notes say when a version cannot be rolled back.

## Binaries

Download the binary for your system and `SHA256SUMS` from the [releases page](https://github.com/fxckcode/fxck-bot/releases), then check it:

```sh
sha256sum --check --ignore-missing SHA256SUMS   # macOS: shasum -a 256 --check --ignore-missing SHA256SUMS
```

On your own computer, run it and follow the setup link it prints (see [Install on your computer](../README.md#install-on-your-computer)). On a server it takes the same settings as the image; see [Deployment](deployment.md). To update, replace the file with the new version and start it again.

## Cutting a release (maintainers)

1. Move the `[Unreleased]` entries of `CHANGELOG.md` under `## [X.Y.Z] - YYYY-MM-DD`.
2. Set `version = "X.Y.Z"` in `Cargo.toml` and run `cargo check` to update `Cargo.lock`.
3. Merge, then tag the merge commit: `git tag vX.Y.Z && git push origin vX.Y.Z`.

The [release workflow](../.github/workflows/release.yml) refuses a tag that does not match `Cargo.toml` or has no changelog section. It creates a draft, uploads the binaries and the image, checks the checksums and only then publishes the release.
