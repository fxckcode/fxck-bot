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
- [x] T3 (S4) installation token cache | inline | commit: ce0668e (RED 3/6 observed; 6 tests; JWT signing + real HTTP source not exercised yet)
- [ ] T4 (S5,S6,S7) worker: summary + labels via GitHub REST + Anthropic | inline | commit: -
- [ ] T5 (S3,S8) Redis impl of both ports | inline | commit: -

## Log
- L1 (2026-12-08): "Sí, Rust y Fase 1" (Fase 1: servidor con firma verificada, cola e idempotencia; worker que resume el PR y lo etiqueta; basado en el estudio de viabilidad del usuario).
- L2: Route: all inline (no Writer trigger: units are sequential and dependent). Stack: axum 0.8, tokio, hmac 0.13, sha2 0.11, reqwest 0.13, jsonwebtoken 12; GitHub/Anthropic via reqwest (few endpoints), no octocrab.
- L3: T1 signature module was written with its tests together (no RED observed); handler RED/GREEN observed. Signature checked against the GitHub docs reference vector.
- L4: jsonwebtoken 12 needs features rust_crypto + use_pem (no-default-features drops PEM parsing). GithubAppSource (RSA signing, HTTP) has no automated test yet; needs a real App key or a mock server (follow-up in T4 wiring).
