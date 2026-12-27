//! Contract tests for the shared GitHub rate-limit classifier.

use super::{LimitKind, RateLimit, Wait, classify, retry_after};
use http::{HeaderMap, HeaderName, HeaderValue, StatusCode};
use rstest::rstest;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Build a header map for one response fixture.
fn headers(values: &[(&'static str, &'static str)]) -> HeaderMap {
    let mut map = HeaderMap::new();
    for (name, value) in values {
        map.insert(
            HeaderName::from_static(name),
            HeaderValue::from_static(value),
        );
    }
    map
}

#[rstest]
#[case::primary_header(
    403,
    &[("x-ratelimit-remaining", "0"), ("x-ratelimit-reset", "180")],
    br"{}",
    Some(RateLimit {
        kind: LimitKind::Primary,
        wait: Some(Wait::Until(UNIX_EPOCH + Duration::from_secs(180))),
    }),
)]
#[case::unidentified_header(
    403,
    &[("retry-after", " 60 ")],
    br"{}",
    Some(RateLimit {
        kind: LimitKind::Unknown,
        wait: Some(Wait::For(Duration::from_secs(60))),
    }),
)]
#[case::unidentified_date(
    429,
    &[("retry-after", "Thu, 01 Jan 1970 00:02:00 GMT")],
    br"{}",
    Some(RateLimit {
        kind: LimitKind::Unknown,
        wait: Some(Wait::For(Duration::from_secs(60))),
    }),
)]
#[case::malformed_primary_hint_uses_reset(
    429,
    &[("x-ratelimit-remaining", "0"), ("retry-after", "tomorrow"), ("x-ratelimit-reset", "180")],
    br"{}",
    Some(RateLimit {
        kind: LimitKind::Primary,
        wait: Some(Wait::Until(UNIX_EPOCH + Duration::from_secs(180))),
    }),
)]
#[case::secondary_message(
    403,
    &[("x-ratelimit-reset", "180")],
    br#"{"message":"You have exceeded a secondary rate limit"}"#,
    Some(RateLimit { kind: LimitKind::Secondary, wait: None }),
)]
#[case::rest_message_with_unrelated_errors(
    403,
    &[],
    br#"{"message":"secondary rate limit","errors":["extra detail"]}"#,
    Some(RateLimit { kind: LimitKind::Secondary, wait: None }),
)]
#[case::graphql_limit(
    200,
    &[],
    br#"{"errors":[{"type":"RATE_LIMITED","message":"Temporarily limited"}]}"#,
    Some(RateLimit { kind: LimitKind::Unknown, wait: None }),
)]
#[case::too_many_requests(
    429,
    &[],
    br"{}",
    Some(RateLimit { kind: LimitKind::Unknown, wait: None }),
)]
#[case::forbidden_permission(403, &[], br#"{"message":"Resource not accessible"}"#, None)]
#[case::nested_message(403, &[], br#"{"details":{"message":"rate limit"}}"#, None)]
#[case::ordinary_graphql_error(200, &[], br#"{"errors":[{"type":"NOT_FOUND"}]}"#, None)]
#[case::ordinary_success(200, &[("x-ratelimit-remaining", "0")], br#"{"data":{}}"#, None)]
fn identifies_only_rate_limit_evidence(
    #[case] status: u16,
    #[case] fields: &[(&'static str, &'static str)],
    #[case] body: &[u8],
    #[case] expected: Option<RateLimit>,
) {
    let observed = UNIX_EPOCH + Duration::from_secs(60);
    let actual = classify(
        StatusCode::from_u16(status).expect("fixture status is valid"),
        &headers(fields),
        body,
        observed,
    );
    assert_eq!(
        actual, expected,
        "wrong rate-limit classification for HTTP {status}"
    );
}

#[rstest]
#[case::seconds("30", Some(Duration::from_secs(30)))]
#[case::spaced_seconds(" 30 ", Some(Duration::from_secs(30)))]
#[case::date("Thu, 01 Jan 1970 00:02:00 GMT", Some(Duration::from_secs(60)))]
#[case::expired_date("Thu, 01 Jan 1970 00:00:30 GMT", Some(Duration::ZERO))]
#[case::invalid("later", None)]
fn parses_retry_after_once(#[case] value: &'static str, #[case] expected: Option<Duration>) {
    let observed = UNIX_EPOCH + Duration::from_secs(60);
    let fields = headers(&[("retry-after", value)]);
    assert_eq!(
        retry_after(&fields, observed),
        expected,
        "wrong delay for {value}"
    );
}

#[rstest]
#[case::duration(Wait::For(Duration::from_secs(30)), 30)]
#[case::future_reset(Wait::Until(UNIX_EPOCH + Duration::from_secs(90)), 30)]
#[case::past_reset(Wait::Until(UNIX_EPOCH + Duration::from_secs(30)), 0)]
fn reports_wait_duration(#[case] wait: Wait, #[case] seconds: u64) {
    let limit = RateLimit {
        kind: LimitKind::Primary,
        wait: Some(wait),
    };
    let observed: SystemTime = UNIX_EPOCH + Duration::from_secs(60);
    assert_eq!(
        limit.retry_after_seconds(observed),
        Some(seconds),
        "wrong wait duration"
    );
}
