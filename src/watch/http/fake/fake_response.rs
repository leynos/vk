//! Build collected HTTP responses for the ordinary and stream test queues.

use http::{Response, StatusCode};
use hyper::body::Bytes;

/// Construct one scripted response with optional headers.
pub(super) fn response_with(
    status: u16,
    headers: &[(&str, &str)],
    body: &serde_json::Value,
) -> Response<Bytes> {
    let mut builder =
        Response::builder().status(StatusCode::from_u16(status).expect("valid status"));
    for (name, value) in headers {
        builder = builder.header(*name, *value);
    }
    builder
        .body(Bytes::from(body.to_string()))
        .expect("scripted response is well formed")
}
