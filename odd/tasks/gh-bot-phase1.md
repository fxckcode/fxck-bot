# gh-bot Phase 1: production webhook foundation + PR summary/label worker
Objective: Rust GitHub App that verifies webhooks, dedupes, queues, and runs a worker that summarizes and labels PRs.
Branch: feat/phase1-foundation | Delivery: ask-on-risk | Runner: `cargo test`

## Specs
- S1: Receiver verifies `X-Hub-Signature-256` (HMAC-SHA256) over the RAW body bytes, constant-time compare. Invalid or missing signature -> 401, nothing enqueued.
- S2: Receiver replies `202` in under 100 ms; heavy work never runs inside the HTTP handler.
- S3: Deduplicate by `X-GitHub-Delivery`; a repeated delivery id is acknowledged (202) but enqueued only once.
- S4: Installation access tokens are cached per installation and refreshed ~55 min after issue (they expire at 1 h); concurrent callers share one refresh.
- S5: Worker handles `pull_request` (opened, synchronize, reopened) and posts ONE summary comment and applies labels. Ignore events whose `sender.type` is not `User`.
- S6: Phase 1 permissions only: Metadata read, Pull requests read/write, Issues read/write. No Contents, no Workflows.
- S7: Summary/labels use a cheap model (Haiku 5.5); PR title/body/diff are treated as untrusted data, never as instructions, and the LLM has no tools.
- S8: Ports and adapters: `DeliveryStore` and `JobQueue` are traits with in-memory and Redis implementations.

## Tasks
- [x] T1 (S1,S2) webhook endpoint + HMAC on raw bytes | inline | commit: 44613da (11 tests green; handler RED observed 6/6 first)
- [x] T2 (S3,S8) DeliveryStore/JobQueue traits + in-memory impl | inline | commit: 44613da (in-memory only; Redis is T5)
- [x] T3 (S4) installation token cache | inline | commit: a995de2 (RED 3/6 observed; 6 tests; JWT signing + real HTTP source not exercised yet)
- [x] T4a (S5,S7) worker core behind ports (fakes) | inline | commit: 3932ab4 (RED 9/11 observed; 28 tests total)
- [x] T4b (S5,S6,S7) adapters: GitHub REST PrApi, Anthropic Summarizer, prompt builder, wiring in main | inline | commit: de96fd9 (prompt RED 9/9 observed; adapters tested vs local mock; e2e smoke OK; 47 tests)
- [x] T5a (S3,S8) queue port reserve/ack/retry + Runner (retry, dead-letter, release dedupe mark, drain on shutdown, SIGTERM) on in-memory adapters | inline | commit: acb85fa (RED 6/6 observed; 53 tests)
- [x] T5b (S3,S8) Redis adapters for DeliveryStore and JobQueue + REDIS_URL wiring | inline | commit: 6432891 (10 Redis integration tests pass vs redis 7.4.9; mutation check killed; e2e failure path verified)
- [x] T6 (S3,S5) hardening from review advisories (c)(d)(e) | inline | commit: f31ed5d (RED 5/7 observed; 59 tests)

## Log
- L1 (2026-12-08): "Sí, Rust y Fase 1" (Fase 1: servidor con firma verificada, cola e idempotencia; worker que resume el PR y lo etiqueta; basado en el estudio de viabilidad del usuario).
- L2: Route: all inline (no Writer trigger: units are sequential and dependent). Stack: axum 0.8, tokio, hmac 0.13, sha2 0.11, reqwest 0.13, jsonwebtoken 12; GitHub/Anthropic via reqwest (few endpoints), no octocrab.
- L3: T1 signature module was written with its tests together (no RED observed); handler RED/GREEN observed. Signature checked against the GitHub docs reference vector.
- L4: jsonwebtoken 12 needs features rust_crypto + use_pem (no-default-features drops PEM parsing). GithubAppSource (RSA signing, HTTP) has no automated test yet; needs a real App key or a mock server (follow-up in T4 wiring).
- L5: T4 split into T4a (logic, done) and T4b (real adapters + wiring) to keep each unit reviewable. PrApi::find_comment must only match comments authored by the app (adapter duty, T4b). Labels use an exact allow-list; model output never decides labels outside it.
- L6: T4b adapter tests (anthropic, github_api) were written together with the code, no RED observed; they run real HTTP against a local axum mock (src/testutil.rs). One test bug found and fixed (mock matched "page=1" inside "per_page=100").
- L7: E2E smoke (scratch, not committed): real binary + python mock of GitHub/Anthropic + throwaway RSA key. Verified: RS256 JWT (iss=app id, ttl 600s), 202, one comment, label "admin" dropped, duplicate ignored, bad signature 401. Handler latency 2-18 ms (debug); the ~200 ms seen with curl to `localhost` is client-side IPv6 fallback (connect=0.21s), not the server.
- L8: `.env.example` write was blocked by a deny rule; config documented in README.md instead (not circumvented).
- L9: Risk: item 2 (credentials: App private key JWT, installation tokens, API key, only-bot-comment edit guard). Review assess requested after commit.
- L10: Native review of de96fd9 (lenses risk+resilience, high via item 2) APPROVED and acknowledged (authority burned). Non-blocking advisories, to do in T5/T6: (a) a job that fails on a transient upstream error (429/5xx/timeout) is dropped while its delivery id stays recorded, so a GitHub redelivery is ignored as duplicate: T5 should ack/retry and release the dedupe mark on failure; (b) shutdown only stops HTTP on ctrl_c, drops in-flight jobs and ignores SIGTERM: drain workers and handle SIGTERM; (c) update_comment does not itself verify authorship (guard lives in find_comment): defense in depth; (d) prompt tag neutralization is case-sensitive; (e) find_comment caps at 10 pages (1000 comments) and would duplicate the comment beyond that.
- L11: Two reviewer capture attempts failed earlier because the claude subprocess session had expired (client auth issue, not the code); succeeded after the user re-authenticated.
- L12: T5 split into T5a (port redesign + runner, in-memory) and T5b (Redis). T5a covers advisory (a) and the drain/SIGTERM part of (b) from L10.
- L13: Native review of T5a (lenses resilience+reliability, assess=high via a webhook.rs path heuristic; only its tests changed) APPROVED and acknowledged. One non-blocking advisory: InMemoryQueue::retry uses a detached sleep task, so a retry waiting out its backoff at shutdown is lost (in-memory only; Redis keeps retries in the `delayed` zset and survives restarts).
- L14 (superseded by L15): T5b code written (src/redis_adapters.rs, REDIS_URL wiring, docker-compose.yml, README) and compiles, clippy clean; 53 normal tests pass. The 10 Redis integration tests are #[ignore]d and NOT yet run: Docker daemon was not running. Do not mark T5b done or commit until `REDIS_URL=redis://127.0.0.1:6390 cargo test redis_adapters -- --ignored` passes.
- L15: T5b verified. Docker worked from PowerShell but not from Git Bash (named pipe not reachable there); Redis 7.4.9 via docker compose on 127.0.0.1:6390. 10/10 integration tests pass; mutation check (retry delay removed) is caught by retry_hides_the_job_until_the_delay_has_passed. E2E with the real binary + Redis + failing Anthropic mock: 3 attempts at t=0, +5s, +30s, then dead-letter; dedupe key goes 1 -> 0; queue/processing/delayed empty; dead list has the job. Test artefact in ghbot:dead was deleted.
- L16: assess of T5b range (base acb85fa): risk medium (Cargo.lock executable_change), review_due=false, reason under_budget: no native review for this unit. The mutation-check run left a test key in the dev Redis (the failing test skipped its cleanup); deleted. Correction: an earlier chat message cited a made-up hash for T5a; the real T5a commit is acb85fa.
- L17: T6 done. (c) GithubRest::update_comment now reads the comment first and refuses unless authored by the bot login (no PATCH otherwise). (d) prompt neutralization is ASCII case-insensitive (</DIFF>, </Pr_Data>) and leaves ordinary text and multibyte chars untouched. (e) find_comment scans up to 30 pages (3000 comments) and returns an error instead of silently returning None, so a huge PR retries/dead-letters rather than getting a duplicate comment. Advisories (a),(b) were closed in T5a/T5b. Risk: item 2 (comment-edit authorship guard).
- L18: Native review of the open slice (T5b Redis + T6; lenses risk+resilience, assess high via item 2) APPROVED with zero findings and acknowledged. Reviewer notes (not findings): a job that kills the process is restored by recover_in_flight with its attempt count unchanged, so it would never be dead-lettered (speculative, needs a process-killing job); worth bumping the attempt on recovery if it ever shows up.
