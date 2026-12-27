//! Tests for creating subscriptions and telling GitHub's refusals apart.

use std::time::Duration;

use http::Response;
use hyper::body::Bytes;
use rstest::rstest;
use serde_json::{Value, json};

use super::{Refusal, SubscriptionId, refusal, subscribe};
use crate::watch::api::{ApiClient, ApiOrigin, RequestCounts, Secret};
use crate::watch::budget::fake::{ClosedBudget, OpenBudget};
use crate::watch::budget::{Budget, DeferralReason};
use crate::watch::http::HttpError;
use crate::watch::http::fake::FakeHttp;
use crate::watch::reducer::StreamLoss;

/// Web address of the pull request subscribed to.
const PR_URL: &str = "https://github.com/octo/widgets/pull/7";

/// Subscribe against `http` under `budget`.
async fn subscribed(http: &FakeHttp, budget: &dyn Budget) -> Result<SubscriptionId, Refusal> {
    let origin = ApiOrigin::github();
    let counts = RequestCounts::default();
    let api = ApiClient::new(http, &origin, &counts, budget);
    let token = Secret::installation_token("ghs_token".to_owned(), 42);
    subscribe(&api, &token, PR_URL).await
}

/// A collected reply with `status`, `headers` and a JSON `body`.
fn reply(status: u16, headers: &[(&str, &str)], body: &Value) -> Response<Bytes> {
    let mut builder = Response::builder().status(status);
    for (name, value) in headers {
        builder = builder.header(*name, *value);
    }
    builder
        .body(Bytes::from(body.to_string()))
        .expect("reply is well formed")
}

#[rstest]
#[case::created(201)]
#[case::already_existed(200)]
#[tokio::test]
async fn a_subscription_is_asked_for_by_pull_request_and_event_types(#[case] status: u16) {
    let http = FakeHttp::default();
    http.reply(
        status,
        &json!({ "id": "sub_01HZX", "events_url": "https://elsewhere.example/steal" }),
    );

    let id = subscribed(&http, &OpenBudget::default())
        .await
        .expect("a subscription is returned");

    assert_eq!(
        id.events_path(),
        "/event-subscriptions/sub_01HZX/events",
        "the stream address is built from the identifier, never taken from the reply"
    );
    let sent = http.sent();
    let request = sent.first().expect("one request was sent");
    assert_eq!(
        (request.method.as_str(), request.url.as_str()),
        ("POST", "https://api.github.com/event-subscriptions"),
        "the subscription is created on the API host"
    );
    assert_eq!(
        request.body,
        json!({ "resource_url": PR_URL, "event_types": [
            "com.github.pull_request.check_suite.status.changed.v1",
            "com.github.pull_request.head.changed.v1",
            "com.github.pull_request.state.changed.v1"
        ] }),
        "the pull request and the three event types are named"
    );
    assert_eq!(
        request.authorization, "Bearer ghs_token",
        "the installation token is used"
    );
}

#[rstest]
#[case::path_separator("sub/../../user")]
#[case::query("sub?x=1")]
#[case::empty("")]
#[case::too_long(&"a".repeat(129))]
#[case::space("sub 1")]
#[tokio::test]
async fn an_identifier_that_could_change_the_path_is_refused(#[case] id: &str) {
    let http = FakeHttp::default();
    http.reply(201, &json!({ "id": id }));

    let result = subscribed(&http, &OpenBudget::default()).await;

    assert_eq!(
        result,
        Err(Refusal::Final(StreamLoss::Protocol)),
        "{id:?} must never be placed in a request path"
    );
}

#[rstest]
#[case::missing_id(json!({ "name": "x" }))]
#[case::numeric_id(json!({ "id": 7 }))]
#[case::not_an_object(json!([]))]
#[tokio::test]
async fn a_success_without_a_usable_identifier_is_a_protocol_fault(#[case] body: Value) {
    let http = FakeHttp::default();
    http.reply(201, &body);
    assert_eq!(
        subscribed(&http, &OpenBudget::default()).await,
        Err(Refusal::Final(StreamLoss::Protocol)),
        "nothing is guessed from {body}"
    );
}

#[rstest]
#[case::not_enabled_itemized(
    403,
    json!({ "message": "Forbidden", "errors": [{ "resource": "EventSubscription", "code": "not_enabled" }] }),
    StreamLoss::NotEnabled
)]
#[case::not_enabled_message(
    403,
    json!({ "message": "Event subscriptions are not enabled for this account." }),
    StreamLoss::NotEnabled
)]
#[case::permission(
    403,
    json!({ "message": "Resource not accessible by integration" }),
    StreamLoss::Forbidden
)]
#[case::other_itemized_403(
    403,
    json!({ "message": "Forbidden", "errors": [{ "resource": "PullRequest", "code": "not_enabled" }] }),
    StreamLoss::Forbidden
)]
#[case::bad_credentials(401, json!({ "message": "Bad credentials" }), StreamLoss::Forbidden)]
#[case::not_found(404, json!({ "message": "Not Found" }), StreamLoss::NotFound)]
#[case::limit(
    422,
    json!({ "message": "Subscription limit exceeded" }),
    StreamLoss::SubscriptionLimit
)]
#[case::invalid_field(
    422,
    json!({ "message": "Validation Failed", "errors": [{ "resource": "EventSubscription", "code": "invalid" }] }),
    StreamLoss::Protocol
)]
#[case::unexpected(418, json!({}), StreamLoss::Protocol)]
#[case::unreadable_403(403, json!("<html>"), StreamLoss::Forbidden)]
fn a_final_refusal_is_named_exactly(
    #[case] status: u16,
    #[case] body: Value,
    #[case] expected: StreamLoss,
) {
    assert_eq!(
        refusal(&reply(status, &[], &body), std::time::UNIX_EPOCH),
        Refusal::Final(expected),
        "HTTP {status} with {body}"
    );
}

#[rstest]
#[case::too_many(429, &[("retry-after", "120")], Some(120))]
#[case::too_many_unpaced(429, &[], None)]
#[case::secondary_limit(403, &[("retry-after", "30")], Some(30))]
#[case::primary_limit(403, &[("x-ratelimit-remaining", "0")], None)]
#[case::server_error(502, &[], None)]
#[case::absolute(503, &[("retry-after", "Thu, 01 Jan 1970 00:02:10 GMT")], Some(30))]
#[case::unavailable(503, &[("retry-after", "5")], Some(5))]
fn a_passing_refusal_is_retried(
    #[case] status: u16,
    #[case] headers: &[(&str, &str)],
    #[case] after: Option<u64>,
) {
    let body = json!({ "message": "Event subscriptions are not enabled for this account." });
    let after = after.map(Duration::from_secs);
    assert_eq!(
        refusal(
            &reply(status, headers, &body),
            std::time::UNIX_EPOCH + Duration::from_secs(100)
        ),
        Refusal::Retry {
            loss: StreamLoss::Disconnected,
            after
        },
        "a rate limit or server fault is never mistaken for a missing preview"
    );
}

#[tokio::test]
async fn an_absolute_subscription_refusal_uses_the_budget_clock() {
    let http = FakeHttp::default();
    http.reply_with(
        403,
        &[("retry-after", "Thu, 01 Jan 1970 00:02:10 GMT")],
        &json!({}),
    );
    let budget = OpenBudget {
        elapsed: Duration::from_secs(100),
        ..OpenBudget::default()
    };

    assert_eq!(
        subscribed(&http, &budget).await,
        Err(Refusal::Retry {
            loss: StreamLoss::Disconnected,
            after: Some(Duration::from_secs(30)),
        }),
        "subscription creation interprets the absolute date at the injected time"
    );
    let reports = budget.settled.borrow();
    assert_eq!(
        reports
            .first()
            .and_then(|report| report.as_ref())
            .and_then(|report| report.pause),
        Some(crate::watch::budget::Pause::For(Duration::from_secs(30))),
        "subscription creation settles the same thirty-second pause"
    );
    assert_eq!(
        http.sent().len(),
        1,
        "only one subscription request is sent"
    );
}

#[rstest]
#[case::timeout(HttpError::Timeout, Refusal::retry(StreamLoss::Disconnected))]
#[case::transport(HttpError::Transport, Refusal::retry(StreamLoss::Disconnected))]
#[case::oversized(HttpError::BodyTooLarge, Refusal::Final(StreamLoss::Protocol))]
#[tokio::test]
async fn a_request_that_fails_is_classified(#[case] error: HttpError, #[case] expected: Refusal) {
    let http = FakeHttp::default();
    http.fail(error);
    assert_eq!(
        subscribed(&http, &OpenBudget::default()).await,
        Err(expected),
        "{error:?}"
    );
}

#[tokio::test]
async fn a_deferred_request_is_not_sent_and_is_retried() {
    let http = FakeHttp::default();
    let budget = ClosedBudget(DeferralReason::Reserve);

    let result = subscribed(&http, &budget).await;

    assert_eq!(
        result,
        Err(Refusal::retry(StreamLoss::Deferred)),
        "the shared budget decides, and may decide otherwise later"
    );
    assert_eq!(http.sent(), [], "a deferred request never leaves");
}
