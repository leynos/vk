//! Read what a response says about the allowance it was charged to: its
//! rate-limit headers and, for a refusal, the limit its body names.

use std::time::{Duration, SystemTime};

use chrono::{DateTime, Utc};
use http::{HeaderMap, Response};
use hyper::body::Bytes;

use crate::github_rate_limit::{self, RateLimit, Wait};

/// How long GitHub asked a client to stay away.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Pause {
    /// For this long, from a `retry-after` header.
    For(Duration),
    /// Until the window resets: the allowance is exhausted.
    UntilReset,
    /// GitHub limited the request without saying for how long.
    Unspecified,
}

/// The rate-limit facts carried by one response.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct RateReport {
    /// Actual cost reported by a GraphQL operation.
    pub(crate) points: Option<u32>,
    /// Size of the allowance.
    pub(crate) limit: Option<u32>,
    /// Units GitHub says remain.
    pub(crate) remaining: Option<u32>,
    /// When the window resets.
    pub(crate) reset_at: Option<DateTime<Utc>>,
    /// The pause GitHub asked for, when it limited this request.
    pub(crate) pause: Option<Pause>,
}

impl RateReport {
    /// Only the watch rollup query can report points. Decode that projection
    /// independently of the verdict so a partial response still costs quota.
    pub(crate) fn for_request(response: &Response<Bytes>, family: super::Family) -> Self {
        let mut report = rate_report(response);
        if family == super::Family::Graphql {
            report.points = serde_json::from_slice::<CostEnvelope>(response.body())
                .ok()
                .map(|reply| reply.data.rate_limit.cost)
                .filter(|cost| *cost > 0);
        }
        report
    }
}

/// The small accounting projection ignores all check and repository data.
#[derive(serde::Deserialize)]
struct CostEnvelope {
    /// Partial GraphQL data may still include a rate limit.
    data: CostData,
}
/// Quota facts from one response.
#[derive(serde::Deserialize)]
struct CostData {
    /// Cost of the operation.
    #[serde(rename = "rateLimit")]
    rate_limit: Cost,
}
/// Points spent on this operation.
#[derive(serde::Deserialize)]
struct Cost {
    /// A positive number of points when known.
    cost: u32,
}

/// Parse a header holding one unsigned decimal number.
fn number<T: std::str::FromStr>(headers: &HeaderMap, name: &str) -> Option<T> {
    headers.get(name)?.to_str().ok()?.trim().parse().ok()
}

/// Return true for a primary or secondary rate-limit response.
///
/// A 429 is always one, whatever it carries. A 403 is one only when a header
/// or its message says so, because GitHub also answers 403 for a missing
/// permission. GraphQL reports a limit in an answer whose status is 200.
pub(crate) fn is_rate_limited(response: &Response<Bytes>) -> bool {
    github_rate_limit::classify(
        response.status(),
        response.headers(),
        response.body(),
        SystemTime::now(),
    )
    .is_some()
}

/// The pause a rate-limited response asks for.
///
/// An exhausted allowance waits for its reset only when the response says
/// when that is; without one the caller's fallback pause applies, because
/// "until reset" with no reset is no pause at all.
fn pause(limit: RateLimit, report: &RateReport) -> Pause {
    match limit.wait {
        Some(Wait::For(duration)) => Pause::For(duration),
        Some(Wait::Until(_)) if report.remaining == Some(0) && report.reset_at.is_some() => {
            Pause::UntilReset
        }
        _ => Pause::Unspecified,
    }
}

/// Read the rate-limit facts from `response`.
///
/// Headers that are absent or malformed are reported as unknown; they are
/// never guessed at.
pub(crate) fn rate_report(response: &Response<Bytes>) -> RateReport {
    rate_report_at(response, SystemTime::now())
}

/// Read a report with an explicit observation time for date-form hints.
fn rate_report_at(response: &Response<Bytes>, observed: SystemTime) -> RateReport {
    let headers = response.headers();
    let report = RateReport {
        points: None,
        limit: number(headers, "x-ratelimit-limit"),
        remaining: number(headers, "x-ratelimit-remaining"),
        reset_at: number::<i64>(headers, "x-ratelimit-reset")
            .and_then(|seconds| DateTime::<Utc>::from_timestamp(seconds, 0)),
        pause: None,
    };
    RateReport {
        pause: github_rate_limit::classify(response.status(), headers, response.body(), observed)
            .map(|limit| pause(limit, &report)),
        ..report
    }
}

#[cfg(test)]
mod tests {
    //! Tests for reading rate-limit headers.

    use std::time::{Duration, UNIX_EPOCH};

    use chrono::{DateTime, Utc};
    use http::Response;
    use hyper::body::Bytes;
    use rstest::rstest;
    use serde_json::json;

    use super::{Pause, RateReport, is_rate_limited, rate_report, rate_report_at};

    /// A response with `status` and the given headers.
    fn response(status: u16, headers: &[(&str, &str)]) -> Response<Bytes> {
        let mut builder = Response::builder().status(status);
        for (name, value) in headers {
            builder = builder.header(*name, *value);
        }
        builder.body(Bytes::new()).expect("response is well formed")
    }

    #[test]
    fn reads_the_window_from_an_ordinary_response() {
        let report = rate_report(&response(
            200,
            &[
                ("x-ratelimit-limit", "5000"),
                ("x-ratelimit-remaining", "4321"),
                ("x-ratelimit-reset", "3600"),
            ],
        ));
        assert_eq!(
            report,
            RateReport {
                points: None,
                limit: Some(5000),
                remaining: Some(4321),
                reset_at: DateTime::<Utc>::from_timestamp(3600, 0),
                pause: None,
            },
            "an ordinary response reports its window and asks for no pause"
        );
    }

    #[rstest]
    #[case::absent(&[])]
    #[case::not_numbers(&[("x-ratelimit-remaining", "many"), ("x-ratelimit-reset", "soon")])]
    #[case::negative(&[("x-ratelimit-remaining", "-1")])]
    fn missing_or_malformed_headers_are_unknown(#[case] headers: &[(&str, &str)]) {
        assert_eq!(
            rate_report(&response(200, headers)),
            RateReport::default(),
            "nothing is guessed from {headers:?}"
        );
    }

    #[rstest]
    #[case::retry_after(429, &[("retry-after", "90")], Some(Pause::For(Duration::from_secs(90))))]
    #[case::secondary(403, &[("retry-after", "60")], Some(Pause::For(Duration::from_secs(60))))]
    #[case::exhausted(
        403,
        &[("x-ratelimit-remaining", "0"), ("x-ratelimit-reset", "1700000000")],
        Some(Pause::UntilReset)
    )]
    #[case::exhausted_without_a_reset(403, &[("x-ratelimit-remaining", "0")], Some(Pause::Unspecified))]
    #[case::too_many_without_a_reset(429, &[("x-ratelimit-remaining", "0")], Some(Pause::Unspecified))]
    #[case::unparseable_retry_after(429, &[("retry-after", "later")], Some(Pause::Unspecified))]
    #[case::bare_too_many_requests(429, &[], Some(Pause::Unspecified))]
    #[case::plain_forbidden(403, &[("x-ratelimit-remaining", "12")], None)]
    #[case::success_at_zero(200, &[("x-ratelimit-remaining", "0")], None)]
    fn a_limited_response_says_how_long_to_stay_away(
        #[case] status: u16,
        #[case] headers: &[(&str, &str)],
        #[case] expected: Option<Pause>,
    ) {
        let response = response(status, headers);
        assert_eq!(
            rate_report(&response).pause,
            expected,
            "unexpected pause for {status} with {headers:?}"
        );
        assert_eq!(
            is_rate_limited(&response),
            expected.is_some(),
            "a pause is reported exactly when the response is a rate limit"
        );
    }

    #[test]
    fn a_date_form_retry_after_sets_the_watch_pause() {
        let response = response(429, &[("retry-after", "Thu, 01 Jan 1970 00:02:00 GMT")]);
        let observed = UNIX_EPOCH + Duration::from_secs(60);
        assert_eq!(
            rate_report_at(&response, observed).pause,
            Some(Pause::For(Duration::from_secs(60))),
            "watch must honour the shared HTTP-date parser"
        );
    }

    /// A response with `status`, no rate-limit header, and a JSON `body`.
    fn answer(status: u16, body: &serde_json::Value) -> Response<Bytes> {
        Response::builder()
            .status(status)
            .body(Bytes::from(body.to_string()))
            .expect("response is well formed")
    }

    #[rstest]
    #[case::secondary_limit(
        403,
        json!({ "message": "You have exceeded a secondary rate limit. Please wait." }),
        Some(Pause::Unspecified)
    )]
    #[case::primary_limit(
        403,
        json!({ "message": "API rate limit exceeded for installation ID 42." }),
        Some(Pause::Unspecified)
    )]
    #[case::graphql_limit(
        200,
        json!({ "errors": [{ "type": "RATE_LIMITED", "message": "API rate limit exceeded" }] }),
        Some(Pause::Unspecified)
    )]
    #[case::graphql_secondary_limit(
        200,
        json!({ "errors": [{ "message": "You have exceeded a secondary rate limit." }] }),
        Some(Pause::Unspecified)
    )]
    #[case::missing_permission(
        403,
        json!({ "message": "Resource not accessible by integration" }),
        None
    )]
    #[case::graphql_answer(200, json!({ "data": { "rateLimit": { "cost": 1 } } }), None)]
    #[case::graphql_other_error(200, json!({ "errors": [{ "type": "NOT_FOUND" }] }), None)]
    #[case::not_json(403, json!("rate limit"), None)]
    fn a_limit_named_only_in_the_body_is_still_a_limit(
        #[case] status: u16,
        #[case] body: serde_json::Value,
        #[case] expected: Option<Pause>,
    ) {
        let response = answer(status, &body);
        assert_eq!(
            rate_report(&response).pause,
            expected,
            "unexpected pause for {status} with {body}"
        );
        assert_eq!(
            is_rate_limited(&response),
            expected.is_some(),
            "a pause is reported exactly when the response is a rate limit"
        );
    }
}
