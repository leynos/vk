//! HTTP response wrapper used by the GraphQL client.

use http::HeaderMap;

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
