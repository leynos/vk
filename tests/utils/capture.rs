//! Body capture for integrations that inspect outgoing requests.
//!
//! Uses the sibling loopback listener's shutdown handle and bounds incoming
//! bodies before handing their bytes to a shared response handler.

use super::utils::ShutdownHandle;
use bytes::Bytes;
use http_body_util::{BodyExt, Full, Limited};
use hyper::{Request, Response, body::Incoming};
use std::{
    io,
    net::SocketAddr,
    sync::{Arc, Mutex},
};
use vk::test_utils::scripted_http::serve_loopback;

/// Shared handler type for capturing request bodies.
pub type CaptureHandler =
    Arc<Mutex<Box<dyn Fn(&Request<Bytes>) -> Response<Full<Bytes>> + Send + Sync>>>;

/// Start an HTTP server forwarding requests to a shared handler while capturing request bodies for assertions.
///
/// # Errors
///
/// Returns an error if the server fails to bind to a local port.
///
/// Oversized bodies yield HTTP 413 and other read failures yield HTTP 400.
/// Neither failure invokes the responder.
pub fn start_mitm_capture()
-> impl Future<Output = io::Result<(SocketAddr, CaptureHandler, ShutdownHandle)>> {
    let handler: CaptureHandler = Arc::new(Mutex::new(Box::new(|_req| {
        let mut response = Response::new(Full::new(Bytes::from_static(b"No handler")));
        *response.status_mut() = hyper::StatusCode::NOT_FOUND;
        response
    })));
    let responder_pool = Arc::clone(&handler);
    let result = serve_loopback(move |request: Request<Incoming>| {
        let shared = Arc::clone(&responder_pool);
        async move {
            let (parts, body) = request.into_parts();
            let bytes = match Limited::new(body, 1_048_576).collect().await {
                Ok(collected) => collected.to_bytes(),
                Err(error) => {
                    let mut rejection = Response::new(Full::new(Bytes::new()));
                    *rejection.status_mut() = if error.is::<http_body_util::LengthLimitError>() {
                        hyper::StatusCode::PAYLOAD_TOO_LARGE
                    } else {
                        hyper::StatusCode::BAD_REQUEST
                    };
                    return rejection;
                }
            };
            let captured = Request::from_parts(parts, bytes);
            let responder = shared
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            (responder)(&captured)
        }
    })
    .map(|(address, join)| (address, handler, ShutdownHandle::new(join)));
    std::future::ready(result)
}
