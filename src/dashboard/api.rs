//! What the page asks for. Every answer is JSON, and every error has the same shape.

use std::sync::Arc;
use std::time::Duration;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use rusqlite::Connection;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::time::Instant;

use super::queries::{self, DAY, Filters, MAX_ATTEMPTS};
use super::server::Visitor;
use super::{CachedPrs, Dashboard};
use crate::failure::{self, Failure};
use crate::history::{AuditEntry, History, now_ms};
use crate::ports::{CiState, OpenPr, Requeued};
use crate::releases::VersionCheck;

const PRS_LAST: Duration = Duration::from_secs(60);
const PRS_PATIENCE: Duration = Duration::from_secs(20);
/// The time limit of one ACP review step.
const STEP_LIMIT_MS: u64 = 180_000;
const REVIEWS_AT_ONCE: u32 = 2;
const JOBS_AT_ONCE: u32 = 4;

type App = State<Arc<Dashboard>>;

#[derive(Debug)]
pub struct ApiError {
    pub status: StatusCode,
    pub code: &'static str,
    pub message: String,
    /// When it can be tried again.
    pub until: Option<i64>,
}

impl ApiError {
    pub fn new(status: StatusCode, code: &'static str, message: impl Into<String>) -> Self {
        Self {
            status,
            code,
            message: message.into(),
            until: None,
        }
    }

    pub fn no_route() -> Self {
        Self::new(
            StatusCode::NOT_FOUND,
            "not_found",
            "That route does not exist.",
        )
    }

    fn internal(err: &anyhow::Error) -> Self {
        tracing::error!("the dashboard could not answer: {err:#}");
        Self::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "The bot could not answer this request.",
        )
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let mut bytes = [0; 4];
        let _ = getrandom::fill(&mut bytes);
        let id = format!("req_{}", hex::encode(bytes));
        if self.status.is_server_error() {
            tracing::warn!(
                correlation_id = id,
                code = self.code,
                "dashboard request failed"
            );
        }
        let mut error = json!({
            "code": self.code,
            "message": self.message,
            "correlation_id": id,
        });
        if let Some(until) = self.until {
            error["until"] = until.into();
        }
        (self.status, Json(json!({ "error": error }))).into_response()
    }
}

type Answer = Result<Json<Value>, ApiError>;

impl Dashboard {
    /// Reads the history away from the threads that serve requests.
    async fn read<T: Send + 'static>(
        self: &Arc<Self>,
        query: impl FnOnce(&Connection, &History) -> rusqlite::Result<T> + Send + 'static,
    ) -> Result<T, ApiError> {
        let app = self.clone();
        let read = move || {
            let history = &app.sources.history;
            history.read(|db| query(db, history))
        };
        match tokio::task::spawn_blocking(read).await {
            Ok(result) => result.map_err(|err| ApiError::internal(&err)),
            Err(err) => Err(ApiError::internal(&err.into())),
        }
    }

    pub(super) async fn audit(
        self: &Arc<Self>,
        who: &Visitor,
        action: &'static str,
        target: &str,
        result: &'static str,
    ) {
        let (app, who, target) = (self.clone(), who.clone(), target.to_owned());
        let write = move || {
            app.sources.history.audit(&AuditEntry {
                operator: who.operator,
                action,
                target: &target,
                result,
                ip: &who.ip,
            })
        };
        if let Ok(Err(err)) = tokio::task::spawn_blocking(write).await {
            tracing::error!(
                action,
                "an action was not written in the audit log: {err:#}"
            );
        }
    }

    fn discord_state(&self) -> &'static str {
        match &self.sources.discord {
            None => "off",
            Some(connected) if *connected.borrow() => "on",
            Some(_) => "down",
        }
    }

    fn kept_for(&self) -> String {
        let days = self.config.history_days;
        format!("It may have expired: history is kept for {days} days.")
    }
}

fn plural(n: u64, one: &str, many: &str) -> String {
    if n == 1 {
        format!("1 {one}")
    } else {
        format!("{n} {many}")
    }
}

pub async fn health(State(app): App) -> Answer {
    let signals = app.signals.read().await.clone();
    let (totals, latest, summary) = app
        .read(|db, _| {
            Ok((
                queries::totals(db)?,
                queries::latest(db)?,
                queries::last_summary(db)?,
            ))
        })
        .await?;
    let s = &app.sources;
    let queue_is_up = signals.queue.is_some();
    let discord = app.discord_state();
    let backend = summary.flatten().filter(|f| f.needs_a_person());

    let problem = |f: Failure| json!({"text": f.text, "fix": f.fix});
    let dependency = |key, name, state, label: &str, detail: String, problem: Value| json!({"key": key, "name": name, "state": state, "label": label, "detail": detail, "problem": problem});
    let webhook = dependency(
        "http",
        "Webhook server",
        if queue_is_up { "good" } else { "bad" },
        if queue_is_up {
            "Listening"
        } else {
            "Refusing webhooks"
        },
        format!("Port {}", s.webhook_port),
        Value::Null,
    );
    let redis = match (&s.redis, queue_is_up) {
        (None, _) => ("notice", "In-memory mode", "REDIS_URL is not set".into()),
        (Some(address), true) => ("good", "Connected", address.clone()),
        (Some(address), false) => ("bad", "Not answering", address.clone()),
    };
    let github = match signals.github {
        None => ("off", "Checking", Value::Null),
        Some(Ok(())) => ("good", "Signed in", Value::Null),
        Some(Err(f)) if f == failure::GITHUB_AUTH => ("bad", "Rejected", problem(f)),
        Some(Err(f)) => ("notice", "Not answering", problem(f)),
    };
    let people = s.discord_people as u64;
    let (discord_state, discord_label, discord_detail) = match discord {
        "on" => (
            "good",
            "Connected",
            plural(people, "person allowed", "people allowed"),
        ),
        "down" => ("notice", "Disconnected", "Trying to reconnect".into()),
        _ => ("off", "Turned off", "It is optional".into()),
    };
    let backend_label = match (backend, summary) {
        (Some(f), _) => ("bad", "Needs attention", problem(f)),
        (None, None) => ("off", "Not used yet", Value::Null),
        (None, Some(Some(_))) => ("notice", "Last one failed", Value::Null),
        (None, Some(None)) => ("good", "Working", Value::Null),
    };

    let mut reasons = Vec::new();
    if let Some(f) = backend {
        reasons.push(f.text.to_owned());
    }
    if let Some(Err(f)) = signals.github {
        reasons.push(f.text.to_owned());
    }
    if discord == "down" {
        reasons.push("Discord is disconnected.".into());
    }
    if s.redis.is_none() {
        reasons.push("There is no Redis: waiting jobs are lost on restart.".into());
    }
    if totals.delayed > 0 {
        let jobs = plural(totals.delayed, "job is", "jobs are");
        reasons.push(format!("{jobs} waiting to try again."));
    }
    if totals.recent_dead > 0 {
        let jobs = plural(totals.recent_dead, "job", "jobs");
        reasons.push(format!("{jobs} gave up in the last hour."));
    }
    let status = match (queue_is_up, reasons.is_empty()) {
        (false, _) => "down",
        (true, false) => "degraded",
        (true, true) => "healthy",
    };
    if !queue_is_up {
        reasons = vec!["Redis is not answering. New webhooks are refused until it does.".into()];
    }
    let now = now_ms();
    Ok(Json(json!({
        "status": status,
        "reasons": reasons,
        "started_at": app.started_at,
        "version": env!("CARGO_PKG_VERSION"),
        "last_webhook_at": latest.0,
        "last_job_at": latest.1,
        "refused": s.history.refused(),
        "history_is_stored": s.history.is_stored,
        "checked_at": now,
        "now": now,
        "dependencies": [
            webhook,
            dependency("redis", "Redis", redis.0, redis.1, redis.2, Value::Null),
            dependency("discord", "Discord", discord_state, discord_label, discord_detail, Value::Null),
            dependency("github", "GitHub App", github.0, github.1, s.bot_login.clone(), github.2),
            dependency("backend", "Summaries", backend_label.0, backend_label.1, s.backend.name.clone(), backend_label.2),
        ],
    })))
}

pub async fn queue(State(app): App) -> Answer {
    let counts = app.read_queue().await;
    let (totals, hours) = app
        .read(|db, _| Ok((queries::totals(db)?, queries::hours(db)?)))
        .await?;
    // The worker reserves a few jobs ahead, so those are still waiting.
    let waiting = counts.map(|c| (c.queued + c.in_flight).saturating_sub(totals.working));
    Ok(Json(json!({
        "available": counts.is_some(),
        "queue": waiting,
        "processing": totals.working,
        "delayed": totals.delayed,
        "dead": totals.dead,
        "limit": JOBS_AT_ONCE,
        "hours": hours,
    })))
}

pub async fn running_reviews(State(app): App) -> Answer {
    let items = app.read(queries::running_reviews).await?;
    Ok(Json(json!({
        "items": items,
        "limit": REVIEWS_AT_ONCE,
        "step_limit_ms": STEP_LIMIT_MS,
        "discord": app.discord_state(),
    })))
}

pub async fn activity(State(app): App, Query(filters): Query<Filters>) -> Answer {
    let days = app.config.history_days;
    app.read(move |db, history| queries::activity(db, history, &filters, days))
        .await
        .map(Json)
}

pub async fn delivery(State(app): App, Path(id): Path<String>) -> Answer {
    let found = app
        .read(move |db, history| queries::delivery(db, history, &id))
        .await?;
    found.map(Json).ok_or_else(|| {
        let message = format!("There is no record of this delivery. {}", app.kept_for());
        ApiError::new(StatusCode::NOT_FOUND, "not_found", message)
    })
}

pub async fn review(State(app): App, Path(id): Path<String>) -> Answer {
    let found = app
        .read(move |db, history| queries::review(db, history, &id))
        .await?;
    let mut row = found.ok_or_else(|| {
        let message = format!("There is no record of this review. {}", app.kept_for());
        ApiError::new(StatusCode::NOT_FOUND, "not_found", message)
    })?;
    row["step_limit_ms"] = STEP_LIMIT_MS.into();
    Ok(Json(row))
}

/// Puts a job that gave up back in the queue.
pub async fn retry(
    State(app): App,
    axum::Extension(who): axum::Extension<Visitor>,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    let at = now_ms();
    let (result, answer) = match app.sources.queue.requeue_dead(&id).await {
        Ok(Requeued::Queued) => {
            app.sources.history.retried(at, &id, who.operator);
            tracing::info!(delivery_id = id, operator = who.operator, "job retried");
            let body = Json(json!({ "id": id }));
            ("queued", Ok((StatusCode::ACCEPTED, body).into_response()))
        }
        Ok(Requeued::InFlight) => {
            let message = "This job is already waiting or running.";
            let error = ApiError::new(StatusCode::CONFLICT, "already_running", message);
            ("already_running", Err(error))
        }
        Ok(Requeued::NotFound) => {
            let message = "This job is not in the dead-letter list.";
            let error = ApiError::new(StatusCode::NOT_FOUND, "not_dead", message);
            ("refused", Err(error))
        }
        Err(err) => {
            tracing::error!(%err, delivery_id = id, "job not retried");
            let message = "Redis is not answering, so nothing was retried.";
            let status = StatusCode::SERVICE_UNAVAILABLE;
            (
                "failed",
                Err(ApiError::new(status, "queue_unavailable", message)),
            )
        }
    };
    let target: String = id.chars().take(100).collect();
    app.audit(&who, "retry", &target, result).await;
    answer
}

impl Dashboard {
    /// Asks GitHub again when the last answer is old. Titles come with it, and they are
    /// not in the history.
    pub(super) async fn refresh_prs(&self, cache: &mut Option<CachedPrs>) -> Result<(), ApiError> {
        if cache.as_ref().is_some_and(|c| c.at.elapsed() < PRS_LAST) {
            return Ok(());
        }
        let asked = tokio::time::timeout(PRS_PATIENCE, self.sources.prs.readable_prs()).await;
        let found = match asked {
            Ok(Ok(found)) => Ok(found),
            Ok(Err(err)) => {
                tracing::warn!(%err, "open pull requests not read for the dashboard");
                Err(Failure::of(None, &err.0))
            }
            Err(_) => Err(failure::GITHUB_DOWN),
        }
        .map_err(|f| {
            let status = if f == failure::GITHUB_RATE {
                StatusCode::TOO_MANY_REQUESTS
            } else {
                StatusCode::BAD_GATEWAY
            };
            ApiError::new(status, f.kind, f.text)
        })?;
        let history = &self.sources.history;
        for repo in found.iter().flat_map(|(repos, _)| repos) {
            for pr in &repo.prs {
                history.remember_title(&repo.repo, pr.number, &pr.title);
            }
        }
        *cache = Some(CachedPrs {
            at: Instant::now(),
            at_ms: now_ms(),
            found,
        });
        history.touch();
        Ok(())
    }
}

pub async fn prs(State(app): App) -> Answer {
    let mut cache = app.prs.lock().await;
    app.refresh_prs(&mut cache).await?;
    let (at_ms, found) = cache
        .as_ref()
        .map(|c| (c.at_ms, c.found.clone()))
        .unwrap_or_default();
    drop(cache);
    let Some((repos, failed)) = found else {
        return Ok(Json(
            json!({"installed": false, "groups": [], "failed": 0, "checked_at": at_ms}),
        ));
    };

    let (running, known) = app
        .read(|db, history| {
            Ok((
                queries::running_reviews(db, history)?,
                queries::last_reviews(db)?,
            ))
        })
        .await?;
    let review = |repo: &str, pr: &OpenPr| {
        let is_this = |r: &&Value| {
            r["pr"] == pr.number
                && r["repo"]
                    .as_str()
                    .is_some_and(|x| x.eq_ignore_ascii_case(repo))
        };
        if let Some(r) = running.iter().find(is_this) {
            return json!({"state": "running", "id": r["id"], "agent": r["agent"], "stage": r["stage"]});
        }
        let Some(last) = &pr.last_review else {
            return json!({"state": "none"});
        };
        let known = known.get(&(repo.to_ascii_lowercase(), pr.number as i64));
        json!({
            "state": if last.current { "current" } else { "outdated" },
            "at": last.at * 1000,
            "url": last.url,
            "id": known.map(|(id, _)| id),
            "agent": known.map(|(_, agent)| agent),
        })
    };
    let ci = |state| match state {
        CiState::Passing => "passing",
        CiState::Failing => "failing",
        CiState::Pending => "pending",
        CiState::Unknown => "unknown",
    };
    let groups: Vec<_> = repos
        .iter()
        .map(|group| {
            let items: Vec<_> = group
                .prs
                .iter()
                .map(|pr| {
                    json!({
                        "repo": group.repo,
                        "n": pr.number,
                        "title": pr.title,
                        "author": pr.author,
                        "created_at": pr.created_at * 1000,
                        "draft": pr.draft,
                        "ci": ci(pr.ci),
                        "review": review(&group.repo, pr),
                    })
                })
                .collect();
            json!({"repo": group.repo, "total": group.total, "items": items})
        })
        .collect();
    Ok(Json(json!({
        "installed": true,
        "groups": groups,
        "failed": failed,
        "checked_at": at_ms,
    })))
}

#[derive(Deserialize)]
pub struct Tab {
    #[serde(default)]
    tab: String,
}

pub async fn errors(State(app): App, Query(Tab { tab }): Query<Tab>) -> Answer {
    let is_up = app.signals.read().await.queue.is_some();
    let (totals, items) = app
        .read(move |db, history| {
            let items = match tab.as_str() {
                "system" => queries::events(db)?,
                "reviews" => queries::failed_reviews(db, history)?,
                "delayed" => queries::stuck_jobs(db, history, "retrying")?,
                _ => queries::stuck_jobs(db, history, "dead")?,
            };
            Ok((queries::totals(db)?, items))
        })
        .await?;
    Ok(Json(json!({
        "counts": {
            "dead": totals.dead,
            "delayed": totals.delayed,
            "reviews": totals.failed_reviews,
            "system": totals.events,
        },
        "can_retry": is_up,
        "items": items,
    })))
}

pub async fn agents(State(app): App) -> Answer {
    let agents = app.sources.agents.clone();
    let (day, week, review) = app
        .read(move |db, _| {
            Ok((
                queries::summary_stats(db, DAY)?,
                queries::summary_stats(db, 7 * DAY)?,
                queries::review_agents(db, &agents)?,
            ))
        })
        .await?;
    let backend = &app.sources.backend;
    Ok(Json(json!({
        "summaries": {
            "backend": backend.kind,
            "name": backend.name,
            "api_url": backend.api_url,
            "command": backend.command,
            "day": day,
            "week": week,
        },
        "discord": app.discord_state(),
        "review": review,
    })))
}

pub async fn settings(State(app): App) -> Json<Value> {
    Json(json!({ "sections": app.sources.settings }))
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub struct AuditFilters {
    operator: String,
    action: String,
    range: String,
}

pub async fn audit(State(app): App, Query(f): Query<AuditFilters>) -> Answer {
    let within = queries::range(Some(&f.range));
    app.read(move |db, _| queries::audit(db, &f.operator, &f.action, within))
        .await
        .map(Json)
}

pub async fn version(State(app): App) -> Json<Value> {
    let signals = app.signals.read().await;
    let (status, latest) = match (app.config.checks_updates, &signals.version_check) {
        (false, _) => ("disabled", None),
        (true, VersionCheck::Pending) => ("pending", None),
        (true, VersionCheck::Unavailable) => ("unavailable", None),
        (true, VersionCheck::UpToDate) => ("up_to_date", None),
        (true, VersionCheck::UpdateAvailable(latest)) => ("update_available", Some(latest)),
    };
    Json(json!({
        "current": env!("CARGO_PKG_VERSION"),
        "build": if cfg!(debug_assertions) { "debug" } else { "release" },
        "latest": latest,
        "check": app.config.checks_updates,
        "check_status": status,
        "max_attempts": MAX_ATTEMPTS,
    }))
}
