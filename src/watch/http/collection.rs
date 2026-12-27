//! Preserve authoritative watch refusals across bounded body collection.

use super::HttpError;
use crate::bounded_http::{BodyError, collect_bounded};
use http::Response;
use hyper::body::{Bytes, Incoming};
use tokio::time::{Instant, timeout_at};

/// Keep a rate-limit response even if its optional body fails.
/// For example, a stalled 429 still carries its Retry-After header.
pub(super) async fn collect(
    response: Response<Incoming>,
    deadline: Instant,
) -> Result<Response<Bytes>, HttpError> {
    let (parts, body) = response.into_parts();
    // A server failure or rate refusal is authoritative even when its optional body fails.
    let fallback = (parts.status.is_server_error()
        || crate::github_rate_limit::limit_kind(parts.status, &parts.headers, &[]).is_some())
    .then(|| Response::from_parts(parts.clone(), Bytes::new()));
    let bounded = collect_bounded(Response::from_parts(parts, body));
    let failure = match timeout_at(deadline, bounded).await {
        Ok(Ok(response)) => return Ok(response),
        Ok(Err(BodyError::TooLarge)) => HttpError::BodyTooLarge,
        Ok(Err(BodyError::Read(_))) => HttpError::Transport,
        Err(_) => HttpError::Timeout,
    };
    fallback.ok_or(failure)
}
