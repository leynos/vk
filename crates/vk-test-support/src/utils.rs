//! Loopback HTTP adapter for integration tests.
//!
//! The listener and connection lifetime live in the shared scripted server.
//! This module keeps the mutable handler shape used by command tests.

use bytes::Bytes;
use http_body_util::Full;
use hyper::{Request, Response, body::Incoming};
use std::{
    io,
    net::SocketAddr,
    sync::{Arc, Mutex},
};

use crate::scripted_http::serve_loopback;

/// Mutable handler invoked for each incoming request.
pub type Handler = Arc<Mutex<Box<dyn FnMut(&Request<Incoming>) -> Response<Full<Bytes>> + Send>>>;

/// Handle for stopping a listener and all its connections.
pub struct ShutdownHandle {
    /// Shared listener that owns the serving tasks.
    join: crate::scripted_http::Listener,
}

impl ShutdownHandle {
    /// Wrap the task returned by the shared loopback listener.
    #[must_use]
    pub fn new(join: crate::scripted_http::Listener) -> Self {
        Self { join }
    }

    /// Stop accepting requests and close active connections.
    /// For example, `shutdown().await` finishes before the test returns and
    /// leaves no pooled request connection running.
    pub async fn shutdown(self) {
        self.join.shutdown().await;
    }
}

/// Start a loopback server forwarding requests to a shared handler.
///
/// # Errors
///
/// Returns a listener bind or address error.
/// For example, a command test can set the returned handler to answer one
/// GraphQL query and then point `GITHUB_GRAPHQL_URL` at the returned address.
pub fn start_mitm() -> impl Future<Output = io::Result<(SocketAddr, Handler, ShutdownHandle)>> {
    let handler: Handler = Arc::new(Mutex::new(Box::new(|_req| {
        let mut response = Response::new(Full::new(Bytes::from_static(b"No handler")));
        *response.status_mut() = hyper::StatusCode::NOT_FOUND;
        response
    })));
    let shared = Arc::clone(&handler);
    let result = serve_loopback(move |request| {
        let shared = Arc::clone(&shared);
        async move {
            let mut responder = shared
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            (responder)(&request)
        }
    })
    .map(|(address, join)| (address, handler, ShutdownHandle::new(join)));
    std::future::ready(result)
}
