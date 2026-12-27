//! Local HTTP stub for process tests that need to observe requests.
//!
//! The stub records the request line of every connection and answers with a
//! 500 so a test can distinguish "the merge succeeded and the client ran" from
//! "configuration failed before any request". Dropping the stub wakes the
//! accept loop and joins its worker.

use http_body_util::Full;
use hyper::{Response, StatusCode, body::Bytes};
use std::sync::{Arc, Mutex};
use vk::test_utils::scripted_http::ProcessListener;

/// Local HTTP stub that records the request line of every connection it accepts.
pub struct StubServer {
    _listener: ProcessListener,
    url: String,
    request_lines: Arc<Mutex<Vec<String>>>,
}

impl StubServer {
    /// Bind an ephemeral loopback port and answer every request with a 500.
    ///
    /// # Panics
    ///
    /// Panics when the loopback listener cannot bind or report its address.
    pub fn start() -> Self {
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
                recorded.lock().expect("record request line").push(line);
                let mut response = Response::new(Full::new(Bytes::new()));
                *response.status_mut() = StatusCode::INTERNAL_SERVER_ERROR;
                response
            }
        })
        .expect("start process stub");
        Self {
            url: format!("http://{}", listener.address),
            _listener: listener,
            request_lines,
        }
    }

    /// Request lines received so far.
    ///
    /// # Panics
    ///
    /// Panics when the request log mutex is poisoned.
    pub fn requests(&self) -> Vec<String> {
        self.request_lines.lock().expect("stub request log").clone()
    }

    /// Base URL of the stub server.
    pub fn url(&self) -> &str {
        &self.url
    }
}
