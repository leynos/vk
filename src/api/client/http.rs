//! HTTP response wrapper used by the GraphQL client.

use http::HeaderMap;
use std::time::SystemTime;

use super::helpers::{BODY_SNIPPET_LEN, snippet};
use super::port::GraphQlHttpResponse;
use crate::api::{EnvelopeKind, GraphQlError};
use crate::boxed::BoxedStr;
use crate::github_rate_limit;

/// The status and body returned by a GraphQL HTTP request.
#[derive(Debug)]
pub(crate) struct HttpResponse {
    /// The HTTP response status code.
    pub(super) status: u16,
    /// Response headers retained for GitHub rate-limit classification.
    pub(super) headers: HeaderMap,
    /// The response body as text.
    pub(super) body: String,
}

impl From<&GraphQlHttpResponse> for HttpResponse {
    fn from(response: &GraphQlHttpResponse) -> Self {
        Self {
            status: response.status(),
            headers: response.headers().clone(),
            body: String::from_utf8_lossy(response.body()).into_owned(),
        }
    }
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
        return Err(GraphQlError::RateLimit {
            context: format!(
                "HTTP status {} | body snippet: {}",
                resp.status,
                snippet(&resp.body, BODY_SNIPPET_LEN)
            )
            .boxed(),
            status: resp.status,
            kind: limit.kind.as_str(),
            retry_after_seconds: limit.retry_after_seconds(observed),
        });
    }
    if !(200..300).contains(&resp.status) {
        let cause = if resp.status == 401 {
            "authentication failed; check the GitHub token"
        } else {
            "GitHub rejected the request"
        };
        return Err(GraphQlError::HttpStatus {
            status: resp.status,
            message: format!(
                "{cause} | body snippet: {}",
                snippet(&resp.body, BODY_SNIPPET_LEN)
            )
            .boxed(),
        });
    }
    Ok(())
}
