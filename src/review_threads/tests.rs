//! Tests for review thread fetching helpers.

use super::*;
use crate::{MissingResource, VkError};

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
        comments: CommentConnection {
            nodes: vec![ReviewComment {
                url: "https://example.com#discussion_r1".into(),
                ..Default::default()
            }],
            ..Default::default()
        },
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
            comments: CommentConnection {
                nodes: vec![ReviewComment {
                    url: "https://example.com#discussion_r1".into(),
                    ..Default::default()
                }],
                ..Default::default()
            },
            ..Default::default()
        },
        ReviewThread {
            comments: CommentConnection {
                nodes: vec![ReviewComment {
                    url: "https://example.com#discussion_r2".into(),
                    ..Default::default()
                }],
                ..Default::default()
            },
            ..Default::default()
        },
    ];
    let thread = thread_for_comment(threads, 2).expect("thread present");
    assert_eq!(
        thread.comments.nodes.len(),
        1,
        "thread for comment picks correct thread among multiple"
    );
    let url = thread.comments.nodes.first().map(|c| c.url.as_str());
    assert_eq!(
        url,
        Some("https://example.com#discussion_r2"),
        "select the matching thread"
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
        comments: CommentConnection {
            nodes: vec![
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
        },
        ..Default::default()
    }];
    let thread = thread_for_comment(threads, id).expect("thread present");
    assert_eq!(
        thread.comments.nodes.len(),
        expected,
        "the slice must start at comment {id}"
    );
    let body = thread
        .comments
        .nodes
        .first()
        .map(|comment| comment.body.as_str());
    assert_eq!(
        body,
        Some(expected_body),
        "the selected comment must be first"
    );
}

#[rstest]
#[case::empty("")]
#[case::whitespace(" ")]
#[tokio::test]
async fn comment_path_validation_error(
    repo: RepoInfo,
    #[case] path_value: &str,
    #[future]
    #[with(serde_json::Value::String(path_value.to_string()))]
    path_variant_client: TestClient,
) {
    let TestClient { client, join, .. } = path_variant_client.await;
    let err =
        fetch_review_threads_with_options(&client, &repo, 1, FetchOptions::unresolved_current())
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

#[tokio::test]
async fn null_comment_continuation_preserves_the_missing_thread_id() {
    let first = serde_json::json!({"data": {"repository": {"pullRequest": {
        "reviewThreads": {
            "nodes": [{"id": "missing-thread", "isResolved": false, "isOutdated": false,
                "comments": {"nodes": [comment("first")],
                    "pageInfo": {"hasNextPage": true, "endCursor": "cursor"}}}],
            "pageInfo": {"hasNextPage": false, "endCursor": null}
        }
    }}}});
    let TestClient { client, join, .. } = start_server(vec![
        first.to_string(),
        serde_json::json!({"data": {"node": null}}).to_string(),
    ]);
    let result =
        fetch_review_threads_with_options(&client, &repo(), 42, FetchOptions::unresolved_current())
            .await;
    join.shutdown().await;
    assert!(
        matches!(&result, Err(VkError::MissingThreadNode { thread_id }) if thread_id.as_ref() == "missing-thread"),
        "a vanished continuation node must retain its thread identifier: {result:?}"
    );
}
