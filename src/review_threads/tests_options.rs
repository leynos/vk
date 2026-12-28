//! Tests for fetching review threads with options, retries and number bounds.

use super::tests::{comment, pagination_client, repo};
use super::*;
use crate::VkError;
use crate::api::GraphQLClient;
use crate::ref_parser::RepoInfo;
use crate::test_utils::{TestClient, start_server};
use rstest::{fixture, rstest};
use std::sync::atomic::Ordering;

#[fixture]
async fn retry_client() -> Result<TestClient, Box<dyn std::error::Error>> {
    let page1 = serde_json::json!({
        "data": {"repository": {"pullRequest": {"reviewThreads": {
            "nodes": [{
                "id": "t1",
                "isResolved": false,
                "isOutdated": false,
                "comments": {"nodes": [], "pageInfo": {"hasNextPage": false, "endCursor": null}}
            }],
            "pageInfo": {"hasNextPage": true, "endCursor": "c1"},
        }}}}
    })
    .to_string();
    let error = "{}".to_owned();
    let page2 = serde_json::json!({
        "data": {"repository": {"pullRequest": {"reviewThreads": {
            "nodes": [{
                "id": "t2",
                "isResolved": false,
                "isOutdated": false,
                "comments": {"nodes": [], "pageInfo": {"hasNextPage": false, "endCursor": null}}
            }],
            "pageInfo": {"hasNextPage": false, "endCursor": null},
        }}}}
    })
    .to_string();
    start_server(vec![page1, error, page2])
}

#[rstest]
#[tokio::test]
async fn retries_bad_page_and_preserves_order(
    repo: RepoInfo,
    #[future] retry_client: Result<TestClient, Box<dyn std::error::Error>>,
) -> Result<(), Box<dyn std::error::Error>> {
    let TestClient {
        client, join, hits, ..
    } = retry_client.await?;
    let threads =
        fetch_review_threads_with_options(&client, &repo, 1, FetchOptions::unresolved_current())
            .await
            .expect("fetch threads");
    let ids: Vec<_> = threads.iter().map(|t| t.id.as_str()).collect();
    assert_eq!(ids, ["t1", "t2"], "retries bad page and preserves order");
    assert_eq!(
        hits.load(Ordering::SeqCst),
        3,
        "retries bad page and preserves order"
    );
    join.shutdown().await;

    Ok(())
}

#[rstest]
#[tokio::test]
async fn rejects_out_of_range_number(repo: RepoInfo) {
    let client = GraphQLClient::new("token", None).expect("client");
    let number = i32::MAX as u64 + 1;
    let err = fetch_review_threads_with_options(
        &client,
        &repo,
        number,
        FetchOptions::unresolved_current(),
    )
    .await
    .expect_err("error");
    assert!(
        matches!(err, VkError::InvalidNumber),
        "rejects out of range number"
    );
}

#[rstest]
#[tokio::test]
async fn accepts_max_i32_number(repo: RepoInfo) -> Result<(), Box<dyn std::error::Error>> {
    // Minimal valid response with no threads.
    let body = serde_json::json!({
        "data": {"repository": {"pullRequest": {"reviewThreads": {
            "nodes": [],
            "pageInfo": { "hasNextPage": false, "endCursor": null }
        }}}}
    })
    .to_string();
    let TestClient {
        client, join, hits, ..
    } = start_server(vec![body])?;
    let threads = fetch_review_threads_with_options(
        &client,
        &repo,
        i32::MAX as u64,
        FetchOptions::unresolved_current(),
    )
    .await
    .expect("should accept i32::MAX");
    assert!(threads.is_empty(), "accepts max i32 number");
    assert_eq!(
        hits.load(Ordering::SeqCst),
        1,
        "unexpected number of HTTP calls"
    );
    join.shutdown().await;

    Ok(())
}

#[rstest]
#[tokio::test]
async fn fetch_review_threads_with_options_can_include_resolved(
    repo: RepoInfo,
) -> Result<(), Box<dyn std::error::Error>> {
    let body = serde_json::json!({
        "data": {"repository": {"pullRequest": {"reviewThreads": {
            "nodes": [
                {
                    "id": "t1",
                    "isResolved": true,
                    "isOutdated": false,
                    "comments": {"nodes": [comment("c1")], "pageInfo": {"hasNextPage": false, "endCursor": null}}
                },
                {
                    "id": "t2",
                    "isResolved": false,
                "isOutdated": false,
                    "comments": {"nodes": [comment("c2")], "pageInfo": {"hasNextPage": false, "endCursor": null}}
                }
            ],
            "pageInfo": {"hasNextPage": false, "endCursor": null}
        }}}}
    }).to_string();
    let TestClient { client, join, .. } = start_server(vec![body.clone()])?;
    let all = fetch_review_threads_with_options(
        &client,
        &repo,
        1,
        FetchOptions {
            include_resolved: true,
            include_outdated: true,
        },
    )
    .await
    .expect("fetch threads");
    assert_eq!(
        all.len(),
        2,
        "fetch review threads with options can include resolved"
    );
    join.shutdown().await;

    let TestClient {
        client: active_client,
        join: server_task,
        ..
    } = start_server(vec![body])?;
    let unresolved_only = fetch_review_threads_with_options(
        &active_client,
        &repo,
        1,
        FetchOptions {
            include_resolved: false,
            include_outdated: true,
        },
    )
    .await
    .expect("fetch threads");
    assert_eq!(
        unresolved_only.len(),
        1,
        "fetch review threads with options can include resolved"
    );
    assert!(
        unresolved_only.first().is_some_and(|t| !t.is_resolved),
        "fetch review threads with options can include resolved"
    );
    server_task.shutdown().await;

    Ok(())
}

/// Script comment pages only for the threads that survive the outdated filter.
fn outdated_pages(include_outdated: bool) -> Vec<String> {
    let threads_body = serde_json::json!({
        "data": {"repository": {"pullRequest": {"reviewThreads": {
            "nodes": [
                {
                    "id": "t1",
                    "isResolved": false,
                    "isOutdated": true,
                    "comments": {"nodes": [], "pageInfo": {"hasNextPage": true, "endCursor": "c1"}}
                },
                {
                    "id": "t2",
                    "isResolved": false,
                    "isOutdated": false,
                    "comments": {"nodes": [], "pageInfo": {"hasNextPage": true, "endCursor": "c2"}}
                }
            ],
            "pageInfo": {"hasNextPage": false, "endCursor": null}
        }}}}
    })
    .to_string();
    let mut bodies = vec![threads_body];
    for cursor in ["c1", "c2"]
        .into_iter()
        .skip(usize::from(!include_outdated))
    {
        bodies.push(
            serde_json::json!({
                "data": {"node": {"comments": {
                    "nodes": [comment(cursor)],
                    "pageInfo": {"hasNextPage": false, "endCursor": null}
                }}}
            })
            .to_string(),
        );
    }
    bodies
}

#[rstest]
#[case::skip(false, vec!["t2"], 2)]
#[case::include(true, vec!["t1", "t2"], 3)]
#[tokio::test]
async fn fetch_review_threads_with_options_filters_outdated(
    repo: RepoInfo,
    #[case] include_outdated: bool,
    #[case] expected_ids: Vec<&'static str>,
    #[case] expected_hits: usize,
) -> Result<(), Box<dyn std::error::Error>> {
    let bodies = outdated_pages(include_outdated);
    let TestClient {
        client, join, hits, ..
    } = start_server(bodies)?;
    let threads = fetch_review_threads_with_options(
        &client,
        &repo,
        1,
        FetchOptions {
            include_resolved: false,
            include_outdated,
        },
    )
    .await
    .expect("fetch threads");
    assert_eq!(
        threads.len(),
        expected_ids.len(),
        "unexpected thread count for include_outdated={include_outdated}"
    );
    let ids: Vec<_> = threads.iter().map(|t| t.id.as_ref()).collect();
    for expected in expected_ids {
        assert!(
            ids.contains(&expected),
            "missing thread {expected} from {ids:?}"
        );
    }
    assert_eq!(
        hits.load(Ordering::SeqCst),
        expected_hits,
        "unexpected page count for include_outdated={include_outdated}"
    );
    join.shutdown().await;

    Ok(())
}

#[rstest]
#[tokio::test]
async fn threads_with_many_comments_do_not_duplicate_first_page(
    repo: RepoInfo,
    #[future] pagination_client: Result<TestClient, Box<dyn std::error::Error>>,
) -> Result<(), Box<dyn std::error::Error>> {
    let TestClient { client, join, .. } = pagination_client.await?;
    let threads =
        fetch_review_threads_with_options(&client, &repo, 1, FetchOptions::unresolved_current())
            .await
            .expect("fetch threads");
    let thread = threads.first().expect("thread present");
    assert_eq!(
        thread.comments.nodes.len(),
        101,
        "threads with many comments do not duplicate first page"
    );
    let bodies: Vec<_> = thread
        .comments
        .nodes
        .iter()
        .map(|c| c.body.clone())
        .collect();
    assert_eq!(
        bodies,
        (0..=100).map(|i| format!("c{i}")).collect::<Vec<_>>(),
        "threads with many comments do not duplicate first page"
    );
    join.shutdown().await;

    Ok(())
}
