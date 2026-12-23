//! Reads the history and shapes it for the page. Times are milliseconds since 1970.

use std::collections::{BTreeMap, HashMap};

use rusqlite::{Connection, OptionalExtension as _, Result, Row, params};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::failure::Failure;
use crate::history::{History, now_ms};

pub const HOUR: i64 = 3_600_000;
pub const DAY: i64 = 24 * HOUR;
const MAX_ROWS: usize = 5_000;
/// Attempts of one round, shown as "2/3".
pub const MAX_ATTEMPTS: u32 = 3;

fn rows<T>(
    db: &Connection,
    sql: &str,
    args: impl rusqlite::Params,
    read: impl FnMut(&Row<'_>) -> Result<T>,
) -> Result<Vec<T>> {
    db.prepare_cached(sql)?.query_map(args, read)?.collect()
}

fn failure(kind: Option<String>) -> Value {
    kind.map_or(Value::Null, |kind| {
        let f = Failure::named(&kind);
        json!({"kind": f.kind, "text": f.text, "cause": f.cause, "fix": f.fix})
    })
}

pub fn range(name: Option<&str>) -> i64 {
    match name {
        Some("1h") => HOUR,
        Some("24h") => DAY,
        Some("7d") => 7 * DAY,
        Some("30d") => 30 * DAY,
        _ => i64::MAX,
    }
}

/// One webhook, or `None` when it is not in the history.
fn webhook_row(db: &Connection, history: &History, id: &str) -> Result<Option<Value>> {
    db.prepare_cached(
        "SELECT d.repo, d.pr, d.action, d.sender, d.received_at, d.started_at, d.finished_at,
                d.status, d.reason, d.created, d.labels, a.n, a.error, a.next_retry_at
         FROM deliveries d LEFT JOIN attempts a ON a.delivery = d.id AND a.round = d.round
         WHERE d.id = ?1 ORDER BY a.n DESC LIMIT 1",
    )?
    .query_row([id], |r| {
        let (repo, pr): (String, i64) = (r.get(0)?, r.get(1)?);
        let labels: String = r.get(10)?;
        Ok(json!({
            "type": "webhook",
            "id": id,
            "title": history.title(&repo, pr.unsigned_abs()),
            "repo": repo,
            "pr": pr,
            "action": r.get::<_, String>(2)?,
            "sender": r.get::<_, String>(3)?,
            "at": r.get::<_, i64>(4)?,
            "started_at": r.get::<_, i64>(5)?,
            "finished_at": r.get::<_, Option<i64>>(6)?,
            "status": r.get::<_, String>(7)?,
            "reason": r.get::<_, Option<String>>(8)?,
            "created": r.get::<_, Option<bool>>(9)?,
            "labels": serde_json::from_str::<Value>(&labels).unwrap_or_else(|_| json!([])),
            "attempt": r.get::<_, Option<u32>>(11)?.unwrap_or(0),
            "max": MAX_ATTEMPTS,
            "error": failure(r.get(12)?),
            "next_retry_at": r.get::<_, Option<i64>>(13)?,
        }))
    })
    .optional()
}

fn stages(db: &Connection, review: &str) -> Result<Vec<Value>> {
    rows(
        db,
        "SELECT key, started_at, finished_at, failed, n FROM stages WHERE review = ?1 ORDER BY rowid",
        [review],
        |r| {
            Ok(json!({
                "key": r.get::<_, String>(0)?,
                "started_at": r.get::<_, i64>(1)?,
                "finished_at": r.get::<_, Option<i64>>(2)?,
                "failed": r.get::<_, bool>(3)?,
                "n": r.get::<_, Option<i64>>(4)?,
            }))
        },
    )
}

fn review_row(db: &Connection, history: &History, id: &str) -> Result<Option<Value>> {
    let stage = stages(db, id)?.pop();
    db.prepare_cached(
        "SELECT agent, repo, pr, by, started_at, finished_at, status, critical, major, minor,
                discarded, url, error FROM reviews WHERE id = ?1",
    )?
    .query_row([id], |r| {
        let (repo, pr): (String, i64) = (r.get(1)?, r.get(2)?);
        Ok(json!({
            "type": "review",
            "id": id,
            "title": history.title(&repo, pr.unsigned_abs()),
            "repo": repo,
            "pr": pr,
            "agent": r.get::<_, String>(0)?,
            "by": r.get::<_, String>(3)?,
            "at": r.get::<_, i64>(4)?,
            "started_at": r.get::<_, i64>(4)?,
            "finished_at": r.get::<_, Option<i64>>(5)?,
            "status": r.get::<_, String>(6)?,
            "stage": stage,
            "counts": {
                "critical": r.get::<_, i64>(7)?,
                "major": r.get::<_, i64>(8)?,
                "minor": r.get::<_, i64>(9)?,
            },
            "discarded": r.get::<_, i64>(10)?,
            "url": r.get::<_, Option<String>>(11)?,
            "error": failure(r.get(12)?),
        }))
    })
    .optional()
}

fn ids(db: &Connection, sql: &str) -> Result<Vec<String>> {
    rows(db, sql, [], |r| r.get(0))
}

pub fn running_reviews(db: &Connection, history: &History) -> Result<Vec<Value>> {
    let ids = ids(
        db,
        "SELECT id FROM reviews WHERE status = 'running' ORDER BY started_at",
    )?;
    ids.iter()
        .filter_map(|id| review_row(db, history, id).transpose())
        .collect()
}

/// The filters of the activity page. An empty one filters nothing.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct Filters {
    #[serde(rename = "type")]
    kind: String,
    /// One or more results, separated by commas.
    status: String,
    repo: String,
    agent: String,
    range: String,
    since: Option<i64>,
    until: Option<i64>,
    q: String,
    as_of: Option<i64>,
    page: Option<usize>,
    limit: Option<usize>,
}

struct Key {
    is_review: bool,
    id: String,
    at: i64,
    repo: String,
    pr: i64,
    agent: String,
    result: String,
}

/// `owner/repo#1`, or the address of a pull request.
fn pull_request(text: &str) -> Option<(&str, i64)> {
    let text = text.trim();
    let text = text
        .split_once("://")
        .and_then(|(_, rest)| rest.split_once('/'))
        .map_or(text, |(_, path)| path);
    let (repo, number) = text.split_once("/pull/").or_else(|| text.split_once('#'))?;
    let digits = number.len()
        - number
            .trim_start_matches(|c: char| c.is_ascii_digit())
            .len();
    (repo.matches('/').count() == 1).then_some((repo, number[..digits].parse().ok()?))
}

impl Filters {
    fn accepts(&self, key: &Key, history: &History) -> bool {
        let one = |want: &str, value: &str| want.is_empty() || want.split(',').any(|w| w == value);
        one(&self.kind, if key.is_review { "review" } else { "webhook" })
            && one(&self.status, &key.result)
            && (self.repo.is_empty() || self.repo.eq_ignore_ascii_case(&key.repo))
            && (self.agent.is_empty() || self.agent == key.agent)
            && self.finds(key, history)
    }

    fn finds(&self, key: &Key, history: &History) -> bool {
        if self.q.trim().is_empty() {
            return true;
        }
        if let Some((repo, number)) = pull_request(&self.q) {
            return key.pr == number && key.repo.eq_ignore_ascii_case(repo);
        }
        let text = self.q.trim().trim_start_matches('#').to_lowercase();
        if text.len() < 6 && text.parse() == Ok(key.pr) {
            return true;
        }
        [
            key.id.to_lowercase(),
            key.repo.to_lowercase(),
            history
                .title(&key.repo, key.pr.unsigned_abs())
                .to_lowercase(),
        ]
        .iter()
        .any(|value| value.contains(&text))
    }
}

pub fn activity(db: &Connection, history: &History, f: &Filters, days: u32) -> Result<Value> {
    let now = now_ms();
    let from = f
        .since
        .unwrap_or(0)
        .max(now.saturating_sub(range(Some(&f.range))));
    let until = f.until.unwrap_or(i64::MAX);
    let mut keys = rows(
        db,
        "SELECT 0, id, received_at, repo, pr, '',
                CASE status WHEN 'queued' THEN 'running' WHEN 'processing' THEN 'running' ELSE status END
         FROM deliveries WHERE received_at BETWEEN ?1 AND ?2
         UNION ALL
         SELECT 1, id, started_at, repo, pr, agent,
                CASE status WHEN 'running' THEN 'running' WHEN 'failed' THEN 'review_failed'
                  ELSE iif(critical + major + minor, 'review_findings', 'review_ok') END
         FROM reviews WHERE started_at BETWEEN ?1 AND ?2
         ORDER BY 3 DESC",
        [from, until],
        |r| {
            Ok(Key {
                is_review: r.get(0)?,
                id: r.get(1)?,
                at: r.get(2)?,
                repo: r.get(3)?,
                pr: r.get(4)?,
                agent: r.get(5)?,
                result: r.get(6)?,
            })
        },
    )?;
    keys.retain(|key| f.accepts(key, history));
    let found = keys.len();
    keys.retain(|key| key.at <= f.as_of.unwrap_or(i64::MAX));

    let (total, limit) = (keys.len(), f.limit.unwrap_or(50).clamp(1, MAX_ROWS));
    let page = f.page.unwrap_or(1).max(1);
    let items = keys
        .iter()
        .skip((page - 1).saturating_mul(limit))
        .take(limit)
        .filter_map(|key| {
            let row = if key.is_review {
                review_row
            } else {
                webhook_row
            };
            row(db, history, &key.id).transpose()
        })
        .collect::<Result<Vec<_>>>()?;
    let repos = ids(
        db,
        "SELECT repo FROM deliveries UNION SELECT repo FROM reviews ORDER BY repo COLLATE NOCASE",
    )?;
    let agents = ids(db, "SELECT DISTINCT agent FROM reviews ORDER BY agent")?;
    Ok(json!({
        "items": items,
        "total": total,
        "newer": found - total,
        "page": page,
        "pages": total.div_ceil(limit).max(1),
        "now": now,
        "any": !repos.is_empty(),
        "retention_days": days,
        "repos": repos,
        "agents": agents,
    }))
}

pub fn delivery(db: &Connection, history: &History, id: &str) -> Result<Option<Value>> {
    let Some(mut row) = webhook_row(db, history, id)? else {
        return Ok(None);
    };
    let (event, round): (String, u32) = db.query_row(
        "SELECT event, round FROM deliveries WHERE id = ?1",
        [id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let mut steps: HashMap<(u32, u32), Vec<Value>> = HashMap::new();
    let read = |r: &Row<'_>| {
        let step = json!({
            "key": r.get::<_, String>(2)?,
            "at": r.get::<_, i64>(3)?,
            "ms": r.get::<_, Option<i64>>(4)?,
            "failed": r.get::<_, bool>(5)?,
        });
        Ok(((r.get(0)?, r.get(1)?), step))
    };
    for (attempt, step) in rows(
        db,
        "SELECT round, n, key, at, ms, failed FROM steps WHERE delivery = ?1 ORDER BY rowid",
        [id],
        read,
    )? {
        steps.entry(attempt).or_default().push(step);
    }
    let attempts = rows(
        db,
        "SELECT round, n, started_at, finished_at, error, next_retry_at, cut
         FROM attempts WHERE delivery = ?1 ORDER BY round, n",
        [id],
        |r| {
            let (round, n) = (r.get(0)?, r.get(1)?);
            Ok(json!({
                "round": round,
                "n": n,
                "started_at": r.get::<_, i64>(2)?,
                "finished_at": r.get::<_, Option<i64>>(3)?,
                "error": failure(r.get(4)?),
                "next_retry_at": r.get::<_, Option<i64>>(5)?,
                "cut": r.get::<_, bool>(6)?,
                "steps": steps.remove(&(round, n)).unwrap_or_default(),
            }))
        },
    )?;
    let retries = rows(
        db,
        "SELECT round, at, by FROM retries WHERE delivery = ?1 ORDER BY round",
        [id],
        |r| {
            Ok(json!({
                "round": r.get::<_, u32>(0)?,
                "at": r.get::<_, i64>(1)?,
                "by": r.get::<_, String>(2)?,
            }))
        },
    )?;
    let duplicates: Vec<i64> = rows(
        db,
        "SELECT at FROM duplicates WHERE delivery = ?1 ORDER BY at LIMIT 20",
        [id],
        |r| r.get(0),
    )?;
    row["received_at"] = row["at"].clone();
    row["event"] = event.into();
    row["round"] = round.into();
    row["attempts"] = attempts.into();
    row["retries"] = retries.into();
    row["duplicates"] = duplicates.into();
    Ok(Some(row))
}

pub fn review(db: &Connection, history: &History, id: &str) -> Result<Option<Value>> {
    let Some(mut row) = review_row(db, history, id)? else {
        return Ok(None);
    };
    let findings = rows(
        db,
        "SELECT severity, title, path, line FROM findings WHERE review = ?1 ORDER BY rowid",
        [id],
        |r| {
            Ok(json!({
                "severity": r.get::<_, String>(0)?,
                "title": r.get::<_, String>(1)?,
                "path": r.get::<_, String>(2)?,
                "line": r.get::<_, Option<u32>>(3)?,
            }))
        },
    )?;
    row["stages"] = stages(db, id)?.into();
    row["findings"] = findings.into();
    Ok(Some(row))
}

/// How many jobs the history knows in each state.
pub struct Totals {
    pub working: u64,
    pub delayed: u64,
    pub dead: u64,
    pub recent_dead: u64,
    pub failed_reviews: u64,
    pub events: u64,
}

pub fn totals(db: &Connection) -> Result<Totals> {
    db.query_row(
        "SELECT
           (SELECT COUNT(*) FROM deliveries WHERE status = 'processing'),
           (SELECT COUNT(*) FROM deliveries WHERE status = 'retrying'),
           (SELECT COUNT(*) FROM deliveries WHERE status = 'dead'),
           (SELECT COUNT(*) FROM deliveries WHERE status = 'dead' AND finished_at > ?1),
           (SELECT COUNT(*) FROM reviews WHERE status = 'failed'),
           (SELECT COUNT(*) FROM events)",
        [now_ms() - HOUR],
        |r| {
            let count = |i| r.get::<_, i64>(i).map(i64::unsigned_abs);
            Ok(Totals {
                working: count(0)?,
                delayed: count(1)?,
                dead: count(2)?,
                recent_dead: count(3)?,
                failed_reviews: count(4)?,
                events: count(5)?,
            })
        },
    )
}

/// Finished and failed jobs in each of the last 24 hours, oldest first.
pub fn hours(db: &Connection) -> Result<Value> {
    let from = now_ms() - DAY;
    let mut hours = [(0, 0); 24];
    let found = rows(
        db,
        "SELECT (finished_at - ?1) / ?2, SUM(status NOT IN ('dead', 'failed')),
                SUM(status IN ('dead', 'failed'))
         FROM deliveries WHERE finished_at >= ?1 GROUP BY 1",
        [from, HOUR],
        |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, i64>(2)?,
            ))
        },
    )?;
    for (hour, done, failed) in found {
        let slot = &mut hours[hour.clamp(0, 23) as usize];
        *slot = (slot.0 + done, slot.1 + failed);
    }
    let hour = |(i, (done, failed)): (usize, &(i64, i64))| json!({"from": from + i as i64 * HOUR, "done": done, "failed": failed});
    Ok(hours.iter().enumerate().map(hour).collect())
}

/// When the last webhook arrived and the last job finished.
pub fn latest(db: &Connection) -> Result<(Option<i64>, Option<i64>)> {
    db.query_row(
        "SELECT MAX(received_at), MAX(finished_at) FROM deliveries",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
}

/// How the last summary went: `None` before the first, then its failure if it had one.
pub fn last_summary(db: &Connection) -> Result<Option<Option<Failure>>> {
    db.query_row(
        "SELECT a.error FROM attempts a JOIN steps s
           ON s.delivery = a.delivery AND s.round = a.round AND s.n = a.n AND s.key = 'backend'
         WHERE a.finished_at IS NOT NULL AND a.error IS NOT ?1
         ORDER BY a.finished_at DESC LIMIT 1",
        [crate::failure::INTERRUPTED.kind],
        |r| {
            let kind: Option<String> = r.get(0)?;
            Ok(kind.map(|kind| Failure::named(&kind)))
        },
    )
    .optional()
}

/// Jobs in one state, with when they were first and last tried.
pub fn stuck_jobs(db: &Connection, history: &History, status: &str) -> Result<Vec<Value>> {
    let found = rows(
        db,
        "SELECT d.id, MIN(a.started_at), MAX(a.finished_at)
         FROM deliveries d LEFT JOIN attempts a ON a.delivery = d.id
         WHERE d.status = ?1 GROUP BY d.id ORDER BY 3 DESC LIMIT 500",
        [status],
        |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, Option<i64>>(1)?,
                r.get::<_, Option<i64>>(2)?,
            ))
        },
    )?;
    let mut items = Vec::new();
    for (id, first, last) in found {
        if let Some(mut row) = webhook_row(db, history, &id)? {
            row["first_attempt_at"] = first.into();
            row["last_attempt_at"] = last.into();
            items.push(row);
        }
    }
    Ok(items)
}

pub fn failed_reviews(db: &Connection, history: &History) -> Result<Vec<Value>> {
    let ids = ids(
        db,
        "SELECT id FROM reviews WHERE status = 'failed' ORDER BY started_at DESC LIMIT 500",
    )?;
    ids.iter()
        .filter_map(|id| review_row(db, history, id).transpose())
        .collect()
}

pub fn events(db: &Connection) -> Result<Vec<Value>> {
    rows(
        db,
        "SELECT at, kind, text FROM events ORDER BY rowid DESC LIMIT 500",
        [],
        |r| {
            Ok(json!({
                "at": r.get::<_, i64>(0)?,
                "kind": r.get::<_, String>(1)?,
                "text": r.get::<_, String>(2)?,
            }))
        },
    )
}

fn stats(r: &Row<'_>) -> Result<Value> {
    Ok(json!({
        "ok": r.get::<_, Option<i64>>(0)?.unwrap_or(0),
        "failed": r.get::<_, Option<i64>>(1)?.unwrap_or(0),
        "avg_ms": r.get::<_, Option<f64>>(2)?,
    }))
}

pub fn summary_stats(db: &Connection, within: i64) -> Result<Value> {
    db.query_row(
        "SELECT SUM(status = 'posted'), SUM(status IN ('dead', 'failed')),
                AVG(iif(status = 'posted', finished_at - started_at, NULL))
         FROM deliveries WHERE received_at > ?1 AND finished_at IS NOT NULL",
        [now_ms() - within],
        stats,
    )
}

pub fn review_agents(db: &Connection, agents: &BTreeMap<String, String>) -> Result<Vec<Value>> {
    let week = now_ms() - 7 * DAY;
    let mut found = Vec::new();
    for (name, command) in agents {
        let last = db
            .query_row(
                "SELECT id, started_at, error FROM reviews
                 WHERE agent = ?1 AND finished_at IS NOT NULL ORDER BY started_at DESC LIMIT 1",
                [name],
                |r| {
                    let error: Option<String> = r.get(2)?;
                    Ok(json!({
                        "id": r.get::<_, String>(0)?,
                        "at": r.get::<_, i64>(1)?,
                        "error": failure(error),
                    }))
                },
            )
            .optional()?;
        let args = params![name, week];
        let mut used = db.query_row(
            "SELECT SUM(status = 'done'), SUM(status = 'failed'),
                    AVG(iif(status = 'done', finished_at - started_at, NULL)), COUNT(*)
             FROM reviews WHERE agent = ?1 AND started_at > ?2",
            args,
            |r| Ok((stats(r)?, r.get::<_, i64>(3)?)),
        )?;
        used.0["count"] = used.1.into();
        let counts = db.query_row(
            "SELECT TOTAL(critical), TOTAL(major), TOTAL(minor)
             FROM reviews WHERE agent = ?1 AND started_at > ?2",
            args,
            |r| {
                let count = |i| r.get::<_, f64>(i).map(|n| n as i64);
                Ok(json!({"critical": count(0)?, "major": count(1)?, "minor": count(2)?}))
            },
        )?;
        found.push(json!({
            "name": name,
            "command": command,
            "last": last,
            "week": used.0,
            "counts": counts,
        }));
    }
    Ok(found)
}

/// The last finished review of each pull request: its ID and agent, by repository and number.
pub fn last_reviews(db: &Connection) -> Result<HashMap<(String, i64), (String, String)>> {
    let found = rows(
        db,
        "SELECT lower(repo), pr, id, agent FROM reviews WHERE status = 'done' ORDER BY finished_at",
        [],
        |r| Ok(((r.get(0)?, r.get(1)?), (r.get(2)?, r.get(3)?))),
    )?;
    Ok(found.into_iter().collect())
}

pub fn audit(db: &Connection, operator: &str, action: &str, within: i64) -> Result<Value> {
    let items = rows(
        db,
        "SELECT at, operator, action, target, result, ip FROM audit
         WHERE (?1 = '' OR operator = ?1) AND (?2 = '' OR action = ?2) AND at > ?3
         ORDER BY rowid DESC LIMIT 500",
        params![operator, action, now_ms().saturating_sub(within)],
        |r| {
            Ok(json!({
                "at": r.get::<_, i64>(0)?,
                "operator": r.get::<_, String>(1)?,
                "action": r.get::<_, String>(2)?,
                "target": r.get::<_, String>(3)?,
                "result": r.get::<_, String>(4)?,
                "ip": r.get::<_, String>(5)?,
            }))
        },
    )?;
    let any: bool = db.query_row("SELECT EXISTS(SELECT 1 FROM audit)", [], |r| r.get(0))?;
    Ok(json!({"items": items, "any": any}))
}

#[cfg(test)]
mod tests {
    use super::pull_request;

    #[test]
    fn a_pull_request_is_found_by_name_or_address() {
        for (text, expected) in [
            ("o/r#12", Some(("o/r", 12))),
            (" https://github.com/o/r/pull/12/files ", Some(("o/r", 12))),
            ("o/r/x#12", None),
            ("#12", None),
            ("o/r#", None),
            ("é#1", None),
        ] {
            assert_eq!(pull_request(text), expected, "{text}");
        }
    }
}
