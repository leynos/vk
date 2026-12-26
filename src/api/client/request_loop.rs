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
use crate::api::retry::{build_retry_builder, should_retry};
use crate::github_rate_limit::RateLimitError;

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
fn rate_limit_delay(error: &VkError) -> RateWait {
    let VkError::RequestContext { source, .. } = error else {
        return RateWait::NotLimited;
    };
    source
        .downcast_ref::<RateLimitError>()
        .map_or(RateWait::NotLimited, |limit| {
            limit
                .retry_after_seconds
                .map_or(RateWait::Unspecified, |seconds| {
                    RateWait::Known(Duration::from_secs(seconds))
                })
        })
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
        let mut rate_wait_used = Duration::ZERO;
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
            let (delay, is_rate_wait) = match rate_limit_delay(&error) {
                RateWait::Known(server_delay) => {
                    let Some(total_wait) = rate_wait_used.checked_add(server_delay) else {
                        return Err(error);
                    };
                    if total_wait > self.retry.request_timeout {
                        return Err(error);
                    }
                    rate_wait_used = total_wait;
                    (server_delay, true)
                }
                RateWait::NotLimited if should_retry(&error) => (backoff_delay, false),
                RateWait::NotLimited | RateWait::Unspecified => return Err(error),
            };
            record_retry();
            warn!(
                operation,
                delay_ms = delay.as_millis(),
                error = %error,
                "retrying GraphQL query"
            );
            let started = Instant::now();
            sleep(delay).await;
            if is_rate_wait {
                rate_wait_used =
                    rate_wait_used.saturating_add(started.elapsed().saturating_sub(delay));
            }
        }
    }
}
