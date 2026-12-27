//! HTTP response wrapper used by the GraphQL client.

use http::header::CONTENT_TYPE;
use http::{HeaderMap, HeaderValue, Method, Request, Uri};
use http_body_util::Full;
use hyper::body::Bytes;
use serde_json::Value;

use super::helpers::{BODY_SNIPPET_LEN, snippet};
use super::types::{Endpoint, GraphQLResponse};
use crate::api::{GraphQlError, HttpGraphQlDetails};
use crate::boxed::BoxedStr;

/// The status and body returned by a GraphQL HTTP request.
#[derive(Debug)]
pub(super) struct HttpResponse {
    /// The HTTP response status code.
    pub(super) status: u16,
    /// Response headers retained for GitHub rate-limit classification.
    pub(super) headers: HeaderMap,
    /// The response body as text.
    pub(super) body: String,
}

/// Keep failed-response context bounded without displaying discarded data.
pub(super) fn response_error_context(response: &HttpResponse, has_data: bool) -> Box<str> {
    if has_data {
        format!("HTTP status {} (partial data discarded)", response.status).boxed()
    } else {
        format!(
            "HTTP status {} | body snippet: {}",
            response.status,
            safe_body_snippet(&response.body)
        )
        .boxed()
    }
}

/// Preserve snippets only when the body can be checked for discarded data.
///
/// For example, a proxy prefix before a JSON object invalidates the whole
/// envelope. Looking only at the first character would expose the payload.
pub(super) fn safe_body_snippet(body: &str) -> String {
    let is_plain = !body.contains(['{', '}', '[', ']', '"', ':', '\\']);
    let is_safe = is_plain
        || (body.trim_start().starts_with('{')
            && serde_json::from_str::<GraphQLResponse<Value>>(body)
                .is_ok_and(|envelope| envelope.data.is_none()));
    if is_safe {
        snippet(body, BODY_SNIPPET_LEN)
    } else {
        "response body omitted".to_owned()
    }
}

/// Build a JSON POST while preserving request-construction errors.
pub(super) fn build_request(
    endpoint: &Endpoint,
    headers: &HeaderMap,
    payload: &Value,
) -> Result<Request<Full<Bytes>>, Box<dyn std::error::Error + Send + Sync>> {
    let uri: Uri = endpoint.as_str().parse()?;
    if !matches!(uri.scheme_str(), Some("http" | "https")) || uri.authority().is_none() {
        return Err("GraphQL endpoint requires an absolute HTTP or HTTPS URI".into());
    }
    let body = Bytes::from(serde_json::to_vec(payload)?);
    let mut request = Request::new(Full::new(body));
    *request.method_mut() = Method::POST;
    *request.uri_mut() = uri;
    let map = request.headers_mut();
    *map = headers.clone();
    map.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    Ok(request)
}

/// Preserve a completed non-success status and any GraphQL errors it supplied.
pub(super) fn http_status_error(response: &HttpResponse) -> GraphQlError {
    let cause = if response.status == 401 {
        "authentication failed; check the GitHub token"
    } else {
        "GitHub rejected the request"
    };
    let (errors, has_data) = GraphQLResponse::error_details(&response.body);
    let has_errors = !errors.is_empty();
    let message = if has_errors {
        let problems = errors
            .iter()
            .map(|error| error.message.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        let problems = snippet(&problems, BODY_SNIPPET_LEN);
        if has_data {
            format!("{cause} | GraphQL errors: {problems} (partial data discarded)")
        } else {
            format!(
                "{cause} | GraphQL errors: {problems} | body snippet: {}",
                safe_body_snippet(&response.body)
            )
        }
    } else if has_data {
        format!("{cause} (partial data discarded)")
    } else {
        format!(
            "{cause} | body snippet: {}",
            safe_body_snippet(&response.body)
        )
    };
    let details =
        (has_errors || has_data).then(|| Box::new(HttpGraphQlDetails { errors, has_data }));
    GraphQlError::HttpStatus {
        status: response.status,
        message: message.boxed(),
        details,
    }
}

#[cfg(test)]
mod tests {
    //! Check the HTTP request boundary independently of network transport.

    use super::*;
    use proptest::prelude::*;
    use rstest::rstest;
    use serde_json::json;

    #[rstest]
    #[case::relative("/graphql", false)]
    #[case::non_http("ftp://example.com/graphql", false)]
    #[case::absolute_http("http://example.com/graphql", true)]
    fn request_requires_an_absolute_http_endpoint(#[case] url: &str, #[case] valid: bool) {
        let result = build_request(&Endpoint::new(url), &HeaderMap::new(), &json!({}));
        assert_eq!(
            result.is_ok(),
            valid,
            "endpoint {url} acceptance changed: {result:?}"
        );
        if !valid {
            assert!(
                result
                    .expect_err("invalid endpoint must fail")
                    .to_string()
                    .contains("absolute HTTP or HTTPS URI"),
                "invalid endpoint {url} must explain its scheme and authority requirement"
            );
        }
    }

    proptest! {
        #[test]
        fn excerpts_respect_the_character_bound(
            body in prop::collection::vec(any::<char>(), 0..1200),
        ) {
            let body: String = body.into_iter().collect();
            let excerpt = safe_body_snippet(&body);
            prop_assert!(excerpt.chars().count() <= BODY_SNIPPET_LEN + "...".len(),
                "excerpt must fit the character budget plus truncation marker");
        }

        #[test]
        fn response_data_never_enters_a_safe_snippet(secret in any::<String>()) {
            let body = json!({"data": {"private": secret}, "errors": [{"message": "failed"}]}).to_string();
            prop_assert_eq!(safe_body_snippet(&body), "response body omitted",
                "a valid envelope with data must not reveal its payload");
            let prefixed = format!("proxy preface: {body}");
            prop_assert_eq!(safe_body_snippet(&prefixed), "response body omitted",
                "a prefixed envelope must not reveal its payload");
        }
    }
}
