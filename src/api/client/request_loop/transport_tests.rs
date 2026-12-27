//! Socket-free contract tests for retry selection and response metadata.

use super::{
    NoopObserver, RetryPolicy, SingleAttemptError, run_payload_once, run_payload_with_transport,
};
use crate::api::GraphQlError;
use crate::api::RetryConfig;
use crate::api::client::port::{
    GraphQlHttpResponse, GraphQlRequest, GraphQlTransport, GraphQlTransportError,
};
use http::HeaderMap;
use hyper::body::Bytes;
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::sync::{
    Mutex,
    atomic::{AtomicUsize, Ordering},
};
use std::time::Duration;

/// Capture completed responses through the caller-selected observation port.
#[derive(Default)]
struct RecordingObserver(Mutex<Vec<(u16, HeaderMap)>>);

impl super::ResponseObserver for RecordingObserver {
    async fn observe(&self, _payload: &Value, _operation: &str, response: &GraphQlHttpResponse) {
        self.0
            .lock()
            .expect("observer lock")
            .push((response.status(), response.headers().clone()));
    }
}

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
    ) -> Result<GraphQlHttpResponse, GraphQlTransportError<GraphQlError>> {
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
    async fn send(
        &self,
        _request: GraphQlRequest<'_>,
    ) -> Result<GraphQlHttpResponse, GraphQlTransportError<Self::Error>> {
        Err(GraphQlTransportError::new(AdmissionError::Deferred))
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

/// One bounded read request reused across retry-policy cases.
fn request(payload: &Value) -> GraphQlRequest<'_> {
    GraphQlRequest {
        payload,
        operation: "Read",
        timeout: Duration::from_secs(1),
    }
}

#[tokio::test]
async fn single_attempt_preserves_the_adapter_error() {
    let payload = json!({"query": "query Read { viewer { login } }", "operationName": "Read"});
    let result: Result<(Value, HeaderMap), _> =
        run_payload_once(&RefusedTransport, &NoopObserver, request(&payload)).await;

    assert!(
        matches!(
            result,
            Err(SingleAttemptError::Transport(GraphQlTransportError {
                error: AdmissionError::Deferred,
                response: None
            }))
        ),
        "an admission refusal must stay typed and must not become a GraphQL error"
    );
}

#[rstest::rstest]
#[case(403, r#"{"errors":[{"message":"forbidden"}]}"#)]
#[case(200, "malformed envelope")]
#[tokio::test]
async fn failed_completed_attempt_retains_headers_for_the_caller(
    #[case] status: u16,
    #[case] body: &str,
) {
    let mut headers = HeaderMap::new();
    headers.insert("x-ratelimit-remaining", "17".parse().expect("quota header"));
    let transport = ScriptedTransport::new(vec![response(status, body, headers)]);
    let observer = RecordingObserver::default();
    let payload = json!({"query": "query Read { viewer { login } }", "operationName": "Read"});
    let result: Result<(Value, HeaderMap), _> =
        run_payload_once(&transport, &observer, request(&payload)).await;
    let error = result.expect_err("invalid response must fail");
    let received = error
        .response()
        .expect("response headers must survive decoding failure");
    assert_eq!(received.status, status, "original status must survive");
    assert_eq!(
        received
            .headers
            .get("x-ratelimit-remaining")
            .expect("quota header"),
        "17",
        "original quota headers must survive"
    );
    let observations = observer.0.lock().expect("observer lock");
    assert_eq!(
        observations.len(),
        1,
        "injected observer must see one attempt"
    );
    assert_eq!(
        observations.first().expect("one observed attempt").0,
        status,
        "observer must see original status"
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
        request(&payload),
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
        request(&payload),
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

/// Yield before classification to model an asynchronous transcript sink.
struct YieldingObserver;

impl super::ResponseObserver for YieldingObserver {
    async fn observe(&self, _payload: &Value, _operation: &str, response: &GraphQlHttpResponse) {
        assert_eq!(
            response.observed(),
            std::time::UNIX_EPOCH,
            "retain the original observation"
        );
        tokio::task::yield_now().await;
    }
}

#[tokio::test]
async fn scripted_response_does_not_use_a_stale_header_clock() {
    let mut headers = HeaderMap::new();
    headers.insert("x-ratelimit-remaining", http::HeaderValue::from_static("0"));
    headers.insert("x-ratelimit-reset", http::HeaderValue::from_static("31"));
    let response = GraphQlHttpResponse::from_parts_at(
        429,
        headers,
        Bytes::from_static(b"{}"),
        std::time::UNIX_EPOCH,
    )
    .expect("bounded rate-limit response");
    let transport = ScriptedTransport::new(vec![response]);
    let payload = json!({"query":"query Read { viewer { login } }"});
    let error = run_payload_once::<_, _, Value>(&transport, &YieldingObserver, request(&payload))
        .await
        .expect_err("a rate limit must be reported");
    assert!(
        matches!(
            error,
            SingleAttemptError::Protocol {
                error: GraphQlError::RateLimit {
                    retry_after_seconds: Some(0),
                    ..
                },
                ..
            }
        ),
        "the absolute reset expired long before classification: {error:?}"
    );
    assert_eq!(
        transport.calls(),
        1,
        "classification cannot send a second request"
    );
}
