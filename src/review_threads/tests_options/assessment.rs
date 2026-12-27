//! Regressions for status filtering and explicit discussion pagination.

use super::*;

/// Change one field of a generated comment fixture without indexing JSON.
fn comment_with_field(body: &str, field: &str, value: serde_json::Value) -> serde_json::Value {
    let mut comment = comment(body);
    comment
        .as_object_mut()
        .expect("comment is an object")
        .insert(field.into(), value);
    comment
}

#[rstest]
#[case::resolved(true, false)]
#[case::outdated(false, true)]
#[tokio::test]
async fn excluded_status_does_not_validate_its_comment_path(
    repo: RepoInfo,
    #[case] is_resolved: bool,
    #[case] is_outdated: bool,
) {
    let invalid = comment_with_field("discarded", "path", serde_json::json!(""));
    let body = serde_json::json!({"data": {"repository": {"pullRequest": {"reviewThreads": {
        "nodes": [{
            "id": "excluded", "isResolved": is_resolved, "isOutdated": is_outdated,
            "comments": {"nodes": [invalid], "pageInfo": {"hasNextPage": false, "endCursor": null}}
        }],
        "pageInfo": {"hasNextPage": false, "endCursor": null}
    }}}}})
    .to_string();
    let TestClient {
        client, join, hits, ..
    } = start_server(vec![body]);
    let threads = fetch_review_threads_with_options(&client, &repo, 1, FetchOptions::default())
        .await
        .expect("excluded thread must not be validated");
    assert!(threads.is_empty(), "excluded status produces no threads");
    assert_eq!(hits.load(Ordering::SeqCst), 1, "no continuation needed");
    join.shutdown().await;
}

#[rstest]
#[tokio::test]
async fn known_discussion_skips_unrelated_continuation(repo: RepoInfo) {
    let target = comment_with_field(
        "target",
        "url",
        serde_json::json!("https://github.com/o/r/pull/1#discussion_r42"),
    );
    let body = serde_json::json!({"data": {"repository": {"pullRequest": {"reviewThreads": {
        "nodes": [
            {"id": "unrelated", "isResolved": false, "isOutdated": false,
             "comments": {"nodes": [comment("other")], "pageInfo": {"hasNextPage": true, "endCursor": "next"}}},
            {"id": "owner", "isResolved": false, "isOutdated": false,
             "comments": {"nodes": [target], "pageInfo": {"hasNextPage": false, "endCursor": null}}}
        ],
        "pageInfo": {"hasNextPage": false, "endCursor": null}
    }}}}}).to_string();
    let TestClient {
        client, join, hits, ..
    } = start_server(vec![body]);
    let threads = fetch_review_threads_with_options(
        &client,
        &repo,
        1,
        FetchOptions {
            comment: Some(42),
            ..FetchOptions::default()
        },
    )
    .await
    .expect("known owner needs no unrelated continuation");
    assert_eq!(threads.len(), 1, "only the owner is retained");
    assert_eq!(
        threads.first().map(|thread| thread.id.as_str()),
        Some("owner"),
        "retain the known owner"
    );
    assert_eq!(
        hits.load(Ordering::SeqCst),
        1,
        "only initial listing is fetched"
    );
    join.shutdown().await;
}

#[rstest]
#[tokio::test]
async fn discussion_on_later_page_is_found(repo: RepoInfo) {
    let target = comment_with_field(
        "target",
        "url",
        serde_json::json!("https://github.com/o/r/pull/1#discussion_r42"),
    );
    let listing = serde_json::json!({"data": {"repository": {"pullRequest": {"reviewThreads": {
        "nodes": [{"id": "owner", "isResolved": false, "isOutdated": false,
            "comments": {"nodes": [comment("first")], "pageInfo": {"hasNextPage": true, "endCursor": "next"}}}],
        "pageInfo": {"hasNextPage": false, "endCursor": null}
    }}}}}).to_string();
    let continuation = serde_json::json!({"data": {"node": {"comments": {
        "nodes": [target], "pageInfo": {"hasNextPage": false, "endCursor": null}
    }}}})
    .to_string();
    let TestClient {
        client, join, hits, ..
    } = start_server(vec![listing, continuation]);
    let threads = fetch_review_threads_with_options(
        &client,
        &repo,
        1,
        FetchOptions {
            comment: Some(42),
            ..FetchOptions::default()
        },
    )
    .await
    .expect("later comment remains searchable");
    assert_eq!(threads.len(), 1, "retain the owner after continuation");
    assert_eq!(hits.load(Ordering::SeqCst), 2, "fetch one continuation");
    join.shutdown().await;
}

#[rstest]
#[case::initial(false, 1)]
#[case::later(true, 2)]
#[tokio::test]
async fn hidden_outdated_discussion_stops_at_its_target(
    repo: RepoInfo,
    #[case] is_later: bool,
    #[case] expected_requests: usize,
) {
    use crate::commands::review::{Empty, Report, Selection, load};

    let target = comment_with_field(
        "target",
        "url",
        serde_json::json!("https://github.com/o/r/pull/1#discussion_r42"),
    );
    let first = if is_later {
        comment("first")
    } else {
        target.clone()
    };
    let listing = serde_json::json!({"data": {"repository": {"pullRequest": {"reviewThreads": {
        "nodes": [{"id": "owner", "isResolved": false, "isOutdated": true,
            "comments": {"nodes": [first], "pageInfo": {"hasNextPage": true, "endCursor": "second"}}}],
        "pageInfo": {"hasNextPage": false, "endCursor": null}
    }}}}}).to_string();
    let mut responses = vec![listing];
    if is_later {
        responses.push(
            serde_json::json!({"data": {"node": {"comments": {
                "nodes": [target], "pageInfo": {"hasNextPage": true, "endCursor": "unavailable"}
            }}}})
            .to_string(),
        );
    }
    let TestClient {
        client, join, hits, ..
    } = start_server(responses);
    let observed_state = std::cell::Cell::new(None);
    let report = load(
        Selection {
            comment: Some(42),
            files: &[],
            show_outdated: false,
        },
        |options| async {
            let threads = fetch_review_threads_with_options(&client, &repo, 1, options).await?;
            observed_state.set(threads.first().map(|thread| thread.comment_state));
            Ok(threads)
        },
        || async { Err(VkError::InvalidEndpoint) },
    )
    .await
    .expect("known hidden match needs no following request");
    assert!(
        matches!(report, Report::Empty(Empty::Outdated)),
        "retain the outdated outcome"
    );
    assert_eq!(
        hits.load(Ordering::SeqCst),
        expected_requests,
        "stop at the matching page"
    );
    assert_eq!(
        observed_state.get(),
        Some(CommentLoadState::HiddenOutdatedMatch),
        "the hidden thread exposes its partial state"
    );
    join.shutdown().await;
}

#[rstest]
#[tokio::test]
async fn visible_later_discussion_loads_remaining_comments(repo: RepoInfo) {
    let target = comment_with_field(
        "target",
        "url",
        serde_json::json!("https://github.com/o/r/pull/1#discussion_r42"),
    );
    let listing = serde_json::json!({"data": {"repository": {"pullRequest": {"reviewThreads": {
        "nodes": [{"id": "owner", "isResolved": false, "isOutdated": true,
            "comments": {"nodes": [comment("first")], "pageInfo": {"hasNextPage": true, "endCursor": "second"}}}],
        "pageInfo": {"hasNextPage": false, "endCursor": null}
    }}}}}).to_string();
    let second = serde_json::json!({"data": {"node": {"comments": {
        "nodes": [target], "pageInfo": {"hasNextPage": true, "endCursor": "third"}
    }}}})
    .to_string();
    let third = serde_json::json!({"data": {"node": {"comments": {
        "nodes": [comment("last")], "pageInfo": {"hasNextPage": false, "endCursor": null}
    }}}})
    .to_string();
    let TestClient {
        client, join, hits, ..
    } = start_server(vec![listing, second, third]);
    let threads = fetch_review_threads_with_options(
        &client,
        &repo,
        1,
        FetchOptions {
            comment: Some(42),
            include_outdated: true,
            ..FetchOptions::default()
        },
    )
    .await
    .expect("visible discussion loads all comments");
    assert_eq!(threads.len(), 1, "retain the visible target thread");
    assert_eq!(
        threads.first().map(|thread| thread.comments.len()),
        Some(3),
        "load the trailing visible comment"
    );
    assert_eq!(
        threads.first().map(|thread| thread.comment_state),
        Some(CommentLoadState::Complete),
        "visible discussion is complete"
    );
    assert_eq!(hits.load(Ordering::SeqCst), 3, "fetch all visible pages");
    join.shutdown().await;
}
