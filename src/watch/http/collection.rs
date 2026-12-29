//! Preserve authoritative watch refusals across bounded body collection.

use super::{HttpError, MAX_RESPONSE_BODY_BYTES};
use http::Response;
use http_body_util::{BodyExt, Limited};
use hyper::body::{Bytes, Incoming};
use std::time::SystemTime;
use tokio::time::{Instant, timeout_at};

/// Keep a rate-limit response even if its optional body fails.
/// For example, a stalled 429 still carries its Retry-After header.
pub(super) async fn collect(
    response: Response<Incoming>,
    deadline: Instant,
) -> Result<Response<Bytes>, HttpError> {
    let (parts, body) = response.into_parts();
    let limited = Limited::new(body, MAX_RESPONSE_BODY_BYTES);
    let outcome = timeout_at(deadline, limited.collect()).await;
    let failure = match outcome {
        Ok(Ok(data)) => return Ok(Response::from_parts(parts, data.to_bytes())),
        Ok(Err(error)) if error.is::<http_body_util::LengthLimitError>() => HttpError::BodyTooLarge,
        Ok(Err(_)) => HttpError::Transport,
        Err(_) => HttpError::Timeout,
    };
    let limit =
        crate::github_rate_limit::classify(parts.status, &parts.headers, &[], SystemTime::now());
    if limit.is_some() {
        Ok(Response::from_parts(parts, Bytes::new()))
    } else {
        Err(failure)
    }
}
