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

/// Serve requests on an ephemeral loopback port until the task is aborted.
///
/// # Errors
///
/// Returns listener bind and address errors to the test caller.
/// For example, a command test supplies a closure that returns a JSON
/// response and receives both its loopback address and cancellable task.
pub fn serve_loopback<H, F, B>(handler: H) -> io::Result<(SocketAddr, JoinHandle<()>)>
where
    H: Fn(Request<Incoming>) -> F + Send + Sync + 'static,
    F: Future<Output = Response<B>> + Send + 'static,
    B: hyper::body::Body<Data = Bytes> + Send + 'static,
    B::Error: Into<Box<dyn std::error::Error + Send + Sync>>,
{
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    listener.set_nonblocking(true)?;
    let address = listener.local_addr()?;
    let listener = TcpListener::from_std(listener)?;
    let handler = Arc::new(handler);
    let task = tokio::spawn(async move {
        let mut connections = tokio::task::JoinSet::new();
        loop {
            tokio::select! {
                accepted = listener.accept() => {
                    let Ok((stream, _)) = accepted else { break };
                    let handler = Arc::clone(&handler);
                    connections.spawn(async move {
                        let service = service_fn(move |request| {
                            let handler = Arc::clone(&handler);
                            async move { Ok::<_, Infallible>(handler(request).await) }
                        });
                        let _ = auto::Builder::new(TokioExecutor::new())
                            .serve_connection(TokioIo::new(stream), service).await;
                    });
                }
                _ = connections.join_next(), if !connections.is_empty() => {}
            }
        }
    });
    Ok((address, task))
}

/// Running scripted server with request history.
pub struct ScriptedServer {
    /// Bound loopback address.
    pub address: SocketAddr,
    /// Number of requests received.
    pub hits: Arc<AtomicUsize>,
    /// JSON request bodies in arrival order.
    pub requests: Arc<Mutex<Vec<Value>>>,
    /// The server task, aborted when the test ends.
    pub join: JoinHandle<()>,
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
        let script = Arc::new(script);
        let hits = Arc::new(AtomicUsize::new(0));
        let requests = Arc::new(Mutex::new(Vec::new()));
        let count = Arc::clone(&hits);
        let received = Arc::clone(&requests);
        let (address, join) = serve_loopback(move |request| {
            let script = Arc::clone(&script);
            let count = Arc::clone(&count);
            let received = Arc::clone(&received);
            let fallback = fallback.clone();
            async move {
                let ordinal = count.fetch_add(1, Ordering::SeqCst);
                let body = Limited::new(request.into_body(), MAX_REQUEST_BYTES)
                    .collect()
                    .await;
                if let Ok(body) = body
                    && let Ok(value) = serde_json::from_slice(&body.to_bytes())
                {
                    received
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .push(value);
                }
                let reply = script.get(ordinal).cloned().unwrap_or(fallback);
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

    /// Abort and await the listener task after test assertions.
    /// For example, a request using the same client after shutdown fails because
    /// the listener and its active connections have closed.
    pub async fn shutdown(self) {
        self.join.abort();
        let _ = self.join.await;
    }
}
