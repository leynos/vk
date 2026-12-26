//! One-attempt GraphQL transport contract shared by direct and admitted clients.

use http::HeaderMap;
use hyper::body::Bytes;
use serde_json::Value;
use std::time::Duration;

use crate::bounded_http::MAX_RESPONSE_BODY_BYTES;

/// An adapter supplied a response body above the shared collection limit.
#[derive(Debug, thiserror::Error)]
#[error("GraphQL response body exceeds size limit")]
pub(crate) struct ResponseSizeError;

/// Inputs for exactly one GraphQL HTTP attempt.
pub(crate) struct GraphQlRequest<'a> {
    /// Serialized GraphQL query and variables.
    pub payload: &'a Value,
    /// Operation name supplied by code generation or the caller.
    pub operation: &'a str,
    /// Deadline covering request submission and body collection.
    pub timeout: Duration,
}

/// Bounded HTTP response available to decoders and quota-aware callers.
#[derive(Debug)]
pub(crate) struct GraphQlHttpResponse {
    /// HTTP status returned by the server.
    status: u16,
    /// Original headers, including GitHub's rate and retry hints.
    headers: HeaderMap,
    /// Response bytes, limited before decoding.
    body: Bytes,
}

impl GraphQlHttpResponse {
    /// Return the HTTP status for classification and quota accounting.
    pub(crate) const fn status(&self) -> u16 {
        self.status
    }

    /// Return the original response headers, including quota hints.
    pub(crate) const fn headers(&self) -> &HeaderMap {
        &self.headers
    }

    /// Return the bounded response bytes for envelope decoding.
    pub(crate) const fn body(&self) -> &Bytes {
        &self.body
    }

    /// Validate an already collected body before it crosses the port boundary.
    ///
    /// # Errors
    ///
    /// Rejects responses above the shared one-megabyte collection bound.
    pub(crate) fn from_parts(
        status: u16,
        headers: HeaderMap,
        body: Bytes,
    ) -> Result<Self, ResponseSizeError> {
        if body.len() > MAX_RESPONSE_BODY_BYTES {
            return Err(ResponseSizeError);
        }
        Ok(Self {
            status,
            headers,
            body,
        })
    }
}

/// Send one attempt without hidden retries, authentication policy, or decoding.
///
/// Implementors own credential attachment and body collection. The caller owns
/// operation retry policy. Watch implementations must admit each attempt to
/// their quota ledger before sending it.
pub(crate) trait GraphQlTransport {
    /// Adapter-owned failure, retained without erasing quota admission errors.
    type Error;

    /// Send one bounded GraphQL attempt and retain its status and headers.
    async fn send(&self, request: GraphQlRequest<'_>) -> Result<GraphQlHttpResponse, Self::Error>;
}

#[cfg(test)]
mod tests {
    //! Verify that callers cannot pass an oversized pre-collected body.

    use super::*;

    #[test]
    fn collected_bodies_still_obey_the_shared_bound() {
        let bytes = Bytes::from(vec![b'x'; MAX_RESPONSE_BODY_BYTES + 1]);
        let result = GraphQlHttpResponse::from_parts(200, HeaderMap::new(), bytes);
        assert!(
            matches!(result, Err(ResponseSizeError)),
            "a port must reject an oversized pre-collected response"
        );
    }
}
