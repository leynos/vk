//! Local HTTP stub for process tests that need to observe requests.
//!
//! The stub records the request line of every connection and answers with a
//! 500 so a test can distinguish "the merge succeeded and the client ran" from
//! "configuration failed before any request".

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::thread;

/// Local HTTP stub that records the request line of every connection it accepts.
pub struct StubServer {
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
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind the stub server");
        let url = format!("http://{}", listener.local_addr().expect("stub address"));
        let request_lines = Arc::new(Mutex::new(Vec::new()));
        let recorded = Arc::clone(&request_lines);
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut reader = BufReader::new(stream);
                let mut first = String::new();
                if reader.read_line(&mut first).is_err() {
                    continue;
                }
                recorded
                    .lock()
                    .expect("stub request log")
                    .push(first.trim_end().to_owned());
                // Drain the headers so the client sees a well-formed exchange.
                let mut line = String::new();
                while reader.read_line(&mut line).is_ok_and(|read| read > 2) {
                    line.clear();
                }
                // The client may already have gone; there is nobody to tell.
                drop(reader.get_mut().write_all(
                    b"HTTP/1.1 500 Internal Server Error\r\ncontent-length: 0\r\nconnection: close\r\n\r\n",
                ));
            }
        });
        Self { url, request_lines }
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
