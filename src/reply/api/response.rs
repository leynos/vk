//! Decode bounded REST responses and classify HTTP failures.

use super::super::Failure;
use crate::bounded_http::{BodyError, collect_bounded};
use http::{HeaderMap, StatusCode};
use hyper::body::{Body, Bytes};
use serde_json::Value;
use std::time::SystemTime;

use crate::github_rate_limit;

/// Classify a definite write refusal from status and available headers.
///
/// An empty body can be supplied when only headers have arrived. A complete
/// 403 body can refine permission denial to a rate-limit failure.
pub(super) fn refusal(
    status: StatusCode,
    headers: &HeaderMap,
    body: &[u8],
    observed: SystemTime,
) -> Option<Failure> {
    if !status.is_client_error() {
        return None;
    }
    if let Some(limit) = github_rate_limit::classify(status, headers, body, observed) {
        let mut failure = Failure::new("rate_limited", "rate_limited");
        failure.mark_retryable();
        failure.set_retry_after(limit.retry_after_seconds(observed));
        return Some(failure);
    }
    Some(match status {
        StatusCode::UNAUTHORIZED => Failure::authentication("authentication_failed"),
        StatusCode::FORBIDDEN => Failure::authentication("permission_denied"),
        StatusCode::NOT_FOUND | StatusCode::GONE => Failure::target("target_gone"),
        _ => Failure::new("failed", "rejected"),
    })
}

/// Only collect refusal bodies that can change the diagnosis or delay.
/// A 403 or 429 with no usable Retry-After may describe a primary limit.
pub(super) fn can_refine(status: StatusCode, headers: &http::HeaderMap, failure: &Failure) -> bool {
    (status == StatusCode::FORBIDDEN && !failure.retryable)
        || (matches!(
            status,
            StatusCode::FORBIDDEN | StatusCode::TOO_MANY_REQUESTS
        ) && failure.retry_after_seconds.is_none()
            && headers.contains_key("x-ratelimit-reset"))
}

/// Retain a preflight refusal if the body cannot refine it by the deadline.
/// For example, a stalled 403 still proves permission was denied.
pub(super) async fn parse_read<B>(
    response: http::Response<B>,
    deadline: tokio::time::Instant,
    observed: SystemTime,
) -> Result<Value, Failure>
where
    B: Body<Data = Bytes>,
    B::Error: Into<Box<dyn std::error::Error + Send + Sync>>,
{
    let fallback = refusal(response.status(), response.headers(), &[], observed);
    tokio::time::timeout_at(deadline, parse_response(response, observed))
        .await
        .map_err(|_| {
            fallback.unwrap_or_else(|| Failure::new("upstream_unavailable", "network_timeout"))
        })?
}

/// Decode a bounded response and preserve definitive 4xx statuses if the body fails.
pub(super) async fn parse_response<B>(
    response: http::Response<B>,
    observed: SystemTime,
) -> Result<Value, Failure>
where
    B: Body<Data = Bytes>,
    B::Error: Into<Box<dyn std::error::Error + Send + Sync>>,
{
    let status = response.status();
    let headers = response.headers().clone();
    if let Some(failure) = refusal(status, &headers, &[], observed)
        .filter(|error| !can_refine(status, &headers, error))
    {
        return Err(failure);
    }
    let body = collect_bounded(response)
        .await
        .map_err(|error| {
            refusal(status, &headers, &[], observed).unwrap_or_else(|| {
                let code = match error {
                    BodyError::TooLarge => "response_too_large",
                    BodyError::Read(_) => "response_read_failed",
                };
                Failure::new("upstream_unavailable", code)
            })
        })?
        .into_body();
    if let Some(failure) = refusal(status, &headers, &body, observed) {
        return Err(failure);
    }
    if !status.is_success() {
        return Err(match status.as_u16() {
            301 | 302 | 307 | 308 => Failure::new("upstream_unavailable", "unexpected_redirect"),
            500..=599 => Failure::new("upstream_unavailable", "server_error"),
            _ => Failure::new("failed", "rejected"),
        });
    }
    serde_json::from_slice(&body)
        .map_err(|_| Failure::new("upstream_unavailable", "invalid_response"))
}

#[cfg(test)]
mod tests {
    //! Status controls for stalled and oversized response bodies.

    use super::*;
    use http_body_util::Full;
    use hyper::body::Frame;
    use rstest::rstest;
    use std::time::{Duration, UNIX_EPOCH};
    use std::{
        convert::Infallible,
        pin::Pin,
        task::{Context, Poll},
    };

    /// Fail after receipt of a successful response head.
    struct Dropped;

    impl Body for Dropped {
        type Data = Bytes;
        type Error = std::io::Error;

        fn poll_frame(
            self: Pin<&mut Self>,
            _: &mut Context<'_>,
        ) -> Poll<Option<Result<Frame<Self::Data>, Self::Error>>> {
            Poll::Ready(Some(Err(std::io::ErrorKind::UnexpectedEof.into())))
        }
    }

    #[rstest]
    #[case(200, "response_read_failed")]
    #[case(403, "permission_denied")]
    #[tokio::test]
    async fn dropped_body_preserves_known_refusals(#[case] status: u16, #[case] expected: &str) {
        let response = http::Response::builder()
            .status(status)
            .body(Dropped)
            .expect("valid status");
        let failure = parse_response(response, UNIX_EPOCH)
            .await
            .expect_err("dropped response");
        assert_eq!(
            failure.code, expected,
            "wrong dropped-body diagnostic for {status}"
        );
    }

    #[tokio::test]
    async fn oversized_body_has_a_distinct_diagnostic() {
        let size = crate::bounded_http::MAX_RESPONSE_BODY_BYTES + 1;
        let response = http::Response::new(Full::new(Bytes::from(vec![0; size])));
        let failure = parse_response(response, UNIX_EPOCH)
            .await
            .expect_err("oversized response");
        assert_eq!(
            failure.code, "response_too_large",
            "size exceeded before parsing"
        );
    }

    /// Body that never yields a frame after the headers are available.
    struct Stalled;
    impl Body for Stalled {
        type Data = Bytes;
        type Error = Infallible;
        fn poll_frame(
            self: Pin<&mut Self>,
            _: &mut Context<'_>,
        ) -> Poll<Option<Result<Frame<Self::Data>, Self::Error>>> {
            Poll::Pending
        }
    }

    #[rstest]
    #[case::unrelated_field(
        r#"{"message":"Conversation is locked","details":"rate limit policy not applicable"}"#,
        false
    )]
    #[case::malformed("RATE LIMIT", false)]
    #[case::nested(r#"{"message":{"text":"rate limit"}}"#, false)]
    #[case::escaped(r#"{"message":"Secondary RaTe\u0020LiMiT"}"#, true)]
    fn rate_signal_requires_a_decoded_message(#[case] body: &str, #[case] limited: bool) {
        let failure = refusal(
            StatusCode::FORBIDDEN,
            &HeaderMap::new(),
            body.as_bytes(),
            UNIX_EPOCH,
        )
        .expect("403 is a definite refusal");
        let expected = if limited {
            "rate_limited"
        } else {
            "permission_denied"
        };
        assert_eq!(failure.code, expected, "only the message is authoritative");
        assert_eq!(failure.retryable, limited, "only rate limits permit retry");
    }

    #[rstest]
    #[case::delay("30", 30)]
    #[case::future("Thu, 01 Jan 1970 00:02:00 GMT", 60)]
    #[case::expired("Thu, 01 Jan 1970 00:00:30 GMT", 0)]
    #[case::malformed("tomorrow", 120)]
    #[tokio::test(start_paused = true)]
    async fn retry_hint_precedes_reset(#[case] hint: &str, #[case] seconds: u64) {
        let response = http::Response::builder()
            .status(429)
            .header("retry-after", hint)
            .header("x-ratelimit-remaining", "0")
            .header("x-ratelimit-reset", "180")
            .body(Stalled)
            .expect("valid rate-limit headers");
        let observed = UNIX_EPOCH + Duration::from_secs(60);
        let deadline = tokio::time::Instant::now() + Duration::from_secs(1);
        let failure = parse_read(response, deadline, observed)
            .await
            .expect_err("429 is a rate limit");
        assert_eq!(
            failure.retry_after_seconds,
            Some(seconds),
            "incorrect delay for {hint}"
        );
    }

    #[rstest]
    #[case::forbidden(403, "permission_denied")]
    #[case::incomplete_success(200, "network_timeout")]
    #[tokio::test(start_paused = true)]
    async fn stalled_read_keeps_known_refusal(#[case] status: u16, #[case] expected: &str) {
        let response = http::Response::builder()
            .status(status)
            .body(Stalled)
            .expect("valid fixture response");
        let deadline = tokio::time::Instant::now() + Duration::from_secs(1);
        let failure = parse_read(response, deadline, UNIX_EPOCH)
            .await
            .expect_err("stalled read");
        assert_eq!(failure.code, expected, "wrong fallback for HTTP {status}");
    }

    #[tokio::test]
    async fn delayed_unauthorized_body_keeps_definite_refusal() {
        let response = http::Response::builder()
            .status(401)
            .body(Stalled)
            .expect("valid fixture response");
        let failure = tokio::time::timeout(
            std::time::Duration::from_millis(10),
            parse_response(response, UNIX_EPOCH),
        )
        .await
        .expect("401 status should not wait for body")
        .expect_err("401 is a refusal");
        assert_eq!(
            failure.code, "authentication_failed",
            "401 must survive a stalled body"
        );
        assert_eq!(
            failure.write_state, "not_posted",
            "401 did not create a reply"
        );
    }

    #[rstest]
    #[case(403, "tomorrow")]
    #[case(429, "invalid")]
    #[tokio::test]
    async fn reply_refines_primary_reset_from_body(#[case] status: u16, #[case] delay: &str) {
        let response = http::Response::builder()
            .status(status)
            .header("retry-after", delay)
            .header("x-ratelimit-reset", "180")
            .body(Full::new(Bytes::from_static(
                br#"{"message":"API rate limit exceeded"}"#,
            )))
            .expect("valid response");
        let failure = parse_response(response, UNIX_EPOCH)
            .await
            .expect_err("primary rate limit is a refusal");
        assert_eq!(
            failure.retry_after_seconds,
            Some(180),
            "honour primary reset"
        );
    }

    #[tokio::test]
    async fn oversized_rate_limit_body_retains_headers() {
        let response = http::Response::builder()
            .status(403)
            .header("retry-after", "60")
            .body(Full::new(Bytes::from(vec![b'x'; 1_048_577])))
            .expect("valid fixture response");
        let failure = parse_response(response, UNIX_EPOCH)
            .await
            .expect_err("rate-limit refusal is definite");
        assert_eq!(
            failure.code, "rate_limited",
            "rate-limit headers must survive truncation"
        );
        assert_eq!(
            failure.retry_after_seconds,
            Some(60),
            "retry delay must be retained"
        );
    }

    #[tokio::test]
    async fn rejected_body_can_be_empty() {
        let response = http::Response::builder()
            .status(422)
            .body(Full::new(Bytes::new()))
            .expect("valid fixture response");
        let failure = parse_response(response, UNIX_EPOCH)
            .await
            .expect_err("422 is a definite refusal");
        assert_eq!(
            failure.write_state, "not_posted",
            "unprocessable request was refused"
        );
    }
}
