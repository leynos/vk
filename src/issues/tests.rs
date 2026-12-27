//! Tests for the public [`fetch_issue`] entry point.
//!
//! These exercise the whole path end to end against a stub server: the
//! operation document, the request variables, and the semantic errors the
//! public API promises. Wire-adapter details are covered by [`super::wire`].

use super::*;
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
#[expect(
    clippy::panic_in_result_fn,
    reason = "Propagate setup errors and assert results"
)]
async fn issue_query_sends_its_operation_and_variables() -> Result<(), Box<dyn std::error::Error>> {
    let body = json!({"data": {"repository": {"issue": {
        "title": "Issue title", "body": "Issue body"
    }}}})
    .to_string();
    let TestClient {
        client,
        join,
        requests,
        ..
    } = start_server(vec![body])?;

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
        let captured_requests = requests.lock().expect("lock requests");
        let request = captured_requests.first().expect("one request");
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

    Ok(())
}

#[tokio::test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "Propagate setup errors and assert results"
)]
async fn missing_issue_returns_a_semantic_error() -> Result<(), Box<dyn std::error::Error>> {
    let TestClient { client, join, .. } =
        start_server(vec![json!({"data": {"repository": null}}).to_string()])?;

    let result = fetch_issue(&client, &repo(), 42).await;

    assert!(
        matches!(result, Err(VkError::BadResponse(message)) if message.as_ref() == "issue #42 not found"),
        "missing issue returns a semantic error"
    );
    join.shutdown().await;

    Ok(())
}

#[tokio::test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "Propagate setup errors and assert results"
)]
async fn missing_issue_node_returns_a_semantic_error() -> Result<(), Box<dyn std::error::Error>> {
    let TestClient { client, join, .. } = start_server(vec![
        json!({
            "data": {"repository": {"issue": null}}
        })
        .to_string(),
    ])?;

    let result = fetch_issue(&client, &repo(), 42).await;

    assert!(
        matches!(result, Err(VkError::BadResponse(message)) if message.as_ref() == "issue #42 not found"),
        "missing issue node returns a semantic error"
    );
    join.shutdown().await;

    Ok(())
}

#[tokio::test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "Propagate setup errors and assert results"
)]
async fn out_of_range_issue_number_does_not_send_a_request()
-> Result<(), Box<dyn std::error::Error>> {
    let TestClient {
        client, join, hits, ..
    } = start_server(Vec::new())?;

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

    Ok(())
}
