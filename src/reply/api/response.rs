//! Decode bounded REST responses and classify HTTP failures.

use super::super::Failure;
use http_body_util::{BodyExt, Limited};
use serde_json::Value;

/// Decode a bounded response and classify its HTTP status.
pub(super) async fn parse_response(
    response: http::Response<
        http_body_util::combinators::BoxBody<hyper::body::Bytes, octocrab::Error>,
    >,
) -> Result<Value, Failure> {
    let status = response.status();
    let headers = response.headers().clone();
    let body = Limited::new(response.into_body(), 1_048_576)
        .collect()
        .await
        .map_err(|_| Failure::new("upstream_unavailable", "response_too_large", 7))?
        .to_bytes();
    if !status.is_success() {
        let rate_limited = status.as_u16() == 429
            || (status.as_u16() == 403
                && (headers.contains_key("retry-after")
                    || headers
                        .get("x-ratelimit-remaining")
                        .is_some_and(|value| value == "0")
                    || String::from_utf8_lossy(&body)
                        .to_ascii_lowercase()
                        .contains("rate limit")));
        if rate_limited {
            let mut failure = Failure::new("rate_limited", "rate_limited", 6);
            failure.retryable = true;
            failure.retry_after_seconds = headers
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
                });
            return Err(failure);
        }
        return Err(match status.as_u16() {
            401 => Failure::authentication("authentication_failed"),
            403 => Failure::authentication("permission_denied"),
            404 | 410 => Failure::target("target_gone"),
            307 | 308 | 301 | 302 => Failure::new("upstream_unavailable", "unexpected_redirect", 7),
            500..=599 => Failure::new("upstream_unavailable", "server_error", 7),
            _ => Failure::new("failed", "rejected", 1),
        });
    }
    serde_json::from_slice(&body)
        .map_err(|_| Failure::new("upstream_unavailable", "invalid_response", 7))
}
