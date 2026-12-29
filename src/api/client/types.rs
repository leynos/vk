//! Types used by the GraphQL client.

use super::super::error::GraphQlProblem;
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
    pub fn new(raw: &str) -> Result<Self, crate::api::GraphQlError> {
        use crate::api::GraphQlError::InvalidEndpoint;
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

#[cfg(test)]
mod property_tests {
    //! Check null-path detection across varied values and path segments.

    use super::*;
    use proptest::prelude::*;
    use serde_json::{Value, json};

    fn problem(path: Vec<Value>) -> GraphQlProblem {
        GraphQlProblem {
            path_is_null: false,
            kind: Some("NOT_FOUND".into()),
            message: "missing".into(),
            path: Some(path),
            extensions: None,
        }
    }

    proptest! {
        #[test]
        fn endpoint_policy_covers_destination_components(
            scheme in prop::sample::select(vec!["https", "HTTPS", "http", "HTTP", "ftp"]),
            host in prop::sample::select(vec![
                ("127.0.0.1", true), ("127.0.0.2", true), ("[::1]", true),
                ("192.0.2.1", false), ("[2001:db8::1]", false),
                ("[::ffff:127.0.0.1]", false), ("localhost", false),
                ("enterprise.example", false),
            ]),
            credentials in any::<bool>(),
            query in any::<bool>(),
            fragment in any::<bool>(),
            path in "[a-z/]{0,20}",
            port in prop::option::of(1_u16..=65535),
        ) {
            let userinfo = if credentials { "user:secret@" } else { "" };
            let port = port.map_or_else(String::new, |number| format!(":{number}"));
            let query_text = if query { "?key=value" } else { "" };
            let fragment_text = if fragment { "#section" } else { "" };
            let raw = format!("{scheme}://{userinfo}{}{port}/{path}{query_text}{fragment_text}", host.0);
            let transport = scheme.eq_ignore_ascii_case("https")
                || (scheme.eq_ignore_ascii_case("http") && host.1);
            let expected = transport && !credentials && !query && !fragment;
            prop_assert_eq!(Endpoint::new(&raw).is_ok(), expected,
                "destination policy must match independently generated components: {}", raw);
        }
        #[test]
        fn take_problems_marks_only_existing_null_nodes(
            key in "[a-z]{1,8}",
            value in prop_oneof![
                Just(Value::Null),
                any::<i64>().prop_map(Value::from),
                any::<bool>().prop_map(Value::from),
                "[a-z]{0,12}".prop_map(Value::from),
            ],
            path_case in 0_u8..5,
            layers in prop::collection::vec(any::<bool>(), 0..9),
        ) {
            let mut path = match path_case {
                0 => vec![json!(key.clone()), json!(0)],
                1 => vec![json!(key.clone()), json!(1)],
                2 => vec![json!(format!("{key}_absent")), json!(0)],
                3 => vec![json!(key.clone()), json!("0")],
                _ => vec![json!(key.clone()), json!(1000)],
            };
            let expected = path_case == 0 && value.is_null();
            let mut fields = serde_json::Map::new();
            fields.insert(key, json!([value]));
            let mut data = Value::Object(fields);
            // Build the oracle from the inside out, independent of path traversal.
            for array in layers {
                if array {
                    data = json!([null, data, 7]);
                    path.insert(0, json!(1));
                } else {
                    data = json!({"child": data, "other": null});
                    path.insert(0, json!("child"));
                }
            }
            let mut response = GraphQLResponse {
                data: Some(data),
                errors: Some(vec![problem(path)]),
            };
            let actual = response.take_problems().first().expect("generated response has one problem").path_is_null;
            prop_assert_eq!(actual, expected, "path case {} resolved incorrectly", path_case);
        }
    }
}
