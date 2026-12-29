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
#[case::fractional_reset(Wait::Until(UNIX_EPOCH + Duration::new(60, 1)), 1)]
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

proptest::proptest! {
    #[test]
    fn rounds_future_resets_up(seconds in 0u32..1_000_000, nanos in 1u32..1_000_000_000) {
        let now = UNIX_EPOCH + Duration::from_secs(100);
        let remaining = Duration::new(u64::from(seconds), nanos);
        let limit = RateLimit { kind: LimitKind::Primary, wait: Some(Wait::Until(now + remaining)) };
        proptest::prop_assert_eq!(limit.retry_after_seconds(now), Some(u64::from(seconds) + 1));
    }

    #[test]
    fn expired_resets_have_no_remaining_delay(seconds in 0u32..1_000_000) {
        let reset = UNIX_EPOCH + Duration::from_secs(10);
        let now = reset + Duration::from_secs(u64::from(seconds));
        let limit = RateLimit { kind: LimitKind::Primary, wait: Some(Wait::Until(reset)) };
        proptest::prop_assert_eq!(limit.retry_after_seconds(now), Some(0));
    }

    #[test]
    fn parses_seconds_with_ascii_whitespace(seconds in proptest::prelude::any::<u64>(), spaces in 0usize..5) {
        let mut map = HeaderMap::new();
        let value = format!("{}{}{}", " ".repeat(spaces), seconds, "\t".repeat(spaces));
        map.insert("retry-after", HeaderValue::from_str(&value).expect("valid decimal header"));
        proptest::prop_assert_eq!(retry_after(&map, UNIX_EPOCH), Some(Duration::from_secs(seconds)));
    }

    #[test]
    fn non_primary_limits_ignore_primary_reset(
        reset in proptest::prelude::any::<u32>(),
        status in proptest::sample::select(vec![200u16, 403, 429]),
        secondary in proptest::prelude::any::<bool>(),
        retry in proptest::sample::select(vec![None, Some("later"), Some("37")]),
        remaining in proptest::sample::select(vec![None, Some("1"), Some("invalid")]),
        body_variant in proptest::prelude::any::<bool>(),
    ) {
        let mut map = HeaderMap::new();
        map.insert("x-ratelimit-reset", HeaderValue::from_str(&reset.to_string()).expect("valid reset"));
        for (name, value) in [("retry-after", retry), ("x-ratelimit-remaining", remaining)] {
            if let Some(value) = value {
                map.insert(HeaderName::from_static(name), HeaderValue::from_static(value));
            }
        }
        let body = match (status, secondary, body_variant) {
            (200, true, _) => br#"{"errors":[{"message":"secondary rate limit"}]}"#.as_slice(),
            (200, false, true) => br#"{"errors":[{"type":"RATE_LIMITED"}]}"#.as_slice(),
            (200, false, false) => br#"{"errors":[{"message":"rate limit"}]}"#.as_slice(),
            (_, true, _) => br#"{"message":"secondary rate limit"}"#.as_slice(),
            (429, false, true) => b"".as_slice(),
            (_, false, _) => br#"{"message":"rate limit"}"#.as_slice(),
        };
        let status = StatusCode::from_u16(status).expect("valid generated status");
        let limit = classify(status, &map, body, UNIX_EPOCH).expect("constructed non-primary refusal");
        let expected_kind = if secondary { LimitKind::Secondary } else { LimitKind::Unknown };
        proptest::prop_assert_eq!(limit.kind, expected_kind);
        let expected_wait = (retry == Some("37")).then_some(Wait::For(Duration::from_secs(37)));
        proptest::prop_assert_eq!(limit.wait, expected_wait);
    }

}

proptest::proptest! {
    #[test]
    fn limit_presence_is_independent_of_observation_time(first in proptest::prelude::any::<u32>(), second in proptest::prelude::any::<u32>(), status in proptest::sample::select(vec![200u16, 403, 429])) {
        let map = headers(&[("retry-after", "Thu, 01 Jan 1970 00:02:00 GMT")]);
        let status = StatusCode::from_u16(status).expect("valid HTTP status");
        let observed = |seconds| UNIX_EPOCH + Duration::from_secs(u64::from(seconds));
        let first = classify(status, &map, b"", observed(first)).map(|limit| limit.kind);
        let second = classify(status, &map, b"", observed(second)).map(|limit| limit.kind);
        proptest::prop_assert_eq!(first, second);
    }
}
