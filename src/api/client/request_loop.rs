//! Apply bounded, operation-aware retries around one GraphQL request.

use backon::BackoffBuilder;
use serde::de::DeserializeOwned;
use serde_json::Value;
use std::time::Duration;
use tokio::time::{Instant, sleep};
use tracing::warn;

use super::GraphQLClient;
use super::metrics::record_retry;
use super::operation_kind::is_read_query;
use crate::VkError;
use crate::api::client::ServerRetryAfter;
use crate::api::retry::{build_retry_builder, should_retry};
use crate::github_rate_limit::RateLimitError;

/// Whether the response supplied a wait for a rate limit or HTTP 503.
enum ServerWait {
    /// The failure has no server-directed wait policy.
    NotDirected,
    /// A server-directed delay was supplied.
    Known(Duration),
    /// A rate limit has no usable delay.
    Unspecified,
}

/// Distinguish a bounded server delay from an unqualified rate limit.
fn server_wait(error: &VkError) -> ServerWait {
    let VkError::RequestContext { source, .. } = error else {
        return ServerWait::NotDirected;
    };
    if let Some(refusal) = source.downcast_ref::<ServerRetryAfter>() {
        return ServerWait::Known(refusal.retry_after);
    }
    source
        .downcast_ref::<RateLimitError>()
        .map_or(ServerWait::NotDirected, |limit| {
            limit
                .retry_after_seconds
                .map_or(ServerWait::Unspecified, |seconds| {
                    ServerWait::Known(Duration::from_secs(seconds))
                })
        })
}

/// Choose one retry delay without performing a request or sleeping.
///
/// For example, a two-second server hint within a thirty-second budget
/// consumes two seconds of the rate-wait allowance.
fn next_delay(
    error: &VkError,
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

/// Charge scheduling overshoot against the same allowance as the requested wait.
/// For example, a two-second wait waking after three consumes one extra second.
async fn wait_for_retry(delay: Duration, is_server_wait: bool, used: &mut Duration) {
    let started = Instant::now();
    sleep(delay).await;
    if is_server_wait {
        *used = used.saturating_add(started.elapsed().saturating_sub(delay));
    }
}

impl GraphQLClient {
    /// Send a typed operation and retry only failures safe for a read.
    ///
    /// A mutation or unknown operation is sent once. Explicit rate limits use
    /// GitHub's delay only while the accumulated wait fits `request_timeout`;
    /// an absent or excessive hint is returned for user guidance.
    ///
    /// # Errors
    ///
    /// Returns a [`VkError`] if the request, response or retry budget fails.
    pub(super) async fn run_payload<T>(
        &self,
        payload: &Value,
        operation: &str,
    ) -> Result<T, VkError>
    where
        T: DeserializeOwned,
    {
        let is_read = is_read_query(payload, operation);
        let mut backoff = build_retry_builder(self.retry).build();
        let mut server_wait_used = Duration::ZERO;
        loop {
            let attempt = self
                .execute_single_request(payload, operation)
                .await
                .and_then(|response| Self::process_graphql_response::<T>(&response, operation));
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
                self.retry.request_timeout,
            ) else {
                return Err(error);
            };
            record_retry();
            warn!(
                operation,
                delay_ms = delay.as_millis(),
                error = %error,
                "retrying GraphQL query"
            );
            wait_for_retry(delay, is_server_wait, &mut server_wait_used).await;
        }
    }
}

#[cfg(test)]
mod tests;
