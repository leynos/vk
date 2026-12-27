//! Public review-fetch tests for nullable GraphQL resource nodes.

use super::*;
use crate::test_utils::{TestClient, start_server};
use crate::{MissingResource, VkError};
use rstest::rstest;

#[rstest]
#[case(serde_json::json!({"repository": null}), MissingResource::Repository)]
#[case(serde_json::json!({"repository": {"pullRequest": null}}), MissingResource::PullRequest(42))]
#[tokio::test]
async fn missing_review_parent_is_typed(
    #[case] data: serde_json::Value,
    #[case] expected: MissingResource,
) {
    let TestClient { client, join, .. } =
        start_server(vec![serde_json::json!({"data": data}).to_string()]);
    let repo = RepoInfo {
        owner: "o".into(),
        name: "r".into(),
    };
    let error = fetch_reviews(&client, &repo, 42)
        .await
        .expect_err("missing resource must fail");
    assert!(
        matches!(error, VkError::ResourceNotFound(resource) if resource == expected),
        "nullable resources must have a semantic error"
    );
    join.abort();
    let _ = join.await;
}

#[rstest]
#[case::repository(serde_json::json!({}), "repository")]
#[case::pull_request(serde_json::json!({"repository": {}}), "pullRequest")]
#[tokio::test]
async fn omitted_review_parent_is_a_decode_error(
    #[case] data: serde_json::Value,
    #[case] field: &str,
) {
    let TestClient { client, join, .. } =
        start_server(vec![serde_json::json!({"data": data}).to_string()]);
    let repo = RepoInfo {
        owner: "o".into(),
        name: "r".into(),
    };
    let error = fetch_reviews(&client, &repo, 42)
        .await
        .expect_err("omitted resource field must fail decoding");
    assert!(
        matches!(&error, VkError::BadResponseSerde { message, .. } if message.contains(field)),
        "omitted {field} must be a decode failure: {error:?}"
    );
    join.abort();
    let _ = join.await;
}
