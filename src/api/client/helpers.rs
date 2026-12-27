//! Construct the application's authenticated GitHub headers.

use crate::boxed::BoxedStr;
use http::header::{ACCEPT, AUTHORIZATION, HeaderMap, HeaderValue, USER_AGENT};
use vk_graphql::{GraphQlError, Token};

/// Build standard GraphQL headers with an optional authorization token.
pub(super) fn build_headers(token: &Token) -> Result<HeaderMap, GraphQlError> {
    let mut headers = HeaderMap::new();
    headers.insert(
        USER_AGENT,
        HeaderValue::from_static(crate::github_request::USER_AGENT_VALUE),
    );
    headers.insert(
        ACCEPT,
        HeaderValue::from_static("application/vnd.github+json"),
    );
    headers.insert(
        "x-github-api-version",
        HeaderValue::from_static(crate::github_request::API_VERSION),
    );
    if !token.is_empty() {
        let value = crate::github_request::bearer(token.as_str()).map_err(|e| {
            GraphQlError::RequestBuild {
                context: "parse Authorization header".to_string().boxed(),
                source: Box::new(e),
            }
        })?;

        headers.insert(AUTHORIZATION, value);
    }
    Ok(headers)
}

#[cfg(test)]
mod tests {
    //! Authentication and API header contracts.
    use super::*;

    #[test]
    fn invalid_authorization_value_retains_request_build_context() {
        let error = build_headers(&Token::new("invalid\nheader"))
            .expect_err("a newline in a token must reject Authorization");
        assert!(
            matches!(&error, GraphQlError::RequestBuild { context, .. } if context.as_ref() == "parse Authorization header"),
            "invalid header must retain RequestBuild and its context: {error:?}"
        );
    }

    #[test]
    fn build_headers_includes_base_headers_without_token() {
        let headers =
            build_headers(&Token::new("")).expect("failed to build headers without a token");
        assert!(headers.contains_key(USER_AGENT));
        assert!(headers.contains_key(ACCEPT));
        assert!(!headers.contains_key(AUTHORIZATION));
    }

    #[test]
    fn build_headers_adds_authorization_with_token() {
        let headers =
            build_headers(&Token::new("token")).expect("failed to build headers with a token");
        assert!(
            headers
                .get(AUTHORIZATION)
                .is_some_and(::http::HeaderValue::is_sensitive),
            "authorization must be sensitive"
        );
        let auth = headers
            .get(AUTHORIZATION)
            .and_then(|value| value.to_str().ok())
            .expect("authorization header missing or invalid for token");
        assert_eq!(auth, "Bearer token");
    }
}
