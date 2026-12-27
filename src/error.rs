//! Command failures and conversions at the binary boundary.

use crate::{MissingResource, agent_context, ref_parser};
use std::sync::Arc;
use thiserror::Error;

/// Shared ownership wrapper for configuration errors.
type SharedConfigError = Arc<ortho_config::OrthoError>;

/// Error type for the `vk` binary.
///
/// String payloads and external errors are boxed to keep the enum small. A
/// `Cow<'static, str>` would avoid allocations for static strings but would
/// enlarge the type and still allocate for dynamic values, so boxing is
/// preferred.
#[derive(Error, Debug)]
#[non_exhaustive]
pub enum VkError {
    /// The selected command has no REST write deadline.
    #[error("--http-timeout and --connect-timeout require reply or a REST resolve message")]
    UnsupportedTimeout,
    /// The endpoint is unsuitable for authenticated requests.
    #[error("invalid API endpoint (expected HTTPS or loopback HTTP)")]
    InvalidEndpoint,
    /// This build cannot honour a requested reply.
    #[error("resolve --message unavailable in this build. Use vk reply first")]
    ReplyUnavailable,
    /// A nullable GitHub resource was absent in an otherwise valid response.
    #[error("{0}")]
    ResourceNotFound(#[from] MissingResource),
    /// User input or local Git resolution failed.
    #[error(transparent)]
    Reference(#[from] ref_parser::ReferenceError),
    /// Context declarations and the command tree disagree.
    #[error(transparent)]
    Context(#[from] agent_context::ContextError),
    /// Serializing the command description failed.
    #[error("cannot encode command description: {0}")]
    ContextEncoding(#[source] serde_json::Error),
    /// A GitHub request failed while running the named operation.
    #[error("request failed when running {context}: {source}")]
    RequestContext {
        /// Operation being performed when the request failed.
        context: Box<str>,
        /// Underlying request error.
        #[source]
        source: Box<dyn std::error::Error + Send + Sync>,
    },
    /// A completed GraphQL request failed with an HTTP status.
    #[error("HTTP status {0}: {1}")]
    HttpStatus(u16, Box<str>),
    /// No GitHub token was supplied for an operation that requires one.
    #[error("GitHub token not set")]
    MissingAuth,
    /// A pull-request number could not be parsed or is outside the valid range.
    #[error("pull request number out of range")]
    InvalidNumber,
    /// A review thread did not contain the expected comment path.
    #[error("missing comment path at index {index} in thread {thread_id}")]
    EmptyCommentPath {
        /// Review-thread identifier containing the missing path.
        thread_id: Box<str>,
        /// Position at which the path segment was expected.
        index: usize,
    },
    /// The cursor chain could not be followed to completion.
    #[error("bad response: {0}")]
    Pagination(#[from] crate::api::PaginationError),
    /// The query only covers the first hundred comments of each thread.
    #[error(
        "bad response: comment {comment_id} was not found in the fetched first 100 comments of a review thread"
    )]
    TruncatedDiscussion {
        /// Comment whose absence cannot be established.
        comment_id: u64,
    },
    /// A nullable GraphQL node made the discussion search inconclusive.
    #[error("bad response: incomplete discussion search for comment {comment_id}")]
    IncompleteDiscussion {
        /// Comment whose absence cannot be established.
        comment_id: u64,
    },
    /// The follow-up response omitted the node for a known thread.
    #[error("bad response: Missing comment node in response for thread {thread_id}")]
    MissingThreadNode {
        /// Thread selected by the preceding request.
        thread_id: Box<str>,
    },
    /// The resolve mutation omitted its result for the selected thread.
    #[error("bad response: missing resolveReviewThread for thread {thread_id}")]
    MissingResolveResult {
        /// Thread submitted to the resolve mutation.
        thread_id: Box<str>,
    },
    /// The API returned no data for a successful GraphQL operation.
    #[error("empty GraphQL response (status {status}) for {operation}: {snippet}")]
    EmptyResponse {
        /// HTTP status returned by the API.
        status: u16,
        /// GraphQL operation that produced the response.
        operation: Box<str>,
        /// Bounded response excerpt retained for diagnostics.
        snippet: Box<str>,
    },
    /// The API response could not be deserialized.
    #[error("malformed response (status {status}): {message} | snippet:{snippet}")]
    BadResponseSerde {
        /// HTTP status returned by the API.
        status: u16,
        /// Deserialization error message.
        message: Box<str>,
        /// Bounded response excerpt retained for diagnostics.
        snippet: Box<str>,
    },
    /// The API returned one or more GraphQL errors.
    #[error("API errors: {0}")]
    ApiErrors(Box<str>),
    /// An I/O operation failed.
    #[error("io error: {0}")]
    Io(#[from] Box<std::io::Error>),
    /// Configuration loading or validation failed.
    #[error("configuration error: {0}")]
    Config(#[from] SharedConfigError),
}

/// Implement `From<$source>` for `VkError` by boxing the source into `$variant`.
macro_rules! boxed_error_from {
    ($source:ty, $variant:ident) => {
        impl From<$source> for VkError {
            fn from(source: $source) -> Self {
                Self::$variant(Box::new(source))
            }
        }
    };
}

boxed_error_from!(std::io::Error, Io);

impl From<ortho_config::OrthoError> for VkError {
    fn from(source: ortho_config::OrthoError) -> Self {
        Self::Config(Arc::new(source))
    }
}
