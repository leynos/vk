//! Tests for the public [`fetch_issue`] entry point.
//!
//! These exercise the whole path end to end against a stub server: the
//! operation document, the request variables, and the semantic errors the
//! public API promises. Wire-adapter details are covered by [`super::wire`].

use super::*;
use crate::MissingResource;
use crate::test_utils::{TestClient, start_server};
use serde_json::json;

/// Repository used by every case in this module.
fn repo() -> RepoInfo {
    RepoInfo {
        owner: "owner".into(),
        name: "repository".into(),
    }
}

#[tokio::test]
async fn issue_query_sends_its_operation_and_variables() {
    let body = json!({"data": {"repository": {"issue": {
        "title": "Issue title", "body": "Issue body"
    }}}})
    .to_string();
    let TestClient {
        client,
        join,
        requests,
        ..
    } = start_server(vec![body]);

    let issue = fetch_issue(&client, &repo(), 42)
        .await
        .expect("fetch issue");

    assert_eq!(
        issue.title, "Issue title",
        "issue query sends its operation and variables"
    );
    assert_eq!(
        issue.body, "Issue body",
        "issue query sends its operation and variables"
    );
    {
        let requests = requests.lock().expect("lock requests");
        let request = requests.first().expect("one request");
        assert_eq!(
            request.get("operationName"),
            Some(&json!("IssueQuery")),
            "issue query sends its operation and variables"
        );
        assert_eq!(
            request.pointer("/variables/owner"),
            Some(&json!("owner")),
            "issue query sends its operation and variables"
        );
        assert_eq!(
            request.pointer("/variables/name"),
            Some(&json!("repository")),
            "issue query sends its operation and variables"
        );
        assert_eq!(
            request.pointer("/variables/number"),
            Some(&json!(42)),
            "issue query sends its operation and variables"
        );
    }
    join.shutdown().await;
}

#[rstest::rstest]
#[case::repository(json!(null), MissingResource::Repository)]
#[case::issue(json!({"issue": null}), MissingResource::Issue(42))]
#[tokio::test]
async fn missing_issue_resource_is_typed(
    #[case] repository: serde_json::Value,
    #[case] expected: MissingResource,
) {
    let body = json!({"data": {"repository": repository}});
    let TestClient { client, join, .. } = start_server(vec![body.to_string()]);
    let result = fetch_issue(&client, &repo(), 42).await;
    join.shutdown().await;
    assert!(
        matches!(&result, Err(VkError::ResourceNotFound(actual)) if *actual == expected),
        "explicit null must identify {expected:?}: {result:?}"
    );
}

#[tokio::test]
async fn out_of_range_issue_number_does_not_send_a_request() {
    let TestClient {
        client, join, hits, ..
    } = start_server(Vec::new());

    let result = fetch_issue(&client, &repo(), i32::MAX as u64 + 1).await;

    assert!(
        matches!(result, Err(VkError::InvalidNumber)),
        "out of range issue number does not send a request"
    );
    assert_eq!(
        hits.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "out of range issue number does not send a request"
    );
    join.shutdown().await;
}

#[rstest::rstest]
#[case::absent(json!({"issue":null}), "issue", true)]
#[case::present(json!({"issue":{}}), "issue", false)]
#[case::omitted(json!({}), "issue", false)]
#[case::different_field(json!({"issue":null,"other":null}), "other", false)]
#[tokio::test]
async fn not_found_requires_a_matching_null(
    #[case] repository: serde_json::Value,
    #[case] field: &str,
    #[case] absent: bool,
) {
    let body = json!({
        "data":{"repository":repository},
        "errors":[{"type":"NOT_FOUND","message":"unavailable","path":["repository",field]}]
    });
    let TestClient { client, join, .. } = start_server(vec![body.to_string()]);
    let error = fetch_issue(&client, &repo(), 42)
        .await
        .expect_err("errors must reject partial data");
    join.shutdown().await;
    if absent {
        assert!(
            matches!(&error, VkError::ResourceNotFound(MissingResource::Partial(resource)) if **resource == MissingResource::Issue(42)),
            "expected typed issue error, got {error:?}"
        );
    } else {
        assert!(
            matches!(error, VkError::ApiErrors(_)),
            "unrelated errors must remain API errors, got {error:?}"
        );
    }
}

#[rstest::rstest]
#[case::repository(json!({}), "repository")]
#[case::issue(json!({"repository": {}}), "issue")]
#[tokio::test]
async fn omitted_issue_resource_is_malformed(#[case] data: serde_json::Value, #[case] field: &str) {
    let TestClient { client, join, .. } = start_server(vec![json!({"data": data}).to_string()]);
    let error = fetch_issue(&client, &repo(), 42)
        .await
        .expect_err("omitted field must fail");
    join.shutdown().await;
    assert!(
        matches!(&error, VkError::BadResponseSerde { message, .. } if message.contains(field)),
        "omitted {field} must fail decoding: {error:?}"
    );
}
