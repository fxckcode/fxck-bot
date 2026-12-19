---
name: prove-a-finding
description: What must be shown before claiming a specific problem, such as SQL injection, XSS, command injection, path traversal, exposed secrets, missing authorization, race conditions, crashes or off-by-one errors, and what looks like one but is not. Use while reviewing code, before reporting a vulnerability or bug.
---

# Prove a finding

Find the claim you want to make. Report it only if you can show everything under "Show". If anything under "It is not one when" applies, drop it.

## Security

### SQL injection
- **Show**: text an outsider controls is joined into the SQL string itself, and the line where that happens.
- **It is not one when**: the value is passed as a query parameter; the joined text comes from a constant, an enum or a lookup in a fixed table; or the value was converted to a number first. An f-string or concatenation alone proves nothing.

### Command injection
- **Show**: outside text reaches a shell, such as `shell=True`, `sh -c` or `exec` with one string.
- **It is not one when**: the program gets a list of arguments and no shell is involved.

### Cross-site scripting
- **Show**: outside text reaches HTML without escaping, such as `innerHTML`, `dangerouslySetInnerHTML` or a raw template filter.
- **It is not one when**: the framework escapes it by default or it is set as text.

### Path traversal
- **Show**: outside text becomes part of a path and can contain `../` or an absolute path.
- **It is not one when**: the value is a number, comes from a fixed list, or the final path is checked against the allowed folder.

### Exposed secret
- **Show**: a credential that works somewhere real is committed, logged or returned to someone who should not have it.
- **It is not one when**: it is a test fixture, a placeholder, a public key or the name of a variable.

### Sensitive data returned without need
- **Show**: the column or field, such as a password hash, token or private document, that this change selects, returns or logs, and that the described feature does not need.
- **It is not one when**: the feature exists to handle that data, or the value is masked.

### Missing authorization
- **Show**: the entry point in this change that an unauthorized person can call, and what they get.
- **It is not one when**: you only see an internal function and not who calls it. Callers may already check.

## Correctness

### Off-by-one or wrong range
- **Show**: one concrete value and the result worked out by hand, such as "page 1 gives offset 20, so rows 1 to 20 never appear".

### Does not do what the description says
- **Show**: the sentence that promises it and the code that does something else.

### Crash on missing or empty data
- **Show**: which real input is missing or empty, and the line that then fails.
- **It is not one when**: raising an error is the documented or tested behavior.

### Race condition
- **Show**: two operations that really run at the same time, the order that breaks them and the damage.
- **It is not one when**: a lock, transaction or single worker already prevents it, or nothing runs them concurrently.

### Resource leak or lost write
- **Show**: the path where the resource is never released or the write is never saved, taking into account who owns it.
- **It is not one when**: the caller owns the connection, file or transaction. A function that receives one normally leaves commit and close to its caller.

### Slow code
- **Show**: the size of the data in real use and the work it causes, such as one query per row of an unbounded list.
- **It is not one when**: the data is small or limited.
