# Discord connection and /prs
Objective: first slice of the self-hosted Discord assistant: connect to Discord and list open PRs, without using a model.
Branch: feat/discord-prs | Delivery: ask-on-risk | Runner: `cargo test`

## Specs
- S1: The bot connects to Discord over the gateway (outbound, no public URL) when `DISCORD_TOKEN` is set. Without it, the GitHub webhook bot behaves exactly as before.
- S2: Only users in an explicit allow-list, in one configured server, can use commands. An empty or missing allow-list is a startup error, never "everyone".
- S3: `/prs` lists open PRs ("que pueda mirar que PRs tengo abiertas") with age, author and CI state, for every repository where the GitHub App is installed.
- S4: Replies are visible only to the requester, because they can name private repositories. PR titles are untrusted: they cannot ping, format or inject links.
- S5: Missing CI data shows no CI label, never "passing". Output that does not fit in a Discord message says how many PRs were left out.
- S6: Errors shown in Discord are fixed messages; details go to the log, never tokens.

## Tasks
- [x] T1 (S3,S5) list open PRs through the GitHub App | inline | commit: 0c732f9 (RED 5/5 observed)
- [x] T2 (S1,S2,S4,S5,S6) Discord adapter, access control, rendering, wiring, README | inline | commit: dd1495b (RED 9/9 observed), layout fix in the commit adding this line

## Log
- L1 (2026-12-19): "dale, empieza con la conexión a Discord y /prs"
- L2 (2026-12-19), product vision: "me gusta que sea discord, puede ser, que tenga el tema del review, que pueda mirar que PRs tengo abiertas, review por PR, un buen sistema de contribuciones por ejemplo si tengo un repo Open Source y la comunidad me está subiendo muchos issues o PRs que me ayude a gestionarlo, etc, es la idea, que sea un bot muy completo para todo tipo de casos"
- L3: Later slices, out of scope here: `/review` with a selectable agent, community triage.
- L4: serenity 0.12.5 with minimal features; poise not needed for plain slash commands.
- L5: Live probe with the sandbox installation: one GraphQL `nodes(ids:)` call returns open PRs per repository. `statusCheckRollup` was null because the sandbox has no CI, so whether extra permissions are needed is unverified.
- L6: Evidence: 93 tests pass on Linux, clippy clean, Docker image builds. On native Windows 4 ACP tests that use the Python fake agent fail, as they did before this branch. Real GitHub data rendered correctly for the sandbox. A fake Discord token reaches the gateway, gets close code 4004 and leaves the webhook server running.
- L7: Not verified yet: command registration and replies in a real server (needs the user's Discord app), and reading CI state (needs a repository with CI and the two extra permissions).
- L8: Risk: item 2 (access control: `/prs` exposes private repository names to allow-listed users).
- L9: The slice is above the 400-line heuristic, mostly tests; pull request slicing to be decided before any PR.
- L10 (2026-12-19): Native review of 045ef6d..dd1495b (risk, resilience) approved with no findings.
- L11: Live check in a real server: `/prs` is registered, answers in under 3 s and only the requester sees it; a user outside the allow-list is refused and logged. Using it as a user led to layout changes: no "opened" (mixed languages with Discord's localized age), no repeated "CI unknown", repository link. A title with mentions, markdown and a link rendered as inert text.
- L12: Discord shows backslash escapes literally inside link text and breaks the link, so untrusted titles must stay outside it. Unit tests could not show this.
- L13: Still unverified: reading CI state in a repository with CI.
