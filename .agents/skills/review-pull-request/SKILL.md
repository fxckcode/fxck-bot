---
name: review-pull-request
description: Review a pull request, branch or diff and report only problems that can be proven from the code. Use when asked to review a change, look for bugs or security holes in a diff, or comment on a pull request.
---

# Review a pull request

A false finding costs more than a missed nitpick: someone has to read it, check it and argue against it. Report a problem only when you can prove it.

## The rule

Every finding needs all four parts. If one is missing, do not report it.

1. **Evidence**: the exact code that causes the problem, copied from the change.
2. **Trigger**: a concrete input, state or order of events that a real caller can produce.
3. **Result**: what goes wrong then: wrong output, crash, lost data or unauthorized access.
4. **Fix**: the smallest change that prevents it.

"Could", "might" or "if the directory does not exist" without a reason to expect it is a guess, not a trigger.

## Steps

1. Read the title and description. Write down what the change promises.
2. Read the whole diff before judging any line. Code that looks wrong is often handled a few lines away.
3. Compare each promise with the code: filters, limits, ordering, first and last page, error cases.
4. Follow data that comes from outside until it is used. Check the matching entry in the `prove-a-finding` skill before you name a vulnerability.
5. Try to prove yourself wrong. Look for the check, constant, type or test that makes the problem impossible. Drop the finding if you find it.
6. Report what is left. "No problems found" is a good review.

## What you cannot see

If you only have the diff, do not report problems that depend on code outside it: missing callers, configuration, directories, permissions or tests elsewhere. If you can open the repository, read that code first and quote it.

## Do not report

- Style, naming, formatting, or a different design you would prefer.
- Missing tests, comments, logs or docs, unless the change promises them. A test that passes while the promised behavior is broken may be reported.
- Failures of the environment, such as a full disk, a missing directory or a program that is not installed.
- Problems in code the change does not touch or make worse.
- The same cause twice. Report it once, where it should be fixed.

## Severity

- **critical**: a security hole, data loss, or a crash in normal use.
- **major**: wrong behavior that users will see.
- **minor**: wrong behavior only in unusual but real cases.

If you hesitate between two levels, pick the lower one.
