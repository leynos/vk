//! Unit tests for printer helpers.

use super::*;

use chrono::Utc;
use rstest::rstest;

use crate::{
    CommentConnection, ReviewComment, ReviewThread, User,
    test_utils::{
        assert_diff_lines_not_blank_separated, assert_no_triple_newlines, strip_ansi_codes,
    },
};
use vk::icons::{ICON_COMMENT, ICON_FILE, ICON_PERMALINK, ICON_REVIEW};

const CODERABBIT_COMMENT: &str = include_str!("../../tests/fixtures/comment_coderabbit.txt");

/// Build a `ReviewComment` with the standard one-line diff hunk used by the
/// `write_thread` layout tests, leaving `body` and `url` as the only knobs.
fn diff_comment(body: &str, url: &str) -> ReviewComment {
    ReviewComment {
        body: body.into(),
        diff_hunk: "@@ -1 +1 @@\n-old\n+new\n".into(),
        path: "src/lib.rs".into(),
        url: url.into(),
        ..Default::default()
    }
}

/// Wrap `comments` in a `ReviewThread` with default thread metadata.
fn thread_with(comments: Vec<ReviewComment>) -> ReviewThread {
    ReviewThread {
        comments: CommentConnection {
            nodes: comments,
            ..Default::default()
        },
        ..Default::default()
    }
}

#[test]
fn print_reviews_formats_authors_and_states() {
    let reviews = [
        PullRequestReview {
            body: "Needs work".into(),
            submitted_at: Some(Utc::now()),
            state: "CHANGES_REQUESTED".into(),
            author: Some(User {
                login: "alice".into(),
            }),
        },
        PullRequestReview {
            body: "Looks good".into(),
            submitted_at: Some(Utc::now()),
            state: "APPROVED".into(),
            author: None,
        },
    ];
    let skin = MadSkin::default();
    let mut buf = Vec::new();
    print_reviews(&mut buf, &skin, &reviews).expect("print reviews");
    let out = String::from_utf8(buf).expect("utf8");
    assert!(out.contains("alice"));
    assert!(out.contains("(unknown)"));
    assert!(out.contains("CHANGES_REQUESTED"));
    assert!(out.contains("APPROVED"));
}

struct BannerAuthor {
    login: Option<&'static str>,
    expected: &'static str,
}

const UNKNOWN: BannerAuthor = BannerAuthor {
    login: None,
    expected: "(unknown)",
};

#[rstest]
#[case(BannerAuthor { login: Some("bob"), expected: "bob" }, "CHANGES_REQUESTED")]
#[case(UNKNOWN, "APPROVED")]
fn write_review_formats_banner(#[case] author: BannerAuthor, #[case] state: &str) {
    let BannerAuthor {
        login,
        expected: expected_login,
    } = author;
    let review = PullRequestReview {
        body: "Nice".into(),
        submitted_at: Some(Utc::now()),
        state: state.into(),
        author: login.map(|l| User { login: l.into() }),
    };
    let mut buf = Vec::new();
    write_review(&mut buf, &MadSkin::default(), &review).expect("write review");
    let out = String::from_utf8(buf).expect("utf8");
    assert!(
        out.contains(expected_login),
        "missing review author {expected_login}"
    );
    assert!(out.contains(state), "missing review state {state}");
    // The review banner must carry the memo icon from `vk::icons`.
    assert!(out.contains(ICON_REVIEW), "missing review icon");
}

#[test]
fn write_review_collapses_details() {
    let review = PullRequestReview {
        body: "<details><summary>sum</summary>hidden</details>".into(),
        submitted_at: Some(Utc::now()),
        state: "APPROVED".into(),
        author: None,
    };
    let mut buf = Vec::new();
    write_review(&mut buf, &MadSkin::default(), &review).expect("write review");
    let out = String::from_utf8(buf).expect("utf8");
    assert!(out.contains("▶ sum"));
    assert!(!out.contains("hidden"));
}

#[rstest]
#[case(BannerAuthor { login: Some("carol"), expected: "carol" })]
#[case(UNKNOWN)]
fn write_comment_body_formats_banner(#[case] author: BannerAuthor) {
    let BannerAuthor {
        login,
        expected: expected_login,
    } = author;
    let comment = ReviewComment {
        body: "Hi".into(),
        author: login.map(|l| User { login: l.into() }),
        ..Default::default()
    };
    let mut buf = Vec::new();
    write_comment_body(&mut buf, &MadSkin::default(), &comment).expect("write comment");
    let out = String::from_utf8(buf).expect("utf8");
    assert!(
        out.contains(expected_login),
        "missing comment author {expected_login}"
    );
    assert!(out.contains("wrote"), "missing attribution");
    // Ensure the banner icon is included in the rendered output.
    assert!(out.contains(ICON_COMMENT), "missing comment icon");
}

#[test]
fn write_comment_body_collapses_details() {
    let comment = ReviewComment {
        body: "<details><summary>sum</summary>hidden</details>".into(),
        ..Default::default()
    };
    let mut buf = Vec::new();
    write_comment_body(&mut buf, &MadSkin::default(), &comment).expect("write comment");
    let out = String::from_utf8(buf).expect("utf8");
    assert!(out.contains("▶ sum"));
    assert!(!out.contains("hidden"));
}

#[rstest]
#[case(("", ""))]
#[case(("a", "a"))]
#[case(("a\nb", "a\nb"))]
#[case(("a\n\nb", "a\n\nb"))]
#[case(("a\n\n\nb", "a\n\nb"))]
#[case(("a\n\n\n\nb", "a\n\nb"))]
#[case(("a\n\n\nb\n\n\nc", "a\n\nb\n\nc"))]
#[case(("```\na\n\n\nb\n```", "```\na\n\n\nb\n```"))]
#[case(("    a\n\n\n    b", "    a\n\n\n    b"))]
fn collapse_excessive_newlines_handles_edge_cases(#[case] example: (&str, &str)) {
    let (input, expected) = example;
    assert_eq!(
        collapse_excessive_newlines(input.to_string()),
        expected,
        "collapse runs in {input:?}"
    );
}

#[test]
fn write_comment_body_renders_coderabbit_comment() {
    let comment = ReviewComment {
        body: CODERABBIT_COMMENT.into(),
        ..Default::default()
    };
    let mut buf = Vec::new();
    write_comment_body(&mut buf, &MadSkin::default(), &comment).expect("write comment");
    let out = String::from_utf8(buf).expect("utf8");
    let plain = strip_ansi_codes(&out);
    assert_no_triple_newlines(&plain);
    assert!(
        plain.contains("▶ 📝 Committable suggestion"),
        "collapsed suggestion summary missing:\n{plain}"
    );
    assert_diff_lines_not_blank_separated(&plain, "printf");
}

#[test]
fn write_thread_emits_structured_layout_per_comment() {
    let thread = thread_with(vec![
        diff_comment("First", "https://example.com#discussion_r1"),
        diff_comment("Second", "https://example.com#discussion_r2"),
    ]);
    let mut buf = Vec::new();
    write_thread(&mut buf, &MadSkin::default(), &thread).expect("write thread");
    let out = strip_ansi_codes(&String::from_utf8(buf).expect("utf8"));

    let url1_banner = format!("{ICON_PERMALINK} https://example.com#discussion_r1");
    let url2_banner = format!("{ICON_PERMALINK} https://example.com#discussion_r2");
    let path_banner = format!("{ICON_FILE} src/lib.rs:");

    // The first comment opens with a blank line followed by the URL.
    assert!(out.starts_with(&format!("\n{url1_banner}\n")));
    // Follow-up comments are preceded by the previous comment's closing
    // thematic break and a single blank line.
    assert!(out.contains(&format!("\n---\n\n{url2_banner}\n")));

    // The first comment renders the path and diff; the second omits both.
    assert!(out.contains(&format!("{path_banner}\n")));
    assert_eq!(out.matches(&path_banner).count(), 1);
    assert_eq!(out.matches("|-old").count(), 1);

    // Each comment block closes with `---` on its own line.
    assert_eq!(out.matches("\n---\n").count(), 2);

    // The URL precedes the body banner for both comments.
    let url1 = out.find(&url1_banner).expect("first URL");
    let url2 = out.find(&url2_banner).expect("second URL");
    let banner1 = out.find("First").expect("first body");
    let banner2 = out.find("Second").expect("second body");
    assert!(url1 < banner1, "first URL must precede first body");
    assert!(url2 < banner2, "second URL must precede second body");
}

#[test]
fn write_thread_frames_each_comment_with_single_blank_before_separator() {
    let thread = thread_with(vec![diff_comment(
        "Only",
        "https://example.com#discussion_r1",
    )]);
    let mut buf = Vec::new();
    write_thread(&mut buf, &MadSkin::default(), &thread).expect("write thread");
    let out = strip_ansi_codes(&String::from_utf8(buf).expect("utf8"));
    assert_no_triple_newlines(&out);
    // A single blank line precedes the closing thematic break.
    assert!(
        out.ends_with("\n\n---\n"),
        "output must end with one blank line before `---`: {out:?}"
    );
}

#[test]
fn write_thread_with_no_comments_produces_no_output() {
    let thread = thread_with(Vec::new());
    let mut buf = Vec::new();
    write_thread(&mut buf, &MadSkin::default(), &thread).expect("write thread");
    assert!(
        buf.is_empty(),
        "empty thread must produce no output: {buf:?}"
    );
}

#[test]
fn print_reviews_propagates_writer_errors() {
    let review = PullRequestReview {
        body: "Nice".into(),
        submitted_at: Some(Utc::now()),
        state: "APPROVED".into(),
        author: None,
    };
    let skin = MadSkin::default();
    let err = print_reviews(FailWriter, &skin, &[review]).expect_err("should fail");
    assert!(err.downcast_ref::<std::io::Error>().is_some());
}

#[test]
fn write_thread_propagates_writer_errors() {
    let thread = ReviewThread {
        comments: CommentConnection {
            nodes: vec![ReviewComment {
                body: "First".into(),
                url: "https://example.com#discussion_r1".into(),
                ..Default::default()
            }],
            ..Default::default()
        },
        ..Default::default()
    };
    let skin = MadSkin::default();
    let err = write_thread(FailWriter, &skin, &thread).expect_err("should fail");
    assert!(err.downcast_ref::<std::io::Error>().is_some());
}

struct FailWriter;

impl std::io::Write for FailWriter {
    fn write(&mut self, _buf: &[u8]) -> std::io::Result<usize> {
        Err(std::io::Error::other("fail"))
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[rstest]
#[case::escape('\u{1b}')]
#[case::bell('\u{7}')]
#[case::c1('\u{9b}')]
#[case::carriage_return('\r')]
#[case::direction('\u{202e}')]
fn github_fields_are_filtered_before_styling(#[case] control: char) {
    let text = format!("a{control}b");
    let author = || {
        Some(User {
            login: text.clone(),
        })
    };
    let review = PullRequestReview {
        body: text.clone(),
        state: text.clone(),
        submitted_at: None,
        author: author(),
    };
    let mut comment = diff_comment(&text, &text);
    comment.path.clone_from(&text);
    comment.diff_hunk = format!("@@ -1 +1 @@\n+{text}");
    comment.author = author();
    let mut out = Vec::new();
    let skin = MadSkin::default();
    write_review(&mut out, &skin, &review).expect("render review");
    write_thread(&mut out, &skin, &thread_with(vec![comment])).expect("render thread");
    crate::summary::write_summary(&mut out, &[(text.clone(), 1)]).expect("render summary");
    let rendered = String::from_utf8(out).expect("UTF-8 rendering");
    assert!(!rendered.contains(&text), "raw field leaked: {rendered:?}");
    assert_eq!(
        rendered.matches("a�b").count(),
        9,
        "expected every field: {rendered:?}"
    );
    assert!(
        rendered.contains("\x1b[1m"),
        "retain the local author styling"
    );
}

#[test]
fn review_text_preserves_literal_markup_and_filters_decoded_controls() {
    let mut comment = diff_comment(
        "**日本語** 🎉\n\nalpha\tbeta\n\n    Box<U>\n\n`Vec<T>`\n\n<details><summary>a&#x202e;b</summary>hidden</details>",
        "https://example.com",
    );
    comment.diff_hunk = "@@ -1 +1 @@\n+last\r".into();
    let mut out = Vec::new();
    write_thread(&mut out, &MadSkin::default(), &thread_with(vec![comment]))
        .expect("display review");
    let rendered = String::from_utf8(out).expect("UTF-8 review");
    for expected in [
        "日本語",
        "🎉",
        "alpha\tbeta",
        "Box<U>",
        "Vec<T>",
        "a�b",
        "last�",
    ] {
        assert!(
            rendered.contains(expected),
            "missing {expected} in {rendered:?}"
        );
    }
}

#[rstest]
#[case("See <https://example.com>.", "<https://example.com>")]
#[case("Email <mona@example.com>.", "<mona@example.com>")]
#[case(
    r#"[label](<https://example.com> "example](title")"#,
    "https://example.com"
)]
#[case("[label](<https://example.com/](path>)", "https://example.com/](path")]
#[case("[label](<https://example.com>)", "https://example.com")]
#[case("```\nfirst\n\n\nlast\n```", "first\n\n\nlast")]
#[case("    first\n\n\n    last", "first\n\n\nlast")]
fn review_preserves_markdown_literals(#[case] body: &str, #[case] expected: &str) {
    let mut out = Vec::new();
    let comment = diff_comment(body, "https://example.com/review");
    write_formattable(&mut out, &MadSkin::default(), &comment).expect("write comment");
    let plain = strip_ansi_codes(&String::from_utf8(out).expect("UTF-8 review"));
    let text = plain
        .lines()
        .map(str::trim_end)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(text.contains(expected), "expected {expected:?} in {text:?}");
}
