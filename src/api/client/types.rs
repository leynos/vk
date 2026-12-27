//! Types used by the GraphQL client.

use serde::Deserialize;

/// A GitHub API authentication token.
#[derive(Clone)]
pub struct Token(String);

impl std::fmt::Debug for Token {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Token([redacted])")
    }
}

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
    /// Accept HTTPS origins and numeric loopback HTTP for local simulations.
    ///
    /// # Errors
    ///
    /// Reject ambiguous URLs without reflecting their contents in diagnostics.
    pub fn new(raw: &str) -> Result<Self, crate::VkError> {
        use crate::VkError::InvalidEndpoint;
        let url = url::Url::parse(raw).map_err(|_| InvalidEndpoint)?;
        let credentials = !url.username().is_empty() || url.password().is_some();
        let suffix = url.fragment().is_some() || url.query().is_some();
        let plain_path = !credentials && !suffix;
        if !Self::allows_transport(&url) || !plain_path {
            return Err(InvalidEndpoint);
        }
        Ok(Self(url.into()))
    }

    /// Only numeric loopback addresses may use a plaintext simulator.
    fn allows_transport(url: &url::Url) -> bool {
        let loopback = match url.host() {
            Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
            Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
            _ => false,
        };
        url.scheme() == "https" || (url.scheme() == "http" && loopback)
    }

    /// Return the endpoint URL.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl AsRef<str> for Endpoint {
    fn as_ref(&self) -> &str {
        self.as_str()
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
    pub(super) errors: Option<Vec<GraphQLError>>,
}

/// An error reported in a GraphQL response.
#[derive(Debug, Deserialize)]
pub(super) struct GraphQLError {
    /// Human-readable error message.
    pub(super) message: String,
}

#[cfg(test)]
mod tests {
    //! Validate destination policy and credential redaction.
    use super::{Endpoint, Token};
    use rstest::rstest;

    #[rstest]
    #[case("https://enterprise.example/api/graphql", true)]
    #[case("https://api.github.com/graphql", true)]
    #[case("http://127.0.0.1:3030/graphql", true)]
    #[case("http://[::1]:3030/", true)]
    #[case("http://example.org/graphql", false)]
    #[case("ftp://127.0.0.1/graphql", false)]
    #[case("https://user:private@example.org", false)]
    #[case("https://example.org/?secret", false)]
    #[case("https://example.org/#fragment", false)]
    #[case("invalid", false)]
    fn validates_destinations(#[case] raw: &str, #[case] accepted: bool) {
        assert_eq!(
            Endpoint::new(raw).is_ok(),
            accepted,
            "unexpected destination decision for {raw}"
        );
    }

    #[test]
    fn token_debug_is_redacted() {
        assert_eq!(
            format!("{:?}", Token::new("private")),
            "Token([redacted])",
            "debug output must omit credentials"
        );
    }
}
