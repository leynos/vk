//! Identify nullable GitHub resources rejected by feature wire adapters.

use thiserror::Error;

/// A requested resource was absent from an otherwise valid response.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum MissingResource {
    /// The named repository does not exist or is not visible to the token.
    #[error("repository not found")]
    Repository,
    /// The repository exists but the numbered pull request is absent.
    #[error("pull request #{0} not found")]
    PullRequest(u64),
    /// The repository exists but the numbered issue is absent.
    #[error("issue #{0} not found")]
    Issue(u64),
    /// No pull request matches the requested branch.
    #[error("no pull request found for branch '{0}'")]
    Branch(Box<str>),
    /// The complete discussion contained no matching comment.
    #[error("comment {0} not found")]
    Comment(u64),
}
