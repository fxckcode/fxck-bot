# Release validation

Manual checks that need a real GitHub App, a Discord server and real agents. Unit tests do not replace them. Use sandbox repositories with non-sensitive content only, and never paste tokens, keys or `.env` contents into a report.

For every run, record the bot version or commit, the operating system, the install type (binary, image or source), and the expected and observed results.

## What to prepare

- A GitHub App installed on **two** sandbox repositories, with the permissions in [Register a GitHub App](../README.md#register-a-github-app).
- A private Discord server with the bot connected as described in [Connect Discord](../README.md#connect-discord-optional).
- One or more ACP agents, signed in, listed in `REVIEW_AGENTS`.

## CI labels in `/prs` (#21)

In one sandbox repository, open four pull requests: one with pending CI, one passing, one failing and one with no CI. To cover both sources, report results with both a check run (a GitHub Actions workflow) and a commit status:

```sh
gh api repos/OWNER/REPO/statuses/SHA -f state=success -f context=sandbox
```

Change **Checks** and **Commit statuses** in the App's repository permissions, approve the change on the installation, then restart the bot so it requests a new token. Run `/prs` for each row. All four pull requests must be listed every time.

| Checks | Commit statuses | Expected label | Observed |
| --- | --- | --- | --- |
| Read-only | Read-only | pending, passing, failing, and none for no CI | |
| Read-only | No access | no CI label on any pull request | |
| No access | Read-only | no CI label on any pull request | |
| No access | No access | no CI label on any pull request | |

A missing permission must never show `CI passing`. If a row behaves differently, update the permissions paragraph in the README.

## Reviews with real agents (#24)

| Scenario | How | Expected | Observed |
| --- | --- | --- | --- |
| Large diff | `/review` a pull request whose diff is over 60,000 bytes | The review and `/status` say `Partial review` | |
| Concurrency | Start two reviews, then a third | The third is refused with `Two reviews are already running` | |
| Stalled agent | Add a `REVIEW_AGENTS` entry that never answers, such as `["node","-e","setInterval(()=>{},1000)"]` | After three minutes the review fails with `ACP review timed out. Nothing was published.`, and a new review can start | |
| `/status` expiry | Run `/status` and wait 15 minutes | The message stops updating after 14 minutes | |
| Several repositories | `/prs` with open pull requests in both repositories | Both repositories are listed | |

The entry that never answers stalls at session start. To stall an agent in the middle of a prompt, use a real agent and record what you did.

### False findings

Prepare two diffs: a correct one that only looks suspicious (for example, SQL built from a constant table, a subprocess started without a shell, a test-only password) and a broken one with a known list of planted defects. Run each diff at least three times with every agent.

| Agent and adapter version | Diff | Runs | Planted defects | Found | Missed | False findings |
| --- | --- | --- | --- | --- | --- | --- |
| | | | | | | |

State for each agent whether it can be advertised as supported.

## Triage from Discord

Triage can write to GitHub, so use a sandbox repository only. Follow [Triage issues and pull requests](../README.md#triage-issues-and-pull-requests-optional-webhooks-only) on a webhook install, restarting the bot after each change of stage.

| Stage | How | Expected | Observed |
| --- | --- | --- | --- |
| `announce` | Open and reopen an issue and a pull request | The channel shows repository, kind and number only; nothing changes on GitHub | |
| `suggest` | Open an issue titled `Crash on startup` | A `bug, high priority` suggestion, without buttons; nothing changes on GitHub | |
| `approve` | Click the label, reply and close buttons, then click one again | Each action happens once on GitHub; a user outside the allow-list is refused | |
| Listed repository | Push to a pull request and run `/review` on it | No automatic comment or labels, and `/review` is refused | |

## Clean-machine install (#27)

Run this after the release is published. The tester is someone outside the project who follows only the README, on a machine without a clone of the repository and without building the bot. Note every step where they had to ask or guess.

- [ ] The published bot starts with the documented prerequisites and `/health` returns HTTP 200.
- [ ] A new sandbox pull request gets one summary, and a push updates the same comment.
- [ ] `/prs`, `/review` and `/status` give the expected GitHub and Discord results.
- [ ] Version and platform are recorded, and missing README steps are fixed.
