//! One-attempt GraphQL transport contract shared by direct and admitted clients.

use http::HeaderMap;
use hyper::body::Bytes;
use serde_json::Value;
use std::time::{Duration, SystemTime};
use tokio::time::Instant;

use crate::bounded_http::MAX_RESPONSE_BODY_BYTES;

/// An adapter supplied a response body above the shared collection limit.
#[derive(Debug, thiserror::Error)]
#[error("GraphQL response body exceeds size limit")]
pub(crate) struct ResponseSizeError;

/// Bounded classification of one HTTP attempt, without request data.
#[derive(Clone, Copy, Debug)]
pub(crate) enum AttemptOutcome {
    /// A completed HTTP response.
    Response {
        /// HTTP status returned by the server.
        status: u16,
    },
    /// A request or body deadline elapsed.
    Timeout {
        /// Status received before the deadline, if any.
        status: Option<u16>,
    },
    /// Construction or sending failed before response headers.
    TransportFailure,
    /// Reading a response body failed after headers arrived.
    BodyReadFailure {
        /// Status received before body collection failed.
        status: u16,
    },
    /// A response body exceeded the configured bound.
    BodyLimitFailure {
        /// Status received before the size limit was exceeded.
        status: u16,
    },
}

/// Record low-cardinality facts for each attempt without selecting a sink.
pub(crate) trait AttemptRecorder: Send + Sync {
    /// Record the completed attempt and its elapsed time.
    fn record(&self, started_at: Instant, outcome: AttemptOutcome);
}

/// Response facts available even when collection or decoding fails.
#[derive(Clone)]
pub(crate) struct ResponseMetadata {
    /// HTTP status received before body handling.
    pub status: u16,
    /// Original headers needed by quota-aware callers.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "issue #497 consumes failed-attempt quota headers after stacking"
        )
    )]
    pub headers: HeaderMap,
    /// Adapter clock observation for absolute server dates.
    pub observed: SystemTime,
}

impl std::fmt::Debug for ResponseMetadata {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ResponseMetadata")
            .field("status", &self.status)
            .field("observed", &self.observed)
            .field("headers", &"[redacted]")
            .finish()
    }
}

/// Preserve an adapter's typed failure and any headers it already received.
#[derive(Debug)]
pub(crate) struct GraphQlTransportError<E> {
    /// Adapter-owned error, including admission refusals.
    pub error: E,
    /// Present when response headers arrived before the failure.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "issue #497 consumes failed-attempt metadata after stacking"
        )
    )]
    pub response: Option<Box<ResponseMetadata>>,
}

impl<E> GraphQlTransportError<E> {
    /// Record a failure before any response headers arrived.
    pub(crate) fn new(error: E) -> Self {
        Self {
            error,
            response: None,
        }
    }

    /// Record a failure after response headers arrived.
    pub(crate) fn with_response(error: E, response: ResponseMetadata) -> Self {
        Self {
            error,
            response: Some(Box::new(response)),
        }
    }
}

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
    /// Wall time captured by the sending adapter for reset-header interpretation.
    observed: SystemTime,
    /// Adapter clock read after response observation for absolute retry dates.
    decision_clock: fn() -> SystemTime,
}

impl GraphQlHttpResponse {
    /// Return response facts independently of the collected body.
    pub(crate) fn metadata(&self) -> ResponseMetadata {
        ResponseMetadata {
            status: self.status,
            headers: self.headers.clone(),
            observed: self.observed,
        }
    }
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

    /// Return the adapter's response clock observation.
    pub(crate) const fn observed(&self) -> SystemTime {
        self.observed
    }

    /// Supply the adapter clock for classification after response observation.
    pub(crate) fn with_decision_clock(mut self, clock: fn() -> SystemTime) -> Self {
        self.decision_clock = clock;
        self
    }

    /// Return the current classification time, retaining the header observation.
    pub(crate) fn decision_time(&self) -> SystemTime {
        (self.decision_clock)()
    }

    /// Validate an already collected body before it crosses the port boundary.
    ///
    /// # Errors
    ///
    /// Rejects responses above the shared one-megabyte collection bound.
    #[cfg(test)]
    pub(crate) fn from_parts(
        status: u16,
        headers: HeaderMap,
        body: Bytes,
    ) -> Result<Self, ResponseSizeError> {
        Self::from_parts_at(status, headers, body, SystemTime::now())
    }

    /// Construct a bounded response with the sending adapter's clock value.
    /// Use a live clock after observation unless the adapter injects its own.
    pub(crate) fn from_parts_at(
        status: u16,
        headers: HeaderMap,
        body: Bytes,
        observed: SystemTime,
    ) -> Result<Self, ResponseSizeError> {
        if body.len() > MAX_RESPONSE_BODY_BYTES {
            return Err(ResponseSizeError);
        }
        Ok(Self {
            status,
            headers,
            body,
            observed,
            decision_clock: SystemTime::now,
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
    async fn send(
        &self,
        request: GraphQlRequest<'_>,
    ) -> Result<GraphQlHttpResponse, GraphQlTransportError<Self::Error>>;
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

    #[test]
    fn failed_attempt_debug_output_redacts_response_headers() {
        let mut headers = HeaderMap::new();
        headers.insert(
            "authorization",
            "secret-token".parse().expect("header value"),
        );
        let response = ResponseMetadata {
            status: 401,
            headers,
            observed: SystemTime::now(),
        };
        let diagnostic = format!("{response:?}");
        assert!(
            diagnostic.contains("401"),
            "status should remain diagnosable"
        );
        assert!(
            !diagnostic.contains("secret-token") && !diagnostic.contains("authorization"),
            "header names and values must not enter error diagnostics: {diagnostic}"
        );
    }
}
