//! Direct hyper transport for GraphQL requests.
//!
//! Replaces the former reqwest client with a pooled `hyper_util` legacy client
//! layered over a `hyper_rustls` HTTPS connector. This reassembles what reqwest
//! provided for free — connection pooling, rustls TLS, a total-request timeout,
//! and body collection. It implements the one-attempt [`GraphQlTransport`]
//! port; response classification, transcripts, and retry policy live outside
//! this adapter.
//!
//! Deliberate behavioural differences from the reqwest client it replaces:
//!
//! - System proxies are not honoured. reqwest read `HTTP(S)_PROXY` from the
//!   environment by default; a bare hyper client does not, and this transport
//!   intentionally does not restore that. GraphQL traffic to GitHub (or a
//!   loopback test server) does not traverse a proxy in any supported
//!   deployment, so this is an accepted, untested blind spot.
//! - Redirects are not followed. reqwest followed up to ten redirects by
//!   default; the GraphQL POST target never issues one in practice, so a 3xx
//!   would surface as a non-2xx error exactly like any other unexpected status.

use std::time::{Duration, Instant};

use crate::bounded_http::{self, Pool, RetryCancelled};
use http::header::CONTENT_TYPE;
use http::{HeaderMap, HeaderValue, Method, Request, Uri};
use http_body_util::Full;
use hyper::{
    Response,
    body::{Bytes, Incoming},
};
use serde_json::Value;
use thiserror::Error;
use tracing::instrument;

use super::helpers::payload_snippet;
use super::metrics::{GraphQLAttemptOutcome, record_transport_attempt};
use super::port::{GraphQlHttpResponse, GraphQlRequest, GraphQlTransport};
use super::types::Endpoint;
use crate::api::GraphQlError;
use crate::boxed::BoxedStr;

/// Failure category retained behind the command's request context.
#[derive(Debug, Error)]
pub(crate) enum TransportFailure {
    /// The endpoint or request body could not be constructed.
    #[error("request construction failed: {0}")]
    Build(#[source] Box<dyn std::error::Error + Send + Sync>),
    /// The connection failed before a complete response was available.
    #[error("request transport failed: {0}")]
    Send(#[source] Box<dyn std::error::Error + Send + Sync>),
    /// The request or body deadline elapsed.
    #[error("request timed out after {0:?}")]
    Timeout(Duration),
    /// A completed response body was too large or could not be read.
    #[error(transparent)]
    Body(#[from] bounded_http::BodyError),
}

/// Owns the pooled hyper client used for GraphQL requests.
pub(super) struct Transport {
    /// Pooled client shared by every GraphQL request.
    client: Pool,
    /// Headers applied to the request.
    headers: HeaderMap,
    /// Validated endpoint for this direct client.
    endpoint: Endpoint,
}

/// Builds the established GraphQL request-error context for one attempt.
///
/// Each transport attempt owns only low-level context for request
/// construction, transport, and body errors.
struct RequestErrorContext {
    /// Redacted operation and payload details shared by all attempt errors.
    base: String,
}

impl RequestErrorContext {
    /// Derive the stable, redacted error details from a GraphQL request payload.
    fn from_request(request: &GraphQlRequest<'_>) -> Self {
        let snip = payload_snippet(request.payload);
        let operation = request.operation;
        Self {
            base: format!("operation {operation}; {snip}"),
        }
    }

    /// Add a known HTTP status to the stable error context.
    fn with_status(&self, status: Option<u16>) -> Box<str> {
        BoxedStr::boxed(status.map_or_else(
            || self.base.clone(),
            |status| format!("{}; status {status}", self.base),
        ))
    }
}

impl Transport {
    /// Build a transport with a pooled client over an HTTPS/HTTP connector.
    ///
    /// The connector serves both `https://` (production) and `http://` (the
    /// loopback stub servers used by the test suite) URLs. Its root store is
    /// Mozilla's webpki roots with the ring crypto provider, matching reqwest's
    /// former `rustls-tls` feature.
    ///
    pub(super) fn new(endpoint: Endpoint, headers: HeaderMap) -> Self {
        let client = bounded_http::client(None, RetryCancelled::Disabled);
        Self {
            client,
            headers,
            endpoint,
        }
    }
}

impl GraphQlTransport for Transport {
    type Error = GraphQlError;

    /// Send the supplied `request` as a JSON POST and return its status and body.
    ///
    /// The `timeout` bounds the entire exchange (connection, send, and body
    /// collection), mirroring reqwest's `.timeout()` scope. A timeout maps to a
    /// [`GraphQlError::Timeout`], which the retry classifier treats as
    /// transient, exactly as a reqwest timeout was treated. Transport and
    /// body-collection failures reproduce the same context strings the reqwest
    /// client built.
    ///
    /// # Errors
    ///
    /// Returns a [`GraphQlError`] if the endpoint URL is invalid, the
    /// request cannot be built or sent, the request times out, or the response
    /// body cannot be collected within its size limit.
    #[instrument(
        name = "vk.graphql_transport_attempt",
        skip_all,
        fields(
            operation = %request.operation,
            outcome = tracing::field::Empty,
            status_class = tracing::field::Empty,
            failure_category = tracing::field::Empty,
        )
    )]
    async fn send(&self, request: GraphQlRequest<'_>) -> Result<GraphQlHttpResponse, GraphQlError> {
        let context = RequestErrorContext::from_request(&request);
        let started_at = Instant::now();
        let timeout = request.timeout;
        let request =
            build_request(&self.endpoint, &self.headers, request.payload).map_err(|source| {
                record_transport_attempt(started_at, GraphQLAttemptOutcome::TransportFailure);
                GraphQlError::RequestBuild {
                    context: context.with_status(None),
                    source,
                }
            })?;

        let response = tokio::time::timeout(timeout, self.client.request(request))
            .await
            .map_err(|_| {
                record_transport_attempt(
                    started_at,
                    GraphQLAttemptOutcome::Timeout { status: None },
                );
                request_timeout_error(context.with_status(None), timeout)
            })?
            .map_err(|source| {
                record_transport_attempt(started_at, GraphQLAttemptOutcome::TransportFailure);
                GraphQlError::Transport {
                    context: context.with_status(None),
                    source: Box::new(source),
                }
            })?;
        collect_response_body(response, &context, timeout, started_at).await
    }
}

/// Collect a limited response body while retaining its known status in errors.
async fn collect_response_body(
    response: Response<Incoming>,
    context: &RequestErrorContext,
    timeout: Duration,
    started_at: Instant,
) -> Result<GraphQlHttpResponse, GraphQlError> {
    let status = response.status().as_u16();
    let headers = response.headers().clone();
    let remaining = timeout.saturating_sub(started_at.elapsed());
    let collected = tokio::time::timeout(remaining, bounded_http::collect_bounded(response))
        .await
        .map_err(|_| {
            record_transport_attempt(
                started_at,
                GraphQLAttemptOutcome::Timeout {
                    status: Some(status),
                },
            );
            request_timeout_error(context.with_status(Some(status)), timeout)
        })?
        .map_err(|source| {
            let outcome = if matches!(source, bounded_http::BodyError::TooLarge) {
                GraphQLAttemptOutcome::BodyLimitFailure { status }
            } else {
                GraphQLAttemptOutcome::BodyReadFailure { status }
            };
            record_transport_attempt(started_at, outcome);
            match source {
                bounded_http::BodyError::TooLarge => GraphQlError::BodyLimit {
                    context: context.with_status(Some(status)),
                },
                bounded_http::BodyError::Read(source) => GraphQlError::BodyRead {
                    context: context.with_status(Some(status)),
                    source,
                },
            }
        })?;
    let response = GraphQlHttpResponse::from_parts(status, headers, collected.into_body())
        .map_err(|_| {
            record_transport_attempt(
                started_at,
                GraphQLAttemptOutcome::BodyLimitFailure { status },
            );
            GraphQlError::BodyLimit {
                context: context.with_status(Some(status)),
            }
        })?;
    record_transport_attempt(started_at, GraphQLAttemptOutcome::Response { status });
    Ok(response)
}

/// Convert an elapsed request deadline into the established error shape.
fn request_timeout_error(context: Box<str>, timeout: Duration) -> GraphQlError {
    GraphQlError::Timeout {
        context,
        duration: timeout,
    }
}

/// Boxed error alias for the low-level request-construction failures.
type BoxError = Box<dyn std::error::Error + Send + Sync>;

/// Build the POST request, serialising `payload` as a JSON body and applying
/// `headers` plus a `Content-Type: application/json` header.
///
/// Failures (an unparsable endpoint URL or payload serialisation) are returned
/// as boxed errors for the caller to wrap with the appropriate context.
fn build_request(
    endpoint: &Endpoint,
    headers: &HeaderMap,
    payload: &Value,
) -> Result<Request<Full<Bytes>>, BoxError> {
    let uri: Uri = endpoint.as_str().parse()?;
    let body = Bytes::from(serde_json::to_vec(payload)?);
    let mut request = Request::new(Full::new(body));
    *request.method_mut() = Method::POST;
    *request.uri_mut() = uri;
    let map = request.headers_mut();
    *map = headers.clone();
    map.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    Ok(request)
}

#[cfg(test)]
#[path = "transport_tests.rs"]
pub(in crate::api::client) mod tests;

#[cfg(test)]
#[path = "transport_contract_tests.rs"]
mod contract_tests;
