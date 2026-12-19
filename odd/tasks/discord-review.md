# /review from Discord
Objective: review a pull request with a chosen ACP agent from Discord and publish the findings on GitHub.
Branch: feat/discord-review (on top of feat/discord-prs) | Delivery: ask-on-risk | Runner: `cargo test`

## Specs
- S1: `/review` takes a PR and an agent ("elegir Claude, Codex o agy desde Discord y recibir los hallazgos en el PR"). Agents are configured in `REVIEW_AGENTS`; without it the command is not registered.
- S2: The PR option suggests open PRs; a PR URL or `owner/repo#number` also works. Only repositories with the GitHub App installed can be reviewed.
- S3: Findings have a severity and are published as one GitHub review with comments on the diff lines. The bot never approves or requests changes.
- S4: A finding whose location is not in the diff goes in the review body; it is never dropped or moved to another line.
- S5: The requester sees progress, then the finding count, the worst findings and a link. Failures say what to do; details without secrets go to the log.
- S6: PR content is untrusted: model output cannot ping people or load images on GitHub. Agents run without tools, as in the existing ACP adapter.
- S7: The access rules of `/prs` apply, suggestions included. At most two reviews run at once.

## Tasks
- [ ] T1 (S1,S3,S4,S6) agent port, numbered diff, review service, GitHub adapter | inline | commit:
- [ ] T2 (S1,S2,S5,S7) Discord command, wiring, README | inline | commit:

## Log
- L1 (2026-12-19): "si dale", accepting: "¿Sigo con `/review`, para elegir Claude, Codex o agy desde Discord y recibir los hallazgos en el PR?"
- L2: Models miscount diff lines and GitHub rejects a whole review if one comment is outside the diff, so the prompt numbers the lines and every location is checked before publishing.
