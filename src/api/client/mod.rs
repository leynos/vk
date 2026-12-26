//! GraphQL client implementation and request orchestration.

mod decoder;
mod helpers;
mod http;
mod metrics;

mod operation_kind;
mod pagination;
pub(crate) mod port;
pub(crate) mod request_loop;
mod transcript;
mod transport;
pub(crate) use transport::TransportFailure;
mod types;

// `::http` disambiguates the extern crate from this module's own `http`
// submodule, which would otherwise shadow it.
use ::http::HeaderMap;
use serde::de::DeserializeOwned;
use std::path::Path;
use tracing::warn;

use crate::api::GraphQlError;
use crate::boxed::BoxedStr;

use self::helpers::build_headers;
use self::transcript::{TranscriptWriter, open_transcript};
use self::transport::Transport;
use super::retry::RetryConfig;

pub use self::types::{Endpoint, Token};

#[cfg(test)]
mod builder_tests;
#[cfg(test)]
mod client_response_tests;
#[cfg(test)]
mod retry_policy_tests;
#[cfg(test)]
mod tests;

/// Create a [`GraphQLClient`], falling back to no transcript on failure.
///
/// This attempts to initialize the client with the provided `transcript`.
/// If the transcript cannot be created, it emits a `WARN` event (visible when
/// `RUST_LOG` enables warnings) and retries without one.
///
/// # Examples
///
/// ```no_run
/// # use crate::api::build_graphql_client;
/// # fn demo(token: &str, transcript: Option<&std::path::Path>) -> Result<(), crate::api::GraphQlError> {
/// let client = build_graphql_client(token, transcript, &crate::api::Endpoint::default())?;
/// # let _ = client;
/// # Ok(())
/// # }
/// ```
pub(crate) fn build_graphql_client(
    token: &str,
    transcript: Option<&Path>,
    endpoint: &Endpoint,
) -> Result<GraphQLClient, GraphQlError> {
    match GraphQLClient::with_endpoint(token, endpoint, transcript.map(Path::to_path_buf)) {
        Ok(client) => Ok(client),
        Err(error @ GraphQlError::TranscriptIo(_)) => {
            warn!("failed to create transcript: {error}");
            GraphQLClient::with_endpoint(token, endpoint, None)
        }
        Err(error) => Err(error),
    }
}

/// Client for communicating with the GitHub GraphQL API.
///
/// The client handles authentication headers and optional request
/// transcription for debugging.
pub struct GraphQLClient {
    /// Optional writer for request and response transcripts.
    transcript: Option<TranscriptWriter>,
    /// Retry and timeout settings for requests.
    retry: RetryConfig,
    /// Pooled direct HTTP transport for GraphQL requests.
    transport: Transport,
}

impl GraphQLClient {
    /// Create a client using the standard GitHub endpoint.
    ///
    /// The optional `transcript` path records each request and response
    /// for troubleshooting failed queries.
    ///
    /// # Errors
    ///
    /// Returns a [`GraphQlError`] if the transcript file cannot be opened or the
    /// authorization header cannot be constructed.
    pub fn new(
        token: impl Into<Token>,
        transcript: Option<std::path::PathBuf>,
    ) -> Result<Self, GraphQlError> {
        let token = token.into();
        let endpoint = Endpoint::default();
        Self::with_endpoint_retry(token, endpoint, transcript, RetryConfig::default())
    }

    /// Create a client targeting a custom API endpoint.
    ///
    /// This is primarily used in tests to point the client at a mock
    /// server.
    ///
    /// # Errors
    ///
    /// Returns a [`GraphQlError`] if the transcript file cannot be opened or the
    /// authorization header cannot be constructed.
    pub fn with_endpoint(
        token: impl Into<Token>,
        endpoint: impl AsRef<str>,
        transcript: Option<std::path::PathBuf>,
    ) -> Result<Self, GraphQlError> {
        Self::with_endpoint_retry(token, endpoint, transcript, RetryConfig::default())
    }

    /// Create a client targeting a custom API endpoint with custom retry settings.
    ///
    /// # Errors
    ///
    /// Returns a [`GraphQlError`] if the transcript file cannot be opened or the
    /// authorization header cannot be constructed.
    pub fn with_endpoint_retry(
        token: impl Into<Token>,
        endpoint: impl AsRef<str>,
        transcript: Option<std::path::PathBuf>,
        retry: RetryConfig,
    ) -> Result<Self, GraphQlError> {
        let token = token.into();
        let endpoint = Endpoint::new(endpoint.as_ref())?;
        let headers = build_headers(&token)?;
        let transcript = open_transcript(transcript)?;
        Ok(Self::from_parts(endpoint, headers, transcript, retry))
    }

    /// Assemble a client from validated and prepared inputs without I/O.
    fn from_parts(
        endpoint: Endpoint,
        headers: HeaderMap,
        transcript: Option<TranscriptWriter>,
        retry: RetryConfig,
    ) -> Self {
        Self {
            transport: Transport::new(endpoint, headers),
            transcript,
            retry,
        }
    }

    /// Execute a `graphql_client` codegen'd GraphQL operation using this client.
    ///
    /// The operation's `QueryBody` serializes to the standard
    /// `{"query", "variables", "operationName"}` envelope, and the request is
    /// dispatched through the shared POST, retry, transcript, and
    /// deserialization core ([`run_payload`](Self::run_payload)), so behaviour
    /// (retries, error text, transcript shape) matches the retired string-based
    /// path exactly.
    ///
    /// # Errors
    ///
    /// Returns a [`GraphQlError`] if the variables cannot be serialized, the request
    /// fails, or the response cannot be deserialized.
    ///
    /// # Examples
    /// ```no_run
    /// use graphql_client::GraphQLQuery;
    /// use vk::api::GraphQLClient;
    ///
    /// # async fn run<Q: GraphQLQuery>(
    /// #     client: GraphQLClient,
    /// #     variables: Q::Variables,
    /// # ) -> Result<Q::ResponseData, vk::api::GraphQlError> {
    /// let data = client.run_operation::<Q>(variables).await?;
    /// # Ok(data)
    /// # }
    /// ```
    pub async fn run_operation<Q>(
        &self,
        variables: Q::Variables,
    ) -> Result<Q::ResponseData, GraphQlError>
    where
        Q: graphql_client::GraphQLQuery,
    {
        self.run_operation_as::<Q, Q::ResponseData>(variables).await
    }

    /// Execute a codegen'd operation but deserialize the response into `T`
    /// rather than the generated `ResponseData`.
    ///
    /// This is the escape hatch used where the generated `ResponseData` would
    /// be stricter than the operation's documented behaviour or than the
    /// hand-written domain structs the tests and fixtures rely on (for example
    /// the review-thread listing, whose `isOutdated` field carries a
    /// client-side default, and the reviews listing, whose `state` is a GraphQL
    /// enum that the public `String` field preserves verbatim). The query is
    /// still built from `Q` — so `graphql_client` validates the selection
    /// against the vendored schema at compile time — while the wire body is
    /// decoded into `T` through the same `serde_path_to_error` machinery as
    /// [`run_operation`](Self::run_operation), keeping error text and retry
    /// behaviour identical.
    ///
    /// # Errors
    ///
    /// Returns a [`GraphQlError`] if the variables cannot be serialized, the request
    /// fails, or the response cannot be deserialized into `T`.
    pub(crate) async fn run_operation_as<Q, T>(
        &self,
        variables: Q::Variables,
    ) -> Result<T, GraphQlError>
    where
        Q: graphql_client::GraphQLQuery,
        T: DeserializeOwned,
    {
        let body = Q::build_query(variables);
        let operation = body.operation_name.to_string();
        let payload = serde_json::to_value(&body).map_err(|e| GraphQlError::RequestBuild {
            context: format!("serializing {operation} variables").boxed(),
            source: Box::new(e),
        })?;
        self.run_payload::<T>(&payload, &operation).await
    }
}
