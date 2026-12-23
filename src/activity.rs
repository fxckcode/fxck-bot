//! What the bot is doing now and did lately. Kept in memory: it starts empty on each restart.

use std::fmt::Write as _;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use tokio::sync::watch;

use crate::card::{Card, Tone};
use crate::lang::{Lang, Text};
use crate::review::PrRef;

const KEPT_RESULTS: usize = 5;

/// Steps of a review, in order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Stage {
    Reading,
    Reviewing,
    /// Trying to refute this many findings.
    Checking(usize),
    Publishing,
}

impl Stage {
    /// Its name in the history.
    pub fn key(self) -> &'static str {
        match self {
            Self::Reading => "reading",
            Self::Reviewing => "reviewing",
            Self::Checking(_) => "checking",
            Self::Publishing => "publishing",
        }
    }

    /// What is happening, for lists with one line per review.
    pub fn doing(self, lang: Lang) -> String {
        match (self, lang) {
            (Self::Reading, Lang::En) => "reading the pull request".into(),
            (Self::Reading, Lang::Es) => "leyendo el pull request".into(),
            (Self::Reviewing, Lang::En) => "looking for problems".into(),
            (Self::Reviewing, Lang::Es) => "buscando problemas".into(),
            (Self::Checking(1), Lang::En) => "trying to refute 1 finding".into(),
            (Self::Checking(1), Lang::Es) => "intentando refutar 1 hallazgo".into(),
            (Self::Checking(n), Lang::En) => format!("trying to refute {n} findings"),
            (Self::Checking(n), Lang::Es) => format!("intentando refutar {n} hallazgos"),
            (Self::Publishing, Lang::En) => "publishing on GitHub".into(),
            (Self::Publishing, Lang::Es) => "publicando en GitHub".into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Running {
    id: u64,
    pub agent: String,
    pub pr: PrRef,
    pub stage: Stage,
    /// Unix seconds.
    pub since: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finished {
    agent: String,
    pr: PrRef,
    /// Finding counts and review URL, or why it failed.
    result: Result<(Text, String), Text>,
    at: i64,
}

#[derive(Debug, Clone, Default)]
pub struct Snapshot {
    pub running: Vec<Running>,
    /// Newest first.
    pub finished: Vec<Finished>,
}

pub fn unix_now() -> i64 {
    let elapsed = SystemTime::now().duration_since(UNIX_EPOCH);
    elapsed.map_or(0, |d| d.as_secs().try_into().unwrap_or(i64::MAX))
}

pub struct Activity {
    started_at: i64,
    next_id: AtomicU64,
    state: watch::Sender<Snapshot>,
}

impl Activity {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            started_at: unix_now(),
            next_id: AtomicU64::new(0),
            state: watch::Sender::new(Snapshot::default()),
        })
    }

    pub fn snapshot(&self) -> Snapshot {
        self.state.borrow().clone()
    }

    /// Wakes up on every change.
    pub fn watch(&self) -> watch::Receiver<Snapshot> {
        self.state.subscribe()
    }

    /// Shows a review as running until the returned job finishes or is dropped.
    pub fn start(self: &Arc<Self>, agent: &str, pr: &PrRef) -> Job {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        self.state.send_modify(|s| {
            s.running.push(Running {
                id,
                agent: agent.into(),
                pr: pr.clone(),
                stage: Stage::Reading,
                since: unix_now(),
            });
        });
        Job {
            activity: self.clone(),
            id,
        }
    }

    pub fn card(&self, agents: &[String], lang: Lang) -> Card {
        let state = self.snapshot();
        let t = |en, es| lang.pick(en, es);
        let mut text = format!(
            "{} <t:{}:R>\n",
            t("Online since", "En línea desde"),
            self.started_at
        );
        let agents = if agents.is_empty() {
            t("none configured", "ninguno configurado").into()
        } else {
            agents.join(", ")
        };
        let _ = write!(
            text,
            "{}: {agents}\n\n**{}**\n",
            t("Review agents", "Agentes de review"),
            t("Reviewing now", "Revisando ahora")
        );
        if state.running.is_empty() {
            text.push_str(t("Nothing running.\n", "Nada en curso.\n"));
        }
        for r in &state.running {
            let _ = writeln!(
                text,
                "⏳ {}#{} · **{}** {} {} · {} <t:{}:R>",
                r.pr.repo,
                r.pr.number,
                r.agent,
                t("is", "está"),
                r.stage.doing(lang),
                t("started", "empezó"),
                r.since
            );
        }
        let _ = write!(text, "\n**{}**\n", t("Latest reviews", "Últimas reviews"));
        if state.finished.is_empty() {
            text.push_str(t(
                "None since the bot started.\n",
                "Ninguna desde que arrancó el bot.\n",
            ));
        }
        for f in &state.finished {
            let name = format!("{}#{}", f.pr.repo, f.pr.number);
            let _ = match &f.result {
                Ok((counts, url)) => writeln!(
                    text,
                    "✅ [{name}]({url}) · **{}** · {} · <t:{}:R>",
                    f.agent,
                    counts.get(lang),
                    f.at
                ),
                Err(why) => writeln!(
                    text,
                    "❌ {name} · **{}** · {} · <t:{}:R>",
                    f.agent,
                    why.get(lang),
                    f.at
                ),
            };
        }
        Card::new(Tone::Info, t("Bot status", "Estado del bot"), text)
    }
}

pub struct Job {
    activity: Arc<Activity>,
    id: u64,
}

impl Job {
    /// Unique across restarts, unlike the number of the job.
    pub fn history_id(&self) -> String {
        format!("review-{:x}-{}", self.activity.started_at, self.id)
    }

    pub fn stage(&self, stage: Stage) {
        self.activity.state.send_modify(|s| {
            if let Some(r) = s.running.iter_mut().find(|r| r.id == self.id) {
                r.stage = stage;
            }
        });
    }

    pub fn finish(self, result: Result<(Text, String), Text>) {
        self.activity.state.send_modify(|s| {
            if let Some(i) = s.running.iter().position(|r| r.id == self.id) {
                let Running { agent, pr, .. } = s.running.remove(i);
                let at = unix_now();
                s.finished.insert(
                    0,
                    Finished {
                        agent,
                        pr,
                        result,
                        at,
                    },
                );
                s.finished.truncate(KEPT_RESULTS);
            }
        });
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        // Already gone after finish(). Otherwise the review was cancelled.
        self.activity.state.send_if_modified(|s| {
            let before = s.running.len();
            s.running.retain(|r| r.id != self.id);
            s.running.len() != before
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pr(number: u64) -> PrRef {
        PrRef {
            repo: "o/r".into(),
            number,
        }
    }

    #[test]
    fn a_job_is_listed_until_it_finishes_or_is_dropped() {
        let activity = Activity::new();
        let first = activity.start("codex", &pr(1));
        let second = activity.start("claude", &pr(2));
        first.stage(Stage::Checking(2));
        let running = activity.snapshot().running;
        assert_eq!((running.len(), running[0].stage), (2, Stage::Checking(2)));
        first.finish(Ok((Text::new("1 major", "1 mayor"), "https://x/1".into())));
        drop(second);
        let state = activity.snapshot();
        assert!(state.running.is_empty());
        assert_eq!(state.finished.len(), 1, "a cancelled review has no result");
    }

    #[test]
    fn only_the_latest_results_are_kept() {
        let activity = Activity::new();
        for n in 1..=7 {
            activity
                .start("codex", &pr(n))
                .finish(Err(Text::new("why", "por qué")));
        }
        let kept: Vec<_> = activity.snapshot().finished;
        let numbers: Vec<_> = kept.iter().map(|f| f.pr.number).collect();
        assert_eq!(numbers, [7, 6, 5, 4, 3]);
    }

    #[tokio::test]
    async fn watchers_wake_up_on_every_change() {
        let activity = Activity::new();
        let mut changes = activity.watch();
        let job = activity.start("codex", &pr(1));
        changes.changed().await.unwrap();
        job.stage(Stage::Publishing);
        changes.changed().await.unwrap();
        drop(job);
        changes.changed().await.unwrap();
        assert!(!changes.has_changed().unwrap());
    }

    #[test]
    fn the_status_card_shows_running_and_finished_reviews() {
        let activity = Activity::new();
        let text = activity.card(&[], Lang::En).text;
        assert!(text.contains("none configured") && text.contains("Nothing running."));
        assert!(text.contains("None since the bot started."));

        let done = activity.start("claude", &pr(1));
        done.finish(Ok((Text::new("1 major", "1 mayor"), "https://x/1".into())));
        activity
            .start("agy", &pr(2))
            .finish(Err(Text::new("No quota.", "Sin cuota.")));
        let job = activity.start("codex", &pr(3));
        job.stage(Stage::Checking(1));
        let agents = ["claude".to_owned(), "codex".to_owned()];
        let text = activity.card(&agents, Lang::En).text;
        for expected in [
            "Review agents: claude, codex\n",
            "⏳ o/r#3 · **codex** is trying to refute 1 finding · started <t:",
            "✅ [o/r#1](https://x/1) · **claude** · 1 major · <t:",
            "❌ o/r#2 · **agy** · No quota. · <t:",
        ] {
            assert!(text.contains(expected), "{expected}\n{text}");
        }

        let text = activity.card(&agents, Lang::Es).text;
        for expected in [
            "Agentes de review: claude, codex\n",
            "⏳ o/r#3 · **codex** está intentando refutar 1 hallazgo · empezó <t:",
            "✅ [o/r#1](https://x/1) · **claude** · 1 mayor · <t:",
            "❌ o/r#2 · **agy** · Sin cuota. · <t:",
        ] {
            assert!(text.contains(expected), "{expected}\n{text}");
        }
    }
}
