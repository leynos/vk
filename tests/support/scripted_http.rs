//! One bounded, scripted HTTP server for GraphQL and command tests.
//!
//! Consumers supply response bodies and inspect parsed request payloads.
//! Protocol edge cases such as a silent socket or truncated body use their
//! own server because the failure itself is the scenario under test.

use std::{
    convert::Infallible,
    future::Future,
    io,
    net::SocketAddr,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};

use http_body_util::{BodyExt, Full, Limited};
use hyper::{
    Request, Response, StatusCode,
    body::{Bytes, Incoming},
    service::service_fn,
};
use hyper_util::{
    rt::{TokioExecutor, TokioIo},
    server::conn::auto,
};
use serde_json::Value;
use tokio::{net::TcpListener, task::JoinHandle};

/// Bound for a test request body, matching the one MiB production boundary.
const MAX_REQUEST_BYTES: usize = 1_048_576;

/// One response selected by ordinal request number.
#[derive(Clone)]
pub struct ScriptedReply {
    /// HTTP status returned to the client.
    pub status: StatusCode,
    /// Response body sent to the client.
    pub body: String,
    /// Content type sent with the response.
    pub content_type: &'static str,
}

impl ScriptedReply {
    /// Make a JSON response with the supplied status and body.
    ///
    /// # Examples
    ///
    /// `ScriptedReply::json(200, r#"{"data":{}}"#)` prepares a successful
    /// JSON response.
    pub fn json(status: u16, body: impl Into<String>) -> Self {
        Self {
            status: StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR),
            body: body.into(),
            content_type: "application/json; charset=utf-8",
        }
    }
}

/// Own the listener and signal cancellation when the fixture goes out of scope.
pub struct Listener {
    /// Signal the listener to stop accepting requests.
    stop: tokio::sync::oneshot::Sender<()>,
    /// Own the listener and its connection set.
    task: JoinHandle<()>,
}

impl Listener {
    /// Close the listener and await all connection tasks.
    /// For example, `listener.shutdown().await` also closes pooled sockets.
    ///
    /// # Panics
    ///
    /// Resumes a failed responder assertion in the calling test.
    pub async fn shutdown(self) {
        let _stop_result = self.stop.send(());
        propagate(self.task.await);
    }
}

/// Never turn a responder assertion into an apparently successful test.
fn propagate(result: Result<(), tokio::task::JoinError>) {
    if let Err(error) = result
        && error.is_panic()
    {
        std::panic::resume_unwind(error.into_panic());
    }
}

/// Serve requests on an ephemeral loopback port until shutdown.
///
/// # Errors
///
/// Returns listener bind and address errors to the test caller.
/// For example, a command test supplies a closure that returns a JSON
/// response and receives both its loopback address and cancellable task.
pub fn serve_loopback<H, F, B>(handler: H) -> io::Result<(SocketAddr, Listener)>
where
    H: Fn(Request<Incoming>) -> F + Send + Sync + 'static,
    F: Future<Output = Response<B>> + Send + 'static,
    B: hyper::body::Body<Data = Bytes> + Send + 'static,
    B::Error: Into<Box<dyn std::error::Error + Send + Sync>>,
{
    let socket = std::net::TcpListener::bind("127.0.0.1:0")?;
    socket.set_nonblocking(true)?;
    let address = socket.local_addr()?;
    let listener = TcpListener::from_std(socket)?;
    let shared = Arc::new(handler);
    let (stop, mut stopped) = tokio::sync::oneshot::channel();
    let task = tokio::spawn(async move {
        let mut connections = tokio::task::JoinSet::new();
        loop {
            tokio::select! {
                _ = &mut stopped => break,
                accepted = listener.accept() => {
                    let Ok((stream, _)) = accepted else { break };
                    let connection = Arc::clone(&shared);
                    connections.spawn(async move {
                        let service = service_fn(move |request| {
                            let respond = Arc::clone(&connection);
                            async move { Ok::<_, Infallible>(respond(request).await) }
                        });
                        drop(auto::Builder::new(TokioExecutor::new())
                            .serve_connection(TokioIo::new(stream), service).await);
                    });
                }
                Some(result) = connections.join_next(), if !connections.is_empty() => propagate(result),
            }
        }
        connections.abort_all();
        while let Some(result) = connections.join_next().await {
            propagate(result);
        }
    });
    Ok((address, Listener { stop, task }))
}

/// Distinguish malformed JSON from a request that exceeds the fixture budget.
async fn capture(request: Request<Incoming>) -> Result<Value, StatusCode> {
    let body = Limited::new(request.into_body(), MAX_REQUEST_BYTES)
        .collect()
        .await
        .map_err(|error| {
            if error.is::<http_body_util::LengthLimitError>() {
                StatusCode::PAYLOAD_TOO_LARGE
            } else {
                StatusCode::BAD_REQUEST
            }
        })?
        .to_bytes();
    if body.is_empty() {
        return Ok(Value::Null);
    }
    serde_json::from_slice(&body).map_err(|_| StatusCode::BAD_REQUEST)
}

/// Running scripted server with request history.
pub struct ScriptedServer {
    /// Bound loopback address.
    pub address: SocketAddr,
    /// Number of requests received.
    pub hits: Arc<AtomicUsize>,
    /// JSON bodies in request order, with null for pending or invalid bodies.
    pub requests: Arc<Mutex<Vec<Value>>>,
    /// The server task, aborted when the test ends.
    pub join: Listener,
}

impl ScriptedServer {
    /// Start a response script, answering empty JSON when exhausted.
    ///
    /// # Errors
    ///
    /// Returns the listener bind or address error.
    /// For example, a script containing one 503 response returns that status
    /// for the first request and an empty JSON response for later requests.
    pub fn start(script: Vec<ScriptedReply>) -> io::Result<Self> {
        Self::start_with_fallback(script, ScriptedReply::json(200, "{}"))
    }

    /// Start a script whose exhausted responses use a specified fallback.
    ///
    /// # Errors
    ///
    /// Returns the listener bind or address error. For example, a 503
    /// fallback preserves that status across a client's retry attempts.
    pub fn start_with_fallback(
        script: Vec<ScriptedReply>,
        fallback: ScriptedReply,
    ) -> io::Result<Self> {
        let replies = Arc::new(script);
        let hits = Arc::new(AtomicUsize::new(0));
        let requests = Arc::new(Mutex::new(Vec::new()));
        let count = Arc::clone(&hits);
        let received = Arc::clone(&requests);
        let (address, join) = serve_loopback(move |request| {
            let steps = Arc::clone(&replies);
            let counter = Arc::clone(&count);
            let history = Arc::clone(&received);
            let exhausted = fallback.clone();
            async move {
                // Reserve a slot before reading so a slower first body cannot
                // move behind a later request in the capture log.
                let ordinal = {
                    let mut log = history
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    let index = log.len();
                    log.push(Value::Null);
                    counter.fetch_add(1, Ordering::SeqCst);
                    index
                };
                let value = match capture(request).await {
                    Ok(value) => value,
                    Err(status) => {
                        let mut response = Response::new(Full::new(Bytes::new()));
                        *response.status_mut() = status;
                        return response;
                    }
                };
                if let Some(slot) = history
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .get_mut(ordinal)
                {
                    *slot = value;
                }
                let reply = steps.get(ordinal).cloned().unwrap_or(exhausted);
                Response::builder()
                    .status(reply.status)
                    .header("Content-Type", reply.content_type)
                    .body(Full::new(Bytes::from(reply.body)))
                    .unwrap_or_else(|_| Response::new(Full::new(Bytes::new())))
            }
        })?;
        Ok(Self {
            address,
            hits,
            requests,
            join,
        })
    }

    /// Base URL for an HTTP client under test.
    /// For example, a listener on port 1234 returns `http://127.0.0.1:1234`.
    #[must_use]
    pub fn url(&self) -> String {
        format!("http://{}", self.address)
    }

    /// Number of requests accepted so far.
    /// For example, this returns two after two client requests complete.
    #[must_use]
    pub fn hits(&self) -> usize {
        self.hits.load(Ordering::SeqCst)
    }

    /// Parsed JSON request bodies in arrival order.
    /// For example, a POST carrying `{"query":"x"}` adds that object to the list.
    #[must_use]
    pub fn requests(&self) -> Vec<Value> {
        self.requests
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Stop the listener and await all connections after test assertions.
    /// For example, a request using the same client after shutdown fails because
    /// the listener and its active connections have closed.
    pub async fn shutdown(self) {
        self.join.shutdown().await;
    }
}

/// Drive the same listener on a private runtime while a test blocks on a CLI.
pub struct ProcessListener {
    /// Loopback address to pass to the child process.
    pub address: SocketAddr,
    /// Signal the listener to stop accepting requests.
    stop: Option<tokio::sync::oneshot::Sender<()>>,
    /// Drive the runtime until shutdown completes.
    worker: Option<std::thread::JoinHandle<()>>,
}

impl ProcessListener {
    /// Start a server that outlives synchronous child process calls.
    /// For example, `ProcessListener::start(handler)?` serves until dropped.
    ///
    /// # Errors
    ///
    /// Returns runtime, socket or worker creation errors.
    pub fn start<H, F, B>(handler: H) -> io::Result<Self>
    where
        H: Fn(Request<Incoming>) -> F + Send + Sync + 'static,
        F: Future<Output = Response<B>> + Send + 'static,
        B: hyper::body::Body<Data = Bytes> + Send + 'static,
        B::Error: Into<Box<dyn std::error::Error + Send + Sync>>,
    {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let (address, listener) = {
            let _guard = runtime.enter();
            serve_loopback(handler)?
        };
        let (stop, stopped) = tokio::sync::oneshot::channel();
        let worker = std::thread::Builder::new().spawn(move || {
            runtime.block_on(async {
                let _stop_result = stopped.await;
                listener.shutdown().await;
            });
        })?;
        Ok(Self {
            address,
            stop: Some(stop),
            worker: Some(worker),
        })
    }
}

impl Drop for ProcessListener {
    fn drop(&mut self) {
        drop(self.stop.take());
        let Some(worker) = self.worker.take() else {
            return;
        };
        if let Err(payload) = worker.join()
            && !std::thread::panicking()
        {
            std::panic::resume_unwind(payload);
        }
    }
}
