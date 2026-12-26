//! Socket-free contract tests for retry selection and response metadata.

use super::{
    NoopObserver, RetryPolicy, SingleAttemptError, run_payload_once, run_payload_with_transport,
};
use crate::api::GraphQlError;
use crate::api::RetryConfig;
use crate::api::client::port::{GraphQlHttpResponse, GraphQlRequest, GraphQlTransport};
use http::HeaderMap;
use hyper::body::Bytes;
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::sync::{
    Mutex,
    atomic::{AtomicUsize, Ordering},
};
use std::time::Duration;

/// Script one response per transport attempt without opening a socket.
struct ScriptedTransport {
    responses: Mutex<VecDeque<GraphQlHttpResponse>>,
    calls: AtomicUsize,
}

impl ScriptedTransport {
    /// Create a transport with the supplied response sequence.
    fn new(responses: Vec<GraphQlHttpResponse>) -> Self {
        Self {
            responses: Mutex::new(responses.into()),
            calls: AtomicUsize::new(0),
        }
    }

    /// Return the observed number of sends.
    fn calls(&self) -> usize {
        self.calls.load(Ordering::Relaxed)
    }
}

impl GraphQlTransport for ScriptedTransport {
    type Error = GraphQlError;

    #[expect(
        clippy::unused_async_trait_impl,
        reason = "the scripted port has no I/O to await"
    )]
    async fn send(
        &self,
        _request: GraphQlRequest<'_>,
    ) -> Result<GraphQlHttpResponse, GraphQlError> {
        self.calls.fetch_add(1, Ordering::Relaxed);
        Ok(self
            .responses
            .lock()
            .expect("script lock")
            .pop_front()
            .expect("script response"))
    }
}

/// A caller-owned admission failure that must not become a network error.
#[derive(Debug, PartialEq, Eq)]
enum AdmissionError {
    /// The quota ledger refused to admit the attempt.
    Deferred,
}

/// Refuse every attempt before any HTTP exchange.
struct RefusedTransport;

impl GraphQlTransport for RefusedTransport {
    type Error = AdmissionError;

    #[expect(
        clippy::unused_async_trait_impl,
        reason = "admission refuses before network I/O"
    )]
    async fn send(&self, _request: GraphQlRequest<'_>) -> Result<GraphQlHttpResponse, Self::Error> {
        Err(AdmissionError::Deferred)
    }
}

/// Build a bounded response through the same port constructor as adapters.
fn response(status: u16, body: &str, headers: HeaderMap) -> GraphQlHttpResponse {
    GraphQlHttpResponse::from_parts(status, headers, Bytes::copy_from_slice(body.as_bytes()))
        .expect("bounded fixture")
}

/// Retry settings with no delays or jitter for deterministic policy assertions.
fn retry() -> RetryConfig {
    RetryConfig {
        attempts: 1,
        base_delay: Duration::ZERO,
        request_timeout: Duration::from_secs(1),
        jitter: false,
    }
}

#[tokio::test]
async fn single_attempt_preserves_the_adapter_error() {
    let payload = json!({"query": "query Read { viewer { login } }", "operationName": "Read"});
    let result: Result<(Value, HeaderMap), _> = run_payload_once(
        &RefusedTransport,
        &NoopObserver,
        &payload,
        "Read",
        Duration::from_secs(1),
    )
    .await;

    assert!(
        matches!(
            result,
            Err(SingleAttemptError::Transport(AdmissionError::Deferred))
        ),
        "an admission refusal must stay typed and must not become a GraphQL error"
    );
}

#[tokio::test]
async fn none_policy_sends_a_read_only_once() {
    let transport = ScriptedTransport::new(vec![
        response(503, "unavailable", HeaderMap::new()),
        response(
            200,
            r#"{"data":{"viewer":{"login":"ok"}}}"#,
            HeaderMap::new(),
        ),
    ]);
    let payload = json!({"query": "query Read { viewer { login } }", "operationName": "Read"});
    let result: Result<(Value, HeaderMap), _> = run_payload_with_transport(
        &transport,
        &NoopObserver,
        &payload,
        "Read",
        RetryPolicy::None {
            request_timeout: Duration::from_secs(1),
        },
    )
    .await;
    assert!(
        matches!(result, Err(GraphQlError::HttpStatus { status: 503, .. })),
        "None must return the first HTTP error without replaying"
    );
    assert_eq!(transport.calls(), 1, "None must send exactly one attempt");
}

#[tokio::test]
async fn read_retry_preserves_response_headers() {
    let mut headers = HeaderMap::new();
    headers.insert("x-ratelimit-remaining", "42".parse().expect("header value"));
    let transport = ScriptedTransport::new(vec![
        response(503, "unavailable", HeaderMap::new()),
        response(200, r#"{"data":{"viewer":{"login":"ok"}}}"#, headers),
    ]);
    let payload = json!({"query": "query Read { viewer { login } }", "operationName": "Read"});
    let (data, returned): (Value, HeaderMap) = run_payload_with_transport(
        &transport,
        &NoopObserver,
        &payload,
        "Read",
        RetryPolicy::ReadQueries(retry()),
    )
    .await
    .expect("retry read query");
    assert_eq!(
        transport.calls(),
        2,
        "read policy must replay the transient request once"
    );
    assert_eq!(
        data.get("viewer").and_then(|viewer| viewer.get("login")),
        Some(&Value::String("ok".into())),
        "the decoded data should come from retry"
    );
    assert_eq!(
        returned.get("x-ratelimit-remaining").expect("rate header"),
        "42",
        "caller must receive the final response's quota headers"
    );
}
