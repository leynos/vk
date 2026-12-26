//! Apply explicit retry policy around a single-attempt GraphQL transport.

use backon::BackoffBuilder;
use http::HeaderMap;
use serde::de::DeserializeOwned;
use serde_json::Value;
use std::time::{Duration, SystemTime};
use tokio::time::{Instant, sleep};
use tracing::warn;

use super::GraphQLClient;
use super::decoder::decode_response;
use super::http::{HttpResponse, classify_response};
use super::metrics::record_retry;
use super::operation_kind::is_read_query;
use super::port::{GraphQlRequest, GraphQlTransport};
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
    async fn observe(&self, payload: &Value, operation: &str, response: &HttpResponse);
}

/// The quota-aware watch path does not own direct-client transcripts.
pub(crate) struct NoopObserver;

impl ResponseObserver for NoopObserver {
    async fn observe(&self, _payload: &Value, _operation: &str, _response: &HttpResponse) {}
}

impl ResponseObserver for GraphQLClient {
    async fn observe(&self, payload: &Value, operation: &str, response: &HttpResponse) {
        self.log_transcript(payload, operation, response).await;
    }
}

/// Whether GitHub supplied a usable delay for an explicit rate limit.
enum RateWait {
    /// The failure is not a rate limit.
    NotLimited,
    /// A server-directed delay was supplied.
    Known(Duration),
    /// The limit has no usable delay.
    Unspecified,
}

/// Distinguish a bounded server delay from an unqualified rate limit.
fn rate_limit_delay(error: &GraphQlError) -> RateWait {
    let GraphQlError::RateLimit {
        retry_after_seconds,
        ..
    } = error
    else {
        return RateWait::NotLimited;
    };
    retry_after_seconds.map_or(RateWait::Unspecified, |seconds| {
        RateWait::Known(Duration::from_secs(seconds))
    })
}

/// Distinguish an adapter refusal from a completed response's protocol error.
#[derive(Debug)]
pub(crate) enum SingleAttemptError<E> {
    /// The caller-owned adapter failed or refused admission before a response.
    Transport(E),
    /// HTTP classification or GraphQL decoding rejected a completed response.
    Protocol(GraphQlError),
}

impl From<SingleAttemptError<Self>> for GraphQlError {
    fn from(error: SingleAttemptError<Self>) -> Self {
        match error {
            SingleAttemptError::Transport(error) | SingleAttemptError::Protocol(error) => error,
        }
    }
}

/// Send one attempt and preserve headers for quota-aware callers.
async fn send_one<T, O>(
    transport: &T,
    observer: &O,
    payload: &Value,
    operation: &str,
    timeout: Duration,
) -> Result<HttpResponse, SingleAttemptError<T::Error>>
where
    T: GraphQlTransport,
    O: ResponseObserver,
{
    let response = transport
        .send(GraphQlRequest {
            payload,
            operation,
            timeout,
        })
        .await
        .map_err(SingleAttemptError::Transport)?;
    let response = HttpResponse::from(&response);
    observer.observe(payload, operation, &response).await;
    classify_response(&response, SystemTime::now()).map_err(SingleAttemptError::Protocol)?;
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
    payload: &Value,
    operation: &str,
    timeout: Duration,
) -> Result<(D, HeaderMap), SingleAttemptError<T::Error>>
where
    T: GraphQlTransport,
    O: ResponseObserver,
    D: DeserializeOwned,
{
    let response = send_one(transport, observer, payload, operation, timeout).await?;
    decode_response(&response, operation)
        .map(|data| (data, response.headers))
        .map_err(SingleAttemptError::Protocol)
}

/// Send and decode under an explicit retry policy.
pub(crate) async fn run_payload_with_transport<T, O, D>(
    transport: &T,
    observer: &O,
    payload: &Value,
    operation: &str,
    policy: RetryPolicy,
) -> Result<(D, HeaderMap), GraphQlError>
where
    T: GraphQlTransport<Error = GraphQlError>,
    O: ResponseObserver,
    D: DeserializeOwned,
{
    let RetryPolicy::ReadQueries(config) = policy else {
        return run_payload_once(
            transport,
            observer,
            payload,
            operation,
            policy.request_timeout(),
        )
        .await
        .map_err(GraphQlError::from);
    };
    let is_read = is_read_query(payload, operation);
    let mut backoff = build_retry_builder(config).build();
    let mut rate_wait_used = Duration::ZERO;
    loop {
        let attempt = run_payload_once(
            transport,
            observer,
            payload,
            operation,
            config.request_timeout,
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
        let (delay, is_rate_wait) = match rate_limit_delay(&error) {
            RateWait::Known(server_delay) => {
                let Some(total_wait) = rate_wait_used.checked_add(server_delay) else {
                    return Err(error);
                };
                if total_wait > config.request_timeout {
                    return Err(error);
                }
                rate_wait_used = total_wait;
                (server_delay, true)
            }
            RateWait::NotLimited if should_retry(&error) => (backoff_delay, false),
            RateWait::NotLimited | RateWait::Unspecified => return Err(error),
        };
        record_retry();
        warn!(operation, delay_ms = delay.as_millis(), error = %error, "retrying GraphQL query");
        let started = Instant::now();
        sleep(delay).await;
        if is_rate_wait {
            rate_wait_used = rate_wait_used.saturating_add(started.elapsed().saturating_sub(delay));
        }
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
        let result = if self.transcript.is_some() {
            run_payload_with_transport(&self.transport, self, payload, operation, policy).await
        } else {
            run_payload_with_transport(&self.transport, &NoopObserver, payload, operation, policy)
                .await
        };
        result.map(|(data, _headers)| data)
    }
}

#[cfg(test)]
#[path = "request_loop_tests.rs"]
mod tests;
