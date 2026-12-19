//! Numbers the lines of a unified diff, so a model can point at them and the bot can check it.

use std::collections::{HashMap, HashSet};
use std::fmt::Write;

pub struct NumberedDiff {
    /// The diff with new-file line numbers in front of added and unchanged lines.
    pub text: String,
    lines: HashMap<String, HashSet<u32>>,
}

/// `@@ -a,b +c,d @@` as (old count, new start, new count).
fn hunk(line: &str) -> Option<(u32, u32, u32)> {
    let (ranges, _) = line.strip_prefix("@@ -")?.split_once(" @@")?;
    let (old, new) = ranges.split_once(" +")?;
    let range = |s: &str| -> Option<(u32, u32)> {
        let (start, count) = s.split_once(',').unwrap_or((s, "1"));
        Some((start.parse().ok()?, count.parse().ok()?))
    };
    let (new_start, new_count) = range(new)?;
    Some((range(old)?.1, new_start, new_count))
}

impl NumberedDiff {
    pub fn parse(diff: &str) -> Self {
        let mut text = String::new();
        let mut lines: HashMap<String, HashSet<u32>> = HashMap::new();
        let mut path = None;
        // Lines left in the current hunk. Counting them tells content like "+++ x" from headers.
        let (mut old, mut new, mut number) = (0u32, 0u32, 0u32);
        for line in diff.lines() {
            let kind = line.chars().next().unwrap_or(' ');
            if (old > 0 || new > 0) && kind == '-' {
                old = old.saturating_sub(1);
                let _ = writeln!(text, "      {line}");
            } else if (old > 0 || new > 0) && (kind == '+' || kind == ' ') {
                new = new.saturating_sub(1);
                if kind == ' ' {
                    old = old.saturating_sub(1);
                }
                if let Some(path) = &path {
                    lines.entry(String::clone(path)).or_default().insert(number);
                }
                let _ = writeln!(text, "{number:>5} {line}");
                number += 1;
            } else {
                if line.starts_with("diff --git ") {
                    path = None;
                } else if let Some(name) = line.strip_prefix("+++ b/") {
                    // Git ends names that contain spaces with a tab.
                    path = Some(name.trim_end_matches('\t').to_owned());
                } else if let Some(h) = hunk(line) {
                    (old, number, new) = h;
                }
                let _ = writeln!(text, "{line}");
            }
        }
        Self { text, lines }
    }

    /// Whether GitHub accepts a comment on this line of the new file.
    pub fn contains(&self, path: &str, line: u32) -> bool {
        self.lines.get(path).is_some_and(|l| l.contains(&line))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DIFF: &str = "\
diff --git a/a b.rs b/a b.rs
--- a/a b.rs\t
+++ b/a b.rs\t
@@ -10,3 +10,4 @@ fn x() {
 keep
--- old
+++ new
+more
 end
@@ -30 +31 @@
-x
+y
\\ No newline at end of file
diff --git a/gone.rs b/gone.rs
--- a/gone.rs
+++ /dev/null
@@ -1,1 +0,0 @@
-bye
";

    #[test]
    fn numbers_new_and_unchanged_lines_only() {
        let text = NumberedDiff::parse(DIFF).text;
        let body: Vec<_> = text.lines().skip(3).take(10).collect();
        assert_eq!(
            body,
            [
                "@@ -10,3 +10,4 @@ fn x() {",
                "   10  keep",
                "      --- old",
                "   11 +++ new",
                "   12 +more",
                "   13  end",
                "@@ -30 +31 @@",
                "      -x",
                "   31 +y",
                "\\ No newline at end of file",
            ]
        );
    }

    #[test]
    fn only_lines_in_the_diff_can_be_commented() {
        let d = NumberedDiff::parse(DIFF);
        assert!(
            [10, 11, 12, 13, 31]
                .iter()
                .all(|l| d.contains("a b.rs", *l))
        );
        assert!(![9, 14, 30, 32].iter().any(|l| d.contains("a b.rs", *l)));
        assert!(!d.contains("new", 12), "content that looks like a header");
        assert!(!d.contains("gone.rs", 1) && !d.contains("other.rs", 10));
    }

    #[test]
    fn a_truncated_hunk_keeps_the_lines_it_has() {
        let d = NumberedDiff::parse("+++ b/a\n@@ -0,0 +1,9 @@\n+one\n[diff truncated]\n");
        assert!(d.contains("a", 1) && !d.contains("a", 2));
        assert!(d.text.ends_with("\n[diff truncated]\n"));
    }
}
