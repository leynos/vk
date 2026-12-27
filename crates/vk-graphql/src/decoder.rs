//! Pure GraphQL envelope decoding independent of transport and retry.

use serde::de::DeserializeOwned;
use tracing::warn;

use super::helpers::{BODY_SNIPPET_LEN, VALUE_SNIPPET_LEN, snippet};
use super::response::HttpResponse;
use super::types::GraphQLResponse;
use crate::{EnvelopeKind, GraphQlError};

/// Avoid displaying malformed response bodies that may contain discarded data.
fn malformed_envelope_error(status: u16, body: &str, error: &serde_json::Error) -> GraphQlError {
    let is_html = body.trim_start().starts_with('<');
    let has_data = GraphQLResponse::error_details(body).1;
    let body_snippet = if is_html {
        super::response::safe_body_snippet(body)
    } else if has_data {
        "partial data discarded".to_owned()
    } else {
        "response body omitted".to_owned()
    };
    GraphQlError::MalformedEnvelope {
        status,
        message: if has_data {
            "invalid GraphQL envelope".into()
        } else {
            error.to_string().into()
        },
        snippet: body_snippet.into(),
        kind: if is_html {
            EnvelopeKind::Html
        } else {
            EnvelopeKind::Other
        },
    }
}

/// Parse a GraphQL response body into the desired type.
///
/// # Errors
///
/// Returns a [`GraphQlError`] if the body cannot be deserialized or contains
/// GraphQL errors.
pub(super) fn decode_response<T>(resp: &HttpResponse, operation: &str) -> Result<T, GraphQlError>
where
    T: DeserializeOwned,
{
    let body = &resp.body;
    let status = resp.status;
    let mut resp: GraphQLResponse<serde_json::Value> = serde_json::from_str(body)
        .map_err(|error| malformed_envelope_error(status, body, &error))?;
    let errors = resp.take_problems();
    if !errors.is_empty() {
        return Err(GraphQlError::ApiErrors {
            errors,
            has_data: resp.data.is_some(),
        });
    }
    let Some(value) = resp.data else {
        let body_snippet = snippet(body, BODY_SNIPPET_LEN);
        return Err(GraphQlError::MissingData {
            status,
            operation: operation.to_string().into(),
            snippet: body_snippet.into(),
        });
    };
    match serde_path_to_error::deserialize::<_, T>(value.clone()) {
        Ok(v) => Ok(v),
        Err(e) => {
            let snippet = match serde_json::to_string_pretty(&value) {
                Ok(json) => snippet(&json, VALUE_SNIPPET_LEN),
                Err(e) => {
                    warn!("Failed to serialize error snippet: {e}");
                    "<failed to serialize error snippet>".to_string()
                }
            };
            let path = e.path().to_string();
            let inner = e.into_inner();
            Err(GraphQlError::UndecodableData {
                status,
                message: format!("{inner} at {path}").into(),
                snippet: snippet.into(),
            })
        }
    }
}

#[cfg(test)]
mod tests {
    //! Guard both malformed JSON and malformed GraphQL against data disclosure.

    use super::{EnvelopeKind, GraphQlError, HttpResponse, decode_response};
    use rstest::rstest;

    #[rstest]
    #[case::truncated(r#"{"data":{"private":"discarded-marker"}"#)]
    #[case::invalid_errors(r#"{"data":{"private":"discarded-marker"},"errors":42}"#)]
    fn malformed_json_envelopes_omit_private_data(#[case] body: &str) {
        let response = HttpResponse {
            status: 200,
            headers: http::HeaderMap::new(),
            body: body.to_owned(),
            observed: std::time::SystemTime::UNIX_EPOCH,
        };
        let error = decode_response::<serde_json::Value>(&response, "Probe")
            .expect_err("the decoder must reject an invalid envelope");
        assert!(
            matches!(
                &error,
                GraphQlError::MalformedEnvelope {
                    kind: EnvelopeKind::Other,
                    ..
                }
            ),
            "a malformed non-HTML response must preserve its classification"
        );
        assert!(
            !format!("{error:?}").contains("discarded-marker"),
            "debug output must not include discarded data"
        );
    }
}
