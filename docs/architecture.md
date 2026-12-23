# Architecture

`fxck-bot` separates application behavior from external services through ports and adapters.

## Event flow

1. GitHub sends a `pull_request` webhook to `/webhook`.
2. The HTTP handler verifies `X-Hub-Signature-256` over the original bytes before parsing the body.
3. A delivery ID is recorded atomically with queue insertion so duplicate deliveries are ignored.
4. Redis stores queued, in-flight, delayed, and dead-letter jobs. Development without Redis uses an in-memory implementation that does not survive restarts.
5. The worker obtains a GitHub App installation token, fetches the pull request data and diff, calls the selected API or ACP review backend, and updates GitHub.
6. Failed jobs are retried and eventually moved to the dead-letter list.

Discord is an outbound connection. Its commands query GitHub installations and can start separate ACP review sessions. Automatic webhook summaries and Discord reviews have independent backend configuration.

The dashboard runs in the same process, on its own listener. Every part of the bot reports what it does through the `Recorder` port. One thread writes it to SQLite, so a slow disk never delays a job. The page is built into the binary, reads a JSON API and listens for changes over server-sent events.

## Trust boundaries

- Webhook bodies, pull request text, diffs, model output, and issue content are untrusted.
- GitHub App keys, webhook secrets, provider keys, Discord tokens, Redis, and ACP credentials must remain isolated from pull request content and agent workspaces.
- PR title, body, and diff are sent to the configured external model provider. Redis can retain raw webhook payloads.
- ACP adapters are trusted executables. The protocol restrictions reduce exposure but do not sandbox arbitrary native tools.

## Operational constraints

- Run one worker process per Redis queue; startup recovery assumes a single consumer.
- The health endpoint confirms the HTTP process is alive, not that Redis or external APIs are ready.
- Active Discord review state is in memory and is lost on restart.
- Dead-letter payloads may contain sensitive repository data and require an operator-defined retention and purge policy.