//! Error type for the `vk` binary.
//!
//! The error enum lives in its own module so `main.rs` stays focused on
//! command dispatch and composition. String payloads and external errors are
//! boxed to keep the enum small.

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
    /// The repository could not be determined from the available references.
    #[error("unable to determine repository")]
    RepoNotFound,
    /// Git failed while discovering local repository context.
    #[error("Git repository discovery failed: {source}")]
    GitDiscovery {
        /// Underlying process or file error.
        #[source]
        source: Box<std::io::Error>,
    },
    /// A GitHub request failed while running the named operation.
    #[error("request failed when running {context}: {source}")]
    RequestContext {
        /// Operation being performed when the request failed.
        context: Box<str>,
        /// Underlying request error.
        #[source]
        source: Box<dyn std::error::Error + Send + Sync>,
    },
    /// A supplied repository or pull-request reference is invalid.
    #[error("invalid reference")]
    InvalidRef,
    /// A selected repository default is malformed.
    #[error("invalid repository in {input}, expected owner/repo")]
    InvalidRepository {
        /// The command-line, environment, or configuration setting.
        input: &'static str,
    },
    /// The repository is in detached HEAD state and has no branch to inspect.
    #[error("cannot auto-detect PR: repository is in detached HEAD state")]
    DetachedHead,
    /// No GitHub token was supplied for an operation that requires one.
    #[error("GitHub token not set")]
    MissingAuth,
    /// A pull-request number could not be parsed or is outside the valid range.
    #[error("pull request number out of range")]
    InvalidNumber,
    /// A URL contained an unexpected resource segment.
    #[error("expected URL path segment in {expected:?}, found '{found}'")]
    WrongResourceType {
        /// Resource segments accepted at this location.
        expected: &'static [&'static str],
        /// Resource segment found in the supplied URL.
        found: Box<str>,
    },
    /// A review thread did not contain the expected comment path.
    #[error("missing comment path at index {index} in thread {thread_id}")]
    EmptyCommentPath {
        /// Review-thread identifier containing the missing path.
        thread_id: Box<str>,
        /// Position at which the path segment was expected.
        index: usize,
    },
    /// A requested review comment was not found.
    #[error("comment {comment_id} not found")]
    CommentNotFound {
        /// Identifier of the missing comment.
        comment_id: u64,
    },
    /// No pull request was found for the supplied branch.
    #[error("no pull request found for branch '{branch}'")]
    NoPrForBranch {
        /// Branch for which no pull request exists.
        branch: Box<str>,
    },
    /// An API request or local processing step failed with a textual diagnostic.
    ///
    /// This includes unsuccessful API responses and local failures such as
    /// request serialization errors or pagination exceeding its page limit.
    #[error("bad response: {0}")]
    BadResponse(Box<str>),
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
    /// GitHub App authentication or token scoping failed.
    #[error("GitHub App authentication failed: {0}")]
    AppAuth(Box<dyn std::error::Error + Send + Sync>),
    /// GitHub App host configuration could not be used.
    #[error("GitHub App host configuration could not be used: {0}")]
    AppConfig(Box<dyn std::error::Error + Send + Sync>),
    /// A request made as the GitHub App failed.
    #[error("GitHub App request failed: {0}")]
    AppRequest(Box<dyn std::error::Error + Send + Sync>),
    /// A GitHub App mutation may have been applied after its response was lost.
    #[error("GitHub App mutation outcome is uncertain: {0}")]
    AppMutationUncertain(Box<dyn std::error::Error + Send + Sync>),
    /// `vk resolve --message` cannot post a reply as the GitHub App.
    #[error(
        "vk resolve --message cannot post a reply as the GitHub App; omit --message or pass \
         --github-token to use your personal token"
    )]
    AppReplyUnsupported,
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
