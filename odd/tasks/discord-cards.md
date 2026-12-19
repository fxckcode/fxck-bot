# Cards, pages and live status in Discord
Objective: make it easy to see which PRs are open, which are being reviewed and what the bot is doing.
Branch: feat/discord-cards (on top of feat/review-evidence) | Delivery: stacked PRs | Runner: `cargo test`

## Specs
- S1: Answers are embeds with color and buttons instead of plain text ("utilices el tema de embeds en Discord, paginaciones y demás").
- S2: `/prs` has pages and shows for each PR whether it was never reviewed, is being reviewed, was reviewed, or has new commits since ("qué PRs tiene abiertas, cuáles está revisando, cuál es el estatus").
- S3: `/review` edits one message as it advances, and ends with the result ("actualizaciones en vivo y en directo, ediciones").
- S4: `/status` shows running and latest reviews and updates by itself while Discord allows it ("para ver cómo va el estatus del bot").
- S5: The access rules also apply to buttons. Text from GitHub stays inert inside embeds.

## Tasks
- [x] T1 (S1-S5) | inline | commit: the one adding this file

## Log
- L1 (2026-12-19): "También me gustaría que utilices el tema de embeds en Discord, paginaciones y demás, para que sea mucho más sencillo para el usuario ver qué PRs tiene abiertas, cuáles está revisando, cuál es el estatus. En temas de embeds y demás también se puede hacer actualizaciones en vivo y en directo, ediciones, para ver cómo va el estatus del bot y demás."
- L2: Review status comes from GitHub (the bot's latest review and the commit it covers), so it survives restarts. Running and latest reviews in `/status` are in memory and start empty.
- L3: Discord allows edits for 15 minutes after a command, so `/status` is live for 14 and then says so.
- L4: Live check as a user: pages change in about 1.3 s, and `/status` and `/review` followed every step of a codex review (37 s). Using it led to more space between PRs and no repeated total.
- L5: The sandbox server has other bots with `/status`, and theirs can be listed first.
- L6: Not checked live: the end of the 14 minutes, two reviews at once, and more than one repository (unit tests cover pages across repositories).
- L7: Native review (risk, resilience, reliability) approved. Its one note doubted that GitHub's GraphQL accepts the `[bot]` login when filtering reviews. Checked live: the API only returns the reviews with that suffix, and `/prs` showed reviewed, outdated and not reviewed PRs correctly.
