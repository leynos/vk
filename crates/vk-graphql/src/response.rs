//! HTTP response wrapper used by the GraphQL client.

use http::HeaderMap;
use serde_json::Value;
use std::time::SystemTime;

use super::helpers::{BODY_SNIPPET_LEN, snippet};
use super::port::GraphQlHttpResponse;
use super::types::GraphQLResponse;
use crate::github_rate_limit;
use crate::{EnvelopeKind, GraphQlError, HttpGraphQlDetails};

/// The status and body returned by a GraphQL HTTP request.
#[derive(Debug)]
pub struct HttpResponse {
    /// The HTTP response status code.
    pub status: u16,
    /// Response headers retained for GitHub rate-limit classification.
    pub headers: HeaderMap,
    /// The response body as text.
    pub body: String,
    /// Adapter clock value for absolute reset headers.
    pub observed: SystemTime,
}

impl From<&GraphQlHttpResponse> for HttpResponse {
    fn from(response: &GraphQlHttpResponse) -> Self {
        Self {
            status: response.status(),
            headers: response.headers().clone(),
            body: String::from_utf8_lossy(response.body()).into_owned(),
            observed: response.observed(),
        }
    }
}

/// Keep completed-error context bounded without displaying discarded data.
fn response_error_context(response: &HttpResponse, has_data: bool) -> Box<str> {
    if has_data {
        format!("HTTP status {} (partial data discarded)", response.status).into()
    } else {
        format!(
            "HTTP status {} | body snippet: {}",
            response.status,
            safe_body_snippet(&response.body)
        )
        .into()
    }
}

/// Preserve snippets only when the body can be checked for discarded data.
///
/// For example, a proxy prefix before a JSON object invalidates the whole
/// envelope. Looking only at the first character would expose the payload.
pub(crate) fn safe_body_snippet(body: &str) -> String {
    let is_plain = !body.contains(['{', '}', '[', ']', '"', ':', '\\', '<', '>']);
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

/// Retain a bounded server-directed wait on a completed HTTP 5xx refusal.
fn server_error_wait(resp: &HttpResponse, observed: SystemTime) -> Option<GraphQlError> {
    if !(500..600).contains(&resp.status) {
        return None;
    }
    let retry_after = github_rate_limit::retry_after(&resp.headers, observed)?;
    let (errors, has_data) = GraphQLResponse::error_details(&resp.body);
    let details =
        (!errors.is_empty() || has_data).then(|| Box::new(HttpGraphQlDetails { errors, has_data }));
    Some(GraphQlError::ServerRetryAfter {
        context: response_error_context(resp, has_data),
        status: resp.status,
        retry_after,
        details,
    })
}

/// Classify a complete HTTP response without transport or retry side effects.
pub(super) fn classify_response(
    resp: &HttpResponse,
    observed: SystemTime,
) -> Result<(), GraphQlError> {
    if let Some(limit) = github_rate_limit::classify(
        ::http::StatusCode::from_u16(resp.status).map_err(|_| GraphQlError::MalformedEnvelope {
            status: resp.status,
            message: "invalid HTTP status".into(),
            snippet: "".into(),
            kind: EnvelopeKind::Other,
        })?,
        &resp.headers,
        resp.body.as_bytes(),
        observed,
    ) {
        let (errors, has_data) = GraphQLResponse::error_details(&resp.body);
        return Err(GraphQlError::RateLimit {
            context: response_error_context(resp, has_data),
            errors,
            has_data,
            status: resp.status,
            kind: limit.kind.as_str(),
            retry_after_seconds: limit.retry_after_seconds(observed),
        });
    }
    if let Some(error) = server_error_wait(resp, observed) {
        return Err(error);
    }
    if !(200..300).contains(&resp.status) {
        return Err(http_status_error(resp));
    }
    Ok(())
}

/// Keep completed HTTP problems typed without showing discarded data.
fn http_status_error(response: &HttpResponse) -> GraphQlError {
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
        message: message.into(),
        details,
    }
}

#[cfg(test)]
mod tests {
    //! Check the HTTP request boundary independently of network transport.

    use super::*;
    use proptest::prelude::*;
    use serde_json::json;

    #[test]
    fn malformed_html_never_enters_a_status_snippet() {
        let body = "<html><body>private token value</body></html>";
        assert_eq!(
            safe_body_snippet(body),
            "response body omitted",
            "an HTML error page must not expose private content"
        );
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
