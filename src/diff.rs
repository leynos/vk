//! Helpers for parsing and formatting diff hunks from review comments.

use regex::Regex;
use std::fmt::Write;
use std::sync::LazyLock;

use crate::ReviewComment;
use crate::review_threads::DiffSide;

/// Width of the line number gutter in diff output
pub const GUTTER_WIDTH: usize = 5;

/// Recognize the line-range header at the start of a unified diff hunk.
///
/// The pattern is a literal checked by `hunk_re_compiles`; a build failure would
/// leave `None`, and the hunk would then be read without its header offsets
/// rather than panicking.
static HUNK_RE: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(
        r"@@ -(?P<old>\d+)(?:,(?P<old_count>\d+))? \+(?P<new>\d+)(?:,(?P<new_count>\d+))? @@",
    )
    .ok()
});

/// Parse diff lines while tracking their old and new line numbers.
fn parse_diff_lines<'a, I>(
    lines: I,
    mut old_line: Option<i32>,
    mut new_line: Option<i32>,
) -> Vec<(Option<i32>, Option<i32>, String)>
where
    I: Iterator<Item = &'a str>,
{
    // Each side advances independently. A coordinate outside GraphQL's
    // signed range cannot match a comment, but the other side may still do so.
    let advance = |position: &mut Option<i32>| {
        let current = *position;
        *position = current.and_then(|line| line.checked_add(1));
        current
    };
    lines
        .map(|line| match line.as_bytes().first() {
            Some(b'\\') => (None, None, line.to_owned()),
            Some(b'+') => (None, advance(&mut new_line), line.to_owned()),
            Some(b'-') => (advance(&mut old_line), None, line.to_owned()),
            _ => {
                let text = line.strip_prefix(' ').unwrap_or(line);
                (
                    advance(&mut old_line),
                    advance(&mut new_line),
                    format!(" {text}"),
                )
            }
        })
        .collect()
}

/// Format a line number for the fixed-width diff gutter.
fn num_disp(num: i32) -> String {
    let mut s = num.to_string();
    if s.len() > GUTTER_WIDTH {
        let start = s.len() - GUTTER_WIDTH;
        s = s.split_off(start);
    }
    format!("{s:>GUTTER_WIDTH$}")
}

/// Match a numbered file line on the thread side, never a missing coordinate.
fn matches_target(
    comment: &ReviewComment,
    side: DiffSide,
    old: Option<i32>,
    new: Option<i32>,
) -> bool {
    let revisions = [comment.original_line, comment.line];
    let matches = |coordinate: Option<i32>| coordinate.is_some() && revisions.contains(&coordinate);
    match side {
        DiffSide::Left => matches(old),
        DiffSide::Right => matches(new),
        DiffSide::Unknown => {
            new.is_some_and(|n| Some(n) == comment.line)
                || old.is_some_and(|n| Some(n) == comment.original_line)
        }
    }
}

/// Format a diff hunk, annotating line numbers and truncating output.
///
/// Show up to five lines on either side of the target. For example, a
/// comment on line 539 of a hunk spanning 500–539 shows lines 534–539.
/// If neither coordinate matches, show the last 20 lines of the hunk.
pub fn format_comment_diff(
    comment: &ReviewComment,
    side: DiffSide,
) -> Result<String, std::fmt::Error> {
    format_diff_with(comment, side, HUNK_RE.as_ref())
}

/// Format a diff hunk using `hunk_re` to read the header offsets.
///
/// `None` stands for a pattern that failed to compile: the hunk is then read
/// without its header offsets, leaving the line-number gutter blank. Taking the
/// pattern as a parameter lets tests exercise that fallback.
fn format_diff_with(
    comment: &ReviewComment,
    side: DiffSide,
    hunk_re: Option<&Regex>,
) -> Result<String, std::fmt::Error> {
    let diff_lines: Vec<&str> = comment
        .diff_hunk
        .lines()
        .map(|l| l.trim_end_matches('\r'))
        .collect();
    let mut lines_iter = diff_lines.iter().copied();
    let Some(header) = lines_iter.next() else {
        return Ok(String::new());
    };

    let lines: Vec<(Option<i32>, Option<i32>, String)> =
        hunk_re.and_then(|re| re.captures(header)).map_or_else(
            || parse_diff_lines(diff_lines.iter().copied(), None, None),
            |caps| {
                let old_start = caps.name("old").and_then(|m| m.as_str().parse().ok());
                let new_start = caps.name("new").and_then(|m| m.as_str().parse().ok());
                parse_diff_lines(lines_iter, old_start, new_start)
            },
        );

    // A historical hunk ends at the review target. When both revisions
    // fall inside it, the later candidate is the one closest to that end.
    let target_idx = lines
        .iter()
        .rposition(|(old, new, _)| matches_target(comment, side, *old, *new));
    let (start, end) = target_idx.map_or_else(
        || (lines.len().saturating_sub(20), lines.len()),
        |idx| (idx.saturating_sub(5), std::cmp::min(lines.len(), idx + 6)),
    );

    let mut out = String::new();
    for (o, n, text) in lines.get(start..end).unwrap_or(&[]) {
        // Prefer the new line number, fall back to old, or blanks if neither
        let disp = n.or(*o).map_or_else(|| " ".repeat(GUTTER_WIDTH), num_disp);

        writeln!(&mut out, "{disp}|{text}")?;
    }
    Ok(out)
}

#[cfg(test)]
mod tests;
