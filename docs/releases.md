# Releases and updates

Each version tag (`v0.1.0`, `v0.2.0`, …) publishes:

- A Docker image: `ghcr.io/fxckcode/fxck-bot:<version>` and `:latest`.
- Binaries named `fxck-bot-<target>` for Linux (`x86_64-unknown-linux-gnu`), macOS (`aarch64-apple-darwin`, `x86_64-apple-darwin`) and Windows (`x86_64-pc-windows-msvc`, with `.exe`), each with a `.sha256` file.
- `SHA256SUMS` with the checksums of every binary.
- Release notes taken from that version's section in [CHANGELOG.md](../CHANGELOG.md).

The bot never updates itself. With `DASHBOARD_UPDATE_CHECK=true` the dashboard says when a newer release exists.

To be told in Discord, set `DISCORD_RELEASE_CHANNEL_ID` to a channel of your server and let the bot **View Channel**, **Send Messages** and **Embed Links** there. It checks when it starts and twice a day, and posts each new version once, with a link to its release notes. It remembers the last one in the file `announced-release`, next to the dashboard database.

## Install from the image

Choose an actual tag from [Releases](https://github.com/fxckcode/fxck-bot/releases). If there are none, the published install is not available yet. For Linux x86-64 with Docker Compose v2, download the two files from that tag, not the source tree:

```sh
mkdir fxck-bot && cd fxck-bot
version=0.1.0  # example; replace with the published version without v
base="https://raw.githubusercontent.com/fxckcode/fxck-bot/v$version"
curl -fsSLO "$base/docker-compose.yml"
curl -fsSLO "$base/.env.example"
cp .env.example .env
printf '\nFXCK_BOT_VERSION=%s\n' "$version" >> .env
chmod 600 .env
```

Fill in the required values in `.env` and place the GitHub App key at `./github-app.pem`. Grant the container UID 10001 read access to the key, not all users. Use the API backend; for ACP or restarts see [Keep the bot running](running-as-a-service.md).

```sh
docker compose pull
docker compose up -d --no-build --pull never --wait
curl -fsS http://127.0.0.1:3000/ready
```

## Update

Read the release notes for migrations and [back up configuration and data](running-as-a-service.md) first. Record the current version and replace the single `FXCK_BOT_VERSION` line in `.env` with the new version (without `v`). In the same directory and Compose project:

```sh
docker compose pull bot
docker compose up -d --no-build --pull never --wait
curl -fsS http://127.0.0.1:3000/ready
```

Configuration stays in `.env` and the key file. Redis data stays in the `redis_data` volume and the dashboard history in `bot_data`: `docker compose up -d` replaces the container, not the volumes. Never run `docker compose down -v`, which deletes them.

## Roll back

If the data format is compatible, change `FXCK_BOT_VERSION` back to the recorded value in `.env`. Reuse the local image (run `docker compose pull bot` first if it was removed):

```sh
docker compose up -d --no-build --pull never --wait
curl -fsS http://127.0.0.1:3000/ready
```

Releases before `v1.0.0` can change the queue or history format. The release notes say when a version cannot be rolled back.

## Binaries

Download the binary and its matching `.sha256` from the same [release](https://github.com/fxckcode/fxck-bot/releases) into an empty directory. Check before running:

```sh
sha256sum --check fxck-bot-*.sha256     # Linux
shasum -a 256 --check fxck-bot-*.sha256 # macOS
```

```powershell
$file = 'fxck-bot-x86_64-pc-windows-msvc.exe'
if ((Get-FileHash $file -Algorithm SHA256).Hash -ne ((Get-Content "$file.sha256") -split '\s+')[0]) { throw 'Checksum mismatch' }
```

On your own computer, run it and follow the setup link it prints (see [Install on your computer](../README.md#install-on-your-computer)). On a server it takes the same settings as the image; see [Deployment](deployment.md). To update, stop the bot, back up its settings directory, keep the old executable and start the verified replacement as the same user. To roll back, stop it and run the previous executable, restoring the backup if formats changed.

## Smoke tests

On a disposable Linux host with ports 3000, 3001 and 6390 free, pull both versioned bot images and run `bash tests/release_image.sh NEW OLD` from a checkout (versions without `v`). This starts OLD → NEW → OLD without building, recreating Redis and checking readiness, configuration and a persistent Redis value each time. Omit OLD for the first release. Only the temporary project's volumes are removed.

The checks that need real GitHub, Discord and agents are in [Release validation](validation.md).

## Cutting a release (maintainers)

1. Move the `[Unreleased]` entries of `CHANGELOG.md` under `## [X.Y.Z] - YYYY-MM-DD`.
2. Set `version = "X.Y.Z"` in `Cargo.toml` and run `cargo check` to update `Cargo.lock`.
3. Merge, then tag the merge commit: `git tag vX.Y.Z && git push origin vX.Y.Z`.

The [release workflow](../.github/workflows/release.yml) refuses a tag that does not match `Cargo.toml` or has no changelog section. It checks all four setup forms and the Compose image, verifies the draft downloads, then publishes and repeats the download checks anonymously. On first publication, confirm the GHCR package is public. A failed public check does not undo publication; do not advertise downloads until it passes.
