//! Classify what GitHub answered before anything is decoded from it.

use http::{Response, StatusCode};
use hyper::body::Bytes;

use crate::watch::api::ApiError;
use crate::watch::http::HttpError;
use crate::watch::reducer::FetchFailure;

/// Return the response when GitHub answered successfully.
///
/// # Errors
///
/// Returns how the read fails otherwise: transiently for a timeout, a server
/// error, or a rate limit; as access denied when the credential cannot read
/// the resource; and as a protocol failure for anything unexpected.
pub(super) fn usable(
    response: Result<Response<Bytes>, ApiError>,
) -> Result<Response<Bytes>, FetchFailure> {
    let response = response.map_err(|error| match error {
        ApiError::Http(HttpError::Timeout | HttpError::Transport) => FetchFailure::Transient,
        ApiError::Http(HttpError::BodyTooLarge) | ApiError::InvalidRequest => {
            FetchFailure::Protocol
        }
    })?;
    match response.status() {
        StatusCode::OK => Ok(response),
        status if is_rate_limited(&response) || status.is_server_error() => {
            Err(FetchFailure::Transient)
        }
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN | StatusCode::NOT_FOUND => {
            Err(FetchFailure::AccessDenied)
        }
        _ => Err(FetchFailure::Protocol),
    }
}

/// Return true for a primary or secondary rate-limit response.
fn is_rate_limited(response: &Response<Bytes>) -> bool {
    let is_exhausted = response
        .headers()
        .get("x-ratelimit-remaining")
        .is_some_and(|remaining| remaining == "0");
    let is_limit_status = matches!(
        response.status(),
        StatusCode::FORBIDDEN | StatusCode::TOO_MANY_REQUESTS
    );
    is_limit_status && (is_exhausted || response.headers().contains_key("retry-after"))
}
