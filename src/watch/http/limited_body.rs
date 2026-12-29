//! Refusal facts retained across a failed body read.

use super::{Bytes, HttpError, Response};

/// Authoritative refusal facts retained when body collection fails.
///
/// Only transport collection constructs this value. API orchestration supplies
/// its injected observation time and settles the retained headers once.
#[derive(Clone, PartialEq, Eq, thiserror::Error)]
#[error("HTTP {status}: {failure}")]
pub(crate) struct LimitedBody {
    /// Authoritative response status.
    pub(crate) status: http::StatusCode,
    /// Retained response headers, excluded from diagnostics.
    pub(crate) headers: http::HeaderMap,
    /// Original body-collection failure.
    #[source]
    pub(crate) failure: HttpError,
    /// API clock time supplied before settlement.
    pub(crate) observed: std::time::SystemTime,
}

impl std::fmt::Debug for LimitedBody {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.debug_struct("LimitedBody")
            .field("status", &self.status)
            .field("failure", &self.failure)
            .finish_non_exhaustive()
    }
}

impl LimitedBody {
    /// Construct response facts for classification without claiming a body read succeeded.
    pub(crate) fn response(&self) -> Response<Bytes> {
        let mut response = Response::new(Bytes::new());
        *response.status_mut() = self.status;
        *response.headers_mut() = self.headers.clone();
        response
    }
}
