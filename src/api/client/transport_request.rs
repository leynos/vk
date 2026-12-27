//! Build direct GraphQL requests and preserve request deadline diagnostics.

use crate::api::GraphQlError;
use http::header::CONTENT_TYPE;
use http::{HeaderMap, HeaderValue, Method, Request, Uri};
use http_body_util::Full;
use hyper::body::Bytes;
use serde_json::Value;
use std::time::Duration;

use super::types::Endpoint;

/// Boxed error alias for the low-level request-construction failures.
type BoxError = Box<dyn std::error::Error + Send + Sync>;

/// Build a JSON POST and preserve construction failures for the caller.
pub(super) fn build_request(
    endpoint: &Endpoint,
    headers: &HeaderMap,
    payload: &Value,
) -> Result<Request<Full<Bytes>>, BoxError> {
    let uri: Uri = endpoint.as_str().parse()?;
    let body = Bytes::from(serde_json::to_vec(payload)?);
    let mut request = Request::new(Full::new(body));
    *request.method_mut() = Method::POST;
    *request.uri_mut() = uri;
    let map = request.headers_mut();
    *map = headers.clone();
    map.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    Ok(request)
}

/// Convert an elapsed request deadline into the established error shape.
pub(super) fn request_timeout_error(context: Box<str>, timeout: Duration) -> GraphQlError {
    GraphQlError::Timeout {
        context,
        duration: timeout,
    }
}
