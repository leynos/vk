//! Local HTTP stub for process tests that need to observe requests.
//!
//! The stub records the request line of every connection and answers with a
//! 500 so a test can distinguish "the merge succeeded and the client ran" from
//! "configuration failed before any request". Dropping the stub wakes the
//! accept loop and joins its worker.

use crate::scripted_http::ProcessListener;
use http_body_util::Full;
use hyper::{Response, StatusCode, body::Bytes};
use std::sync::{Arc, Mutex};

/// Local HTTP stub that records the request line of every connection it accepts.
pub struct StubServer {
    /// Listener and its owned connection tasks.
    _listener: ProcessListener,
    /// Base URL supplied to the child process.
    url: String,
    /// Request lines recorded in arrival order.
    request_lines: Arc<Mutex<Vec<String>>>,
}

impl StubServer {
    /// Bind an ephemeral loopback port and answer every request with a 500.
    ///
    /// # Errors
    ///
    /// Returns an error when the loopback listener cannot bind or report its address.
    pub fn start() -> std::io::Result<Self> {
        let request_lines = Arc::new(Mutex::new(Vec::new()));
        let recorded = Arc::clone(&request_lines);
        let listener = ProcessListener::start(move |request| {
            let recorded = Arc::clone(&recorded);
            async move {
                let line = format!(
                    "{} {} {:?}",
                    request.method(),
                    request.uri(),
                    request.version()
                );
                recorded
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .push(line);
                let mut response = Response::new(Full::new(Bytes::new()));
                *response.status_mut() = StatusCode::INTERNAL_SERVER_ERROR;
                response
            }
        })?;
        Ok(Self {
            url: format!("http://{}", listener.address),
            _listener: listener,
            request_lines,
        })
    }

    /// Request lines received so far.
    ///
    #[must_use]
    pub fn requests(&self) -> Vec<String> {
        self.request_lines
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Base URL of the stub server.
    #[must_use]
    pub fn url(&self) -> &str {
        &self.url
    }
}
