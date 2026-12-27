//! Snapshot failure classification at the admitted GraphQL boundary.

use rstest::rstest;
use serde_json::{Value, json};

use super::{fetch, fetch_with_budget, fetch_with_number};
use crate::watch::budget::DeferralReason;
use crate::watch::budget::fake::{ClosedBudget, OpenBudget};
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
        Err(FetchFailure::Deferred(DeferralReason::Reserve)),
        "an admission refusal remains a quota deferral"
    );
    assert_eq!(
        (fetched.graphql_requests, http.sent().len()),
        (0, 0),
        "a deferred request is neither counted nor sent"
    );
}

/// A page that says another follows but gives no cursor to ask for it by.
pub(super) fn page_without_a_cursor() -> Value {
    let mut body = page(HEAD, HEAD, &json!([]), Some("c1"));
    let cursor = "/data/repository/pullRequest/commits/nodes/0/commit/statusCheckRollup/contexts/pageInfo/endCursor";
    if let Some(value) = body.pointer_mut(cursor) {
        *value = Value::Null;
    }
    body
}

/// A complete snapshot body must not make a null error list look absent.
fn page_with_null_errors() -> Value {
    let mut body = page(HEAD, HEAD, &json!([]), None);
    body.as_object_mut()
        .expect("snapshot envelope must be an object")
        .insert("errors".into(), Value::Null);
    body
}

#[rstest]
#[case::rate_limited(
    json!({ "errors": [{ "type": "RATE_LIMITED" }] }),
    FetchFailure::Transient
)]
#[case::not_found(
    json!({ "data": { "repository": null }, "errors": [{ "type": "NOT_FOUND" }] }),
    FetchFailure::AccessDenied
)]
#[case::forbidden(
    json!({ "errors": [{ "type": "FORBIDDEN" }] }),
    FetchFailure::AccessDenied
)]
#[case::malformed_error(json!({ "errors": [{ "type": 1 }] }), FetchFailure::Protocol)]
#[case::null_errors_with_data(page_with_null_errors(), FetchFailure::Protocol)]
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
#[case::server_wait(Ok(reply(503, &[("retry-after", "5")])), FetchFailure::Transient)]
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
async fn server_retry_after_is_transient_and_settled_once() {
    let http = FakeHttp::default();
    http.reply_with(
        503,
        &[("retry-after", "5"), ("x-ratelimit-remaining", "9")],
        &json!({ "message": "temporarily unavailable" }),
    );
    let budget = OpenBudget::default();

    let fetched = fetch_with_budget(&http, 7, &budget).await;

    assert_eq!(
        fetched.result,
        Err(FetchFailure::Transient),
        "a server-directed wait remains transient without a hidden retry"
    );
    assert_eq!(
        (
            budget.reserved.borrow().len(),
            http.sent().len(),
            fetched.graphql_requests
        ),
        (1, 1, 1),
        "one failed GraphQL attempt must have one admission and one send"
    );
    let settled = budget.settled.borrow();
    assert_eq!(settled.len(), 1, "one admitted attempt must settle once");
    assert_eq!(
        settled
            .first()
            .and_then(Option::as_ref)
            .and_then(|report| report.remaining),
        Some(9),
        "settlement must retain the reported allowance after a server failure"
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
        Err(FetchFailure::Protocol),
        "number outside shared i32 range is a local failure"
    );
    assert_eq!(
        (fetched.graphql_requests, http.sent().len()),
        (0, 0),
        "invalid number must not consume quota or send a request"
    );
}

#[tokio::test]
async fn created_is_not_a_snapshot_even_with_valid_data() {
    let http = FakeHttp::default();
    http.reply_with(201, &[], &page(HEAD, HEAD, &json!([]), None));
    assert_eq!(
        fetch(&http).await.result,
        Err(FetchFailure::Protocol),
        "only HTTP 200 can supply a snapshot"
    );
}

#[tokio::test]
async fn oversized_server_failure_settles_from_real_headers() {
    use crate::bounded_http::MAX_RESPONSE_BODY_BYTES;
    use crate::test_utils::scripted_http::serve_loopback;
    use crate::watch::http::HyperHttp;
    use http_body_util::Full;
    use hyper::body::Bytes;
    let (address, listener) = serve_loopback(|_| async {
        http::Response::builder()
            .status(503)
            .header("retry-after", "5")
            .header("x-ratelimit-remaining", "9")
            .body(Full::new(Bytes::from(vec![
                b'x';
                MAX_RESPONSE_BODY_BYTES + 1
            ])))
            .expect("valid server failure")
    })
    .expect("bind loopback origin");
    let origin = super::ApiOrigin::parse(&format!("http://{address}")).expect("loopback origin");
    let budget = OpenBudget::default();
    let fetched = super::fetch_at(&HyperHttp::new(), 7, &budget, &origin).await;
    listener.shutdown().await;
    assert_eq!(
        fetched.result,
        Err(FetchFailure::Transient),
        "the server failure survives body rejection"
    );
    assert_eq!(
        (budget.reserved.borrow().len(), fetched.graphql_requests),
        (1, 1),
        "only one request may be admitted"
    );
    let settled = budget.settled.borrow();
    assert_eq!(settled.len(), 1, "settle once");
    assert_eq!(
        settled
            .first()
            .and_then(Option::as_ref)
            .and_then(|report| report.remaining),
        Some(9),
        "preserve allowance through body rejection"
    );
}

#[tokio::test]
async fn invalid_utf8_in_a_check_name_is_a_protocol_failure() {
    use crate::watch::snapshot::fixtures::check_run;

    let node = check_run("compile", "COMPLETED", Some("SUCCESS"));
    let body = page(HEAD, HEAD, &json!([node]), None);
    let mut bytes = serde_json::to_vec(&body).expect("serialize a valid snapshot");
    let marker = br#""name":"compile""#;
    let start = bytes
        .windows(marker.len())
        .position(|part| part == marker)
        .expect("the fixture includes the check name");
    *bytes
        .get_mut(start + br#""name":""#.len())
        .expect("the check name has a first byte") = 0xff;
    let http = FakeHttp::default();
    http.reply_bytes(bytes);
    let fetched = fetch(&http).await;
    assert_eq!(
        fetched.result,
        Err(FetchFailure::Protocol),
        "lossy decoding must never turn a malformed check name into evidence"
    );
    assert_eq!(
        (fetched.graphql_requests, http.sent().len()),
        (1, 1),
        "a malformed snapshot costs one attempt and is never retried"
    );
}
