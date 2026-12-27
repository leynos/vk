//! Identify nullable GitHub resources rejected by feature wire adapters.

use thiserror::Error;

/// A requested GraphQL resource was absent from an otherwise valid response.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum MissingResource {
    /// GitHub also returned partial data, which the caller must not use.
    #[error("{0} (partial data discarded)")]
    Partial(Box<Self>),
    /// The named repository does not exist or is not visible to the token.
    #[error("repository not found")]
    Repository,
    /// The repository exists but the numbered pull request is absent.
    #[error("pull request #{0} not found")]
    PullRequest(u64),
    /// The repository exists but the numbered issue is absent.
    #[error("issue #{0} not found")]
    Issue(u64),
}

use crate::{VkError, api::GraphQlError};

/// Preserve the request number until pagination has finished decoding errors.
#[derive(Debug, Error)]
pub(crate) enum PageFailure {
    #[error(transparent)]
    /// A nullable node was absent.
    Missing(#[from] MissingResource),
    #[error(transparent)]
    /// The request failed before page conversion.
    Request(#[from] GraphQlError),
}

impl PageFailure {
    /// Attach the number from the original query.
    pub(crate) fn for_pull_request(self, number: u64) -> VkError {
        match self {
            Self::Missing(resource) => resource.into(),
            Self::Request(error) => MissingResource::PullRequest(number).classify(error),
        }
    }
}

impl MissingResource {
    /// Only translate a single failure at the exact requested null field.
    pub(crate) fn classify(self, error: GraphQlError) -> VkError {
        match missing_path(&error) {
            Some([root]) if root == "repository" => {
                Self::Partial(Box::new(Self::Repository)).into()
            }
            Some([root, child]) if root == "repository" && self.matches_field(child) => {
                Self::Partial(Box::new(self)).into()
            }
            _ => error.into(),
        }
    }

    /// Restrict nested failures to the requested resource type.
    fn matches_field(&self, field: &serde_json::Value) -> bool {
        match self {
            Self::Issue(_) => field == "issue",
            Self::PullRequest(_) => field == "pullRequest",
            Self::Repository | Self::Partial(_) => false,
        }
    }
}

/// Mixed errors must retain their original diagnostic.
fn missing_path(error: &GraphQlError) -> Option<&[serde_json::Value]> {
    let GraphQlError::ApiErrors { errors, .. } = error else {
        return None;
    };
    let [problem] = errors.as_slice() else {
        return None;
    };
    problem
        .path
        .as_deref()
        .filter(|_| problem.path_is_null && problem.kind.as_deref() == Some("NOT_FOUND"))
}
