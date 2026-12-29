//! Tests for diff hunk formatting and coordinate tracking.

use super::*;
use proptest::{prop_assert, prop_assert_eq};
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
    let data = include_str!("../../tests/fixtures/review_comment.json");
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

#[test]
fn side_and_revision_select_distinct_rows_deep_in_the_original_hunk() {
    let mut diff_hunk = String::from("@@ -100,36 +70,66 @@\n");
    for index in 0..10 {
        writeln!(&mut diff_hunk, " context-{index}").expect("write context");
    }
    diff_hunk.push_str("-removed-110\n");
    for index in 0..31 {
        writeln!(&mut diff_hunk, "+added-{index}").expect("write addition");
    }
    for index in 0..25 {
        writeln!(&mut diff_hunk, " context-after-{index}").expect("write trailing context");
    }
    let comment = ReviewComment {
        diff_hunk,
        line: Some(110),
        ..ReviewComment::default()
    };

    let left = format_comment_diff(&comment, DiffSide::Left).expect("render left side");
    let right = format_comment_diff(&comment, DiffSide::Right).expect("render right side");

    assert!(
        left.contains("110|-removed-110"),
        "left thread must centre on its deleted line: {left}"
    );
    assert!(
        right.contains("110|+added-30"),
        "right thread must centre on the later added line with the same coordinate: {right}"
    );
    assert_eq!(
        left.lines().count(),
        11,
        "the deep left target receives five neighbouring rows on each side"
    );
    assert_eq!(
        right.lines().count(),
        11,
        "the deep right target receives five neighbouring rows on each side"
    );
    assert_eq!(
        left.lines().next(),
        Some("   75| context-5"),
        "the left target's centered window starts five rows before deletion"
    );
    assert_eq!(
        right.lines().next(),
        Some("  105|+added-25"),
        "the right target's centered window starts five rows before addition"
    );
}

proptest::proptest! {
    #[test]
    fn comment_excerpt_matches_coordinates_and_window_bounds(
        old_start in 1_i32..10_000,
        new_start in 1_i32..10_000,
        length in 1_usize..60,
        current_offset in proptest::option::of(0_usize..62),
        original_offset in proptest::option::of(0_usize..62),
    ) {
        let mut diff_hunk = format!("@@ -{old_start},{length} +{new_start},{length} @@\n");
        for index in 0..length {
            writeln!(&mut diff_hunk, " context {index}").expect("write context");
        }
        let comment = ReviewComment {
            diff_hunk,
            line: current_offset.map(|offset| new_start.saturating_add(i32::try_from(offset).expect("bounded generated offset"))),
            original_line: original_offset.map(|offset| old_start.saturating_add(i32::try_from(offset).expect("bounded generated offset"))),
            ..ReviewComment::default()
        };

        for side in [DiffSide::Left, DiffSide::Right, DiffSide::Unknown] {
            let selected = (0..length).rfind(|index| {
                let old = old_start + i32::try_from(*index).expect("bounded generated index");
                let new = new_start + i32::try_from(*index).expect("bounded generated index");
                match side {
                    DiffSide::Left => comment.line == Some(old) || comment.original_line == Some(old),
                    DiffSide::Right => comment.line == Some(new) || comment.original_line == Some(new),
                    DiffSide::Unknown => comment.line == Some(new) || comment.original_line == Some(old),
                }
            });

            let rendered = format_comment_diff(&comment, side).expect("format generated hunk");
            let target = selected.map(|index| format!(" context {index}"));
            let window_start = selected.map_or_else(
                || length.saturating_sub(20),
                |index| index.saturating_sub(5),
            );
            let window_end = selected.map_or(length, |index| length.min(index + 6));
            let expected_rows = window_end - window_start;

            prop_assert_eq!(
                rendered.lines().count(),
                expected_rows,
                "side {:?}, selected {:?}, length {}: {}", side, selected, length, rendered
            );
            if let Some(target) = target {
                prop_assert!(
                    rendered.contains(&target),
                    "a matching comment coordinate must be visible for {side:?}: {rendered}"
                );
                prop_assert!(
                    rendered.lines().count() <= 11,
                    "a matched target must produce at most eleven rows: {rendered}"
                );
            } else {
                prop_assert!(
                    rendered.lines().count() <= 20,
                    "an unmatched coordinate uses at most the last twenty rows: {rendered}"
                );
            }
        }
    }

    #[test]
    fn parsed_coordinates_match_independent_checked_arithmetic(
        operations in proptest::collection::vec(proptest::sample::select(vec![b'+', b'-', b' ', b'\\']), 0..80),
        old_near_limit in proptest::option::of((i32::MAX - 20)..=i32::MAX),
        new_near_limit in proptest::option::of((i32::MAX - 20)..=i32::MAX),
    ) {
        let lines: Vec<String> = operations.iter().enumerate().map(|(index, operation)| {
            match operation {
                b'+' => format!("+added {index}"),
                b'-' => format!("-removed {index}"),
                b'\\' => format!(r"\ marker {index}"),
                _ => format!(" context {index}"),
            }
        }).collect();
        let parsed = parse_diff_lines(
            lines.iter().map(String::as_str),
            old_near_limit,
            new_near_limit,
        );

        let mut old = old_near_limit.map(i64::from);
        let mut new = new_near_limit.map(i64::from);
        let expected: Vec<_> = operations.iter().map(|operation| {
            let coordinate = |position: &mut Option<i64>| {
                let current = *position;
                *position = current.and_then(|number| (number < i64::from(i32::MAX)).then_some(number + 1));
                current.and_then(|number| i32::try_from(number).ok())
            };
            match operation {
                b'+' => (None, coordinate(&mut new)),
                b'-' => (coordinate(&mut old), None),
                b'\\' => (None, None),
                _ => (coordinate(&mut old), coordinate(&mut new)),
            }
        }).collect();
        let actual: Vec<_> = parsed.iter().map(|(old, new, _)| (*old, *new)).collect();

        prop_assert_eq!(
            actual,
            expected,
            "side coordinates must stop at i32::MAX independently without wrapping"
        );
    }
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
