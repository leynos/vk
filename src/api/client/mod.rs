//! GraphQL client implementation and request orchestration.

mod helpers;

mod pagination;
#[cfg(test)]
mod request_loop;
mod transcript;
#[cfg(test)]
mod transport;

use http::HeaderMap;
use serde::de::DeserializeOwned;
use std::path::Path;
use tracing::warn;

use crate::api::GraphQlError;

use self::helpers::build_headers;
pub use self::transcript::PreparedTranscript;

use vk_graphql::{AttemptRecorder, Endpoint, MetricsRecorder, RetryConfig, Token, Transport};

#[cfg(test)]
mod builder_tests;
#[cfg(test)]
mod client_response_tests;
#[cfg(test)]
mod http_error_tests;
#[cfg(test)]
mod retry_body_tests;
#[cfg(test)]
mod retry_count_table_tests;
#[cfg(test)]
mod retry_metadata_tests;
#[cfg(test)]
mod retry_policy_tests;
#[cfg(test)]
mod tests;

/// Create a [`GraphQLClient`], falling back to no transcript on failure.
///
/// The command assembly validates credentials, then opens the optional
/// transcript. A file-creation failure emits a `WARN` event (visible when
/// `RUST_LOG` enables warnings) and assembles a client without transcription.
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
    let endpoint = Endpoint::new(endpoint.as_str())?;
    let headers = build_headers(&Token::new(token))?;
    let transcript = transcript.and_then(|path| match PreparedTranscript::open(path) {
        Ok(writer) => Some(writer),
        Err(error) => {
            warn!("failed to create transcript: {error}");
            None
        }
    });
    Ok(GraphQLClient::from_parts(
        endpoint,
        headers,
        RetryConfig::default(),
        ClientRecording::direct(transcript),
    ))
}

/// Recording sinks prepared by the direct client's composition root.
///
/// Keep these together only while assembling the client; request decoding and
/// retry never create or select recording infrastructure.
pub(crate) struct ClientRecording {
    /// Optional transcript observer for completed responses.
    pub(crate) transcript: Option<PreparedTranscript>,
    /// Recorder for bounded low-level attempt outcomes.
    pub(crate) attempts: Box<dyn AttemptRecorder>,
}

impl ClientRecording {
    /// Select the command's default metric sink and optional prepared transcript.
    fn direct(transcript: Option<PreparedTranscript>) -> Self {
        Self {
            transcript,
            attempts: Box::new(MetricsRecorder),
        }
    }
}

/// Client for communicating with the GitHub GraphQL API.
///
/// The client handles authentication headers and optional request
/// transcription for debugging.
pub struct GraphQLClient {
    /// Optional writer for request and response transcripts.
    transcript: Option<PreparedTranscript>,
    /// Retry and timeout settings for requests.
    retry: RetryConfig,
    /// Pooled direct HTTP transport for GraphQL requests.
    transport: Transport,
}

impl GraphQLClient {
    /// Assemble a test client with an injected clock for absolute HTTP dates.
    #[cfg(test)]
    fn with_wall_time(self, wall_time: fn() -> std::time::SystemTime) -> Self {
        let Self {
            transport,
            transcript,
            retry,
        } = self;
        Self {
            transport: transport.with_wall_time(wall_time),
            transcript,
            retry,
        }
    }

    /// Create a client using the standard GitHub endpoint.
    ///
    /// A prepared transcript records request and response pairs. Opening the
    /// file is a separate, explicit step before constructing the client.
    ///
    /// # Errors
    ///
    /// Returns a [`GraphQlError`] if the authorization header is invalid.
    #[cfg(test)]
    pub fn new(
        token: impl Into<Token>,
        transcript: Option<PreparedTranscript>,
    ) -> Result<Self, GraphQlError> {
        let token = token.into();
        let endpoint = Endpoint::default();
        Self::with_endpoint_retry(token, endpoint, transcript, RetryConfig::default())
    }

    /// Create a client targeting a custom API endpoint with custom retry settings.
    ///
    /// # Errors
    ///
    /// Returns a [`GraphQlError`] if the endpoint or authorization header is invalid.
    #[cfg(test)]
    pub fn with_endpoint_retry(
        token: impl Into<Token>,
        endpoint: impl AsRef<str>,
        transcript: Option<PreparedTranscript>,
        retry: RetryConfig,
    ) -> Result<Self, GraphQlError> {
        let token = token.into();
        let endpoint = Endpoint::new(endpoint.as_ref())?;
        let headers = build_headers(&token)?;
        Ok(Self::from_parts(
            endpoint,
            headers,
            retry,
            ClientRecording::direct(transcript),
        ))
    }

    /// Assemble a client from validated and prepared inputs without I/O.
    pub(crate) fn from_parts(
        endpoint: Endpoint,
        headers: HeaderMap,
        retry: RetryConfig,
        recording: ClientRecording,
    ) -> Self {
        Self {
            transport: Transport::new(endpoint, headers, recording.attempts),
            transcript: recording.transcript,
            retry,
        }
    }

    /// Execute a `graphql_client` codegen'd GraphQL operation using this client.
    ///
    /// The command supplies its configured transport and transcript observer
    /// to [`vk_graphql::execute`]. For example, `run_operation::<IssueQuery>`
    /// returns the issue operation's generated response type.
    ///
    /// # Errors
    ///
    /// Returns a [`GraphQlError`] if the variables cannot be serialized, the
    /// request fails, or the response cannot be deserialized.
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
        let policy = vk_graphql::RetryPolicy::ReadQueries(self.retry);
        let (data, _) = if let Some(transcript) = &self.transcript {
            vk_graphql::execute::<Q, T>(&self.transport, transcript, variables, policy).await?
        } else {
            vk_graphql::execute::<Q, T>(
                &self.transport,
                &vk_graphql::NoopObserver,
                variables,
                policy,
            )
            .await?
        };
        Ok(data)
    }
}
