//! Exercise the projection through in-memory loaders, without an HTTP client.

use super::*;
use crate::review_threads::{CommentConnection, ReviewComment};
use rstest::{fixture, rstest};
use std::future::ready;

#[fixture]
fn outdated() -> ReviewThread {
    ReviewThread {
        is_outdated: true,
        is_resolved: true,
        comments: CommentConnection {
            nodes: vec![ReviewComment {
                path: "lib.rs".into(),
                url: "https://github.com/o/r/pull/1#discussion_r42".into(),
                ..ReviewComment::default()
            }],
            ..CommentConnection::default()
        },
        ..ReviewThread::default()
    }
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
            assert_eq!(
                options.include_outdated,
                comment.is_some(),
                "explicit discussions must distinguish hidden from missing"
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
