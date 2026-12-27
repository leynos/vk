//! Loopback behavioural tests for the GraphQL HTTP transport.

use crate::api::client::port::{AttemptOutcome, AttemptRecorder};
use crate::api::client::{ClientRecording, Endpoint, Token};
use crate::api::{GraphQLClient, RetryConfig};
use crate::bounded_http::MAX_RESPONSE_BODY_BYTES;
use crate::test_utils::scripted_http::serve_loopback;
use futures::{StreamExt, future::join_all};
use http_body_util::{BodyExt, Full, StreamBody};
use hyper::{
    Request, Response, StatusCode,
    body::{Bytes, Frame, Incoming},
};
use serde_json::{Value, json};
use std::{
    convert::Infallible,
    future::Future,
    net::SocketAddr,
    sync::{Arc, Mutex},
};
use tokio::time::{Duration, sleep};

/// Caller-owned recorder used to prove assembly selects the attempt sink.
struct RecordingAttempts(Arc<Mutex<Vec<AttemptOutcome>>>);

impl AttemptRecorder for RecordingAttempts {
    fn record(&self, _started_at: tokio::time::Instant, outcome: AttemptOutcome) {
        self.0.lock().expect("attempt recorder lock").push(outcome);
    }
}

#[tokio::test]
async fn transport_uses_the_injected_attempt_recorder() {
    let (address, server_task) = start_loopback_server(|_request| async {
        Ok::<_, Infallible>(Response::new(body(r#"{"data":{}}"#)))
    });
    let recorded = Arc::new(Mutex::new(Vec::new()));
    let client = GraphQLClient::from_parts(
        Endpoint::new(&format!("http://{address}")).expect("loopback endpoint"),
        super::super::helpers::build_headers(&Token::new("token")).expect("request headers"),
        RetryConfig::default(),
        ClientRecording {
            transcript: None,
            attempts: Box::new(RecordingAttempts(Arc::clone(&recorded))),
        },
    );
    let payload = json!({"query": "query Probe { viewer { login } }", "operationName": "Probe"});
    let response = client
        .run_payload::<Value>(&payload, "Probe")
        .await
        .expect("one bounded response");
    assert_eq!(
        response,
        json!({}),
        "the client must decode the scripted data"
    );
    {
        let attempts = recorded.lock().expect("attempt recorder lock");
        assert!(
            matches!(
                attempts.as_slice(),
                [AttemptOutcome::Response { status: 200 }]
            ),
            "the injected recorder must receive exactly one completed attempt: {attempts:?}"
        );
    }
    stop_loopback_server(server_task).await;
}

/// Full body for a normal scripted response.
pub(in crate::api::client) fn body(data: impl Into<Bytes>) -> Full<Bytes> {
    Full::new(data.into())
}

/// Start a loopback server for the transport edge case under test.
pub(in crate::api::client) fn start_loopback_server<F, Fut, B>(
    handler: F,
) -> (SocketAddr, vk::test_utils::scripted_http::Listener)
where
    F: Fn(Request<Incoming>) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = Result<Response<B>, Infallible>> + Send + 'static,
    B: hyper::body::Body<Data = Bytes> + Send + 'static,
    B::Error: Into<Box<dyn std::error::Error + Send + Sync>>,
{
    serve_loopback(move |request| {
        let response = handler(request);
        async move { response.await.expect("infallible test response") }
    })
    .expect("bind loopback server")
}
/// Stop a loopback stub after the client has completed its assertion path.
pub(super) async fn stop_loopback_server(task: vk::test_utils::scripted_http::Listener) {
    task.shutdown().await;
}
/// Build deterministic retry settings for one loopback scenario.
pub(super) fn loopback_retry(timeout: Duration) -> RetryConfig {
    RetryConfig {
        attempts: 0,
        base_delay: Duration::from_millis(1),
        request_timeout: timeout,
        jitter: false,
    }
}
/// Assert that a low-level transport result keeps the supplied diagnostics.
fn assert_request_context(error: &crate::api::GraphQlError, expected_fragments: &[&str]) {
    match error {
        crate::api::GraphQlError::RequestBuild { .. }
        | crate::api::GraphQlError::Transport { .. }
        | crate::api::GraphQlError::Timeout { .. }
        | crate::api::GraphQlError::BodyLimit { .. }
        | crate::api::GraphQlError::BodyRead { .. } => {}
        other => panic!("unexpected error: {other:?}"),
    }
    let diagnostic = error.to_string();
    for fragment in expected_fragments {
        assert!(diagnostic.contains(fragment), "{diagnostic}");
    }
}
/// Execute one named request through the client shared by concurrent callers.
async fn run_concurrent_query(
    client: Arc<GraphQLClient>,
    operation: &'static str,
) -> (&'static str, Value) {
    let query = format!("query {operation} {{ viewer {{ login }} }}");
    let payload = json!({"query": query, "variables": {}, "operationName": operation});
    let response = client
        .run_payload(&payload, operation)
        .await
        .expect("execute concurrent query");
    (operation, response)
}
/// Assert each operation contributes one complete request/response transcript pair.
fn assert_transcript_pairs(transcript: &str, operations: &[&str]) {
    let entries: Vec<Value> = transcript
        .lines()
        .map(|line| serde_json::from_str(line).expect("parse transcript line"))
        .collect();
    assert_eq!(
        entries.len(),
        operations.len(),
        "each operation should have one transcript pair"
    );
    for operation in operations {
        let matching_entries = entries
            .iter()
            .filter(|entry| {
                entry.get("operation").and_then(Value::as_str) == Some(*operation)
                    && entry
                        .get("request")
                        .and_then(|request| request.get("operationName"))
                        .and_then(Value::as_str)
                        == Some(*operation)
                    && entry
                        .get("response")
                        .and_then(Value::as_str)
                        .is_some_and(|body| body.contains(operation))
            })
            .count();
        assert_eq!(
            matching_entries, 1,
            "missing transcript pair for {operation}"
        );
    }
}
#[tokio::test]
async fn transport_maps_refused_loopback_connections_to_request_context() {
    let address = {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("reserve loopback port");
        let address = listener.local_addr().expect("read reserved address");
        drop(listener);
        address
    };
    let client = GraphQLClient::with_endpoint_retry(
        "token",
        format!("http://{address}"),
        None,
        loopback_retry(Duration::from_millis(100)),
    )
    .expect("build GraphQL client");
    let payload = json!({"query": "query RefusedConnection { viewer { login } }", "variables": {}, "operationName": "RefusedConnection"});
    let error = client
        .run_payload::<Value>(&payload, "RefusedConnection")
        .await
        .expect_err("refused connection fails");
    assert_request_context(&error, &[]);
}
#[tokio::test]
async fn transport_preserves_non_success_status_and_body_snippet() {
    let (address, server_task) = start_loopback_server(|_request| async {
        Ok::<_, Infallible>(
            Response::builder()
                .status(StatusCode::BAD_GATEWAY)
                .body(body("upstream is unavailable"))
                .expect("build failure response"),
        )
    });
    let client = GraphQLClient::with_endpoint_retry(
        "token",
        format!("http://{address}"),
        None,
        loopback_retry(Duration::from_secs(1)),
    )
    .expect("build GraphQL client");

    let payload = json!({"query": "query NonSuccess { viewer { login } }", "variables": {}, "operationName": "NonSuccess"});
    let error = client
        .run_payload::<Value>(&payload, "NonSuccess")
        .await
        .expect_err("non-success response fails");
    stop_loopback_server(server_task).await;

    assert!(
        matches!(
            error,
            crate::api::GraphQlError::HttpStatus { status: 502, .. }
        ),
        "completed HTTP response must retain its status: {error:?}"
    );
    assert!(
        error.to_string().contains("upstream is unavailable"),
        "bounded body snippet must remain visible: {error}"
    );
}
#[tokio::test]
async fn transport_times_out_before_receiving_response_headers() {
    let (address, server_task) = start_loopback_server(|_request| async {
        sleep(Duration::from_millis(100)).await;
        Ok::<_, Infallible>(Response::new(body("{}")))
    });
    let client = GraphQLClient::with_endpoint_retry(
        "token",
        format!("http://{address}"),
        None,
        loopback_retry(Duration::from_millis(20)),
    )
    .expect("build GraphQL client");

    let payload = json!({"query": "query HeaderTimeout { viewer { login } }", "variables": {}, "operationName": "HeaderTimeout"});
    let error = client
        .run_payload::<Value>(&payload, "HeaderTimeout")
        .await
        .expect_err("header wait times out");
    stop_loopback_server(server_task).await;

    assert_request_context(&error, &["HeaderTimeout", "request timed out after"]);
}
#[tokio::test]
async fn transport_rejects_response_bodies_over_the_limit() {
    let oversized_body = vec![b'x'; MAX_RESPONSE_BODY_BYTES + 1];
    let (address, server_task) = start_loopback_server(move |_request| {
        let oversized_body = oversized_body.clone();
        async move {
            Ok::<_, Infallible>(
                Response::builder()
                    .status(StatusCode::SERVICE_UNAVAILABLE)
                    .body(body(oversized_body))
                    .expect("build oversized response"),
            )
        }
    });
    let client = GraphQLClient::with_endpoint_retry(
        "token",
        format!("http://{address}"),
        None,
        loopback_retry(Duration::from_secs(1)),
    )
    .expect("build GraphQL client");

    let payload = json!({"query": "query OversizedBody { viewer { login } }", "variables": {}, "operationName": "OversizedBody"});
    let error = client
        .run_payload::<Value>(&payload, "OversizedBody")
        .await
        .expect_err("oversized response fails");
    stop_loopback_server(server_task).await;

    assert_request_context(&error, &["OversizedBody", "status 503"]);
}
#[tokio::test]
async fn transport_reports_non_timeout_response_body_read_failures() {
    let first = futures::stream::once(async {
        Ok::<_, std::io::Error>(Frame::data(Bytes::from_static(b"{\"data\":")))
    });
    let broken = futures::stream::once(async {
        // Let Hyper flush the status and first frame before breaking the body.
        sleep(Duration::from_millis(30)).await;
        Err::<Frame<Bytes>, _>(std::io::Error::other("deliberately broken response body"))
    });
    let body = Arc::new(Mutex::new(Some(StreamBody::new(first.chain(broken)))));
    let (address, server_task) = start_loopback_server(move |_request| {
        let body = Arc::clone(&body);
        async move {
            Ok::<_, Infallible>(
                Response::builder()
                    .status(StatusCode::SERVICE_UNAVAILABLE)
                    .body(
                        body.lock()
                            .expect("lock response body")
                            .take()
                            .expect("send one body"),
                    )
                    .expect("build fallible response"),
            )
        }
    });
    let client = GraphQLClient::with_endpoint_retry(
        "token",
        format!("http://{address}"),
        None,
        loopback_retry(Duration::from_secs(1)),
    )
    .expect("build GraphQL client");

    let payload = json!({"query": "query BrokenBody { viewer { login } }", "variables": {}, "operationName": "BrokenBody"});
    let error = client
        .run_payload::<Value>(&payload, "BrokenBody")
        .await
        .expect_err("body read failure fails the request");
    stop_loopback_server(server_task).await;

    assert_request_context(&error, &["BrokenBody", "status 503"]);
    assert!(
        !error.to_string().contains("request timed out after"),
        "{error}"
    );
}
#[tokio::test]
async fn pooled_transport_keeps_concurrent_responses_and_transcripts_isolated() {
    let (address, server_task) = start_loopback_server(|request| async move {
        let payload: Value = serde_json::from_slice(
            &request
                .into_body()
                .collect()
                .await
                .expect("read request body")
                .to_bytes(),
        )
        .expect("parse GraphQL request");
        let operation = payload
            .get("operationName")
            .and_then(Value::as_str)
            .expect("request operation name")
            .to_string();
        Ok::<_, Infallible>(Response::new(body(
            json!({"data": {"operation": operation}}).to_string(),
        )))
    });
    let transcript_directory = tempfile::tempdir().expect("create transcript directory");
    let transcript_path = transcript_directory.path().join("graphql.jsonl");
    let client = Arc::new(
        GraphQLClient::with_endpoint_retry(
            "token",
            format!("http://{address}"),
            Some(crate::api::PreparedTranscript::open(&transcript_path).expect("open transcript")),
            loopback_retry(Duration::from_secs(1)),
        )
        .expect("build GraphQL client"),
    );
    let operations = [
        "ConcurrentAlpha",
        "ConcurrentBeta",
        "ConcurrentGamma",
        "ConcurrentDelta",
    ];
    let results = join_all(
        operations
            .into_iter()
            .map(|operation| run_concurrent_query(Arc::clone(&client), operation)),
    )
    .await;
    let transcript = crate::fs_access::read_to_string(&transcript_path).expect("read transcript");
    stop_loopback_server(server_task).await;

    for (operation, response) in results {
        assert_eq!(
            response,
            json!({"operation": operation}),
            "pooled responses should match their requests"
        );
    }
    assert_transcript_pairs(&transcript, &operations);
}
