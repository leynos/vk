//! Tests for origin validation, credential redaction, and budget
//! admission of every request.

use futures::FutureExt;

use rstest::rstest;
use serde_json::json;

use super::{ApiClient, ApiError, ApiOrigin, OriginError, RequestCounts, Secret};
use crate::watch::budget::fake::{ClosedBudget, OpenBudget};
use crate::watch::budget::{Account, Bucket, DeferralReason, Family, Pause, RateReport};
use crate::watch::http::HttpError;
use crate::watch::http::fake::{FakeBody, FakeHttp, Stalled};
use crate::watch::telemetry::recorded;

#[rstest]
#[case::github("https://api.github.com")]
#[case::github_trailing_slash("https://api.github.com/")]
#[case::loopback_v4("http://127.0.0.1:8080")]
#[case::loopback_v6("http://[::1]:8080")]
fn accepts_trusted_origins(#[case] text: &str) {
    assert!(
        ApiOrigin::parse(text).is_ok(),
        "{text} should be an accepted origin"
    );
}

#[rstest]
#[case::other_host("https://example.com")]
#[case::plain_github("http://api.github.com")]
#[case::lookalike("https://api.github.com.example.com")]
#[case::loopback_name("http://localhost:8080")]
#[case::loopback_https_path("http://127.0.0.1:8080/api")]
#[case::private_network("http://192.168.1.10:8080")]
#[case::credentials("http://user:pw@127.0.0.1:8080")]
#[case::not_a_url("api.github.com")]
fn rejects_untrusted_origins(#[case] text: &str) {
    assert_eq!(
        ApiOrigin::parse(text),
        Err(OriginError),
        "{text} must not receive an installation token"
    );
}

#[test]
fn secrets_are_redacted_in_debug_output() {
    let secret = Secret::installation_token("ghs_example".to_owned(), 42);
    assert_eq!(
        format!("{secret:?}"),
        "Secret(<redacted>)",
        "a credential must never be printed"
    );
}

#[rstest]
#[case::github("https://api.github.com", "api.github.com")]
#[case::loopback("http://127.0.0.1:8080", "127.0.0.1:8080")]
fn the_authority_names_the_host_requests_go_to(#[case] text: &str, #[case] expected: &str) {
    let origin = ApiOrigin::parse(text).expect("origin is trusted");
    assert_eq!(
        origin.authority(),
        expected,
        "an allowance belongs to the host that grants it"
    );
}

/// An installation token for installation 7.
fn installation_token() -> Secret {
    Secret::installation_token("ghs_example".to_owned(), 7)
}

#[tokio::test]
async fn every_request_is_charged_to_the_allowance_of_its_credential() {
    let http = FakeHttp::default();
    for _ in 0..3 {
        http.reply(200, &json!({}));
    }
    let origin = ApiOrigin::github();
    let counts = RequestCounts::default();
    let budget = OpenBudget::default();
    let api = ApiClient::new(&http, &origin, &counts, &budget);
    let jwt = Secret::app_jwt("header.claims.signature".to_owned());

    api.get("/repos/o/r/installation", &jwt)
        .await
        .expect("sent");
    api.get("/repos/o/r/actions/runs/1", &installation_token())
        .await
        .expect("sent");
    api.graphql(&installation_token(), &json!({ "query": "{}" }))
        .await
        .expect("sent");

    assert_eq!(
        *budget.reserved.borrow(),
        [
            Bucket {
                account: Account::App,
                family: Family::Rest
            },
            Bucket {
                account: Account::Installation(7),
                family: Family::Rest
            },
            Bucket {
                account: Account::Installation(7),
                family: Family::Graphql
            },
        ],
        "a JWT draws on the App's allowance, a token on its installation's"
    );
}

#[tokio::test]
async fn a_deferred_request_is_neither_sent_nor_counted() {
    let http = FakeHttp::default();
    let origin = ApiOrigin::github();
    let counts = RequestCounts::default();
    let budget = ClosedBudget(DeferralReason::Reserve);
    let api = ApiClient::new(&http, &origin, &counts, &budget);

    let rest = api.get("/rate_limit", &installation_token()).await;
    let graphql = api
        .graphql(&installation_token(), &json!({ "query": "{}" }))
        .await;

    let reason = |outcome: Result<_, ApiError>| match outcome {
        Err(ApiError::Deferred(deferral)) => Some(deferral.reason),
        _ => None,
    };
    assert_eq!(
        (reason(rest), reason(graphql)),
        (Some(DeferralReason::Reserve), Some(DeferralReason::Reserve)),
        "the caller learns why nothing was sent"
    );
    assert!(http.sent().is_empty(), "a deferred request never leaves");
    assert_eq!(
        (counts.rest(), counts.graphql()),
        (0, 0),
        "a request that was not sent is not counted"
    );
}

#[tokio::test]
async fn the_budget_hears_what_each_response_reported() {
    let http = FakeHttp::default();
    http.reply_with(
        200,
        &[
            ("x-ratelimit-limit", "5000"),
            ("x-ratelimit-remaining", "4990"),
            ("x-ratelimit-reset", "3600"),
        ],
        &json!({}),
    )
    .fail(HttpError::Timeout);
    let origin = ApiOrigin::github();
    let counts = RequestCounts::default();
    let budget = OpenBudget::default();
    let api = ApiClient::new(&http, &origin, &counts, &budget);

    api.get("/a", &installation_token())
        .await
        .expect("answered");
    let lost = api.get("/b", &installation_token()).await;

    assert_eq!(
        lost.map(|_| ()),
        Err(ApiError::Http(HttpError::Timeout)),
        "the transport failure still reaches the caller"
    );
    let settled = budget.settled.borrow();
    assert_eq!(
        settled.as_slice(),
        [
            Some(RateReport {
                points: None,
                limit: Some(5000),
                remaining: Some(4990),
                reset_at: chrono::DateTime::from_timestamp(3600, 0),
                pause: None,
            }),
            None,
        ],
        "an answered request reports its headers; a lost one reports nothing"
    );
    assert_eq!(counts.rest(), 2, "both requests were sent and counted");
}

#[tokio::test]
async fn a_limit_named_in_a_body_reaches_the_budget_as_a_pause() {
    let http = FakeHttp::default();
    http.reply(
        403,
        &json!({ "message": "You have exceeded a secondary rate limit." }),
    )
    .reply(200, &json!({ "errors": [{ "type": "RATE_LIMITED" }] }));
    let origin = ApiOrigin::github();
    let counts = RequestCounts::default();
    let budget = OpenBudget::default();
    let api = ApiClient::new(&http, &origin, &counts, &budget);

    api.get("/a", &installation_token())
        .await
        .expect("answered");
    api.graphql(&installation_token(), &json!({}))
        .await
        .expect("answered");

    let pauses: Vec<Option<Pause>> = budget
        .settled
        .borrow()
        .iter()
        .map(|report| report.and_then(|report| report.pause))
        .collect();
    assert_eq!(
        pauses,
        [Some(Pause::Unspecified), Some(Pause::Unspecified)],
        "the shared ledger is told to stay away before the caller decodes the refusal"
    );
}

/// Which series of a request's metrics a test reads.
#[derive(Clone, Copy, Debug)]
enum Series {
    Count,
    Duration,
}

impl Series {
    /// The metric's name.
    const fn name(self) -> &'static str {
        match self {
            Self::Count => "vk.watch.requests.total",
            Self::Duration => "vk.watch.request.duration.seconds",
        }
    }
}

/// What an `ApiClient` with an open budget borrows: origin, counts, budget.
fn client_parts() -> (ApiOrigin, RequestCounts, OpenBudget) {
    (
        ApiOrigin::github(),
        RequestCounts::default(),
        OpenBudget::default(),
    )
}

#[rstest]
#[tokio::test]
async fn every_request_sent_is_counted_by_family_and_outcome(
    #[values(Series::Count, Series::Duration)] series: Series,
) {
    let http = FakeHttp::default();
    http.reply(200, &json!({}))
        .reply(503, &json!({}))
        .fail(HttpError::Timeout);
    let (origin, counts, budget) = client_parts();
    let api = ApiClient::new(&http, &origin, &counts, &budget);

    let mut counted = recorded(series.name(), || async {
        drop(api.get("/rate_limit", &installation_token()).await);
        drop(api.get("/rate_limit", &installation_token()).await);
        drop(
            api.graphql(&installation_token(), &json!({ "query": "{}" }))
                .await,
        );
    })
    .await;
    counted.sort();

    let labels = |family: &str, outcome: &str, class: &str| {
        vec![
            format!("family={family}"),
            format!("outcome={outcome}"),
            format!("status_class={class}"),
        ]
    };
    assert_eq!(
        counted,
        [
            (labels("graphql", "timeout", "none"), 1),
            (labels("rest", "response", "2xx"), 1),
            (labels("rest", "response", "5xx"), 1)
        ],
        "each request is counted once, with only bounded labels"
    );
}

#[tokio::test]
async fn a_deferral_is_counted_by_its_reason() {
    let http = FakeHttp::default();
    let (origin, counts) = (ApiOrigin::github(), RequestCounts::default());
    let budget = ClosedBudget(DeferralReason::Busy);
    let api = ApiClient::new(&http, &origin, &counts, &budget);

    let counted = recorded("vk.watch.requests.deferred.total", || async {
        drop(api.get("/rate_limit", &installation_token()).await);
    })
    .await;

    assert_eq!(
        counted,
        [(vec!["reason=quota_busy".to_owned()], 1)],
        "a request the shared budget holds back is counted by why"
    );
}

#[rstest]
#[tokio::test]
async fn every_stream_opening_is_counted_like_a_request(
    #[values(Series::Count, Series::Duration)] series: Series,
) {
    let http = FakeHttp::default();
    http.stream(FakeBody::silent(&[]))
        .refuse_stream(403, &json!({}));
    let (origin, counts, budget) = client_parts();
    let api = ApiClient::new(&http, &origin, &counts, &budget);

    let mut counted = recorded(series.name(), || async {
        for _ in 0..3 {
            drop(api.open_stream("/events", &installation_token()).await);
        }
    })
    .await;
    counted.sort();

    let labels = |outcome: &str, class: &str| {
        vec![
            "family=stream".to_owned(),
            format!("outcome={outcome}"),
            format!("status_class={class}"),
        ]
    };
    assert_eq!(
        counted,
        [
            (labels("response", "4xx"), 1),
            (labels("stream", "2xx"), 1),
            (labels("transport", "none"), 1),
        ],
        "an opened stream, a refusal, and a failure are each counted once"
    );
}

#[rstest]
#[tokio::test]
async fn a_request_abandoned_in_flight_is_counted_once_as_cancelled(
    #[values(Series::Count, Series::Duration)] series: Series,
    #[values(false, true)] is_stream: bool,
) {
    let (origin, counts, budget) = client_parts();
    let api = ApiClient::new(&Stalled, &origin, &counts, &budget);

    let counted = recorded(series.name(), || async {
        let token = installation_token();
        let is_abandoned = if is_stream {
            api.open_stream("/events", &token).now_or_never().is_none()
        } else {
            api.get("/rate_limit", &token).now_or_never().is_none()
        };
        assert!(is_abandoned, "the stalled request must still be in flight");
    })
    .await;

    assert_eq!(
        counted,
        [(
            vec![
                format!("family={}", if is_stream { "stream" } else { "rest" }),
                "outcome=cancelled".to_owned(),
                "status_class=none".to_owned()
            ],
            1
        )],
        "a request dropped before it ends is still counted, once"
    );
}

#[tokio::test]
async fn a_rate_limited_response_is_counted() {
    let http = FakeHttp::default();
    http.reply_with(403, &[("retry-after", "30")], &json!({}));
    let (origin, counts, budget) = client_parts();
    let api = ApiClient::new(&http, &origin, &counts, &budget);

    let counted = recorded("vk.watch.requests.rate_limited.total", || async {
        drop(api.get("/rate_limit", &installation_token()).await);
    })
    .await;

    assert_eq!(
        counted,
        [(vec!["family=rest".to_owned()], 1)],
        "a response that asks the watch to stay away is counted"
    );
}

#[path = "accounting_tests.rs"]
mod accounting;
