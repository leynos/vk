//! Tests for review thread fetching helpers.

use super::*;
use crate::{MissingResource, VkError};

#[derive(Clone, Copy)]
enum ThreadStatus {
    Current,
    Resolved,
    Outdated,
    ResolvedOutdated,
}

#[rstest]
#[case::current_matching(ThreadStatus::Current, "src/lib.rs", None, true)]
#[case::resolved(ThreadStatus::Resolved, "src/lib.rs", None, false)]
#[case::outdated(ThreadStatus::Outdated, "src/lib.rs", None, false)]
#[case::different_file(ThreadStatus::Current, "README.md", None, false)]
#[case::explicit_needs_a_match(ThreadStatus::ResolvedOutdated, "README.md", Some(42), false)]
fn selection_is_pure_over_thread_values(
    #[case] status: ThreadStatus,
    #[case] path: &str,
    #[case] comment: Option<u64>,
    #[case] expected: bool,
) {
    let files = vec!["src/lib.rs".to_owned()];
    let thread = ReviewThread {
        is_resolved: matches!(
            status,
            ThreadStatus::Resolved | ThreadStatus::ResolvedOutdated
        ),
        is_outdated: matches!(
            status,
            ThreadStatus::Outdated | ThreadStatus::ResolvedOutdated
        ),
        comments: vec![ReviewComment {
            path: path.to_owned(),
            ..ReviewComment::default()
        }],
        ..ReviewThread::default()
    };
    let options = FetchOptions {
        files,
        comment,
        ..FetchOptions::default()
    };
    assert_eq!(
        should_load_thread(&thread, false, &options),
        expected,
        "selection mismatch for {thread:?} and {options:?}"
    );
}

#[test]
fn any_initial_comment_selects_a_file() {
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
    let options = FetchOptions {
        files: vec!["b.rs".into()],
        ..FetchOptions::default()
    };
    assert!(
        should_load_thread(&thread, true, &options),
        "a later comment in the initial page must select the thread"
    );
    assert!(
        should_load_thread(&thread, false, &options),
        "the completed selection must agree with initial-page selection"
    );
}

#[rstest]
#[case(serde_json::json!({"repository": null}), MissingResource::Repository)]
#[case(serde_json::json!({"repository": {"pullRequest": null}}), MissingResource::PullRequest(42))]
#[tokio::test]
async fn missing_repository_or_pull_request_is_typed(
    #[case] data: serde_json::Value,
    #[case] expected: MissingResource,
) {
    let TestClient { client, join, .. } =
        start_server(vec![serde_json::json!({"data": data}).to_string()]);
    let error =
        fetch_review_threads_with_options(&client, &repo(), 42, FetchOptions::unresolved_current())
            .await
            .expect_err("missing resource must fail");
    assert!(
        matches!(error, VkError::ResourceNotFound(resource) if resource == expected),
        "nullable resources must have a semantic error"
    );
    join.shutdown().await;
}
use crate::ref_parser::RepoInfo;
use crate::test_utils::{TestClient, start_server};
use rstest::{fixture, rstest};

#[fixture]
pub(super) fn repo() -> RepoInfo {
    RepoInfo {
        owner: "o".into(),
        name: "r".into(),
    }
}

#[fixture]
async fn missing_nodes_client() -> TestClient {
    let body = serde_json::json!({
        "data": {
            "repository": {
                "pullRequest": {
                    "reviewThreads": {
                        "pageInfo": { "hasNextPage": false, "endCursor": null }
                    }
                }
            }
        }
    })
    .to_string();
    // Serve enough identical pages to cover retries/pagination during the test.
    start_server(vec![body.clone(); 6])
}

pub(super) fn comment(body: &str) -> serde_json::Value {
    serde_json::json!({
        "body": body,
        "diffHunk": "",
        "originalPosition": null,
        "position": null,
        "path": "f",
        "url": "",
        "author": null
    })
}

#[fixture]
pub(super) async fn pagination_client() -> TestClient {
    let first: Vec<_> = (0..100).map(|i| comment(&format!("c{i}"))).collect();
    let thread_body = serde_json::json!({
        "data": {"repository": {"pullRequest": {"reviewThreads": {
            "nodes": [{
                "id": "t",
                "isResolved": false,
                "isOutdated": false,
                "comments": {"nodes": first, "pageInfo": {"hasNextPage": true, "endCursor": "c99"}}
            }],
            "pageInfo": {"hasNextPage": false, "endCursor": null}
        }}}}
    })
    .to_string();
    let comment_body = serde_json::json!({
        "data": {"node": {"comments": {
            "nodes": [comment("c100")],
            "pageInfo": {"hasNextPage": false, "endCursor": null}
        }}}
    })
    .to_string();
    start_server(vec![thread_body, comment_body])
}

#[expect(
    clippy::unused_async,
    reason = "fixture remains async for symmetry with other variants"
)]
#[allow(
    unfulfilled_lint_expectations,
    reason = "clippy::unused_async may not trigger in all toolchains"
)]
#[fixture]
async fn path_variant_client(
    #[default(serde_json::Value::Null)] path_value: serde_json::Value,
) -> TestClient {
    // Intentionally async: other variants await I/O.
    let body = serde_json::json!({
        "data": {"repository": {"pullRequest": {"reviewThreads": {
            "nodes": [{
                "id": "t",
                "isResolved": false,
                "isOutdated": false,
                "comments": {"nodes": [{
                    "body": "c",
                    "diffHunk": "",
                    "originalPosition": null,
                    "position": null,
                    "path": path_value,
                    "url": "",
                    "author": null
                }], "pageInfo": {"hasNextPage": false, "endCursor": null}}
            }],
            "pageInfo": {"hasNextPage": false, "endCursor": null}
        }}}}
    })
    .to_string();
    start_server(vec![body])
}

#[rstest]
#[tokio::test]
async fn missing_nodes_report_incomplete_review(
    repo: RepoInfo,
    #[future] missing_nodes_client: TestClient,
) {
    let TestClient { client, join, .. } = missing_nodes_client.await;
    let result =
        fetch_review_threads_with_options(&client, &repo, 1, FetchOptions::unresolved_current())
            .await;
    let error = result.expect_err("omitted nodes cannot prove an empty review");
    assert!(
        matches!(&error, VkError::BadResponseSerde { message, .. } if message.contains("missing field `nodes`")),
        "omitted nodes must retain the decoding failure: {error:?}"
    );
    join.shutdown().await;
}

#[test]
fn thread_for_comment_returns_none_for_missing_id() {
    let threads = vec![ReviewThread {
        comments: vec![ReviewComment {
            url: "https://example.com#discussion_r1".into(),
            ..Default::default()
        }],
        ..Default::default()
    }];
    assert!(
        thread_for_comment(threads, 2).is_none(),
        "thread for comment returns none for missing id"
    );
}

#[test]
fn thread_for_comment_picks_correct_thread_among_multiple() {
    let threads = vec![
        ReviewThread {
            comments: vec![ReviewComment {
                url: "https://example.com#discussion_r1".into(),
                ..Default::default()
            }],
            ..Default::default()
        },
        ReviewThread {
            comments: vec![ReviewComment {
                url: "https://example.com#discussion_r2".into(),
                ..Default::default()
            }],
            ..Default::default()
        },
    ];
    let thread = thread_for_comment(threads, 2).expect("thread present");
    assert_eq!(thread.comments.len(), 1, "select the matching thread");
    let url = thread.comments.first().map(|c| c.url.as_str());
    assert_eq!(
        url,
        Some("https://example.com#discussion_r2"),
        "retain the requested comment"
    );
}

#[rstest]
#[case::first(1, 2, "")]
#[case::second(2, 1, "second")]
fn thread_for_comment_handles_position(
    #[case] id: u64,
    #[case] expected: usize,
    #[case] expected_body: &str,
) {
    let threads = vec![ReviewThread {
        comments: vec![
            ReviewComment {
                url: "https://example.com#discussion_r1".into(),
                ..Default::default()
            },
            ReviewComment {
                body: "second".into(),
                url: "https://example.com#discussion_r2".into(),
                ..Default::default()
            },
        ],
        ..Default::default()
    }];
    let thread = thread_for_comment(threads, id).expect("thread present");
    assert_eq!(
        thread.comments.len(),
        expected,
        "the slice must start at comment {id}"
    );
    assert_eq!(
        thread.comments.first().map(|comment| comment.body.as_str()),
        Some(expected_body),
        "the selected comment must be first"
    );
}

#[rstest]
#[case::empty("", vec![])]
#[case::whitespace(" ", vec![])]
#[case::empty_discarded("", vec!["other.rs".to_owned()])]
#[case::whitespace_discarded(" ", vec!["other.rs".to_owned()])]
#[tokio::test]
async fn comment_path_validation_error(
    repo: RepoInfo,
    #[case] path_value: &str,
    #[case] files: Vec<String>,
    #[future]
    #[with(serde_json::Value::String(path_value.to_string()))]
    path_variant_client: TestClient,
) {
    let TestClient { client, join, .. } = path_variant_client.await;
    let err = fetch_review_threads_with_options(
        &client,
        &repo,
        1,
        FetchOptions {
            files,
            ..FetchOptions::default()
        },
    )
    .await
    .expect_err("expected error");
    match err {
        VkError::EmptyCommentPath { thread_id, index } => {
            assert_eq!(thread_id.as_ref(), "t", "comment path validation error");
            assert_eq!(index, 0, "unexpected index for {path_value:?}");
        }
        other => panic!("unexpected error: {other}"),
    }
    join.shutdown().await;
}

#[rstest]
#[tokio::test]
async fn null_comment_path_is_error(
    repo: RepoInfo,
    #[future]
    #[with(serde_json::Value::Null)]
    path_variant_client: TestClient,
) {
    let TestClient { client, join, .. } = path_variant_client.await;
    let err =
        fetch_review_threads_with_options(&client, &repo, 1, FetchOptions::unresolved_current())
            .await
            .expect_err("expected error");
    let VkError::BadResponseSerde {
        status,
        message,
        snippet,
    } = err
    else {
        panic!("unexpected error: {err:?}");
    };
    assert_eq!(status, 200, "null comment path is error");
    assert!(message.contains("comments.nodes[0].path"), "{message}");
    assert!(snippet.contains("reviewThreads"), "{snippet}");
    join.shutdown().await;
}

mod filters;
