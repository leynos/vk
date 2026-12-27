//! Convert GraphQL core failures into the command's established diagnostics.

use crate::VkError;
use crate::api::TransportFailure;
use crate::api::{GraphQlError, GraphQlProblem};
use crate::boxed::BoxedStr;
use std::time::Duration;

/// Retain the command's request-context source shape for GraphQL failures.
fn contextual_error(
    context: Box<str>,
    source: impl std::error::Error + Send + Sync + 'static,
) -> VkError {
    VkError::RequestContext {
        context,
        source: Box::new(source),
    }
}

/// Preserve the command's established typed source for HTTP 5xx waits.
#[derive(Debug, thiserror::Error)]
#[error("HTTP status {status}; retry after {retry_after:?}")]
struct ServerRetryAfter {
    /// HTTP status returned by GitHub.
    status: u16,
    /// Delay requested by the server.
    retry_after: Duration,
}

/// Keep the 5xx wait as a typed source in the command diagnostic.
fn server_wait_error(context: Box<str>, status: u16, retry_after: Duration) -> VkError {
    contextual_error(
        context,
        ServerRetryAfter {
            status,
            retry_after,
        },
    )
}

/// Preserve the command's existing diagnostic for GraphQL envelope errors.
fn api_errors(errors: Vec<GraphQlProblem>, has_data: bool) -> VkError {
    let messages = errors
        .into_iter()
        .map(|error| error.message)
        .collect::<Vec<_>>()
        .join(", ");
    let message = if has_data {
        format!("{messages} (partial data discarded)")
    } else {
        messages
    };
    VkError::ApiErrors(message.boxed())
}

/// Discard the body snippet when partial data accompanied a limit.
fn limit_context(context: Box<str>, status: u16, has_data: bool) -> Box<str> {
    if has_data {
        format!("HTTP status {status} (partial data discarded)").boxed()
    } else {
        context
    }
}

/// Preserve body failures as the command's existing transport source.
fn body_error(context: Box<str>, cause: crate::bounded_http::BodyError) -> VkError {
    contextual_error(context, TransportFailure::Body(cause))
}

/// Retain the established command diagnostic for either decode failure.
fn serde_error(status: u16, message: Box<str>, snippet: Box<str>) -> VkError {
    VkError::BadResponseSerde {
        status,
        message,
        snippet,
    }
}

impl From<GraphQlError> for VkError {
    fn from(error: GraphQlError) -> Self {
        match error {
            GraphQlError::InvalidEndpoint => Self::InvalidEndpoint,
            GraphQlError::RequestBuild { context, source } => {
                contextual_error(context, TransportFailure::Build(source))
            }
            GraphQlError::Transport { context, source } => {
                contextual_error(context, TransportFailure::Send(source))
            }
            GraphQlError::Timeout { context, duration } => {
                contextual_error(context, TransportFailure::Timeout(duration))
            }
            GraphQlError::BodyLimit { context } => {
                body_error(context, crate::bounded_http::BodyError::TooLarge)
            }
            GraphQlError::BodyRead { context, source } => {
                body_error(context, crate::bounded_http::BodyError::Read(source))
            }
            GraphQlError::RateLimit {
                context,
                status,
                kind,
                retry_after_seconds,
                has_data,
                ..
            } => contextual_error(
                limit_context(context, status, has_data),
                crate::github_rate_limit::RateLimitError {
                    status,
                    kind,
                    retry_after_seconds,
                },
            ),
            GraphQlError::ServerRetryAfter {
                context,
                status,
                retry_after,
                ..
            } => server_wait_error(context, status, retry_after),
            GraphQlError::HttpStatus {
                status, message, ..
            } => Self::HttpStatus(status, message),
            GraphQlError::MalformedEnvelope {
                status,
                message,
                snippet,
                ..
            }
            | GraphQlError::UndecodableData {
                status,
                message,
                snippet,
            } => serde_error(status, message, snippet),
            GraphQlError::ApiErrors { errors, has_data } => api_errors(errors, has_data),
            GraphQlError::MissingData {
                status,
                operation,
                snippet,
            } => Self::EmptyResponse {
                status,
                operation,
                snippet,
            },
            GraphQlError::Pagination(cause) => Self::Pagination(cause),
            GraphQlError::TranscriptIo(source) => Self::Io(source),
        }
    }
}

#[cfg(test)]
#[path = "graphql_error_adapter/tests.rs"]
mod tests;
