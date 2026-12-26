//! Convert GraphQL core failures into the command's established diagnostics.

use crate::VkError;
use crate::api::GraphQlError;
use crate::api::TransportFailure;
use crate::boxed::BoxedStr;

impl From<GraphQlError> for VkError {
    fn from(error: GraphQlError) -> Self {
        match error {
            GraphQlError::InvalidEndpoint => Self::InvalidEndpoint,
            GraphQlError::RequestBuild { context, source } => Self::RequestContext {
                context,
                source: Box::new(TransportFailure::Build(source)),
            },
            GraphQlError::Transport { context, source } => Self::RequestContext {
                context,
                source: Box::new(TransportFailure::Send(source)),
            },
            GraphQlError::Timeout { context, duration } => Self::RequestContext {
                context,
                source: Box::new(TransportFailure::Timeout(duration)),
            },
            GraphQlError::BodyLimit { context } => Self::RequestContext {
                context,
                source: Box::new(TransportFailure::Body(
                    crate::bounded_http::BodyError::TooLarge,
                )),
            },
            GraphQlError::BodyRead { context, source } => Self::RequestContext {
                context,
                source: Box::new(TransportFailure::Body(
                    crate::bounded_http::BodyError::Read(source),
                )),
            },
            GraphQlError::RateLimit {
                context,
                status,
                kind,
                retry_after_seconds,
            } => Self::RequestContext {
                context,
                source: Box::new(crate::github_rate_limit::RateLimitError {
                    status,
                    kind,
                    retry_after_seconds,
                }),
            },
            GraphQlError::HttpStatus { status, message } => Self::HttpStatus(status, message),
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
            } => Self::BadResponseSerde {
                status,
                message,
                snippet,
            },
            GraphQlError::ApiErrors { errors, has_data } => {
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
                Self::ApiErrors(message.boxed())
            }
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
