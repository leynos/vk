//! Unit tests for printer helpers.

use super::*;

use chrono::Utc;
use rstest::rstest;

use crate::{
    ReviewComment, ReviewThread, User,
    test_utils::{
        assert_diff_lines_not_blank_separated, assert_no_triple_newlines, strip_ansi_codes,
    },
};
use vk::icons::{ICON_COMMENT, ICON_FILE, ICON_PERMALINK, ICON_REVIEW};

const CODERABBIT_COMMENT: &str = include_str!("../../tests/fixtures/comment_coderabbit.txt");

/// Add the standard one-line diff hunk and path to a comment fixture.
fn diff_comment(comment: ReviewComment) -> ReviewComment {
    ReviewComment {
        diff_hunk: "@@ -1 +1 @@\n-old\n+new\n".into(),
        path: "src/lib.rs".into(),
        ..comment
    }
}

/// Wrap `comments` in a `ReviewThread` with default thread metadata.
fn thread_with(comments: Vec<ReviewComment>) -> ReviewThread {
    ReviewThread {
        comments,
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
    assert!(out.contains("alice"), "show the known review author");
    assert!(out.contains("(unknown)"), "show the missing author label");
    assert!(out.contains("CHANGES_REQUESTED"), "show the review state");
    assert!(out.contains("APPROVED"), "show the approval state");
}

#[rstest]
#[case(Some("bob"))]
#[case(None)]
fn write_review_formats_banner(#[case] login: Option<&str>) {
    let state = login.map_or("APPROVED", |_| "CHANGES_REQUESTED");
    let expected_login = login.unwrap_or("(unknown)");
    let review = PullRequestReview {
        body: "Nice".into(),
        submitted_at: Some(Utc::now()),
        state: state.into(),
        author: login.map(|l| User { login: l.into() }),
    };
    let mut buf = Vec::new();
    write_review(&mut buf, &MadSkin::default(), &review).expect("write review");
    let out = String::from_utf8(buf).expect("utf8");
    assert!(out.contains(expected_login), "show the expected author");
    assert!(out.contains(state), "show the selected review state");
    // The review banner must carry the memo icon from `vk::icons`.
    assert!(out.contains(ICON_REVIEW), "show the review icon");
}

#[derive(Clone, Copy)]
enum DetailsTarget {
    Review,
    Comment,
}

#[rstest]
#[case::review(DetailsTarget::Review)]
#[case::comment(DetailsTarget::Comment)]
fn details_are_collapsed(#[case] target: DetailsTarget) {
    let body = "<details><summary>sum</summary>hidden</details>";
    let mut buf = Vec::new();
    match target {
        DetailsTarget::Review => write_review(
            &mut buf,
            &MadSkin::default(),
            &PullRequestReview {
                body: body.into(),
                submitted_at: Some(Utc::now()),
                state: "APPROVED".into(),
                author: None,
            },
        )
        .expect("write review"),
        DetailsTarget::Comment => write_comment_body(
            &mut buf,
            &MadSkin::default(),
            &ReviewComment {
                body: body.into(),
                ..Default::default()
            },
        )
        .expect("write comment"),
    }
    let out = String::from_utf8(buf).expect("utf8");
    assert!(out.contains("▶ sum"), "render the details summary");
    assert!(!out.contains("hidden"), "collapse the details body");
}

#[rstest]
#[case(Some("carol"), "carol")]
#[case(None, "(unknown)")]
fn write_comment_body_formats_banner(#[case] login: Option<&str>, #[case] expected_login: &str) {
    let comment = ReviewComment {
        body: "Hi".into(),
        author: login.map(|l| User { login: l.into() }),
        ..Default::default()
    };
    let mut buf = Vec::new();
    write_comment_body(&mut buf, &MadSkin::default(), &comment).expect("write comment");
    let out = String::from_utf8(buf).expect("utf8");
    assert!(out.contains(expected_login), "show the expected author");
    assert!(out.contains("wrote"), "render the comment author verb");
    // Ensure the banner icon is included in the rendered output.
    assert!(out.contains(ICON_COMMENT), "show the comment icon");
}

#[rstest]
#[case("", "")]
#[case("a", "a")]
#[case("a\nb", "a\nb")]
#[case("a\n\nb", "a\n\nb")]
#[case("a\n\n\nb", "a\n\nb")]
#[case("a\n\n\n\nb", "a\n\nb")]
#[case("a\n\n\nb\n\n\nc", "a\n\nb\n\nc")]
fn collapse_excessive_newlines_handles_edge_cases(#[case] input: &str, #[case] expected: &str) {
    assert_eq!(
        collapse_excessive_newlines(input.to_string()),
        expected,
        "collapse excessive newlines for {input:?}"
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
        diff_comment(ReviewComment {
            body: "First".into(),
            url: "https://example.com#discussion_r1".into(),
            ..Default::default()
        }),
        diff_comment(ReviewComment {
            body: "Second".into(),
            url: "https://example.com#discussion_r2".into(),
            ..Default::default()
        }),
    ]);
    let mut buf = Vec::new();
    write_thread(&mut buf, &MadSkin::default(), &thread).expect("write thread");
    let out = strip_ansi_codes(&String::from_utf8(buf).expect("utf8"));

    let url1_banner = format!("{ICON_PERMALINK} https://example.com#discussion_r1");
    let url2_banner = format!("{ICON_PERMALINK} https://example.com#discussion_r2");
    let path_banner = format!("{ICON_FILE} src/lib.rs:");

    // The first comment opens with a blank line followed by the URL.
    assert!(
        out.starts_with(&format!("\n{url1_banner}\n")),
        "start with the first comment permalink"
    );
    // Follow-up comments are preceded by the previous comment's closing
    // thematic break and a single blank line.
    assert!(
        out.contains(&format!("\n---\n\n{url2_banner}\n")),
        "separate the second permalink with one blank line"
    );

    // The first comment renders the path and diff; the second omits both.
    assert!(
        out.contains(&format!("{path_banner}\n")),
        "render the first comment path"
    );
    assert_eq!(out.matches(&path_banner).count(), 1, "render the path once");
    assert_eq!(out.matches("|-old").count(), 1, "render the diff once");

    // Each comment block closes with `---` on its own line.
    assert_eq!(
        out.matches("\n---\n").count(),
        2,
        "close both comment blocks"
    );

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
    let thread = thread_with(vec![diff_comment(ReviewComment {
        body: "Only".into(),
        url: "https://example.com#discussion_r1".into(),
        ..Default::default()
    })]);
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
    assert_eq!(
        err.kind(),
        std::io::ErrorKind::Other,
        "preserve writer failure"
    );
}

#[test]
fn write_thread_propagates_writer_errors() {
    let thread = ReviewThread {
        comments: vec![ReviewComment {
            body: "First".into(),
            url: "https://example.com#discussion_r1".into(),
            ..Default::default()
        }],
        ..Default::default()
    };
    let skin = MadSkin::default();
    let err = write_thread(FailWriter, &skin, &thread).expect_err("should fail");
    assert_eq!(
        err.kind(),
        std::io::ErrorKind::Other,
        "preserve writer failure"
    );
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
