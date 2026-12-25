# Security policy

## Reporting a vulnerability

Do not report security vulnerabilities in public issues. Sign in to GitHub and [report a vulnerability privately](https://github.com/fxckcode/fxck-bot/security/advisories/new), or select **Security → Report a vulnerability** in this repository. Include the affected version or commit, impact, and steps to reproduce when safe to do so.

You should receive an acknowledgement within three business days and an initial assessment within seven business days. Timelines for a fix and disclosure depend on severity and complexity.

## Supported versions

Until the first stable release, only the latest commit on `main` is supported. Security fixes are not backported to older commits or unpublished builds.

## Deployment notes

- Keep `.env` and the GitHub App private key outside source control.
- The container runs as UID/GID `10001:10001`. Make the host private key owned by that identity and readable only by its owner (`sudo chown 10001:10001 /path/to/github-app.pem && sudo chmod 600 /path/to/github-app.pem`); mount it read-only. Never run the bot container as `0:0`.
- Grant the GitHub App only the repository permissions listed in the README.
- Keep the bot and Redis ports bound to loopback behind an HTTPS reverse proxy.
- Rotate exposed credentials promptly and review webhook delivery logs after a suspected compromise.
