//! Loopback HTTP server and shutdown handle for integration tests.

use bytes::Bytes;
use cap_std::ambient_authority;
use cap_std::fs::Dir;
use http_body_util::Full;
use hyper::{Request, Response, body::Incoming, service::service_fn};
use hyper_util::{rt::TokioExecutor, server::conn::auto};
use serde_json::Value;
use std::io::ErrorKind;
use std::path::Path;
use std::{
    net::SocketAddr,
    sync::{Arc, Mutex},
};
use tokio::{net::TcpListener, sync::oneshot, task::JoinHandle};

/// Shared handler type invoked for each incoming request.
pub type Handler = Arc<Mutex<Box<dyn FnMut(&Request<Incoming>) -> Response<Full<Bytes>> + Send>>>;

/// Handle returned by [`start_mitm`] for shutting down the server.
pub struct ShutdownHandle {
    join: JoinHandle<()>,
    stop: oneshot::Sender<()>,
}

impl ShutdownHandle {
    /// Create a shutdown handle for a running loopback server.
    pub(super) fn new(join: JoinHandle<()>, stop: oneshot::Sender<()>) -> Self {
        Self { join, stop }
    }

    /// Signal the server to stop and await shutdown.
    pub async fn shutdown(self) {
        let _ = self.stop.send(());
        let _ = self.join.await;
    }
}

/// Start an HTTP server forwarding requests to a shared handler.
///
/// # Errors
///
/// Returns an error if the server fails to bind to a local port.
///
/// # Panics
///
/// Panics if the default response cannot be constructed.
pub async fn start_mitm() -> Result<(SocketAddr, Handler, ShutdownHandle), std::io::Error> {
    let handler: Handler = Arc::new(Mutex::new(Box::new(|_req| {
        Response::builder()
            .status(404)
            .body(Full::from("No handler"))
            .expect("failed to create default response")
    })));
    let handler_clone = handler.clone();

    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    let (tx, mut rx) = oneshot::channel();

    let join = tokio::spawn(async move {
        let builder = auto::Builder::new(TokioExecutor::new());
        loop {
            tokio::select! {
                res = listener.accept() => match res {
                    Ok((stream, _)) => {
                        let io = hyper_util::rt::TokioIo::new(stream);
                        let h = handler_clone.clone();
                        let service = service_fn(move |req: Request<Incoming>| {
                            let mut f = h.lock().expect("lock handler in service");
                            let resp = (f)(&req);
                            async move { Ok::<_, std::convert::Infallible>(resp) }
                        });
                        let builder = builder.clone();
                        tokio::spawn(async move {
                            let conn = builder.serve_connection(io, service);
                            let _ = conn.await;
                        });
                    }
                    Err(e) => {
                        eprintln!("accept error: {e}");
                        match e.kind() {
                            ErrorKind::ConnectionAborted
                            | ErrorKind::ConnectionReset
                            | ErrorKind::Interrupted
                            | ErrorKind::WouldBlock => {}
                            _ => break,
                        }
                    }
                },
                _ = &mut rx => break,
            }
        }
    });

    Ok((addr, handler, ShutdownHandle::new(join, tx)))
}
/// Read and parse a GraphQL transcript as JSON Lines.
///
/// Each line written by `--transcript` is one JSON object holding the
/// operation name, HTTP status, request payload, and response excerpt.
///
/// # Panics
///
/// Panics if the transcript cannot be read or contains invalid JSON.
#[allow(
    dead_code,
    reason = "shared helper used by resolve transcript tests only"
)]
pub fn read_transcript(path: &Path) -> Vec<Value> {
    let name = path.file_name().expect("transcript path has a file name");
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let contents = Dir::open_ambient_dir(parent, ambient_authority())
        .expect("open transcript directory")
        .read_to_string(name)
        .expect("read transcript");
    contents
        .lines()
        .map(|line| serde_json::from_str(line).expect("parse transcript entry"))
        .collect()
}

/// Assert transcript entries record the expected operations in order.
///
/// # Panics
///
/// Panics when the recorded operations differ from `expected`, or when an
/// entry did not record a `200` HTTP outcome.
#[allow(
    dead_code,
    reason = "shared helper used by resolve transcript tests only"
)]
pub fn assert_transcript_operations(entries: &[Value], expected: &[&str]) {
    let operations: Vec<&str> = entries
        .iter()
        .map(|entry| {
            entry
                .get("operation")
                .and_then(Value::as_str)
                .expect("transcript entry names its operation")
        })
        .collect();
    assert_eq!(operations, expected, "unexpected transcript operations");
    for entry in entries {
        assert_eq!(
            entry.get("status").and_then(Value::as_u64),
            Some(200),
            "transcript entry must record a successful HTTP outcome: {entry}"
        );
    }
}

const _: fn(SocketAddr) -> Command = vk_cmd;
