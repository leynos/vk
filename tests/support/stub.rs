//! Local HTTP stub for process tests that need to observe requests.
//!
//! The stub records each request line and body and answers with a
//! 500 so a test can distinguish "the merge succeeded and the client ran" from
//! "configuration failed before any request". Dropping the stub wakes the
//! accept loop and joins its worker.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

fn read_body(reader: &mut BufReader<TcpStream>) -> Vec<u8> {
    let mut line = String::new();
    let mut body_len = 0;
    while reader.read_line(&mut line).is_ok_and(|read| read > 2) {
        if let Some((name, value)) = line.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            body_len = value.trim().parse::<usize>().unwrap_or(0).min(64 * 1024);
        }
        line.clear();
    }
    let mut body = vec![0; body_len];
    if reader.read_exact(&mut body).is_ok() {
        body
    } else {
        Vec::new()
    }
}

/// Local HTTP stub that records the request line of every connection it accepts.
pub struct StubServer {
    address: SocketAddr,
    url: String,
    request_lines: Arc<Mutex<Vec<String>>>,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl StubServer {
    /// Bind an ephemeral loopback port and answer every request with a 500.
    ///
    /// # Panics
    ///
    /// Panics when the loopback listener cannot bind or report its address.
    pub fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind the stub server");
        let address = listener.local_addr().expect("stub address");
        let url = format!("http://{address}");
        let request_lines = Arc::new(Mutex::new(Vec::new()));
        let recorded = Arc::clone(&request_lines);
        let stop = Arc::new(AtomicBool::new(false));
        let worker_stop = Arc::clone(&stop);
        let worker = thread::spawn(move || {
            for stream in listener.incoming() {
                if worker_stop.load(Ordering::Relaxed) {
                    break;
                }
                let Ok(stream) = stream else {
                    continue;
                };
                // Bound the read so shutdown also completes after an
                // incomplete request.
                let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                let mut reader = BufReader::new(stream);
                let mut first = String::new();
                if reader.read_line(&mut first).is_err() {
                    continue;
                }
                let body = read_body(&mut reader);
                recorded.lock().expect("stub request log").push(format!(
                    "{}\n{}",
                    first.trim_end(),
                    String::from_utf8_lossy(&body)
                ));
                // The client may already have gone; there is nobody to tell.
                drop(reader.get_mut().write_all(
                    b"HTTP/1.1 500 Internal Server Error\r\ncontent-length: 0\r\nconnection: close\r\n\r\n",
                ));
            }
        });
        Self {
            address,
            url,
            request_lines,
            stop,
            worker: Some(worker),
        }
    }

    /// Request records received so far, each with a line and bounded body.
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

impl Drop for StubServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        // Waking the blocking accept lets the worker observe the stop flag.
        let _ = TcpStream::connect(self.address);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}
