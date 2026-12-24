//! Tests for App mutation outcomes and rate-limit classification.

use graphql_client::GraphQLQuery;
use serde_json::{Value, json};

use super::{AppGraphql, client, payload, runtime};
use crate::VkError;
use crate::api::GraphqlExecutor;
use crate::github_app::clock::fake::FakeClock;
use crate::github_app::http::{HttpError, fake::FakeHttp};

/// Minimal paginated operation used to exercise the executor trait.
#[derive(GraphQLQuery)]
#[graphql(
    schema_path = "graphql/schema.docs.graphql",
    query_path = "graphql/test_pagination.graphql",
    variables_derives = "Clone",
    response_derives = "Debug, Clone, PartialEq"
)]
struct PageTestQuery;

/// Assert `error` reports an uncertain mutation outcome with retry guidance.
fn assert_uncertain_mutation(error: &VkError) {
    assert!(
        matches!(error, VkError::AppMutationUncertain(_)),
        "the error is an uncertain mutation outcome: {error:?}"
    );
    assert!(
        error
            .to_string()
            .contains("check the review thread before retrying"),
        "the error tells the caller what to check: {error}"
    );
}

#[tokio::test]
async fn mutation_reports_uncertain_outcome_when_response_is_lost() {
    let http = FakeHttp::default();
    http.fail(HttpError::Timeout);
    let temp = tempfile::tempdir().expect("create state directory");
    let runtime = runtime(http, temp.path());
    let client = client(&runtime, None);

    let error = client
        .mutate::<Value>(&payload(), "ResolveMutation")
        .await
        .expect_err("a lost mutation response is uncertain");

    assert_uncertain_mutation(&error);
    assert_eq!(
        runtime.http.sent().len(),
        1,
        "a mutation is never retried automatically"
    );
}

#[tokio::test]
async fn executor_mutation_uses_one_attempt_and_reports_uncertainty() {
    let http = FakeHttp::default();
    http.fail(HttpError::Transport);
    let temp = tempfile::tempdir().expect("create state directory");
    let runtime = runtime(http, temp.path());
    let client = client(&runtime, None);

    let error = <AppGraphql<'_, FakeHttp, FakeClock> as GraphqlExecutor>::run_mutation_as::<
        PageTestQuery,
        Value,
    >(&client, page_test_query::Variables { cursor: None })
    .await
    .expect_err("a lost mutation response is uncertain");

    assert_uncertain_mutation(&error);
    assert_eq!(
        runtime.http.sent().len(),
        1,
        "the trait mutation path never retries"
    );
}

#[tokio::test]
async fn ambiguous_successful_mutation_responses_are_uncertain_without_retry() {
    let bodies = [
        json!({}),
        json!({"errors": [{"message": "unexpected failure"}]}),
        json!({"data": 5}),
    ];
    for body in bodies {
        let http = FakeHttp::default();
        http.reply(200, &body);
        let temp = tempfile::tempdir().expect("create state directory");
        let runtime = runtime(http, temp.path());
        let client = client(&runtime, None);

        let error = client
            .mutate::<serde_json::Map<String, Value>>(&payload(), "ResolveMutation")
            .await
            .expect_err("an ambiguous mutation response is uncertain");

        assert_uncertain_mutation(&error);
        assert_eq!(
            runtime.http.sent().len(),
            1,
            "an ambiguous mutation response is not retried"
        );
    }
}

#[tokio::test]
async fn mutation_permission_refusal_is_not_reported_as_uncertain() {
    let http = FakeHttp::default();
    http.reply(
        200,
        &json!({"errors": [{"message": "Resource not accessible by integration"}]}),
    );
    let temp = tempfile::tempdir().expect("create state directory");
    let runtime = runtime(http, temp.path());
    let client = client(&runtime, None);

    let error = client
        .mutate::<Value>(&payload(), "ResolveMutation")
        .await
        .expect_err("a permission refusal fails the mutation");

    assert!(
        matches!(error, VkError::AppRequest(_)),
        "a clear permission refusal is a failure: {error:?}"
    );
    assert!(
        error.to_string().contains("GitHub refused the operation"),
        "the error names the permission refusal: {error}"
    );
    assert_eq!(
        runtime.http.sent().len(),
        1,
        "a permission refusal is not retried"
    );
}

#[tokio::test]
async fn rate_limited_403_is_not_reported_as_permission_refusal() {
    let cases: &[&[(&str, &str)]] = &[
        &[("retry-after", "60")],
        &[
            ("x-ratelimit-remaining", "0"),
            ("x-ratelimit-reset", "3600"),
        ],
    ];
    for headers in cases {
        let http = FakeHttp::default();
        http.reply_with(403, headers, &json!({"message": "Forbidden"}));
        let temp = tempfile::tempdir().expect("create state directory");
        let runtime = runtime(http, temp.path());
        let client = client(&runtime, None);

        let error = client
            .read::<Value>(&payload(), "TestOp")
            .await
            .expect_err("a rate-limited 403 is refused");

        assert!(
            error.to_string().contains("rate-limited"),
            "the error names the rate limit: {error}"
        );
        assert!(
            !error.to_string().contains("GitHub refused the operation"),
            "a rate-limited 403 is not a permission refusal: {error}"
        );
        assert_eq!(
            runtime.http.sent().len(),
            1,
            "a rate-limited refusal is not retried"
        );
    }
}
