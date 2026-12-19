//! Decode bounded REST responses and classify HTTP failures.

use super::super::Failure;
use http::{HeaderMap, StatusCode};
use http_body_util::{BodyExt, Limited};
use hyper::body::{Body, Bytes};
use serde_json::Value;

/// Classify a definite write refusal from status and available headers.
///
/// An empty body can be supplied when only headers have arrived. A complete
/// 403 body can refine permission denial to a rate-limit failure.
pub(super) fn refusal(status: StatusCode, headers: &HeaderMap, body: &[u8]) -> Option<Failure> {
    if !status.is_client_error() {
        return None;
    }
    if is_rate_limited(status, headers, body) {
        let mut failure = Failure::new("rate_limited", "rate_limited", 6);
        failure.retryable = true;
        failure.retry_after_seconds = retry_after(headers);
        return Some(failure);
    }
    Some(match status {
        StatusCode::UNAUTHORIZED => Failure::authentication("authentication_failed"),
        StatusCode::FORBIDDEN => Failure::authentication("permission_denied"),
        StatusCode::NOT_FOUND | StatusCode::GONE => Failure::target("target_gone"),
        _ => Failure::new("failed", "rejected", 1),
    })
}

/// Detect primary, secondary, or content rate-limit signals.
fn is_rate_limited(status: StatusCode, headers: &HeaderMap, body: &[u8]) -> bool {
    status == StatusCode::TOO_MANY_REQUESTS
        || (status == StatusCode::FORBIDDEN
            && (headers.contains_key("retry-after")
                || headers
                    .get("x-ratelimit-remaining")
                    .is_some_and(|value| value == "0")
                || String::from_utf8_lossy(body)
                    .to_ascii_lowercase()
                    .contains("rate limit")))
}

/// Derive the remaining wait from Retry-After or the primary reset time.
fn retry_after(headers: &HeaderMap) -> Option<u64> {
    headers
        .get("retry-after")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse().ok())
        .or_else(|| {
            headers
                .get("x-ratelimit-reset")
                .and_then(|value| value.to_str().ok())
                .and_then(|value| value.parse::<u64>().ok())
                .map(|reset| {
                    reset.saturating_sub(
                        std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .map_or(0, |duration| duration.as_secs()),
                    )
                })
        })
}

/// Decode a bounded response and preserve definitive 4xx statuses if the body fails.
pub(super) async fn parse_response<B>(response: http::Response<B>) -> Result<Value, Failure>
where
    B: Body<Data = Bytes>,
    B::Error: Into<Box<dyn std::error::Error + Send + Sync>>,
{
    let status = response.status();
    let headers = response.headers().clone();
    // A 403 without rate headers is the only refusal whose body can
    // change its classification. Do not spend the deadline on the others.
    if let Some(failure) = refusal(status, &headers, &[])
        .filter(|error| status != StatusCode::FORBIDDEN || error.retryable)
    {
        return Err(failure);
    }
    let body = match Limited::new(response.into_body(), 1_048_576)
        .collect()
        .await
    {
        Ok(body) => body.to_bytes(),
        Err(_) => {
            return Err(refusal(status, &headers, &[])
                .unwrap_or_else(|| Failure::new("upstream_unavailable", "response_too_large", 7)));
        }
    };
    if let Some(failure) = refusal(status, &headers, &body) {
        return Err(failure);
    }
    if !status.is_success() {
        return Err(match status.as_u16() {
            301 | 302 | 307 | 308 => Failure::new("upstream_unavailable", "unexpected_redirect", 7),
            500..=599 => Failure::new("upstream_unavailable", "server_error", 7),
            _ => Failure::new("failed", "rejected", 1),
        });
    }
    serde_json::from_slice(&body)
        .map_err(|_| Failure::new("upstream_unavailable", "invalid_response", 7))
}

#[cfg(test)]
mod tests {
    //! Status controls for stalled and oversized response bodies.

    use super::*;
    use http_body_util::Full;
    use hyper::body::Frame;
    use std::{
        convert::Infallible,
        pin::Pin,
        task::{Context, Poll},
    };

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

    #[tokio::test]
    async fn delayed_unauthorized_body_keeps_definite_refusal() {
        let response = http::Response::builder()
            .status(401)
            .body(Stalled)
            .expect("valid fixture response");
        let failure = tokio::time::timeout(
            std::time::Duration::from_millis(10),
            parse_response(response),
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

    #[tokio::test]
    async fn oversized_rate_limit_body_retains_headers() {
        let response = http::Response::builder()
            .status(403)
            .header("retry-after", "60")
            .body(Full::new(Bytes::from(vec![b'x'; 1_048_577])))
            .expect("valid fixture response");
        let failure = parse_response(response)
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
        let failure = parse_response(response)
            .await
            .expect_err("422 is a definite refusal");
        assert_eq!(
            failure.write_state, "not_posted",
            "unprocessable request was refused"
        );
    }
}
