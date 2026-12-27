//! Asynchronous MITM fixture used by resolve timeout integration tests.

use super::utils::ShutdownHandle;
use bytes::Bytes;
use futures::future::BoxFuture;
use http_body_util::Full;
use hyper::{Request, Response, body::Incoming};
use std::{
    io,
    net::SocketAddr,
    sync::{Arc, Mutex},
};
use vk::test_utils::scripted_http::serve_loopback;

/// Shared asynchronous handler type invoked for each incoming request.
type AsyncHandler = Arc<
    Mutex<Box<dyn FnMut(Request<Incoming>) -> BoxFuture<'static, Response<Full<Bytes>>> + Send>>,
>;

/// Start an HTTP server forwarding requests to an asynchronous shared handler.
///
/// # Errors
///
/// Returns an error if the server fails to bind to a local port.
///
/// # Panics
///
/// Panics if the default response cannot be constructed.
pub(super) fn start_async_mitm()
-> impl Future<Output = io::Result<(SocketAddr, AsyncHandler, ShutdownHandle)>> {
    let handler: AsyncHandler = Arc::new(Mutex::new(Box::new(|_req| {
        Box::pin(async {
            let mut response = Response::new(Full::new(Bytes::from_static(b"No handler")));
            *response.status_mut() = hyper::StatusCode::NOT_FOUND;
            response
        })
    })));
    let responder_pool = Arc::clone(&handler);
    let result = serve_loopback(move |request| {
        let shared = Arc::clone(&responder_pool);
        async move {
            let future = {
                let mut responder = shared
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                (responder)(request)
            };
            future.await
        }
    })
    .map(|(address, join)| (address, handler, ShutdownHandle::new(join)));
    std::future::ready(result)
}
