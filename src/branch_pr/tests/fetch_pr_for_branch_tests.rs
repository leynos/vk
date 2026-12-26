//! Integration-style unit tests for branch pull-request lookup.
//!
//! These drive the real path end to end: the scripted stub server answers the
//! actual `PrForBranchQuery` document, so the operation name, request
//! variables, cursor advancement, and cycle rejection are all asserted against
//! genuine HTTP traffic. The injected-fetcher boundary is covered separately
//! by [`super::fetcher_tests`].

use super::*;
use crate::api::RetryConfig;
use crate::test_utils::scripted_http::{ScriptedReply, ScriptedServer};
use rstest::{fixture, rstest};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use tokio::task::JoinHandle;
use tokio::time::Duration;

/// RAII guard for mock server cleanup with request inspection.
struct MockServer {
    client: GraphQLClient,
    join: JoinHandle<()>,
    captured: Arc<Mutex<Vec<Value>>>,
}

impl MockServer {
    fn client(&self) -> &GraphQLClient {
        &self.client
    }

    /// Get every captured GraphQL request in arrival order.
    fn requests(&self) -> Vec<Value> {
        self.captured.lock().expect("lock").clone()
    }
}

impl Drop for MockServer {
    fn drop(&mut self) {
        self.join.abort();
    }
}

/// Start a mock HTTP server that returns the given JSON body and captures requests.
fn start_mock_server(body: String) -> MockServer {
    start_mock_server_pages(vec![body])
}

/// Start a mock HTTP server that returns scripted JSON responses and captures requests.
fn start_mock_server_pages(bodies: Vec<String>) -> MockServer {
    let server = ScriptedServer::start(
        bodies
            .into_iter()
            .map(|body| ScriptedReply::json(200, body))
            .collect(),
    )
    .expect("bind scripted GraphQL server");
    let retry = RetryConfig {
        base_delay: Duration::from_millis(1),
        jitter: false,
        ..RetryConfig::default()
    };
    let client = GraphQLClient::with_endpoint_retry("token", server.url(), None, retry)
        .expect("build GraphQL client");
    let captured = server.requests;
    let join = server.join;
    MockServer {
        client,
        join,
        captured,
    }
}

/// Assert that scripted pagination stops when a cursor repeats.
async fn assert_repeated_cursor_rejected(
    basic_repo: &RepoInfo,
    pages: Vec<String>,
    expected_requests: usize,
) {
    let server = start_mock_server_pages(pages);

    let result = fetch_pr_for_branch(server.client(), basic_repo, "feature", None).await;

    assert!(
        matches!(
            result,
            Err(VkError::Pagination(
                crate::api::PaginationError::RepeatedCursor
            ))
        ),
        "repeated cursor should reject pagination"
    );
    assert_eq!(
        server.requests().len(),
        expected_requests,
        "pagination should stop at the repeated cursor"
    );
}

#[fixture]
fn basic_repo() -> RepoInfo {
    RepoInfo {
        owner: "owner".into(),
        name: "repo".into(),
    }
}

#[fixture]
fn upstream_repo() -> RepoInfo {
    RepoInfo {
        owner: "upstream".into(),
        name: "repo".into(),
    }
}

/// Node data for building mock PR lookup responses.
#[derive(Debug)]
struct TestPrNode {
    number: u64,
    head_owner: Option<&'static str>,
}

/// Build a JSON response for the PR-for-branch GraphQL query.
fn build_pr_lookup_response(
    nodes: &[TestPrNode],
    has_next_page: bool,
    end_cursor: Option<&str>,
) -> String {
    let nodes_json: Vec<Value> = nodes
        .iter()
        .map(|pr| {
            let head_repository = pr
                .head_owner
                .map_or(Value::Null, |owner| json!({"owner": {"login": owner}}));
            json!({"number": pr.number, "headRepository": head_repository})
        })
        .collect();
    json!({"data": {"repository": {"pullRequests": {
        "nodes": nodes_json,
        "pageInfo": {"hasNextPage": has_next_page, "endCursor": end_cursor}
    }}}})
    .to_string()
}

#[rstest]
#[tokio::test]
async fn returns_pr_number_on_success(basic_repo: RepoInfo) {
    let body = json!({
        "data": {
            "repository": {
                "pullRequests": {
                    "pageInfo": { "hasNextPage": false, "endCursor": null },
                    "nodes": [{
                        "number": 42,
                        "headRepository": {
                            "owner": { "login": "my-fork" }
                        }
                    }]
                }
            }
        }
    })
    .to_string();
    let server = start_mock_server(body);

    let result = fetch_pr_for_branch(server.client(), &basic_repo, "feature", None).await;

    assert_eq!(
        result.expect("success"),
        42,
        "branch lookup should return PR 42"
    );

    // Verify request variables
    let requests = server.requests();
    let request = requests.first().expect("one request");
    assert_eq!(
        request.get("operationName"),
        Some(&json!("PrForBranchQuery")),
        "request should use the branch lookup operation"
    );
    let vars = request.get("variables").expect("captured variables");
    assert_eq!(
        vars.get("owner"),
        Some(&json!("owner")),
        "owner variable should match the repo"
    );
    assert_eq!(
        vars.get("name"),
        Some(&json!("repo")),
        "name variable should match the repo"
    );
    assert_eq!(
        vars.get("headRef"),
        Some(&json!("feature")),
        "headRef should match the branch"
    );
    assert_eq!(
        vars.get("after"),
        Some(&Value::Null),
        "first request should omit a cursor"
    );
}

#[rstest]
#[tokio::test]
async fn returns_no_pr_for_branch_when_empty(basic_repo: RepoInfo) {
    let body = json!({
        "data": {
            "repository": {
                "pullRequests": {
                    "pageInfo": { "hasNextPage": false, "endCursor": null },
                    "nodes": []
                }
            }
        }
    })
    .to_string();
    let server = start_mock_server(body);

    let result = fetch_pr_for_branch(server.client(), &basic_repo, "orphan", None).await;

    match result {
        Err(VkError::ResourceNotFound(crate::MissingResource::Branch(branch))) => {
            assert_eq!(
                branch.as_ref(),
                "orphan",
                "orphan branch should be preserved"
            );
        }
        other => panic!("expected missing branch, got {other:?}"),
    }
}

/// Test cases for PR filtering by head owner.
///
/// Each case specifies:
/// - A list of PRs (number, `head_owner`)
/// - The `head_owner` filter to apply
/// - The expected PR number result
#[rstest]
#[case::filters_by_head_owner_when_provided(
    &[(100, Some("other-fork")), (200, Some("my-fork"))],
    Some("my-fork"),
    200
)]
#[case::skips_pr_with_null_head_repository(
    &[(100, None), (200, Some("my-fork"))],
    Some("my-fork"),
    200
)]
#[case::returns_first_pr_when_head_owner_is_none(
    &[(100, None), (200, Some("my-fork"))],
    None,
    100
)]
#[tokio::test]
async fn head_owner_filtering(
    upstream_repo: RepoInfo,
    #[case] prs: &[(u64, Option<&'static str>)],
    #[case] head_owner: Option<&str>,
    #[case] expected: u64,
) {
    let nodes: Vec<_> = prs
        .iter()
        .map(|(number, owner)| TestPrNode {
            number: *number,
            head_owner: *owner,
        })
        .collect();
    let body = build_pr_lookup_response(&nodes, false, None);
    let server = start_mock_server(body);

    let result = fetch_pr_for_branch(server.client(), &upstream_repo, "feature", head_owner).await;

    assert_eq!(
        result.expect("success"),
        expected,
        "selected branch should resolve to the expected PR"
    );
}

#[rstest]
#[tokio::test]
async fn returns_no_pr_when_head_owner_not_found(upstream_repo: RepoInfo) {
    let body = json!({
        "data": {
            "repository": {
                "pullRequests": {
                    "pageInfo": { "hasNextPage": false, "endCursor": null },
                    "nodes": [{
                        "number": 100,
                        "headRepository": {
                            "owner": { "login": "other-fork" }
                        }
                    }]
                }
            }
        }
    })
    .to_string();
    let server = start_mock_server(body);

    let result = fetch_pr_for_branch(
        server.client(),
        &upstream_repo,
        "feature",
        Some("nonexistent-fork"),
    )
    .await;

    match result {
        Err(VkError::ResourceNotFound(crate::MissingResource::Branch(branch))) => {
            assert_eq!(
                branch.as_ref(),
                "feature",
                "matching branch should be preserved"
            );
        }
        other => panic!("expected missing branch, got {other:?}"),
    }
}

#[rstest]
#[tokio::test]
async fn finds_a_matching_pr_on_a_later_page(basic_repo: RepoInfo) {
    let first_page = build_pr_lookup_response(
        &[TestPrNode {
            number: 1,
            head_owner: Some("other-owner"),
        }],
        true,
        Some("page-2"),
    );
    let second_page = build_pr_lookup_response(
        &[TestPrNode {
            number: 42,
            head_owner: Some("target-owner"),
        }],
        false,
        None,
    );
    let server = start_mock_server_pages(vec![first_page, second_page]);

    let number = fetch_pr_for_branch(
        server.client(),
        &basic_repo,
        "feature",
        Some("target-owner"),
    )
    .await
    .expect("find pull request on second page");

    assert_eq!(number, 42, "second page should contain PR 42");
    let requests = server.requests();
    assert_eq!(requests.len(), 2, "branch lookup should request both pages");
    let first_request = requests.first().expect("first request");
    let second_request = requests.get(1).expect("second request");
    assert_eq!(
        first_request.pointer("/variables/after"),
        Some(&Value::Null),
        "first page should have no cursor"
    );
    assert_eq!(
        second_request.pointer("/variables/after"),
        Some(&json!("page-2")),
        "second page should use the first page cursor"
    );
    assert!(
        requests
            .iter()
            .all(|request| request.get("operationName") == Some(&json!("PrForBranchQuery"))),
        "every request should be a branch lookup"
    );
}

#[rstest]
#[tokio::test]
async fn rejects_an_unchanged_end_cursor(basic_repo: RepoInfo) {
    let page = build_pr_lookup_response(&[], true, Some("same"));
    assert_repeated_cursor_rejected(&basic_repo, vec![page.clone(), page], 2).await;
}

#[rstest]
#[tokio::test]
async fn rejects_a_cursor_cycle(basic_repo: RepoInfo) {
    let page_a = build_pr_lookup_response(&[], true, Some("a"));
    let page_b = build_pr_lookup_response(&[], true, Some("b"));
    assert_repeated_cursor_rejected(&basic_repo, vec![page_a.clone(), page_b, page_a], 3).await;
}
