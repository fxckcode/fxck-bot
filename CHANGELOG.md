# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the project follows [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.1.0] - 2026-12-29

### Added

- Signed GitHub webhook intake with delivery deduplication.
- Persistent Redis queue with retries and dead-letter handling.
- Pull request summaries and allow-listed labels through Anthropic API or ACP agents.
- Setup from the browser for a local install, without Docker, Redis, a public address or a `.env` file.
- Polling mode (`GITHUB_EVENTS=poll`) that asks GitHub for new pull requests every minute instead of waiting for webhooks.
- Discord `/prs`, `/review`, and `/status` commands.
- Discord replies in English or Spanish, following each user's Discord language. GitHub reviews stay in English.
- Evidence-based review comments with a verification pass before publication.
- Opt-in triage of issues and pull requests from Discord, rolled out per repository: announcements, then suggestions and a daily summary, then buttons to approve a label, a reply or a close (`TRIAGE_CHANNEL_ID`, `TRIAGE_REPOS`).
- Dashboard with health, queue, history, open pull requests, errors, retries and an audit log.
- `/ready` readiness check, separate from the `/health` liveness check.
- Tagged releases publish a Docker image on GHCR and binaries for Linux, Windows and macOS (Apple silicon and Intel) with checksums.
- Optional Discord notice, once per version, when a newer release exists (`DISCORD_RELEASE_CHANNEL_ID`).
- Release workflow job that announces each published release once in the project's community Discord changelog, off until maintainers configure it.
- Documentation for running the bot as a service, restarting it and restoring a Redis backup.

### Fixed

- `/prs` lists the installations it could read and says how many it could not, instead of failing.
- `/prs` omits the CI label, instead of showing a partial result as passing, when the GitHub App cannot read both checks and commit statuses.
- `/review` lists its findings in the review body when a push makes GitHub reject the line comments.
- Discord marks a review of a truncated diff as partial in `/review` and `/status`.
- `/status` stops updating after 14 minutes even while activity is pending.
- ACP agents' plain answers that only mention a quota are no longer reported as an exhausted quota.
- ACP agents start correctly on Windows, where they previously could disconnect while creating a session.
- The dashboard no longer says the bot is up to date when the version check fails.
- The dashboard no longer links to a nonexistent pull request for malformed deliveries.
- Issue triage matches whole words and checks crash words before documentation words, so a documentation title containing "debugging" or "error codes" is no longer suggested as a bug.

### Security

- Discord connections use the platform's native TLS library (OpenSSL on Linux, SChannel on Windows, Secure Transport on macOS), which removes the vulnerable `rustls` 0.22.4 and `rustls-webpki` 0.102.8 dependencies. The Linux binary needs OpenSSL 3 (`libssl3`) at run time.
- SQLite updated for CVE-2026-119375 (RUSTSEC-2026-0459). Building now needs Rust 1.89.
- The dashboard listens on localhost, requires a password anywhere else, and never sends secrets to the browser.
- HMAC verification over the original webhook body.
- Non-root, read-only container deployment defaults.
- Explicit handling guidance for untrusted pull request text and diffs.

[Unreleased]: https://github.com/fxckcode/fxck-bot/compare/v0.1.0...HEAD
[0.1.0]: https://github.com/fxckcode/fxck-bot/releases/tag/v0.1.0