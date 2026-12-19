//! The `/prs` capability: shows open pull requests as a chat message or as suggestions.

use std::fmt::Write;

use crate::ports::{CiState, OpenPr, RepoPrs};

/// Discord rejects messages above 2000 characters.
const MAX_CHARS: usize = 2_000;
/// Room kept for the "not shown" line.
const FOOTER_CHARS: usize = 60;
const MAX_TITLE_CHARS: usize = 80;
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

/// The title stays outside the link: Discord shows escapes literally inside link text.
/// No "opened" before the age: Discord writes it in the reader's language.
fn pr_line(pr: &OpenPr) -> String {
    let ci = match pr.ci {
        CiState::Passing => " · CI passing",
        CiState::Failing => " · CI failing",
        CiState::Pending => " · CI pending",
        CiState::Unknown => "",
    };
    format!(
        "- [#{}](<{}>) {} · {} · <t:{}:R>{ci}{}",
        pr.number,
        pr.url,
        plain(&pr.title),
        plain(&pr.author),
        pr.created_at,
        if pr.draft { " · draft" } else { "" },
    )
}

/// The repository's pull request page, taken from a PR link so it also works on GitHub Enterprise.
fn header(repo: &RepoPrs) -> String {
    let page = repo.prs.first().and_then(|pr| pr.url.rsplit_once("/pull/"));
    match page {
        Some((base, _)) => format!(
            "**[{}](<{base}/pulls>)** · {} open\n",
            repo.repo, repo.total
        ),
        None => format!("**{}** · {} open\n", plain(&repo.repo), repo.total),
    }
}

pub fn render(repos: &[RepoPrs]) -> String {
    if repos.is_empty() {
        return "No open pull requests in the repositories where the GitHub App is installed."
            .into();
    }
    let total: usize = repos.iter().map(|r| r.total).sum();
    let mut shown = 0;
    let mut out = String::new();
    'repos: for repo in repos {
        let mut header = header(repo);
        for pr in &repo.prs {
            let line = format!("{header}{}\n", pr_line(pr));
            if out.chars().count() + line.chars().count() > MAX_CHARS - FOOTER_CHARS {
                break 'repos;
            }
            out.push_str(&line);
            header.clear();
            shown += 1;
        }
    }
    if shown < total {
        let _ = write!(out, "…and {} more not shown.", total - shown);
    }
    out.trim_end().to_owned()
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

    fn pr(number: u64, title: &str) -> OpenPr {
        OpenPr {
            number,
            title: title.into(),
            url: format!("https://github.com/o/r/pull/{number}"),
            author: "ana".into(),
            draft: false,
            created_at: 86_400,
            ci: CiState::Passing,
        }
    }

    fn repo(name: &str, prs: Vec<OpenPr>) -> RepoPrs {
        RepoPrs {
            repo: name.into(),
            total: prs.len(),
            prs,
        }
    }

    #[test]
    fn shows_number_title_author_age_ci_and_draft() {
        let draft = OpenPr {
            draft: true,
            ci: CiState::Unknown,
            ..pr(8, "Second")
        };
        assert_eq!(
            render(&[repo("o/r", vec![pr(7, "First"), draft])]),
            "**[o/r](<https://github.com/o/r/pulls>)** · 2 open\n\
             - [#7](<https://github.com/o/r/pull/7>) First · ana · <t:86400:R> · CI passing\n\
             - [#8](<https://github.com/o/r/pull/8>) Second · ana · <t:86400:R> · draft"
        );
    }

    #[test]
    fn says_so_when_there_is_nothing_open() {
        assert_eq!(
            render(&[]),
            "No open pull requests in the repositories where the GitHub App is installed."
        );
    }

    #[test]
    fn untrusted_titles_cannot_ping_format_or_link() {
        let out = render(&[repo(
            "o/r",
            vec![pr(1, "**x** <@1> [a](https://evil)\n# big `c`")],
        )]);
        assert_eq!(out.lines().count(), 2, "the title stays on one line");
        assert!(out.contains(r"\*\*x\*\* \<\@1\> \[a\]\(https\://evil\) \# big \`c\`"));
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
    fn long_titles_are_cut() {
        let out = render(&[repo("o/r", vec![pr(1, &"é".repeat(200))])]);
        assert!(out.contains(&format!(") {}… ·", "é".repeat(79))));
    }

    #[test]
    fn a_long_list_fits_in_a_message_and_counts_what_is_missing() {
        let prs: Vec<_> = (1..=50).map(|n| pr(n, &"*".repeat(80))).collect();
        let many = RepoPrs {
            total: 120,
            ..repo("o/r", prs)
        };
        let out = render(&[many, repo("z/z", vec![pr(1, "last")])]);
        assert!(out.chars().count() <= MAX_CHARS);
        let shown = out.matches("- [#").count();
        assert!(shown > 0);
        assert!(out.ends_with(&format!("\n…and {} more not shown.", 121 - shown)));
        assert!(!out.contains("z/z"), "no header without a PR under it");
    }
}
