//! Direct hyper transport for GraphQL requests.
//!
//! Uses a pooled Hyper/rustls connector and one total request deadline. It
//! implements the one-attempt [`GraphQlTransport`] port and classifies prompt
//! status failures and incomplete bodies. Completed-response classification,
//! transcript recording and retry policy belong to the caller.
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

use std::time::{Duration, SystemTime};
use tokio::time::Instant;

use crate::bounded_http::{self, Pool, RetryCancelled};
use http::HeaderMap;
use http::header::CONTENT_LENGTH;
use hyper::{Response, body::Incoming};
use thiserror::Error;
use tracing::instrument;

use super::helpers::payload_snippet;
use super::port::{
    AttemptOutcome, AttemptRecorder, GraphQlHttpResponse, GraphQlRequest, GraphQlTransport,
    GraphQlTransportError, ResponseMetadata,
};
use super::transport_request::{build_request, request_timeout_error};
use super::types::Endpoint;
use crate::api::GraphQlError;
use crate::boxed::BoxedStr;

/// Bound collection of client-error details within the request deadline.
const CLIENT_ERROR_BODY_TIMEOUT: Duration = Duration::from_millis(250);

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
    /// Clock used to interpret absolute GitHub reset times.
    pub(super) wall_time: fn() -> SystemTime,
    /// Headers applied to the request.
    headers: HeaderMap,
    /// Validated endpoint for this direct client.
    endpoint: Endpoint,
    /// Caller-selected recorder for bounded attempt observations.
    recorder: Box<dyn AttemptRecorder>,
}

/// Builds the established GraphQL request-error context for one attempt.
///
/// Each transport attempt owns only low-level context for request
/// construction, transport, and body errors.
struct RequestErrorContext {
    /// Redacted operation and payload details shared by all attempt errors.
    base: String,
    /// Start of the one-attempt deadline and recording interval.
    started_at: Instant,
    /// Total request and body-collection budget.
    timeout: Duration,
}

impl RequestErrorContext {
    /// Derive the stable, redacted error details from a GraphQL request payload.
    fn from_request(request: &GraphQlRequest<'_>) -> Self {
        let snip = payload_snippet(request.payload);
        let operation = request.operation;
        Self {
            base: format!("operation {operation}; {snip}"),
            started_at: Instant::now(),
            timeout: request.timeout,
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

/// Status and server hints captured before consuming a response body.
struct ResponseFailure<'a> {
    /// Redacted request context retained if the body cannot be collected.
    context: &'a RequestErrorContext,
    /// Status received before body collection started.
    status: http::StatusCode,
    /// Clock instant used to interpret rate-limit reset headers.
    observed: SystemTime,
    /// Headers retained for classification after a body failure.
    headers: http::HeaderMap,
    /// Adapter clock read after any failed body collection.
    wall_time: fn() -> SystemTime,
}

impl<'a> ResponseFailure<'a> {
    /// Capture facts needed if collection later stalls or fails.
    fn from_response(
        response: &Response<Incoming>,
        context: &'a RequestErrorContext,
        observed: SystemTime,
        wall_time: fn() -> SystemTime,
    ) -> Self {
        let status = response.status();
        let headers = response.headers().clone();
        Self {
            context,
            status,
            observed,
            headers,
            wall_time,
        }
    }

    /// Keep permanent status, size-limit, and server wait evidence on body failure.
    fn classify(self, error: GraphQlError) -> GraphQlError {
        let decision_at = (self.wall_time)();
        if matches!(error, GraphQlError::BodyLimit { .. }) {
            return error;
        }
        if let Some(limit) =
            crate::github_rate_limit::classify(self.status, &self.headers, &[], decision_at)
        {
            return GraphQlError::RateLimit {
                context: self.context.with_status(Some(self.status.as_u16())),
                errors: Vec::new(),
                has_data: false,
                status: self.status.as_u16(),
                kind: limit.kind.as_str(),
                retry_after_seconds: limit.retry_after_seconds(decision_at),
            };
        }
        if self.status.is_server_error()
            && let Some(retry_after) =
                crate::github_rate_limit::retry_after(&self.headers, decision_at)
        {
            return GraphQlError::ServerRetryAfter {
                context: self.context.with_status(Some(self.status.as_u16())),
                status: self.status.as_u16(),
                retry_after,
                details: None,
            };
        }
        if self.status.is_client_error() {
            let cause = match self.status.as_u16() {
                401 => "authentication failed; check the GitHub token",
                403 => "rate-limit classification incomplete",
                _ => "GitHub rejected the request",
            };
            return GraphQlError::HttpStatus {
                status: self.status.as_u16(),
                message: format!("{cause} | response body unavailable: {error}").into(),
                details: None,
            };
        }
        error
    }
}

/// Reject HTTP 401 from headers, without waiting for a stalled body.
///
/// An advertised oversized body can be diagnosed without reading it. A
/// chunked body's eventual size is unknowable without delaying the permanent
/// authentication failure, so authentication takes precedence in that case.
fn immediate_status_failure(response: &Response<Incoming>) -> Option<(GraphQlError, bool)> {
    let status = response.status();
    let is_advertised_oversized = response
        .headers()
        .get(CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<u64>().ok())
        .is_some_and(|size| size > bounded_http::MAX_RESPONSE_BODY_BYTES as u64);
    let diagnostic = match status {
        http::StatusCode::UNAUTHORIZED => "authentication failed; check the GitHub token",
        http::StatusCode::FORBIDDEN | http::StatusCode::TOO_MANY_REQUESTS => return None,
        code if code.is_client_error() && is_advertised_oversized => "GitHub rejected the request",
        _ => return None,
    };
    let mut message = diagnostic.to_owned();
    if is_advertised_oversized {
        message.push_str(" | ");
        message.push_str(&bounded_http::BodyError::TooLarge.to_string());
    }
    Some((
        GraphQlError::HttpStatus {
            status: status.as_u16(),
            message: message.into(),
            details: None,
        },
        is_advertised_oversized,
    ))
}

impl Transport {
    /// Build a transport with a pooled client over an HTTPS/HTTP connector.
    ///
    /// The connector permits HTTPS and HTTP for loopback tests.
    pub(super) fn new(
        endpoint: Endpoint,
        headers: HeaderMap,
        recorder: Box<dyn AttemptRecorder>,
    ) -> Self {
        let client = bounded_http::client(None, RetryCancelled::Disabled);
        Self {
            client,
            headers,
            endpoint,
            wall_time: SystemTime::now,
            recorder,
        }
    }
}

impl GraphQlTransport for Transport {
    type Error = GraphQlError;

    /// Send the supplied `request` as a JSON POST and return its status and body.
    ///
    /// The deadline covers connection, send, and bounded body collection.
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
    async fn send(
        &self,
        request: GraphQlRequest<'_>,
    ) -> Result<GraphQlHttpResponse, GraphQlTransportError<GraphQlError>> {
        let context = RequestErrorContext::from_request(&request);
        let started_at = context.started_at;
        let timeout = context.timeout;
        let request =
            build_request(&self.endpoint, &self.headers, request.payload).map_err(|source| {
                self.recorder
                    .record(started_at, AttemptOutcome::TransportFailure);
                GraphQlTransportError::new(GraphQlError::RequestBuild {
                    context: context.with_status(None),
                    source,
                })
            })?;

        let response = tokio::time::timeout(timeout, self.client.request(request))
            .await
            .map_err(|_| {
                self.recorder
                    .record(started_at, AttemptOutcome::Timeout { status: None });
                GraphQlTransportError::new(request_timeout_error(
                    context.with_status(None),
                    timeout,
                ))
            })?
            .map_err(|source| {
                self.recorder
                    .record(started_at, AttemptOutcome::TransportFailure);
                GraphQlTransportError::new(GraphQlError::Transport {
                    context: context.with_status(None),
                    source: Box::new(source),
                })
            })?;
        let metadata = ResponseMetadata {
            status: response.status().as_u16(),
            headers: response.headers().clone(),
            observed: (self.wall_time)(),
        };
        if let Some((error, is_oversized)) = immediate_status_failure(&response) {
            let status = response.status().as_u16();
            let outcome = if is_oversized {
                AttemptOutcome::BodyLimitFailure { status }
            } else {
                AttemptOutcome::Response { status }
            };
            self.recorder.record(started_at, outcome);
            return Err(GraphQlTransportError::with_response(error, metadata));
        }
        let failure =
            ResponseFailure::from_response(&response, &context, metadata.observed, self.wall_time);
        self.collect_response_body(response, &failure)
            .await
            .map_err(|error| {
                GraphQlTransportError::with_response(failure.classify(error), metadata)
            })
    }
}

impl Transport {
    /// Collect a limited response body while retaining its known status in errors.
    async fn collect_response_body(
        &self,
        response: Response<Incoming>,
        failure: &ResponseFailure<'_>,
    ) -> Result<GraphQlHttpResponse, GraphQlError> {
        let context = failure.context;
        let started_at = context.started_at;
        let timeout = context.timeout;
        let status = response.status().as_u16();
        let headers = response.headers().clone();
        let remaining = timeout.saturating_sub(started_at.elapsed());
        let is_bounded_client_error = (400..500).contains(&status) && status != 429;
        let remaining = if is_bounded_client_error {
            remaining.min(CLIENT_ERROR_BODY_TIMEOUT)
        } else {
            remaining
        };
        let reported_timeout = if is_bounded_client_error {
            remaining
        } else {
            timeout
        };
        let collected = tokio::time::timeout(remaining, bounded_http::collect_bounded(response))
            .await
            .map_err(|_| {
                self.recorder.record(
                    started_at,
                    AttemptOutcome::Timeout {
                        status: Some(status),
                    },
                );
                request_timeout_error(context.with_status(Some(status)), reported_timeout)
            })?
            .map_err(|source| {
                let outcome = if matches!(source, bounded_http::BodyError::TooLarge) {
                    AttemptOutcome::BodyLimitFailure { status }
                } else {
                    AttemptOutcome::BodyReadFailure { status }
                };
                self.recorder.record(started_at, outcome);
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
        let response = GraphQlHttpResponse::from_parts_at(
            status,
            headers,
            collected.into_body(),
            failure.observed,
        )
        .map_err(|_| {
            self.recorder
                .record(started_at, AttemptOutcome::BodyLimitFailure { status });
            GraphQlError::BodyLimit {
                context: context.with_status(Some(status)),
            }
        })?;
        let response = response.with_decision_clock(self.wall_time);
        self.recorder
            .record(started_at, AttemptOutcome::Response { status });
        Ok(response)
    }
}

#[cfg(test)]
#[path = "transport_tests.rs"]
pub(in crate::api::client) mod tests;

#[cfg(test)]
#[path = "transport_contract_tests.rs"]
mod contract_tests;
