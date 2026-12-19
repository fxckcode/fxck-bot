//! Finds code quoted by a model in a unified diff, so claims without real code can be discarded.

use std::collections::HashMap;
use std::fmt::Write;

/// Quotes with fewer letters and digits appear by chance, so they must match whole lines.
const MIN_QUOTE_CHARS: usize = 8;

#[derive(Default)]
struct FileLines {
    /// Added and unchanged lines, with their number in the new file.
    new: Vec<(u32, String)>,
    /// Removed and unchanged lines, with their number in the old file.
    old: Vec<(u32, String)>,
}

pub struct NumberedDiff {
    /// The diff with new-file line numbers in front of added and unchanged lines.
    pub text: String,
    files: HashMap<String, FileLines>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    /// A line of the new file that GitHub accepts comments on.
    Line(u32),
    /// Code this change removes.
    Removed,
}

/// `@@ -a,b +c,d @@` as ((old start, old count), (new start, new count)).
fn hunk(line: &str) -> Option<((u32, u32), (u32, u32))> {
    let (ranges, _) = line.strip_prefix("@@ -")?.split_once(" @@")?;
    let (old, new) = ranges.split_once(" +")?;
    let range = |s: &str| -> Option<(u32, u32)> {
        let (start, count) = s.split_once(',').unwrap_or((s, "1"));
        Some((start.parse().ok()?, count.parse().ok()?))
    };
    Some((range(old)?, range(new)?))
}

fn squeeze(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Removes what a model may copy from the numbered diff: the line number and the `+` or `-`.
fn without_markers(line: &str) -> &str {
    let line = line.trim_start();
    let line = line
        .trim_start_matches(|c: char| c.is_ascii_digit())
        .trim_start();
    line.strip_prefix(['+', '-']).unwrap_or(line)
}

/// Finds consecutive `lines` containing the `quote` lines and returns the line to comment on:
/// `hint` when it is one of them, otherwise the last one. When the quote appears several times,
/// the place closest to `hint` wins, or the first one without a hint.
fn find(lines: &[(u32, String)], quote: &[String], hint: Option<u32>) -> Option<u32> {
    let letters = quote.iter().flat_map(|l| l.chars());
    let short = letters.filter(|c| c.is_alphanumeric()).count() < MIN_QUOTE_CHARS;
    let lines: Vec<_> = lines.iter().filter(|(_, text)| !text.is_empty()).collect();
    let mut best: Option<(u32, u32)> = None;
    for window in lines.windows(quote.len()) {
        let matches = window.iter().zip(quote).all(|((_, text), quoted)| {
            if short {
                text == quoted
            } else {
                text.contains(quoted.as_str())
            }
        });
        if !matches {
            continue;
        }
        let quoted_hint = hint.filter(|h| window.iter().any(|(n, _)| n == h));
        let line = quoted_hint.unwrap_or(window[window.len() - 1].0);
        let distance = hint.map_or(0, |h| h.abs_diff(line));
        if best.is_none_or(|(closest, _)| distance < closest) {
            best = Some((distance, line));
        }
    }
    best.map(|(_, line)| line)
}

impl NumberedDiff {
    pub fn parse(diff: &str) -> Self {
        let mut text = String::new();
        let mut files: HashMap<String, FileLines> = HashMap::new();
        let mut path = String::new();
        // Lines left in the current hunk. Counting them tells content like "+++ x" from headers.
        let (mut old_left, mut new_left) = (0u32, 0u32);
        let (mut old_line, mut new_line) = (0u32, 0u32);
        for line in diff.lines() {
            let kind = line.chars().next().unwrap_or(' ');
            if (old_left > 0 || new_left > 0) && matches!(kind, '-' | '+' | ' ') {
                let content = squeeze(line.get(1..).unwrap_or_default());
                let file = files.entry(path.clone()).or_default();
                if kind == '-' {
                    let _ = writeln!(text, "      {line}");
                } else {
                    let _ = writeln!(text, "{new_line:>5} {line}");
                    file.new.push((new_line, content.clone()));
                    new_line += 1;
                    new_left = new_left.saturating_sub(1);
                }
                if kind != '+' {
                    file.old.push((old_line, content));
                    old_line += 1;
                    old_left = old_left.saturating_sub(1);
                }
                continue;
            }
            // Git ends names that contain spaces with a tab.
            if let Some(name) = line
                .strip_prefix("--- a/")
                .or_else(|| line.strip_prefix("+++ b/"))
            {
                path = name.trim_end_matches('\t').to_owned();
            } else if let Some(ranges) = hunk(line) {
                ((old_line, old_left), (new_line, new_left)) = ranges;
            }
            let _ = writeln!(text, "{line}");
        }
        Self { text, files }
    }

    /// Where `quote` appears in `path`. `None` when this diff does not contain that code.
    pub fn locate(&self, path: &str, quote: &str, hint: Option<u32>) -> Option<Place> {
        let file = self.files.get(path)?;
        let clean = |f: fn(&str) -> &str| -> Vec<String> {
            let lines = quote.lines().map(|l| squeeze(f(l)));
            lines.filter(|l| !l.is_empty()).collect()
        };
        for quoted in [clean(|l| l), clean(without_markers)] {
            if !quoted.iter().any(|l| l.contains(char::is_alphanumeric)) {
                continue;
            }
            if let Some(line) = find(&file.new, &quoted, hint) {
                return Some(Place::Line(line));
            }
            if find(&file.old, &quoted, None).is_some() {
                return Some(Place::Removed);
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DIFF: &str = "\
diff --git a/a b.rs b/a b.rs
--- a/a b.rs\t
+++ b/a b.rs\t
@@ -10,3 +10,5 @@ fn x() {
 keep one
--- old code
+++ new code
+
+more code
 end two
@@ -30 +32 @@
-gone code
+more code
\\ No newline at end of file
diff --git a/gone.rs b/gone.rs
--- a/gone.rs
+++ /dev/null
@@ -1,1 +0,0 @@
-bye now
";

    fn locate(path: &str, quote: &str, hint: Option<u32>) -> Option<Place> {
        NumberedDiff::parse(DIFF).locate(path, quote, hint)
    }

    #[test]
    fn numbers_new_and_unchanged_lines_only() {
        let text = NumberedDiff::parse(DIFF).text;
        let body: Vec<_> = text.lines().skip(3).take(11).collect();
        assert_eq!(
            body,
            [
                "@@ -10,3 +10,5 @@ fn x() {",
                "   10  keep one",
                "      --- old code",
                "   11 +++ new code",
                "   12 +",
                "   13 +more code",
                "   14  end two",
                "@@ -30 +32 @@",
                "      -gone code",
                "   32 +more code",
                "\\ No newline at end of file",
            ]
        );
    }

    #[test]
    fn quotes_are_found_whatever_their_spacing_or_copied_markers() {
        for (quote, line) in [
            ("++ new code", 11),
            ("  keep   one ", 10),
            ("end two", 14),
            ("code\nmore cod", 13),
            ("new code\nmore code", 13),
            ("   13 +more code\n   14  end two", 14),
            ("+++ new code", 11),
        ] {
            let found = locate("a b.rs", quote, None);
            assert_eq!(found, Some(Place::Line(line)), "{quote:?}");
        }
    }

    #[test]
    fn the_hint_only_chooses_between_real_matches() {
        let line = |hint| locate("a b.rs", "more code", hint);
        assert_eq!(line(Some(13)), Some(Place::Line(13)));
        assert_eq!(line(Some(31)), Some(Place::Line(32)));
        assert_eq!(line(Some(999)), Some(Place::Line(32)));
        let several = locate("a b.rs", "new code\nmore code\nend two", Some(11));
        assert_eq!(several, Some(Place::Line(11)));
    }

    #[test]
    fn removed_code_has_no_line() {
        assert_eq!(locate("a b.rs", "-- old code", None), Some(Place::Removed));
        assert_eq!(locate("gone.rs", "bye now", None), Some(Place::Removed));
    }

    #[test]
    fn code_that_is_not_in_the_file_is_not_found() {
        for (path, quote) in [
            ("a b.rs", "execute(query)"),
            ("a b.rs", "bye now"),
            ("a b.rs", "end two\nkeep one"),
            ("a b.rs", "{ }"),
            ("a b.rs", "end"),
            ("a b.rs", "code"),
            ("a b.rs", ""),
            ("other.rs", "new code"),
        ] {
            assert_eq!(locate(path, quote, Some(11)), None, "{path} {quote:?}");
        }
    }

    #[test]
    fn a_truncated_hunk_keeps_the_lines_it_has() {
        let d = NumberedDiff::parse("+++ b/a\n@@ -0,0 +1,9 @@\n+one\n[diff truncated]\n");
        assert_eq!(d.locate("a", "one", None), Some(Place::Line(1)));
        assert_eq!(d.locate("a", "truncated", None), None);
        assert!(d.text.ends_with("\n[diff truncated]\n"));
    }
}
