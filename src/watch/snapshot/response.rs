//! Classify what GitHub answered before anything is decoded from it.

use chrono::{DateTime, Utc};
use http::{Response, StatusCode};
use hyper::body::Bytes;

use crate::watch::api::ApiError;
use crate::watch::budget::{Deferral, DeferralReason, is_rate_limited, rate_report};
use crate::watch::http::HttpError;
use crate::watch::reducer::FetchFailure;

/// Return what GitHub answered, whatever its status, once a later request
/// could not do better.
///
/// A caller that reads a refusal differently from [`usable`], as the policy
/// reader does, classifies the status itself.
///
/// # Errors
///
/// Returns a transient failure for a timeout or server error; a deferral
/// for a rate limit or an unadmitted request; and a protocol
/// failure when the request or its reply was malformed.
pub(crate) fn answered(
    response: Result<Response<Bytes>, ApiError>,
    now: DateTime<Utc>,
) -> Result<Response<Bytes>, FetchFailure> {
    let response = response.map_err(|error| match error {
        ApiError::Http(HttpError::Timeout | HttpError::Transport) => FetchFailure::Transient,
        ApiError::InvalidRequest => FetchFailure::InvalidRequest,
        ApiError::Http(HttpError::BodyTooLarge) => FetchFailure::Protocol,
        ApiError::Deferred(deferral) => FetchFailure::Deferred(deferral),
    })?;
    if is_rate_limited(&response) {
        let until = rate_report(&response).cooldown_until(now);
        return Err(FetchFailure::Deferred(Deferral {
            reason: DeferralReason::Cooldown,
            until,
        }));
    }
    if response.status().is_server_error() {
        return Err(FetchFailure::Transient);
    }
    Ok(response)
}

/// Return the response when GitHub answered successfully.
///
/// # Errors
///
/// Returns how the read fails otherwise: as [`answered`] does, as access
/// denied when the credential cannot read the resource, and as a protocol
/// failure for anything unexpected.
pub(super) fn usable(
    response: Result<Response<Bytes>, ApiError>,
    now: DateTime<Utc>,
) -> Result<Response<Bytes>, FetchFailure> {
    let response = answered(response, now)?;
    match response.status() {
        StatusCode::OK => Ok(response),
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN | StatusCode::NOT_FOUND => {
            Err(FetchFailure::AccessDenied)
        }
        status => {
            tracing::debug!(
                status = status.as_u16(),
                "GitHub answered with an unexpected status"
            );
            Err(FetchFailure::Protocol)
        }
    }
}

#[test]
fn invalid_request_is_a_local_failure() {
    let error = answered(Err(ApiError::InvalidRequest), DateTime::<Utc>::UNIX_EPOCH)
        .expect_err("no response was received");
    assert_eq!(
        error,
        FetchFailure::InvalidRequest,
        "retain the local cause"
    );
    let diagnostic =
        crate::watch::outcome::stop_diagnostic(crate::watch::reducer::Stop::InvalidRequest);
    assert_eq!(
        diagnostic.message, "vk could not build the request",
        "do not blame the server"
    );
}
