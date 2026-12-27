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
mod tests {
    //! Tests for diff hunk formatting.

    use super::*;
    use std::fmt::Write;

    #[test]
    fn exhausted_coordinates_do_not_wrap_or_advance_the_other_side() {
        let parsed = parse_diff_lines(
            ["+added", " context", "-removed"].into_iter(),
            Some(7),
            Some(i32::MAX),
        );
        let coordinates: Vec<_> = parsed.iter().map(|(old, new, _)| (*old, *new)).collect();
        assert_eq!(
            coordinates,
            [(None, Some(i32::MAX)), (Some(7), None), (Some(8), None)],
            "an exhausted new coordinate must not corrupt old line numbering"
        );
    }

    #[test]
    fn format_comment_diff_sample() {
        let data = include_str!("../tests/fixtures/review_comment.json");
        let comment: ReviewComment = serde_json::from_str(data).expect("deserialize");
        let diff = format_comment_diff(&comment, DiffSide::Unknown).expect("diff");
        assert!(
            diff.contains("97|+        answer = completion"),
            "missing final target: {diff}"
        );
        assert_eq!(
            diff.lines().count(),
            6,
            "show the target and five preceding lines"
        );
    }

    /// Match a header with the hunk pattern, which must have compiled.
    fn hunk_captures(header: &str) -> Option<regex::Captures<'_>> {
        HUNK_RE.as_ref().and_then(|re| re.captures(header))
    }

    #[test]
    fn an_unavailable_hunk_pattern_leaves_the_gutter_blank() {
        let comment = ReviewComment {
            body: String::new(),
            diff_hunk: "@@ -3,2 +5,2 @@\n-old\n+new".to_string(),
            original_line: None,
            line: None,
            path: String::new(),
            url: String::new(),
            author: None,
        };

        let diff = format_diff_with(&comment, DiffSide::Unknown, None).expect("diff");

        assert!(diff.contains("-old") && diff.contains("+new"));
        assert!(
            diff.lines().all(|line| line.starts_with("     |")),
            "expected a blank gutter on every line: {diff:?}"
        );
    }

    #[test]
    fn hunk_re_compiles() {
        assert!(HUNK_RE.is_some(), "the hunk header pattern must compile");
    }

    #[test]
    fn hunk_re_variants() {
        let caps = hunk_captures("@@ -1 +2 @@").expect("regex");
        assert_eq!(&caps["old"], "1");
        assert!(caps.name("old_count").is_none());
        assert_eq!(&caps["new"], "2");
        assert!(caps.name("new_count").is_none());

        let caps = hunk_captures("@@ -3,4 +5 @@").expect("regex");
        assert_eq!(&caps["old"], "3");
        assert_eq!(caps.name("old_count").expect("old count").as_str(), "4");
        assert_eq!(&caps["new"], "5");
        assert!(caps.name("new_count").is_none());

        let caps = hunk_captures("@@ -7 +8,2 @@").expect("regex");
        assert_eq!(&caps["old"], "7");
        assert!(caps.name("old_count").is_none());
        assert_eq!(&caps["new"], "8");
        assert_eq!(caps.name("new_count").expect("new count").as_str(), "2");
    }

    #[test]
    fn format_comment_diff_invalid_header() {
        let comment = ReviewComment {
            body: String::new(),
            diff_hunk: "not a hunk\n-line1\n+line1".to_string(),
            original_line: None,
            line: None,
            path: String::new(),
            url: String::new(),
            author: None,
        };
        let out = format_comment_diff(&comment, DiffSide::Unknown).expect("diff");
        assert!(out.contains("-line1"));
        assert!(out.contains("+line1"));
    }

    #[rstest::rstest]
    #[case::new_line(Some(529), None, "529| line529", 11)]
    #[case::deleted_line(None, Some(502), "502|-removed", 8)]
    #[case::outdated(None, None, "539| line539", 20)]
    #[case::outside_hunk(Some(42), Some(43), "539| line539", 20)]
    #[case::prefer_current(Some(532), Some(502), "532| line532", 11)]
    fn excerpt_uses_file_coordinates(
        #[case] line: Option<i32>,
        #[case] original_line: Option<i32>,
        #[case] expected: &str,
        #[case] count: usize,
    ) {
        let mut diff_hunk = String::from("@@ -500,41 +500,40 @@\n");
        for number in 500..540 {
            if number == 502 {
                diff_hunk.push_str("-removed\n");
            }
            writeln!(&mut diff_hunk, " line{number}").expect("write diff line");
        }
        let comment = ReviewComment {
            diff_hunk,
            original_line,
            line,
            ..ReviewComment::default()
        };
        let out = format_comment_diff(&comment, DiffSide::Unknown).expect("format hunk");
        assert!(out.contains(expected), "expected {expected:?} in {out}");
        assert_eq!(
            out.lines().count(),
            count,
            "unexpected excerpt length: {out}"
        );
    }

    #[rstest::rstest]
    #[case::deleted(DiffSide::Left, Some(539), None, "-deleted")]
    #[case::outdated(DiffSide::Right, None, Some(559), "559|+added")]
    #[case::moved(DiffSide::Right, Some(535), Some(559), "+added")]
    fn side_and_revision_select_the_original_hunk(
        #[case] side: DiffSide,
        #[case] line: Option<i32>,
        #[case] original_line: Option<i32>,
        #[case] target: &str,
    ) {
        let comment = ReviewComment {
            diff_hunk: format!(
                "@@ -500,40 +520,40 @@\n{}-deleted\n+added",
                " context\n".repeat(39)
            ),
            line,
            original_line,
            ..ReviewComment::default()
        };
        let out = format_comment_diff(&comment, side).expect("render the historical hunk");
        assert!(out.contains(target), "missing {target} in {out}");
    }

    #[rstest::rstest]
    #[case::removed(DiffSide::Left, 37, "37|-old", 8)]
    #[case::added(DiffSide::Right, 39, "39|+new", 6)]
    fn render_lines_adjacent_to_newline_marker(
        #[case] side: DiffSide,
        #[case] line: i32,
        #[case] expected: &str,
        #[case] rows: usize,
    ) {
        let comment = ReviewComment {
            diff_hunk: format!(
                "@@ -7,31 +9,31 @@\n{}-old\n\\ No newline at end of file\n+new",
                " context\n".repeat(30)
            ),
            original_line: Some(line),
            ..ReviewComment::default()
        };
        let rendered = format_comment_diff(&comment, side).expect("render both file endings");
        assert_eq!(
            rendered.lines().count(),
            rows,
            "expected five lines before {expected}: {rendered}"
        );
        assert!(
            rendered.contains(expected),
            "missing {expected} in {rendered}"
        );
    }

    #[test]
    fn multi_line_selection_uses_the_original_range_end() {
        // Reduced from https://github.com/leynos/vk/pull/523#discussion_r5048476904.
        // GitHub returned originalStartLine 987, originalLine 989 and null line.
        // Only the end coordinate is needed by the renderer.
        let comment = ReviewComment {
            diff_hunk: format!(
                "@@ -931,14 +973,17 @@\n{}+rerun\n+match exists\n+can still create a duplicate",
                " context\n".repeat(14)
            ),
            original_line: Some(989),
            line: None,
            ..ReviewComment::default()
        };
        let rendered = format_comment_diff(&comment, DiffSide::Right).expect("render range");
        assert!(
            rendered.contains("989|+can still create a duplicate"),
            "missing end: {rendered}"
        );
        assert!(
            rendered.trim_start().starts_with("984|"),
            "expected five lines before the end: {rendered}"
        );
    }

    #[test]
    fn missing_newline_markers_leave_the_file_coordinates_unchanged() {
        let lines = parse_diff_lines(
            ["-old", r"\ No newline at end of file", "+new"].into_iter(),
            Some(7),
            Some(9),
        );
        assert_eq!(
            lines.last().and_then(|(_, new, _)| *new),
            Some(9),
            "the marker consumes no line"
        );
    }
}
