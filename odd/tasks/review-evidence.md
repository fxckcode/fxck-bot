# Reviews with proof
Objective: stop agents from publishing findings they cannot prove, and share the same review rules with people and their agents.
Branch: feat/review-evidence (on top of feat/discord-review) | Delivery: stacked PRs | Runner: `cargo test`

## Specs
- S1: `AGENTS.md` and a set of skills explain how to argue a review, for Claude Code, Codex and Antigravity ("cuáles son los patrones y cuál es el argumento para poder poner un review en algún cambio").
- S2: The bot reviews with those same files, so there is one set of rules.
- S3: Every finding quotes code from the diff. The bot looks the quote up: without it, the finding is discarded ("la gente puede alucinar y dejar cambios innecesarios cuando no existe SQL injection"). The comment goes on the line where the quoted code is.
- S4: A second pass tries to refute each finding, and refuted ones are not published. If that pass fails, the review says the findings were not double-checked.
- S5: The requester sees how many findings were discarded; the reasons go to the log.

## Tasks
- [x] T1 (S1,S2) AGENTS.md and skills | inline | commit: the one adding this file
- [x] T2 (S3,S4,S5) quote lookup, second check, quota notice | inline | commit: the one adding this file

## Log
- L1 (2026-12-19): "Lo que se puede hacer es que puedes crear un agents.md y una set de skills que le ayuden a la gente, ya sea que haga la ejecución por Claude o lo haga por Codex o lo haga por Antigravity, para que sea mucho más sencillo para la gente entender cuáles son los patrones y cuál es el argumento para poder poner un review en algún cambio, porque la gente puede alucinar y dejar cambios innecesarios cuando no existe SQL injection o otras cosas. La idea es que tenga un argumento de donde mirar ese trabajo."
- L2 (2026-12-19): "haces las funciones con Gently AI de forma automática para ya no estarlo revisando tan constantemente y sigue trabajando" and "tienes toda la autorización para dejar los PRs abiertos ahí y ya luego hago una revisión y voy mezclando uno a uno en orden."
- L3: Replaces S4 of `discord-review.md`: the line now comes from the quoted code, not from the number the model gives.
- L4: Measured on two local diffs. "Broken" has four planted defects. "Correct" only looks suspicious: an f-string in SQL fed from a constant table, a subprocess without a shell, a test password.

  | Agent | Correct: findings before | after | Broken: defects found before | after |
  | --- | --- | --- | --- | --- |
  | claude | 5 (1 run) | 0 (3 runs) | 4 of 4 | 4 of 4 (3 runs) |
  | codex | 1 (1 run) | 0 (3 runs) | 4 of 4 | 4 of 4 (2 runs) |
  | agy | 0 (1 run) | 0 (1 run) | 4 of 4 | 4 of 4 (2 runs) |

  Small samples. A first version of the guide made codex miss the exposed password hash in four runs; the entry "Sensitive data returned without need" fixed it.
- L5: These runs used up the user's agy quota. agy answers with a plain text notice and ends the turn normally, so the bot reported "not understood"; it now reports an exhausted quota.
- L6: Reviews take about twice as many model calls when there are findings.
- L7: Skill locations checked in the official docs: Codex and Antigravity read `.agents/skills`; all three read `AGENTS.md` (Claude Code from 2.1.277, when there is no `CLAUDE.md`).
- L8: Native review (risk, reliability, readability) of the first commit approved with five non-blocking notes. Fixed three: a finding without a quote no longer loses the whole review, quotes with fewer than 8 letters or digits must match whole lines, and the choice of line is simpler. Left: the quota notice also matches other plain text that mentions a quota, which only changes the error message.
