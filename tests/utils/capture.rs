//! Body capture for integrations that inspect outgoing requests.

use super::utils::ShutdownHandle;
use bytes::Bytes;
use http_body_util::{BodyExt, Full, Limited};
use hyper::{Request, Response, body::Incoming};
use std::{
    io,
    net::SocketAddr,
    sync::{Arc, Mutex},
};
use vk_test_support::scripted_http::serve_loopback;

/// Shared handler type for capturing request bodies.
pub type CaptureHandler =
    Arc<Mutex<Box<dyn Fn(&Request<Bytes>) -> Response<Full<Bytes>> + Send + Sync>>>;

/// Start an HTTP server forwarding requests to a shared handler while capturing request bodies for assertions.
///
/// # Errors
///
/// Returns an error if the server fails to bind to a local port.
///
/// # Panics
///
/// Panics if the default response cannot be constructed.
pub fn start_mitm_capture()
-> impl Future<Output = io::Result<(SocketAddr, CaptureHandler, ShutdownHandle)>> {
    let handler: CaptureHandler = Arc::new(Mutex::new(Box::new(|_req| {
        let mut response = Response::new(Full::new(Bytes::from_static(b"No handler")));
        *response.status_mut() = hyper::StatusCode::NOT_FOUND;
        response
    })));
    let shared = Arc::clone(&handler);
    let result = serve_loopback(move |request: Request<Incoming>| {
        let shared = Arc::clone(&shared);
        async move {
            let (parts, body) = request.into_parts();
            let bytes = Limited::new(body, 1_048_576)
                .collect()
                .await
                .map_or_else(|_| Bytes::new(), http_body_util::Collected::to_bytes);
            let request = Request::from_parts(parts, bytes);
            let responder = shared
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            (responder)(&request)
        }
    })
    .map(|(address, join)| (address, handler, ShutdownHandle::new(join)));
    std::future::ready(result)
}
