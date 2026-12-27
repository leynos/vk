//! GraphQL client implementation and request orchestration.

mod helpers;
mod http;
mod metrics;

mod operation_kind;
mod pagination;
mod request_loop;
mod transcript;
mod transport;
pub(crate) use transport::TransportFailure;
mod types;

// `::http` disambiguates the extern crate from this module's own `http`
// submodule, which would otherwise shadow it.
use ::http::header::HeaderMap;
use serde::de::DeserializeOwned;
use std::path::Path;
use std::sync::Arc;
use std::time::SystemTime;
use tracing::warn;

use crate::api::{EnvelopeKind, GraphQlError, HttpGraphQlDetails};
use crate::boxed::BoxedStr;
use crate::github_rate_limit;

use self::helpers::{BODY_SNIPPET_LEN, VALUE_SNIPPET_LEN, build_headers, snippet};
use self::http::{HttpResponse, http_status_error, response_error_context};
use self::transport::{PostJsonRequest, Transport};
use self::types::GraphQLResponse;
use super::retry::RetryConfig;

pub use self::types::{Endpoint, Token};

/// Retain a bounded server-directed wait on an HTTP 5xx refusal.
fn server_error_wait(resp: &HttpResponse, observed: SystemTime) -> Option<GraphQlError> {
    if !(500..600).contains(&resp.status) {
        return None;
    }
    let retry_after = github_rate_limit::retry_after(&resp.headers, observed)?;
    let (errors, has_data) = GraphQLResponse::error_details(&resp.body);
    let details =
        (!errors.is_empty() || has_data).then(|| Box::new(HttpGraphQlDetails { errors, has_data }));
    Some(GraphQlError::ServerRetryAfter {
        context: response_error_context(resp, has_data),
        status: resp.status,
        retry_after,
        details,
    })
}

/// Avoid displaying malformed response bodies that may contain discarded data.
fn malformed_envelope_error(status: u16, body: &str, error: &serde_json::Error) -> GraphQlError {
    let is_html = body.trim_start().starts_with('<');
    let has_data = GraphQLResponse::error_details(body).1;
    let body_snippet = if is_html {
        self::http::safe_body_snippet(body)
    } else if has_data {
        "partial data discarded".to_owned()
    } else {
        "response body omitted".to_owned()
    };
    GraphQlError::MalformedEnvelope {
        status,
        message: if has_data {
            "invalid GraphQL envelope".boxed()
        } else {
            error.to_string().boxed()
        },
        snippet: body_snippet.boxed(),
        kind: if is_html {
            EnvelopeKind::Html
        } else {
            EnvelopeKind::Other
        },
    }
}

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
    /// Headers applied to every GraphQL request.
    headers: HeaderMap,
    /// GraphQL endpoint targeted by this client.
    endpoint: Endpoint,
    /// Optional writer for request and response transcripts.
    transcript: Option<Arc<std::sync::Mutex<std::io::BufWriter<cap_std::fs::File>>>>,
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
        let transcript = transcript
            .map(|p| {
                crate::fs_access::create_file(&p)
                    .map(|file| Arc::new(std::sync::Mutex::new(std::io::BufWriter::new(file))))
            })
            .transpose()
            .map_err(|e| GraphQlError::TranscriptIo(Box::new(e)))?;
        let headers = build_headers(&token)?;
        Ok(Self {
            transport: Transport::new(SystemTime::now)?,
            headers,
            endpoint,
            transcript,
            retry,
        })
    }

    /// Execute an HTTP request and return the status code and body.
    ///
    /// # Errors
    ///
    /// Returns a [`GraphQlError`] if the request fails or the
    /// response body cannot be read.
    async fn execute_single_request(
        &self,
        payload: &serde_json::Value,
        operation: &str,
    ) -> Result<HttpResponse, GraphQlError> {
        let resp = self
            .transport
            .post_json(PostJsonRequest {
                endpoint: &self.endpoint,
                headers: &self.headers,
                payload,
                operation,
                timeout: self.retry.request_timeout,
            })
            .await?;
        self.log_transcript(payload, operation, &resp).await;
        let observed = (self.transport.wall_time)();
        if let Some(limit) = github_rate_limit::classify(
            ::http::StatusCode::from_u16(resp.status).map_err(|_| {
                GraphQlError::MalformedEnvelope {
                    status: resp.status,
                    message: "invalid HTTP status".into(),
                    snippet: "".into(),
                    kind: EnvelopeKind::Other,
                }
            })?,
            &resp.headers,
            resp.body.as_bytes(),
            observed,
        ) {
            let (errors, has_data) = GraphQLResponse::error_details(&resp.body);
            return Err(GraphQlError::RateLimit {
                errors,
                has_data,
                context: response_error_context(&resp, has_data),
                status: resp.status,
                kind: limit.kind.as_str(),
                retry_after_seconds: limit.retry_after_seconds(observed),
            });
        }
        if let Some(error) = server_error_wait(&resp, observed) {
            return Err(error);
        }
        if !(200..300).contains(&resp.status) {
            return Err(http_status_error(&resp));
        }
        Ok(resp)
    }

    /// Parse a GraphQL response body into the desired type.
    ///
    /// # Errors
    ///
    /// Returns a [`GraphQlError`] if the body cannot be deserialized or contains
    /// GraphQL errors.
    fn process_graphql_response<T>(resp: &HttpResponse, operation: &str) -> Result<T, GraphQlError>
    where
        T: DeserializeOwned,
    {
        let body = &resp.body;
        let status = resp.status;
        let mut resp: GraphQLResponse<serde_json::Value> = serde_json::from_str(body)
            .map_err(|error| malformed_envelope_error(status, body, &error))?;
        let errors = resp.take_problems();
        if !errors.is_empty() {
            return Err(GraphQlError::ApiErrors {
                errors,
                has_data: resp.data.is_some(),
            });
        }
        let Some(value) = resp.data else {
            let body_snippet = snippet(body, BODY_SNIPPET_LEN);
            return Err(GraphQlError::MissingData {
                status,
                operation: operation.to_string().boxed(),
                snippet: body_snippet.boxed(),
            });
        };
        match serde_path_to_error::deserialize::<_, T>(value.clone()) {
            Ok(v) => Ok(v),
            Err(e) => {
                let snippet = match serde_json::to_string_pretty(&value) {
                    Ok(json) => snippet(&json, VALUE_SNIPPET_LEN),
                    Err(e) => {
                        warn!("Failed to serialize error snippet: {e}");
                        "<failed to serialize error snippet>".to_string()
                    }
                };
                let path = e.path().to_string();
                let inner = e.into_inner();
                Err(GraphQlError::UndecodableData {
                    status,
                    message: format!("{inner} at {path}").boxed(),
                    snippet: snippet.boxed(),
                })
            }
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
