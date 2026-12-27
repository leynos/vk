//! Apply explicit retry policy around a single-attempt GraphQL transport.

use backon::BackoffBuilder;
use http::HeaderMap;
use serde::de::DeserializeOwned;
use serde_json::Value;
use std::time::Duration;
use tokio::time::{Instant, sleep};
use tracing::warn;

use super::decoder::decode_response;
use super::http::{HttpResponse, classify_response};
use super::metrics::record_retry;
use super::operation_kind::is_read_query;
use super::port::{
    GraphQlHttpResponse, GraphQlRequest, GraphQlTransport, GraphQlTransportError, ResponseMetadata,
};
use super::{GraphQLClient, PreparedTranscript};
use crate::api::GraphQlError;
use crate::api::retry::{RetryConfig, build_retry_builder, should_retry};

/// Retry modes selected at the operation boundary.
#[derive(Clone, Copy)]
pub(crate) enum RetryPolicy {
    /// Send exactly one attempt, including for a query.
    None {
        /// Deadline covering the single exchange and body collection.
        request_timeout: Duration,
    },
    /// Retry only a parsed, named read query under the configured bounds.
    ReadQueries(RetryConfig),
}

impl RetryPolicy {
    /// Return the per-attempt deadline for either mode.
    const fn request_timeout(self) -> Duration {
        match self {
            Self::None { request_timeout } => request_timeout,
            Self::ReadQueries(config) => config.request_timeout,
        }
    }
}

/// Observe a completed response without controlling its retry or decoding.
pub(crate) trait ResponseObserver {
    /// Record a response after transport and before classification.
    async fn observe(&self, payload: &Value, operation: &str, response: &GraphQlHttpResponse);
}

/// The quota-aware watch path does not own direct-client transcripts.
pub(crate) struct NoopObserver;

impl ResponseObserver for NoopObserver {
    async fn observe(&self, _payload: &Value, _operation: &str, _response: &GraphQlHttpResponse) {}
}

impl ResponseObserver for PreparedTranscript {
    async fn observe(&self, payload: &Value, operation: &str, response: &GraphQlHttpResponse) {
        self.log_transcript(payload, operation, &HttpResponse::from(response))
            .await;
    }
}

/// Whether the response supplied a wait for a rate limit or HTTP 5xx.
enum ServerWait {
    /// The failure has no server-directed wait policy.
    NotDirected,
    /// A server-directed delay was supplied.
    Known(Duration),
    /// A rate limit has no usable delay.
    Unspecified,
}

/// Use typed server instructions without treating HTTP 5xx as a rate limit.
fn server_wait(error: &GraphQlError) -> ServerWait {
    match error {
        GraphQlError::ServerRetryAfter { retry_after, .. } => ServerWait::Known(*retry_after),
        GraphQlError::RateLimit {
            retry_after_seconds,
            ..
        } => retry_after_seconds.map_or(ServerWait::Unspecified, |seconds| {
            ServerWait::Known(Duration::from_secs(seconds))
        }),
        _ => ServerWait::NotDirected,
    }
}

/// Choose one retry delay without performing a request or sleeping.
fn next_delay(
    error: &GraphQlError,
    backoff_delay: Duration,
    server_wait_used: &mut Duration,
    wait_budget: Duration,
) -> Option<(Duration, bool)> {
    match server_wait(error) {
        ServerWait::Known(server_delay) => {
            let total_wait = server_wait_used.checked_add(server_delay)?;
            if total_wait > wait_budget {
                return None;
            }
            *server_wait_used = total_wait;
            Some((server_delay, true))
        }
        ServerWait::NotDirected if should_retry(error) => Some((backoff_delay, false)),
        ServerWait::NotDirected | ServerWait::Unspecified => None,
    }
}

/// Charge scheduling overshoot against the server-directed wait allowance.
async fn wait_for_retry(delay: Duration, is_server_wait: bool, used: &mut Duration) {
    let started = Instant::now();
    sleep(delay).await;
    if is_server_wait {
        *used = used.saturating_add(started.elapsed().saturating_sub(delay));
    }
}

/// Distinguish an adapter refusal from a completed response's protocol error.
#[derive(Debug)]
pub(crate) enum SingleAttemptError<E> {
    /// The caller-owned adapter failed or refused admission before a response.
    Transport(GraphQlTransportError<E>),
    /// HTTP classification or GraphQL decoding rejected a completed response.
    Protocol {
        /// Typed response or decoder failure.
        error: GraphQlError,
        /// Original status and headers for quota settlement.
        #[cfg_attr(
            not(test),
            expect(
                dead_code,
                reason = "issue #497 consumes failed-attempt metadata after stacking"
            )
        )]
        response: Box<ResponseMetadata>,
    },
}

impl<E> SingleAttemptError<E> {
    /// Return received response facts even when the attempt failed.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "issue #497 consumes failed-attempt metadata after stacking"
        )
    )]
    pub(crate) fn response(&self) -> Option<&ResponseMetadata> {
        match self {
            Self::Transport(failure) => failure.response.as_deref(),
            Self::Protocol { response, .. } => Some(response),
        }
    }
}

impl From<SingleAttemptError<Self>> for GraphQlError {
    fn from(error: SingleAttemptError<Self>) -> Self {
        match error {
            SingleAttemptError::Transport(failure) => failure.error,
            SingleAttemptError::Protocol { error, .. } => error,
        }
    }
}

/// Send one attempt and preserve headers for quota-aware callers.
async fn send_one<T, O>(
    transport: &T,
    observer: &O,
    request: GraphQlRequest<'_>,
) -> Result<HttpResponse, SingleAttemptError<T::Error>>
where
    T: GraphQlTransport,
    O: ResponseObserver,
{
    let payload = request.payload;
    let operation = request.operation;
    let received = transport
        .send(request)
        .await
        .map_err(SingleAttemptError::Transport)?;
    observer.observe(payload, operation, &received).await;
    let response = HttpResponse::from(&received);
    classify_response(&response, received.decision_time()).map_err(|error| {
        SingleAttemptError::Protocol {
            error,
            response: Box::new(received.metadata()),
        }
    })?;
    Ok(response)
}

/// Send and decode exactly once, retaining the adapter's original error type.
///
/// A quota-aware adapter can return its admission refusal without converting it
/// into a network failure. The decoded success also retains response headers.
///
/// # Errors
///
/// Returns the adapter error as `Transport` or response failure as `Protocol`.
pub(crate) async fn run_payload_once<T, O, D>(
    transport: &T,
    observer: &O,
    request: GraphQlRequest<'_>,
) -> Result<(D, HeaderMap), SingleAttemptError<T::Error>>
where
    T: GraphQlTransport,
    O: ResponseObserver,
    D: DeserializeOwned,
{
    let operation = request.operation;
    let response = send_one(transport, observer, request).await?;
    match decode_response(&response, operation) {
        Ok(data) => Ok((data, response.headers)),
        Err(error) => Err(SingleAttemptError::Protocol {
            error,
            response: Box::new(ResponseMetadata {
                status: response.status,
                headers: response.headers,
                observed: response.observed,
            }),
        }),
    }
}

/// Send and decode under an explicit retry policy.
pub(crate) async fn run_payload_with_transport<T, O, D>(
    transport: &T,
    observer: &O,
    request: GraphQlRequest<'_>,
    policy: RetryPolicy,
) -> Result<(D, HeaderMap), GraphQlError>
where
    T: GraphQlTransport<Error = GraphQlError>,
    O: ResponseObserver,
    D: DeserializeOwned,
{
    match policy {
        RetryPolicy::None { request_timeout } => run_payload_once(
            transport,
            observer,
            GraphQlRequest {
                timeout: request_timeout,
                ..request
            },
        )
        .await
        .map_err(GraphQlError::from),
        RetryPolicy::ReadQueries(config) => {
            retry_read_query(transport, observer, request, config).await
        }
    }
}

/// Retry only a named query, preserving the first unsafe or exhausted error.
async fn retry_read_query<T, O, D>(
    transport: &T,
    observer: &O,
    request: GraphQlRequest<'_>,
    config: RetryConfig,
) -> Result<(D, HeaderMap), GraphQlError>
where
    T: GraphQlTransport<Error = GraphQlError>,
    O: ResponseObserver,
    D: DeserializeOwned,
{
    let GraphQlRequest {
        payload, operation, ..
    } = request;
    let is_read = is_read_query(payload, operation);
    let mut backoff = build_retry_builder(config).build();
    let mut server_wait_used = Duration::ZERO;
    loop {
        let attempt = run_payload_once(
            transport,
            observer,
            GraphQlRequest {
                payload,
                operation,
                timeout: config.request_timeout,
            },
        )
        .await
        .map_err(GraphQlError::from);
        let error = match attempt {
            Ok(value) => return Ok(value),
            Err(error) => error,
        };
        if !is_read {
            return Err(error);
        }
        let Some(backoff_delay) = backoff.next() else {
            return Err(error);
        };
        let Some((delay, is_server_wait)) = next_delay(
            &error,
            backoff_delay,
            &mut server_wait_used,
            config.request_timeout,
        ) else {
            return Err(error);
        };
        record_retry();
        warn!(operation, delay_ms = delay.as_millis(), error = %error, "retrying GraphQL query");
        wait_for_retry(delay, is_server_wait, &mut server_wait_used).await;
    }
}

impl GraphQLClient {
    /// Run a payload with read-query retries and direct-client transcription.
    ///
    /// # Errors
    ///
    /// Returns the typed attempt, response, or decoding failure.
    pub(super) async fn run_payload<D>(
        &self,
        payload: &Value,
        operation: &str,
    ) -> Result<D, GraphQlError>
    where
        D: DeserializeOwned,
    {
        let policy = if is_read_query(payload, operation) {
            RetryPolicy::ReadQueries(self.retry)
        } else {
            RetryPolicy::None {
                request_timeout: self.retry.request_timeout,
            }
        };
        let result = if let Some(transcript) = &self.transcript {
            run_payload_with_transport(
                &self.transport,
                transcript,
                GraphQlRequest {
                    payload,
                    operation,
                    timeout: policy.request_timeout(),
                },
                policy,
            )
            .await
        } else {
            run_payload_with_transport(
                &self.transport,
                &NoopObserver,
                GraphQlRequest {
                    payload,
                    operation,
                    timeout: policy.request_timeout(),
                },
                policy,
            )
            .await
        };
        result.map(|(data, _headers)| data)
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod transport_tests;
