# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the project follows [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added

- `/prs` lists the installations it could read and says how many it could not, instead of failing.
- `/review` lists its findings in the review body when a push makes GitHub reject the line comments.
- ACP agents' plain answers that only mention a quota are no longer reported as an exhausted quota.
- Signed GitHub webhook intake with delivery deduplication.
- Persistent Redis queue with retries and dead-letter handling.
- Pull request summaries and allow-listed labels through Anthropic API or ACP agents.
- Discord `/prs`, `/review`, and `/status` commands.
- Discord replies in English or Spanish, following each user's Discord language. GitHub reviews stay in English.
- Evidence-based review comments with a verification pass before publication.
- Dashboard with health, queue, history, open pull requests, errors, retries and an audit log.
- Tagged releases publish a Docker image on GHCR and binaries for Linux, macOS and Windows with checksums.
- `/ready` readiness check, separate from the `/health` liveness check.
- Optional Discord notice, once per version, when a newer release exists (`DISCORD_RELEASE_CHANNEL_ID`).

### Security

- SQLite updated for CVE-2026-119375 (RUSTSEC-2026-0459). Building now needs Rust 1.89.
- The dashboard listens on localhost, requires a password anywhere else, and never sends secrets to the browser.
- HMAC verification over the original webhook body.
- Non-root, read-only container deployment defaults.
- Explicit handling guidance for untrusted pull request text and diffs.

[Unreleased]: https://github.com/fxckcode/fxck-bot/compare/HEAD...HEAD