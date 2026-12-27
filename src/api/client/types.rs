//! Types used by the GraphQL client.

use super::super::error::GraphQlProblem;
use serde::Deserialize;

/// A GitHub API authentication token.
#[derive(Debug, Clone)]
pub struct Token(String);

impl Token {
    /// Create an authentication token from a string-like value.
    pub fn new(token: impl Into<String>) -> Self {
        Self(token.into())
    }

    /// Return the token text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Return whether the token contains no characters.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl From<&str> for Token {
    fn from(s: &str) -> Self {
        Self(s.to_string())
    }
}

impl AsRef<str> for Token {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

/// A GitHub GraphQL API endpoint URL.
#[derive(Debug, Clone)]
pub struct Endpoint(String);

impl Endpoint {
    /// Create an endpoint from a string-like URL.
    pub fn new(url: impl Into<String>) -> Self {
        Self(url.into())
    }

    /// Return the endpoint URL.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl From<&str> for Endpoint {
    fn from(s: &str) -> Self {
        Self(s.to_string())
    }
}

impl From<String> for Endpoint {
    fn from(s: String) -> Self {
        Self(s)
    }
}

impl Default for Endpoint {
    fn default() -> Self {
        Self(GITHUB_GRAPHQL_URL.to_string())
    }
}

/// Default GitHub GraphQL API endpoint.
const GITHUB_GRAPHQL_URL: &str = "https://api.github.com/graphql";

/// A decoded GraphQL response envelope.
#[derive(Debug, Deserialize)]
pub(super) struct GraphQLResponse<T> {
    /// Data returned by the operation, when present.
    pub(super) data: Option<T>,
    /// Errors reported by the GraphQL service, when present.
    pub(super) errors: Option<Vec<GraphQlProblem>>,
}

impl GraphQLResponse<serde_json::Value> {
    /// Record nulls before discarding partial data, including indexed paths.
    pub(super) fn take_problems(&mut self) -> Vec<GraphQlProblem> {
        let mut problems = self.errors.take().unwrap_or_default();
        for problem in &mut problems {
            problem.path_is_null = self
                .data
                .as_ref()
                .zip(problem.path.as_deref())
                .and_then(|(data, path)| {
                    path.iter().try_fold(data, |node, segment| match segment {
                        serde_json::Value::String(key) => node.get(key),
                        index => node.get(usize::try_from(index.as_u64()?).ok()?),
                    })
                })
                .is_some_and(serde_json::Value::is_null);
        }
        problems
    }

    /// Error statuses can have an empty or non-GraphQL body.
    pub(super) fn error_details(body: &str) -> (Vec<GraphQlProblem>, bool) {
        if let Ok(mut response) = serde_json::from_str::<Self>(body) {
            (response.take_problems(), response.data.is_some())
        } else {
            let has_data = serde_json::from_str::<serde_json::Value>(body)
                .is_ok_and(|value| value.get("data").is_some_and(|data| !data.is_null()));
            (Vec::new(), has_data)
        }
    }
}
