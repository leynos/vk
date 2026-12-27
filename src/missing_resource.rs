//! Identify nullable GitHub resources rejected by feature wire adapters.

use thiserror::Error;

/// A requested resource was absent from an otherwise valid response.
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
    /// No pull request matches the requested branch.
    #[error("no pull request found for branch '{0}'")]
    Branch(Box<str>),
    /// The complete discussion contained no matching comment.
    #[error("comment {0} not found")]
    Comment(u64),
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
            Self::Repository | Self::Branch(_) | Self::Comment(_) | Self::Partial(_) => false,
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

#[cfg(test)]
mod tests {
    //! Exercise partial resource classification at the command boundary.

    use super::*;
    use crate::api::GraphQlProblem;
    use proptest::prelude::*;
    use serde_json::json;

    fn not_found() -> GraphQlProblem {
        GraphQlProblem {
            path_is_null: true,
            kind: Some("NOT_FOUND".into()),
            message: "repository unavailable".into(),
            path: Some(vec![json!("repository")]),
            extensions: None,
        }
    }

    // Substituting Issue(0) for Repository failed only this case in the
    // 16-case negative-control suite. Each control ran in its own process.
    #[test]
    fn single_null_repository_problem_reports_partial_resource() {
        let error = GraphQlError::ApiErrors {
            errors: vec![not_found()],
            has_data: true,
        };
        let result = MissingResource::PullRequest(42).classify(error);
        assert!(
            matches!(result, VkError::ResourceNotFound(MissingResource::Partial(inner)) if *inner == MissingResource::Repository),
            "one NOT_FOUND at a null repository must report discarded partial data"
        );
    }

    // Considering only the first problem failed this case alone.
    #[test]
    fn mixed_problems_keep_the_original_api_error() {
        let error = GraphQlError::ApiErrors {
            errors: vec![
                not_found(),
                GraphQlProblem {
                    kind: Some("FORBIDDEN".into()),
                    message: "access denied".into(),
                    ..not_found()
                },
            ],
            has_data: true,
        };
        let result = MissingResource::PullRequest(42).classify(error);
        assert!(
            matches!(&result, VkError::ApiErrors(message) if message.as_ref() == "repository unavailable, access denied (partial data discarded)"),
            "multiple problems must retain ApiErrors: {result:?}"
        );
    }

    /// Give each problem a distinct message so reordering or loss is visible.
    fn generated_problem(index: usize, spec: (bool, bool, u8)) -> GraphQlProblem {
        let (is_not_found, is_null, path_case) = spec;
        let path = match path_case {
            0 => vec![json!("repository")],
            1 => vec![json!("repository"), json!("issue")],
            2 => vec![json!("repository"), json!("pullRequest")],
            3 => vec![json!("absent")],
            4 => vec![json!("repository"), json!("other")],
            5 => vec![json!("repository"), json!("issue"), json!("extra")],
            _ => vec![json!(0)],
        };
        GraphQlProblem {
            path_is_null: is_null,
            kind: Some(
                if is_not_found {
                    "NOT_FOUND"
                } else {
                    "FORBIDDEN"
                }
                .into(),
            ),
            message: format!("problem {index}"),
            path: Some(path),
            extensions: None,
        }
    }

    proptest! {
        #[test]
        fn classification_requires_one_exact_null_not_found(
            resource_kind in 0_u8..3,
            specs in prop::collection::vec((any::<bool>(), any::<bool>(), 0_u8..7), 0..6),
        ) {
            let resource = match resource_kind {
                0 => MissingResource::Repository,
                1 => MissingResource::Issue(42),
                _ => MissingResource::PullRequest(42),
            };
            let errors = specs.iter().copied().enumerate()
                .map(|(index, spec)| generated_problem(index, spec)).collect();
            let result = resource.classify(GraphQlError::ApiErrors { errors, has_data: true });
            let expected = match (resource_kind, specs.as_slice()) {
                (_, [(true, true, 0)]) => Some(MissingResource::Repository),
                (1, [(true, true, 1)]) => Some(MissingResource::Issue(42)),
                (2, [(true, true, 2)]) => Some(MissingResource::PullRequest(42)),
                _ => None,
            };
            match (expected, result) {
                (Some(wanted), VkError::ResourceNotFound(MissingResource::Partial(inner))) => {
                    prop_assert_eq!(*inner, wanted, "wrong partial resource");
                }
                (None, VkError::ApiErrors(message)) => {
                    let messages = (0..specs.len()).map(|i| format!("problem {i}"))
                        .collect::<Vec<_>>().join(", ");
                    prop_assert_eq!(&*message, format!("{messages} (partial data discarded)"),
                        "fallback must retain the complete API diagnostic");
                }
                (wanted, actual) => prop_assert!(false, "expected {:?}, got {:?}", wanted, actual),
            }
        }
    }
}
