//! Snapshot failure classification at the admitted GraphQL boundary.

use rstest::rstest;
use serde_json::{Value, json};

use super::{fetch, fetch_with_budget, fetch_with_number};
use crate::watch::budget::fake::ClosedBudget;
use crate::watch::budget::{Deferral, DeferralReason};
use crate::watch::http::HttpError;
use crate::watch::http::fake::FakeHttp;
use crate::watch::reducer::FetchFailure;
use crate::watch::snapshot::fixtures::{HEAD, page};

#[tokio::test]
async fn quota_deferral_remains_distinct_from_transport_failure() {
    let http = FakeHttp::default();
    let budget = ClosedBudget(DeferralReason::Reserve);
    let fetched = fetch_with_budget(&http, 7, &budget).await;
    assert_eq!(
        fetched.result,
        Err(FetchFailure::Deferred(Deferral {
            reason: DeferralReason::Reserve,
            until: None,
        })),
        "an admission refusal remains a quota deferral"
    );
    assert_eq!(
        (fetched.graphql_requests, http.sent().len()),
        (0, 0),
        "a deferred request is neither counted nor sent"
    );
}

/// A page that says another follows but gives no cursor to ask for it by.
fn page_without_a_cursor() -> Value {
    let mut body = page(HEAD, HEAD, &json!([]), Some("c1"));
    let cursor = "/data/repository/pullRequest/commits/nodes/0/commit/statusCheckRollup/contexts/pageInfo/endCursor";
    if let Some(value) = body.pointer_mut(cursor) {
        *value = Value::Null;
    }
    body
}

#[rstest]
#[case::rate_limited(
    json!({ "errors": [{ "type": "RATE_LIMITED", "message": "rate limit exceeded" }] }),
    FetchFailure::Transient
)]
#[case::not_found(
    json!({ "data": { "repository": null }, "errors": [{ "type": "NOT_FOUND", "message": "repository not found" }] }),
    FetchFailure::AccessDenied
)]
#[case::forbidden(
    json!({ "errors": [{ "type": "FORBIDDEN", "message": "resource forbidden" }] }),
    FetchFailure::AccessDenied
)]
#[case::malformed_error(json!({ "errors": [{ "type": "FORBIDDEN" }] }), FetchFailure::Protocol)]
#[case::partial_data(
    json!({ "data": { "repository": null }, "errors": [{ "message": "timeout" }] }),
    FetchFailure::Protocol
)]
#[case::missing_pull_request(
    json!({ "data": { "repository": { "pullRequest": null } } }),
    FetchFailure::AccessDenied
)]
// A private repository hides the head commit from a token without Contents.
#[case::hidden_commit(
    json!({ "data": { "repository": { "pullRequest": {
        "state": "OPEN", "headRefOid": HEAD, "baseRefName": "main", "baseRefOid": HEAD,
        "commits": { "nodes": [null] }
    } } } }),
    FetchFailure::AccessDenied
)]
#[case::further_page_without_a_cursor(page_without_a_cursor(), FetchFailure::Protocol)]
#[case::no_data(json!({}), FetchFailure::Protocol)]
#[case::wrong_shape(json!({ "data": { "repository": { "pullRequest": 5 } } }), FetchFailure::Protocol)]
#[tokio::test]
async fn classifies_graphql_failures(#[case] body: Value, #[case] expected: FetchFailure) {
    let http = FakeHttp::default();
    http.reply(200, &body);
    let fetched = fetch(&http).await;
    assert_eq!(
        fetched.result,
        Err(expected),
        "unexpected classification of {body}"
    );
    assert_eq!(
        (fetched.graphql_requests, http.sent().len()),
        (1, 1),
        "a GraphQL refusal still uses exactly one admitted HTTP attempt"
    );
}

/// An HTTP answer with `status` and `headers`.
const fn reply(status: u16, headers: Headers) -> (u16, Headers) {
    (status, headers)
}

/// Response headers as name and value pairs.
type Headers = &'static [(&'static str, &'static str)];

#[rstest]
#[case::bad_gateway(Ok(reply(502, &[])), FetchFailure::Transient)]
#[case::secondary_limit(Ok(reply(403, &[("retry-after", "60")])), FetchFailure::Transient)]
#[case::primary_limit(Ok(reply(403, &[("x-ratelimit-remaining", "0")])), FetchFailure::Transient)]
#[case::too_many_requests(Ok(reply(429, &[("retry-after", "5")])), FetchFailure::Transient)]
#[case::bare_too_many_requests(Ok(reply(429, &[])), FetchFailure::Transient)]
#[case::unauthorized(Ok(reply(401, &[])), FetchFailure::AccessDenied)]
#[case::forbidden(Ok(reply(403, &[])), FetchFailure::AccessDenied)]
#[case::teapot(Ok(reply(418, &[])), FetchFailure::Protocol)]
#[case::timeout(Err(HttpError::Timeout), FetchFailure::Transient)]
#[case::transport(Err(HttpError::Transport), FetchFailure::Transient)]
#[case::oversized(Err(HttpError::BodyTooLarge), FetchFailure::Protocol)]
#[tokio::test]
async fn classifies_http_and_transport_failures(
    #[case] answer: Result<(u16, Headers), HttpError>,
    #[case] expected: FetchFailure,
) {
    let http = FakeHttp::default();
    match answer {
        Ok((status, headers)) => http.reply_with(status, headers, &json!({ "message": "no" })),
        Err(failure) => http.fail(failure),
    };
    let fetched = fetch(&http).await;
    assert_eq!(
        fetched.result,
        Err(expected),
        "unexpected classification of {answer:?}"
    );
    assert_eq!(
        (fetched.graphql_requests, http.sent().len()),
        (1, 1),
        "a failed read still uses one admission and one HTTP attempt"
    );
}

#[tokio::test]
async fn number_outside_shared_graphql_range_is_rejected_before_admission() {
    let number = u64::try_from(i32::MAX).expect("i32 max is positive") + 1;
    assert!(
        i64::try_from(number).is_ok(),
        "old i64 check would accept this number"
    );
    let http = FakeHttp::default();
    let fetched = fetch_with_number(&http, number).await;
    assert_eq!(
        fetched.result,
        Err(FetchFailure::InvalidRequest),
        "number outside shared i32 range is a local failure"
    );
    assert_eq!(
        (fetched.graphql_requests, http.sent().len()),
        (0, 0),
        "invalid number must not consume quota or send a request"
    );
}
