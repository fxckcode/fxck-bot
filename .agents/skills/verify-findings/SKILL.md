---
name: verify-findings
description: Second check of review findings that tries to refute each one against the code and keeps only those that hold. Use after reviewing a change and before publishing comments, or to judge findings written by another person or agent.
---

# Verify findings

You did not write these findings and you do not owe them anything. Your job is to refute them. Keep a finding only when you tried and could not.

For each one:

1. Read the quoted code where it is, with the code around it.
2. Run its trigger by hand, step by step, with real values. Write down what each line does.
3. Look for what makes it impossible: a check, a constant, a fixed list, a type, a parameter instead of joined text, or a test that covers it.
4. Check it against the `prove-a-finding` skill.

Then decide:

- **confirmed**: the trigger is possible and produces the stated result, and the code you can see proves it.
- **refuted**: something prevents it, the result is different, it depends on code or configuration you cannot see, or it is a preference and not a problem.

When you are not sure, refute it. Give the reason in one sentence that names the code that decides it.

Do not add new findings, and do not keep one because it sounds serious.
