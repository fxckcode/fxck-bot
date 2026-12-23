# Local install: configure from the browser

Branch `feat/local-install` from `main`. Commits stay local until the user asks to push.
Runner: `cargo test --locked`. Delivery: `ask-on-risk`.

## Specs

- S1. Settings can come from a file in the user's config folder. Environment variables win.
  Without the file, behavior is the same as before. The file is readable only by its owner.
- S2. On a fresh install with a localhost dashboard, the bot opens a setup page instead of
  exiting. Only someone with the one-time link printed in the console can use it.
- S3. The setup page chooses the API (key) or a known ACP agent. No free command field.
- S4. The setup page connects GitHub with the App manifest flow: ID, key and login are saved
  without copying anything by hand. Secrets are never sent back to the browser.
- S5. A PC install checks GitHub every minute and needs no public address. Pull requests
  already open at the first check are not summarized. Server installs keep webhooks.
- S6. Installable binaries for Windows, macOS and Linux.

## Tasks

- [x] T1 (S1) config file. Inline.
- [x] T2 (S5) polling. Inline.
- [x] T3 (S2, S3, S4) setup page. Inline.
- [x] T4 (S6) release workflow and README. Inline.

## Log

- L1 (2026-12-22): "hazlo, todo lo que falte, estree mas tenga un patrón seguro y que sea fácil
  de montar para un usuario mucho mejor". Plan: `plan-local-install.md` (parent folder).
  Decided earlier: PC installs check GitHub every minute.
- Security review of the merged dashboard (manual, not native): no defects found. Known
  limits: global sign-in lock, 25 MB webhook body read before the signature check.
- Evidence: fmt and clippy clean; 9 new tests pass; end to end against a fake GitHub (setup,
  save, restart, new commit queued). Four ACP tests fail on Windows here and on `main`.
  The setup page reached GitHub's real "Create GitHub App" screen; no App was created.
  The release workflow has not run. Jobs still waiting are lost when a local install stops.
- Native review (risk, reliability): approved after one correction (602b244, dashboard wording
  restored). Non-blocking follow-ups: tests for polling and fresh-install detection, a broken
  settings file now stops env-only installs, setup refuses a Host without a port.
