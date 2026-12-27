//! Direct hyper transport for GraphQL requests.
//!
//! The pooled hyper client owns TLS, request deadlines and bounded body
//! collection. [`super::GraphQLClient`] owns retries and transcripts.
//! The following behaviours differ from the former reqwest transport.
//!
//! - System proxies are not honoured. The former reqwest transport used
//!   `HTTP(S)_PROXY`; this is an accepted, untested deployment blind spot.
//! - Redirects are not followed; a GraphQL POST receiving 3xx surfaces as an unexpected status.

use std::time::{Duration, SystemTime};
use tokio::time::Instant;

use crate::bounded_http::{self, Pool, RetryCancelled};
use http::HeaderMap;
use http::header::CONTENT_LENGTH;
use hyper::{Response, body::Incoming};
use serde_json::Value;
use thiserror::Error;
use tracing::instrument;

use super::helpers::{operation_name, payload_snippet, snippet};
use super::http::HttpResponse;
use super::http::build_request;
use super::metrics::{GraphQLAttemptOutcome, record_transport_attempt};
use super::types::Endpoint;
use crate::api::GraphQlError;
use crate::boxed::BoxedStr;

/// Bound error-body detail collection without delaying permanent 4xx failures.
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
    /// Read wall time only at the HTTP boundary to interpret absolute reset times.
    pub(super) wall_time: fn() -> SystemTime,
}

/// Inputs for one JSON POST through the GraphQL transport.
///
/// Grouping the request data keeps the transport boundary cohesive as the
/// caller preserves the existing GraphQL request contract.
pub(super) struct PostJsonRequest<'a> {
    /// GraphQL endpoint to receive the request.
    pub(super) endpoint: &'a Endpoint,
    /// Headers applied to the request.
    pub(super) headers: &'a HeaderMap,
    /// JSON payload serialized into the request body.
    pub(super) payload: &'a Value,
    /// Stable operation name included in the request envelope.
    pub(super) operation: &'a str,
    /// Deadline covering request submission and body collection.
    pub(super) timeout: Duration,
}

/// Builds the established GraphQL request-error context for one attempt.
///
/// This remains private to the transport: [`super::GraphQLClient`] owns
/// response classification and transcripts, while each transport attempt owns
/// only low-level context for request construction, transport, and body errors.
struct RequestErrorContext {
    /// Redacted operation and payload details shared by all attempt errors.
    base: String,
}

impl RequestErrorContext {
    /// Derive the stable, redacted error details from a GraphQL request payload.
    fn from_payload(payload: &Value) -> Self {
        let snip = payload_snippet(payload);
        let query = payload.get("query").and_then(Value::as_str).unwrap_or("");
        let operation = operation_name(query).map_or_else(|| snippet(query, 64), str::to_string);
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

/// Status and server hints captured before consuming a response body.
struct ResponseFailure<'a> {
    /// Redacted request context retained if the body cannot be collected.
    context: &'a RequestErrorContext,
    /// Status received before body collection started.
    status: http::StatusCode,
    /// Clock instant used to interpret rate-limit reset headers.
    observed: SystemTime,
    /// Explicit GitHub rate limit observed in the status and headers.
    limit: Option<crate::github_rate_limit::RateLimit>,
    /// HTTP 5xx wait instruction, independent of rate-limit classification.
    server_retry_after: Option<Duration>,
}

impl<'a> ResponseFailure<'a> {
    /// Capture facts needed if collection later stalls or fails.
    fn from_response(
        response: &Response<Incoming>,
        context: &'a RequestErrorContext,
        observed: SystemTime,
    ) -> Self {
        let status = response.status();
        let limit = crate::github_rate_limit::classify(status, response.headers(), &[], observed);
        let server_retry_after = status
            .is_server_error()
            .then(|| crate::github_rate_limit::retry_after(response.headers(), observed))
            .flatten();
        Self {
            context,
            status,
            observed,
            limit,
            server_retry_after,
        }
    }

    /// Keep permanent status, size-limit, and server wait evidence on body failure.
    fn classify(self, error: GraphQlError) -> GraphQlError {
        if matches!(error, GraphQlError::BodyLimit { .. }) {
            return error;
        }
        if let Some(limit) = self.limit {
            return GraphQlError::RateLimit {
                errors: Vec::new(),
                has_data: false,
                context: self.context.with_status(Some(self.status.as_u16())),
                status: self.status.as_u16(),
                kind: limit.kind.as_str(),
                retry_after_seconds: limit.retry_after_seconds(self.observed),
            };
        }
        if let Some(retry_after) = self.server_retry_after {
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

/// Reject permanent statuses from headers without waiting for a stalled body.
/// Preserve an advertised size violation; a chunked body's size is unknown.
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
    /// The connector serves both `https://` (production) and `http://` (the
    /// loopback stub servers used by the test suite) URLs. Its root store is
    /// Mozilla's webpki roots with the ring crypto provider, matching reqwest's
    /// former `rustls-tls` feature.
    ///
    /// # Errors
    ///
    /// Returns a [`GraphQlError`] to preserve a fallible construction contract for a
    /// future extraction into a shared crate, where TLS provider selection may
    /// become fallible; the current webpki/ring setup cannot fail.
    #[expect(
        clippy::unnecessary_wraps,
        reason = "the current TLS provider is infallible"
    )]
    pub(super) fn new(wall_time: fn() -> SystemTime) -> Result<Self, GraphQlError> {
        let client = bounded_http::client(None, RetryCancelled::Disabled);
        Ok(Self { client, wall_time })
    }

    /// Send the supplied `request` as a JSON POST and return its status and body.
    ///
    /// The timeout covers connection, send, and bounded body collection.
    /// A timeout becomes [`GraphQlError::Timeout`] for retry classification.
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
    pub(super) async fn post_json(
        &self,
        request: PostJsonRequest<'_>,
    ) -> Result<HttpResponse, GraphQlError> {
        let PostJsonRequest {
            endpoint,
            headers,
            payload,
            operation: _,
            timeout,
        } = request;
        let context = RequestErrorContext::from_payload(payload);
        let started_at = Instant::now();
        let request = build_request(endpoint, headers, payload).map_err(|source| {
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
        if let Some((error, is_oversized)) = immediate_status_failure(&response) {
            let status = response.status().as_u16();
            let outcome = if is_oversized {
                GraphQLAttemptOutcome::BodyLimitFailure { status }
            } else {
                GraphQLAttemptOutcome::Response { status }
            };
            record_transport_attempt(started_at, outcome);
            return Err(error);
        }
        let failure = ResponseFailure::from_response(&response, &context, (self.wall_time)());
        collect_response_body(response, &context, timeout, started_at)
            .await
            .map_err(|error| failure.classify(error))
    }
}

/// Collect a limited response body while retaining its known status in errors.
async fn collect_response_body(
    response: Response<Incoming>,
    context: &RequestErrorContext,
    timeout: Duration,
    started_at: Instant,
) -> Result<HttpResponse, GraphQlError> {
    let status = response.status().as_u16();
    let headers = response.headers().clone();
    let remaining = timeout.saturating_sub(started_at.elapsed());
    // A bounded window retains completed 4xx details. The 403 window may also
    // reveal a body-only limit; header hints survive an incomplete body.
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
            record_transport_attempt(
                started_at,
                GraphQLAttemptOutcome::Timeout {
                    status: Some(status),
                },
            );
            request_timeout_error(context.with_status(Some(status)), reported_timeout)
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
    // Lossily decode, matching reqwest's UTF-8 text handling; decoding never
    // fails, so only a collection error can surface above.
    let body = String::from_utf8_lossy(collected.body()).into_owned();
    record_transport_attempt(started_at, GraphQLAttemptOutcome::Response { status });
    Ok(HttpResponse {
        status,
        headers,
        body,
    })
}

/// Convert an elapsed request deadline into the established error shape.
fn request_timeout_error(context: Box<str>, timeout: Duration) -> GraphQlError {
    GraphQlError::Timeout {
        context,
        duration: timeout,
    }
}

#[cfg(test)]
#[path = "transport_tests.rs"]
pub(in crate::api::client) mod tests;

#[cfg(test)]
#[path = "transport_contract_tests.rs"]
mod contract_tests;
