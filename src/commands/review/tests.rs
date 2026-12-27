//! Exercise the projection through in-memory loaders, without an HTTP client.

use super::*;
use crate::review_threads::{ReviewComment, User};
use rstest::{fixture, rstest};
use std::future::ready;

#[fixture]
fn outdated() -> ReviewThread {
    ReviewThread {
        is_outdated: true,
        is_resolved: true,
        comments: vec![ReviewComment {
            path: "lib.rs".into(),
            url: "https://github.com/o/r/pull/1#discussion_r42".into(),
            ..ReviewComment::default()
        }],
        ..ReviewThread::default()
    }
}

#[rstest]
fn pure_projection_keeps_the_grouped_review_contract(outdated: ReviewThread) {
    let thread = ReviewThread {
        is_outdated: false,
        is_resolved: false,
        ..outdated
    };
    let selected = select(
        Selection {
            comment: None,
            files: &["lib.rs".into()],
            show_outdated: false,
        },
        vec![thread],
    )
    .expect("in-memory selection");
    let Selected::Threads(threads) = selected else {
        panic!("matching file must retain the populated thread")
    };
    let author = Some(User {
        login: "mona".into(),
    });
    let reviews = ["earlier", "later"].map(|body| PullRequestReview {
        body: body.into(),
        submitted_at: None,
        state: "COMMENTED".into(),
        author: author.clone(),
    });
    let Report::Selected(review) = project(threads, reviews.into()) else {
        panic!("populated projection must produce a grouped review")
    };
    assert_eq!(
        review.summary,
        vec![("lib.rs".into(), 1)],
        "count selected comments"
    );
    assert_eq!(review.threads.len(), 1, "retain selected thread");
    assert_eq!(review.reviews.len(), 1, "keep one review per author");
    assert_eq!(
        review.reviews.first().expect("one retained review").body,
        "later",
        "later equal-time review wins"
    );
}

#[test]
fn command_file_selection_uses_all_initial_comments() {
    let thread = ReviewThread {
        comments: vec![
            ReviewComment {
                path: "a.rs".into(),
                ..ReviewComment::default()
            },
            ReviewComment {
                path: "b.rs".into(),
                ..ReviewComment::default()
            },
        ],
        ..ReviewThread::default()
    };
    let selected = select(
        Selection {
            comment: None,
            files: &["b.rs".into()],
            show_outdated: false,
        },
        vec![thread],
    )
    .expect("select plain thread");
    assert!(
        matches!(selected, Selected::Threads(threads) if threads.len() == 1),
        "a matching second comment must retain the thread"
    );
}

#[rstest]
#[case::hidden(false, false)]
#[case::visible(true, true)]
fn in_memory_selection_honours_outdated_flag(
    outdated: ReviewThread,
    #[case] show_outdated: bool,
    #[case] retained: bool,
) {
    let selected = select(
        Selection {
            comment: None,
            files: &[],
            show_outdated,
        },
        vec![ReviewThread {
            is_resolved: false,
            ..outdated
        }],
    )
    .expect("select plain outdated thread");
    assert_eq!(
        matches!(selected, Selected::Threads(_)),
        retained,
        "outdated visibility must match the command flag"
    );
}

#[rstest]
#[case(None, vec![], Empty::NoThreads)]
#[case(None, vec!["other.rs".into()], Empty::NoFiles)]
#[case(Some(42), vec![], Empty::Outdated)]
#[tokio::test]
async fn empty_reports_skip_reviews(
    outdated: ReviewThread,
    #[case] comment: Option<u64>,
    #[case] files: Vec<String>,
    #[case] expected: Empty,
) {
    let report = load(
        Selection {
            comment,
            files: &files,
            show_outdated: false,
        },
        |options| {
            assert_eq!(
                options.include_resolved,
                comment.is_some(),
                "explicit discussions include resolved threads"
            );
            assert!(
                !options.include_outdated,
                "explicit discussions search outdated threads without displaying them"
            );
            ready(Ok(if comment.is_some() {
                vec![outdated]
            } else {
                vec![]
            }))
        },
        || {
            ready(Err(VkError::Reference(
                crate::ref_parser::ReferenceError::InvalidRef,
            )))
        },
    )
    .await
    .expect("empty reports must not load reviews");
    assert!(
        matches!(report,Report::Empty(reason) if reason == expected),
        "unexpected projection {report:?}"
    );
}

#[rstest]
#[case(false)]
#[case(true)]
#[tokio::test]
async fn missing_is_not_hidden(#[case] show_outdated: bool) {
    let result = load(
        Selection {
            comment: Some(42),
            files: &[],
            show_outdated,
        },
        |_| ready(Ok(vec![])),
        || {
            ready(Err(VkError::Reference(
                crate::ref_parser::ReferenceError::InvalidRef,
            )))
        },
    )
    .await;
    assert!(
        matches!(
            result,
            Err(VkError::ResourceNotFound(crate::MissingResource::Comment(
                42
            )))
        ),
        "missing ID must be preserved: {result:?}"
    );
}

#[rstest]
#[tokio::test]
async fn explicit_discussion_overrides_files(outdated: ReviewThread) {
    let report = load(
        Selection {
            comment: Some(42),
            files: &["other.rs".into()],
            show_outdated: true,
        },
        |_| ready(Ok(vec![outdated])),
        || ready(Ok(vec![])),
    )
    .await
    .expect("selected thread");
    let Report::Selected(review) = report else {
        panic!("explicit ID must override file restrictions")
    };
    assert_eq!(
        review.summary,
        vec![("lib.rs".to_owned(), 1)],
        "summarize only selected comments"
    );
    assert_eq!(review.threads.len(), 1, "preserve selected thread");
}

#[rstest]
#[case("lib.rs", true)]
#[case("other.rs", false)]
#[tokio::test]
async fn file_selection_filters_populated_threads(
    outdated: ReviewThread,
    #[case] file: &str,
    #[case] matches_file: bool,
) {
    let thread = ReviewThread {
        is_outdated: false,
        is_resolved: false,
        ..outdated
    };
    let report = load(
        Selection {
            comment: None,
            files: &[file.to_owned()],
            show_outdated: false,
        },
        |_| ready(Ok(vec![thread])),
        || {
            ready(if matches_file {
                Ok(vec![])
            } else {
                Err(VkError::InvalidEndpoint)
            })
        },
    )
    .await
    .expect("filtered-out threads must not trigger a review request");
    match report {
        Report::Selected(review) => {
            assert!(matches_file, "unmatched file must not retain a thread");
            assert_eq!(review.threads.len(), 1, "the matching thread must survive");
            assert_eq!(
                review.summary,
                vec![(file.to_owned(), 1)],
                "summary follows selection"
            );
        }
        Report::Empty(reason) => {
            assert!(!matches_file, "a matching thread must not disappear");
            assert_eq!(
                reason,
                Empty::NoFiles,
                "file filter removed a populated thread"
            );
        }
    }
}
