//! Process tests for App-authenticated pagination and discussion fragments.

use serde_json::{Value, json};

use super::support::{
    EmptyPage, Harness, assert_graphql_used_installation_token, assert_scope, branch_pr,
    branch_pr_page, empty_page, graphql_bodies, init_git_checkout,
};

/// GraphQL requests sent with `operation`.
fn operation_requests(harness: &Harness, operation: &str) -> Vec<Value> {
    graphql_bodies(harness)
        .into_iter()
        .filter(|body| body.get("operationName") == Some(&json!(operation)))
        .collect()
}

/// One review-thread node with a single comment.
fn thread_node(id: &str, is_resolved: bool, body: &str, url: &str) -> Value {
    json!({
        "id": id,
        "isResolved": is_resolved,
        "isOutdated": false,
        "comments": {
            "nodes": [{
                "body": body,
                "diffHunk": "@@ -1 +1 @@\n-old\n+new\n",
                "originalPosition": null,
                "position": null,
                "path": "src/lib.rs",
                "url": url,
                "author": {"login": "alice"}
            }],
            "pageInfo": {"hasNextPage": false, "endCursor": null}
        }
    })
}

/// One page of review threads.
fn threads_page(nodes: &[Value], next_cursor: Option<&str>) -> Value {
    json!({
        "data": {
            "repository": {
                "pullRequest": {
                    "reviewThreads": {
                        "nodes": nodes,
                        "pageInfo": {
                            "hasNextPage": next_cursor.is_some(),
                            "endCursor": next_cursor
                        }
                    }
                }
            }
        }
    })
}

#[test]
fn branch_lookup_paginates_and_matches_the_fork_owner_through_app() {
    let harness = Harness::new();
    init_git_checkout(&harness.sandbox);
    harness
        .github
        .enqueue_graphql(&branch_pr_page(8, "other-owner", Some("cursor-1")));
    harness
        .github
        .enqueue_graphql(&branch_pr_page(7, "leynos", None));
    harness
        .github
        .enqueue_graphql(&empty_page(EmptyPage::Threads));

    let run = harness.run(&["pr"]);

    assert_eq!(
        run.code, 0,
        "the branch lookup finds the fork's PR: {run:?}"
    );
    assert!(run.stdout.contains("No unresolved comments."), "{run:?}");
    let pages = operation_requests(&harness, "PrForBranchQuery");
    assert_eq!(
        pages.len(),
        2,
        "both branch lookup pages are read: {pages:?}"
    );
    assert_eq!(
        pages
            .get(1)
            .and_then(|body| body.pointer("/variables/after")),
        Some(&json!("cursor-1")),
        "the second page follows the first page's cursor: {pages:?}"
    );
    let threads = operation_requests(&harness, "ThreadsQuery");
    assert_eq!(
        threads
            .first()
            .and_then(|body| body.pointer("/variables/number")),
        Some(&json!(7)),
        "the matching fork owner selects PR 7: {threads:?}"
    );
    assert_scope(
        &harness,
        &json!({ "metadata": "read", "pull_requests": "read" }),
    );
    assert_graphql_used_installation_token(&harness);
}

#[test]
fn discussion_fragment_selects_a_resolved_thread_across_pages_through_app() {
    let harness = Harness::new();
    init_git_checkout(&harness.sandbox);
    harness.github.enqueue_graphql(&branch_pr(7));
    harness.github.enqueue_graphql(&threads_page(
        &[thread_node(
            "PRRT_target",
            true,
            "Requested resolved comment",
            "https://github.com/leynos/example/pull/7#discussion_r123",
        )],
        Some("threads-1"),
    ));
    harness.github.enqueue_graphql(&threads_page(
        &[thread_node(
            "PRRT_other",
            false,
            "Other comment",
            "https://github.com/leynos/example/pull/7#discussion_r456",
        )],
        None,
    ));
    harness
        .github
        .enqueue_graphql(&empty_page(EmptyPage::Reviews));

    let run = harness.run(&["pr", "#discussion_r123"]);

    assert_eq!(run.code, 0, "the fragment resolves its thread: {run:?}");
    assert!(
        run.stdout.contains("Requested resolved comment"),
        "the selected resolved thread is printed: {}",
        run.stdout
    );
    assert!(
        !run.stdout.contains("Other comment"),
        "unrelated threads are filtered out: {}",
        run.stdout
    );
    let pages = operation_requests(&harness, "ThreadsQuery");
    assert_eq!(
        pages.len(),
        2,
        "both review-thread pages are read: {pages:?}"
    );
    assert_eq!(
        pages
            .get(1)
            .and_then(|body| body.pointer("/variables/cursor")),
        Some(&json!("threads-1")),
        "the second thread page follows the first cursor: {pages:?}"
    );
    assert_scope(
        &harness,
        &json!({ "metadata": "read", "pull_requests": "read" }),
    );
    assert_graphql_used_installation_token(&harness);
}
