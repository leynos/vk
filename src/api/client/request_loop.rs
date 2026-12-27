//! Select the direct client's transcript observer and retry policy.

use super::GraphQLClient;
use serde::de::DeserializeOwned;
use serde_json::Value;
use vk_graphql::{
    GraphQlError, GraphQlRequest, RetryPolicy, is_read_query, run_payload_with_transport,
};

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
        let request = GraphQlRequest {
            payload,
            operation,
            timeout: self.retry.request_timeout,
        };
        let result = if let Some(transcript) = &self.transcript {
            run_payload_with_transport(&self.transport, transcript, request, policy).await
        } else {
            run_payload_with_transport(&self.transport, &vk_graphql::NoopObserver, request, policy)
                .await
        };
        result.map(|(data, _headers)| data)
    }
}

#[cfg(test)]
mod tests;
