//! The `/prs` capability: shows open pull requests as a card with pages, or as suggestions.

use crate::activity::Snapshot;
use crate::card::{Card, Tone};
use crate::lang::Lang;
use crate::ports::{CiState, OpenPr, RepoPrs};

const MAX_TITLE_CHARS: usize = 80;
const PRS_PER_PAGE: usize = 5;
/// Discord's limits for suggested option values.
const MAX_CHOICES: usize = 25;
const CHOICE_CHARS: usize = 100;

/// Makes untrusted text inert: one line, no markdown, mentions or automatic links.
pub(crate) fn plain(text: &str) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut out = String::new();
    for (i, c) in line.chars().enumerate() {
        if i + 1 == MAX_TITLE_CHARS && line.chars().count() > MAX_TITLE_CHARS {
            out.push('…');
            break;
        }
        if r"\*_~`|<>[]()#@:".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// Whether the bot is reviewing the PR, already did, or should do it again.
fn review_status(repo: &str, pr: &OpenPr, activity: &Snapshot, lang: Lang) -> String {
    let t = |en, es| lang.pick(en, es);
    let running = activity
        .running
        .iter()
        .find(|r| r.pr.number == pr.number && r.pr.repo.eq_ignore_ascii_case(repo));
    if let Some(r) = running {
        return format!(
            "⏳ {} {} {} · {} <t:{}:R>",
            r.agent,
            t("is", "está"),
            r.stage.doing(lang),
            t("started", "empezó"),
            r.since
        );
    }
    let reviewed = t("Reviewed", "Revisado");
    match &pr.last_review {
        Some(r) if r.current => format!("✅ [{reviewed}]({}) <t:{}:R>", r.url, r.at),
        Some(r) => format!(
            "🔄 [{reviewed}]({}) <t:{}:R>, {}",
            r.url,
            r.at,
            t("new commits since", "con commits nuevos desde entonces")
        ),
        None => t("⚪ Not reviewed", "⚪ Sin revisar").into(),
    }
}

/// Two small lines under the title keep the list easy to scan.
/// The title stays outside the link: Discord shows escapes literally inside link text.
fn pr_lines(repo: &str, pr: &OpenPr, activity: &Snapshot, lang: Lang) -> String {
    let t = |en, es| lang.pick(en, es);
    let ci = match pr.ci {
        CiState::Passing => t(" · 🟢 CI passing", " · 🟢 CI en verde"),
        CiState::Failing => t(" · 🔴 CI failing", " · 🔴 CI fallando"),
        CiState::Pending => t(" · 🟡 CI pending", " · 🟡 CI pendiente"),
        CiState::Unknown => "",
    };
    format!(
        "**[#{}]({})** {}\n-# {} · <t:{}:R>{}{ci}\n-# {}\n\n",
        pr.number,
        pr.url,
        plain(&pr.title),
        plain(&pr.author),
        pr.created_at,
        if pr.draft {
            t(" · draft", " · borrador")
        } else {
            ""
        },
        review_status(repo, pr, activity, lang),
    )
}

/// The repository's pull request page, taken from a PR link so it also works on GitHub Enterprise.
fn header(repo: &RepoPrs, pr: &OpenPr, lang: Lang) -> String {
    let open = lang.pick("open", "abiertos");
    match pr.url.rsplit_once("/pull/") {
        Some((base, _)) => format!(
            "### [{}]({base}/pulls) · {} {open}\n",
            repo.repo, repo.total
        ),
        None => format!("### {} · {} {open}\n", plain(&repo.repo), repo.total),
    }
}

/// `page` starts at 0 and is clamped, because PRs may close while the card is open.
/// `unreadable` counts the app installations whose pull requests could not be read.
pub fn card(
    repos: &[RepoPrs],
    page: usize,
    activity: &Snapshot,
    unreadable: usize,
    lang: Lang,
) -> Card {
    let t = |en, es| lang.pick(en, es);
    let all: Vec<_> = repos
        .iter()
        .flat_map(|repo| repo.prs.iter().map(move |pr| (repo, pr)))
        .collect();
    let last = all.len().saturating_sub(1) / PRS_PER_PAGE;
    let page = page.min(last);
    let mut text = String::new();
    let mut current = "";
    for (repo, pr) in all.iter().skip(page * PRS_PER_PAGE).take(PRS_PER_PAGE) {
        if repo.repo != current {
            text.push_str(&header(repo, pr, lang));
            current = &repo.repo;
        }
        text.push_str(&pr_lines(&repo.repo, pr, activity, lang));
    }
    if all.is_empty() && unreadable > 0 {
        text.push_str(t(
            "None in the repositories that could be read.",
            "Ninguno en los repositorios que se pudieron leer.",
        ));
    } else if all.is_empty() {
        text.push_str(t(
            "None in the repositories where the GitHub App is installed.",
            "Ninguno en los repositorios donde está instalada la GitHub App.",
        ));
    }
    let total: usize = repos.iter().map(|r| r.total).sum();
    // In the footer, so it never takes room from the listed pull requests.
    let mut footer = Vec::new();
    match unreadable {
        0 => {}
        1 => footer.push(t(
            "⚠️ 1 installation of the GitHub App could not be read, its pull requests are missing; check the bot logs",
            "⚠️ No se pudo leer 1 instalación de la GitHub App, faltan sus pull requests; revisa los logs del bot",
        ).into()),
        n => footer.push(lang.pick(
            format!("⚠️ {n} installations of the GitHub App could not be read, their pull requests are missing; check the bot logs"),
            format!("⚠️ No se pudieron leer {n} instalaciones de la GitHub App, faltan sus pull requests; revisa los logs del bot"),
        )),
    }
    if last > 0 {
        let (word, of) = lang.pick(("Page", "of"), ("Página", "de"));
        footer.push(format!("{word} {} {of} {}", page + 1, last + 1));
    }
    if repos.len() > 1 {
        let (open, repositories) =
            lang.pick(("open in", "repositories"), ("abiertos en", "repositorios"));
        footer.push(format!("{total} {open} {} {repositories}", repos.len()));
    }
    if total > all.len() {
        footer.push(
            t(
                "only the oldest of each are listed",
                "solo se listan los más antiguos de cada uno",
            )
            .into(),
        );
    }
    let tone = if unreadable > 0 {
        Tone::Warning
    } else {
        Tone::Info
    };
    let title = t("Open pull requests", "Pull requests abiertos");
    let mut card = Card::new(tone, title, text).footer(footer.join(" · "));
    if last > 0 {
        let previous = page.saturating_sub(1);
        card = card
            .press(
                t("Previous", "Anterior"),
                format!("prs:previous:{previous}"),
                page > 0,
            )
            .press(
                t("Next", "Siguiente"),
                format!("prs:next:{}", page + 1),
                page < last,
            );
    }
    card.press(
        t("Refresh", "Actualizar"),
        format!("prs:refresh:{page}"),
        true,
    )
}

/// Up to 25 open PRs matching every typed word, as (label, `owner/repo#number`).
pub fn suggest(repos: &[RepoPrs], typed: &str) -> Vec<(String, String)> {
    let words: Vec<_> = typed.split_whitespace().map(str::to_lowercase).collect();
    let mut out = Vec::new();
    for repo in repos {
        let name = repo.repo.rsplit('/').next().unwrap_or(&repo.repo);
        for pr in &repo.prs {
            let value = format!("{}#{}", repo.repo, pr.number);
            let text = format!("{value} {} {}", pr.title, pr.author).to_lowercase();
            if value.chars().count() <= CHOICE_CHARS && words.iter().all(|w| text.contains(w)) {
                let label = format!("{name}#{} {}", pr.number, pr.title);
                out.push((label.chars().take(CHOICE_CHARS).collect(), value));
            }
        }
    }
    out.truncate(MAX_CHOICES);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::activity::{Activity, Stage};
    use crate::card::Button;
    use crate::ports::LastReview;
    use crate::review::PrRef;

    fn pr(number: u64, title: &str) -> OpenPr {
        OpenPr {
            number,
            title: title.into(),
            url: format!("https://github.com/o/r/pull/{number}"),
            author: "ana".into(),
            draft: false,
            created_at: 86_400,
            ci: CiState::Passing,
            last_review: None,
        }
    }

    fn repo(name: &str, prs: Vec<OpenPr>) -> RepoPrs {
        RepoPrs {
            repo: name.into(),
            total: prs.len(),
            prs,
        }
    }

    fn text(repos: &[RepoPrs]) -> String {
        card(repos, 0, &Snapshot::default(), 0, Lang::En).text
    }

    /// Labels of the buttons that can be pressed, with their IDs.
    fn enabled(card: &Card) -> Vec<String> {
        let ids = card.buttons.iter().filter_map(|b| match b {
            Button::Press { id, enabled, .. } => enabled.then(|| id.clone()),
            Button::Link { .. } => None,
        });
        ids.collect()
    }

    #[test]
    fn shows_number_title_author_age_ci_and_draft() {
        let draft = OpenPr {
            draft: true,
            ci: CiState::Unknown,
            ..pr(8, "Second")
        };
        assert_eq!(
            text(&[repo("o/r", vec![pr(7, "First"), draft])]),
            "### [o/r](https://github.com/o/r/pulls) · 2 open\n\
             **[#7](https://github.com/o/r/pull/7)** First\n\
             -# ana · <t:86400:R> · 🟢 CI passing\n-# ⚪ Not reviewed\n\n\
             **[#8](https://github.com/o/r/pull/8)** Second\n\
             -# ana · <t:86400:R> · draft\n-# ⚪ Not reviewed\n\n"
        );
    }

    #[test]
    fn shows_whether_each_pr_was_reviewed_or_is_being_reviewed() {
        let reviewed = |current| OpenPr {
            last_review: Some(LastReview {
                url: "https://x/review".into(),
                at: 5,
                current,
            }),
            ..pr(1, "t")
        };
        let of = |pr: OpenPr, activity: &Activity| {
            let text = card(
                &[repo("o/r", vec![pr])],
                0,
                &activity.snapshot(),
                0,
                Lang::En,
            )
            .text;
            text.trim_end().lines().last().unwrap().to_owned()
        };
        let activity = Activity::new();
        assert_eq!(
            of(reviewed(true), &activity),
            "-# ✅ [Reviewed](https://x/review) <t:5:R>"
        );
        assert_eq!(
            of(reviewed(false), &activity),
            "-# 🔄 [Reviewed](https://x/review) <t:5:R>, new commits since"
        );
        let same = PrRef {
            repo: "O/R".into(),
            number: 1,
        };
        let job = activity.start("codex", &same);
        job.stage(Stage::Reviewing);
        assert!(
            of(reviewed(true), &activity)
                .starts_with("-# ⏳ codex is looking for problems · started <t:")
        );
    }

    #[test]
    fn says_so_when_there_is_nothing_open() {
        let empty = card(&[], 3, &Snapshot::default(), 0, Lang::En);
        assert_eq!(
            empty.text,
            "None in the repositories where the GitHub App is installed."
        );
        assert_eq!(empty.footer, "");
        assert_eq!(enabled(&empty), ["prs:refresh:0"]);
    }

    #[test]
    fn pages_cover_every_pr_once_and_repeat_the_repository() {
        let first = repo("o/a", (1..=6).map(|n| pr(n, "t")).collect());
        let second = RepoPrs {
            total: 90,
            ..repo("o/b", (7..=11).map(|n| pr(n, "t")).collect())
        };
        let repos = [first, second];
        let page = |n| card(&repos, n, &Snapshot::default(), 0, Lang::En);
        let numbers = |card: &Card| -> Vec<u64> {
            let starts = card.text.lines().filter_map(|l| l.strip_prefix("**[#"));
            starts
                .map(|l| l.split(']').next().unwrap().parse().unwrap())
                .collect()
        };
        assert_eq!(numbers(&page(0)), [1, 2, 3, 4, 5]);
        assert_eq!(numbers(&page(1)), [6, 7, 8, 9, 10]);
        assert_eq!(numbers(&page(2)), [11]);
        assert_eq!(page(9), page(2), "a page that no longer exists");
        assert!(page(1).text.contains("[o/a]") && page(1).text.contains("[o/b]"));
        assert_eq!(
            page(0).footer,
            "Page 1 of 3 · 96 open in 2 repositories · only the oldest of each are listed"
        );
        assert_eq!(enabled(&page(0)), ["prs:next:1", "prs:refresh:0"]);
        assert_eq!(
            enabled(&page(1)),
            ["prs:previous:0", "prs:next:2", "prs:refresh:1"]
        );
        assert_eq!(enabled(&page(2)), ["prs:previous:1", "prs:refresh:2"]);
    }

    #[test]
    fn untrusted_titles_cannot_ping_format_or_link() {
        let out = text(&[repo(
            "o/r",
            vec![pr(1, "**x** <@1> [a](https://evil)\n# big `c`")],
        )]);
        assert_eq!(
            out.trim_end().lines().count(),
            4,
            "the title stays on one line"
        );
        assert!(out.contains(r"\*\*x\*\* \<\@1\> \[a\]\(https\://evil\) \# big \`c\`"));
    }

    #[test]
    fn long_titles_are_cut() {
        let out = text(&[repo("o/r", vec![pr(1, &"é".repeat(200))])]);
        assert!(out.contains(&format!("** {}…\n", "é".repeat(79))));
    }

    #[test]
    fn suggestions_match_every_word_in_any_field() {
        let repos = [
            repo("o/api", vec![pr(1, "Fix login"), pr(2, "Add search")]),
            repo("o/web", vec![pr(3, "Fix search")]),
        ];
        let values = |typed: &str| -> Vec<String> {
            suggest(&repos, typed).into_iter().map(|s| s.1).collect()
        };
        assert_eq!(values(""), ["o/api#1", "o/api#2", "o/web#3"]);
        assert_eq!(values("SEARCH fix"), ["o/web#3"]);
        assert_eq!(values("api#2"), ["o/api#2"]);
        assert_eq!(values("ana login"), ["o/api#1"]);
        assert!(values("nothing").is_empty());
        assert_eq!(suggest(&repos, "login")[0].0, "api#1 Fix login");
    }

    #[test]
    fn suggestions_stay_within_discord_limits() {
        let long = repo("o/r", (1..=30).map(|n| pr(n, &"é".repeat(200))).collect());
        let huge_name = repo(&format!("o/{}", "r".repeat(100)), vec![pr(1, "x")]);
        let out = suggest(&[huge_name, long], "");
        assert_eq!(out.len(), 25);
        assert!(
            out.iter()
                .all(|(l, v)| l.chars().count() <= 100 && v.chars().count() <= 100)
        );
    }

    #[test]
    fn the_list_speaks_the_language_of_whoever_asked() {
        let activity = Activity::new();
        let job = activity.start(
            "codex",
            &PrRef {
                repo: "o/r".into(),
                number: 7,
            },
        );
        job.stage(Stage::Reviewing);
        let repos = [repo("o/r", vec![pr(7, "First")])];
        let es = card(&repos, 0, &activity.snapshot(), 0, Lang::Es);
        assert_eq!(es.title, "Pull requests abiertos");
        assert!(es.text.contains("· 1 abiertos\n"), "{}", es.text);
        assert!(
            es.text
                .contains("⏳ codex está buscando problemas · empezó <t:"),
            "{}",
            es.text
        );
        let en = card(&repos, 0, &activity.snapshot(), 0, Lang::En);
        assert!(
            en.text
                .contains("⏳ codex is looking for problems · started <t:")
        );
        assert_eq!(en.title, "Open pull requests");
    }

    #[test]
    fn missing_installations_are_named_and_never_look_like_an_empty_list() {
        let partial = card(
            &[repo("o/r", vec![pr(7, "First")])],
            0,
            &Snapshot::default(),
            1,
            Lang::En,
        );
        assert_eq!(partial.tone, Tone::Warning);
        assert!(partial.footer.starts_with(
            "⚠️ 1 installation of the GitHub App could not be read, its pull requests are missing"
        ));
        assert!(partial.text.contains("First"));

        let none_readable = card(&[], 0, &Snapshot::default(), 2, Lang::En);
        assert!(none_readable.footer.starts_with("⚠️ 2 installations"));
        assert_eq!(
            none_readable.text,
            "None in the repositories that could be read."
        );

        let empty = card(&[], 0, &Snapshot::default(), 0, Lang::En);
        assert_eq!(empty.tone, Tone::Info);
        assert_eq!(
            empty.text,
            "None in the repositories where the GitHub App is installed."
        );
    }
}
