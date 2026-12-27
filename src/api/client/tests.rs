//! Tests for GraphQL client behaviour.

use super::*;
use crate::VkError;
use crate::api::RetryConfig;
pub(super) use crate::test_utils::TestClient;
use crate::test_utils::scripted_http::ScriptedReply;
use crate::test_utils::scripted_http::serve_loopback;
use crate::test_utils::{self};
use ::http::StatusCode;
use bytes::Bytes;
use http_body_util::StreamBody;
use hyper::{Response, body::Frame};
use serde_json::Value;
use std::convert::Infallible;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};
use tokio::time::Duration;

/// Add an attempt index to the shared listener for retry policy tests.
pub(super) fn create_test_server<F, Fut, B>(
    respond: F,
) -> (
    GraphQLClient,
    vk::test_utils::scripted_http::Listener,
    Arc<AtomicUsize>,
)
where
    F: Fn(usize) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = Result<Response<B>, Infallible>> + Send + 'static,
    B: hyper::body::Body<Data = Bytes> + Send + 'static,
    B::Error: Into<Box<dyn std::error::Error + Send + Sync>>,
{
    let count = Arc::new(AtomicUsize::new(0));
    let hits = Arc::clone(&count);
    let (address, join) = super::transport::tests::start_loopback_server(move |_| {
        respond(hits.fetch_add(1, Ordering::SeqCst))
    });
    let retry = RetryConfig {
        base_delay: Duration::from_millis(1),
        jitter: false,
        ..RetryConfig::default()
    };
    let client =
        GraphQLClient::with_endpoint_retry("token", format!("http://{address}"), None, retry)
            .expect("create client");
    (client, join, count)
}

fn start_server(responses: Vec<String>) -> TestClient {
    test_utils::start_server(responses)
}

pub(super) fn start_server_with_status(responses: Vec<String>, status: StatusCode) -> TestClient {
    test_utils::test_http::start_scripted_with_fallback(
        responses
            .into_iter()
            .map(|body| ScriptedReply::json(status.as_u16(), body))
            .collect(),
        ScriptedReply::json(status.as_u16(), "{}"),
    )
}

#[derive(Clone, Debug)]
struct RespSpec {
    status: StatusCode,
    body: String,
}

fn start_server_sequence(specs: Vec<RespSpec>) -> TestClient {
    test_utils::test_http::start_scripted(
        specs
            .into_iter()
            .map(|spec| {
                let mut reply = ScriptedReply::json(spec.status.as_u16(), spec.body);
                if reply.body.trim_start().starts_with('<') {
                    reply.content_type = "text/html; charset=utf-8";
                }
                reply
            })
            .collect(),
    )
}

#[derive(Clone, Debug)]
struct ScriptedResp {
    status: StatusCode,
    body: String,
    content_type: &'static str,
}

fn start_server_scripted(
    script: Vec<ScriptedResp>,
) -> (
    GraphQLClient,
    vk::test_utils::scripted_http::Listener,
    Arc<AtomicUsize>,
) {
    let server = test_utils::test_http::start_scripted(
        script
            .into_iter()
            .map(|spec| ScriptedReply {
                status: spec.status,
                body: spec.body,
                content_type: spec.content_type,
            })
            .collect(),
    );
    (server.client, server.join, server.hits)
}

/// Capture the body sent by a typed pagination operation.
pub(super) fn mock_server_with_capture() -> (
    GraphQLClient,
    Arc<Mutex<Vec<Value>>>,
    vk::test_utils::scripted_http::Listener,
) {
    let server =
        test_utils::test_http::start_scripted(vec![ScriptedReply::json(200, "{\"data\":{}}")]);
    (server.client, server.requests, server.join)
}
/// Assert the captured request body carries `variables.cursor == expected`.
pub(super) fn assert_cursor_in_request(captured: &Arc<Mutex<Vec<Value>>>, expected: &str) {
    let recorded = captured.lock().expect("lock request history");
    let cursor = recorded
        .last()
        .and_then(|value| value.pointer("/variables/cursor"))
        .and_then(Value::as_str);
    assert_eq!(cursor, Some(expected), "cursor sent in GraphQL request");
}
/// Build the `{"query", "variables", "operationName"}` envelope the retired
/// string-based `run_query` produced, for driving [`GraphQLClient::run_payload`]
/// directly in the characterization tests below.
pub(super) fn payload_for(op_name: &str) -> Value {
    serde_json::json!({
        "query": format!("query {op_name} {{ __typename }}"),
        "variables": {},
        "operationName": op_name,
    })
}

#[rstest::rstest]
#[case::secondary_message(
    StatusCode::FORBIDDEN,
    None,
    r#"{"message":"You have exceeded a secondary rate limit"}"#,
    None
)]
#[case::retry_hint(StatusCode::TOO_MANY_REQUESTS, Some("60"), "{}", Some(60))]
#[tokio::test]
async fn rate_limit_response_stops_after_one_attempt(
    #[case] status: StatusCode,
    #[case] hint: Option<&'static str>,
    #[case] body: &'static str,
    #[case] expected_delay: Option<u64>,
) {
    let (client, join, requests) = create_test_server(move |_| async move {
        let mut response = Response::builder().status(status);
        if let Some(hint) = hint {
            response = response.header("retry-after", hint);
        }
        Ok::<_, Infallible>(
            response
                .body(super::transport::tests::body(body))
                .expect("build rate response"),
        )
    });
    let error = client
        .run_payload::<Value>(&payload_for("RateLimited"), "RateLimited")
        .await
        .expect_err("rate limit must stop the read");
    let VkError::RequestContext { source, .. } = &error else {
        panic!("rate limit must have request context: {error:?}");
    };
    let limit = source
        .downcast_ref::<crate::github_rate_limit::RateLimitError>()
        .expect("rate-limit source must be typed");
    assert_eq!(
        limit.status,
        status.as_u16(),
        "the typed source must retain the HTTP status"
    );
    assert_eq!(
        limit.retry_after_seconds, expected_delay,
        "rate-limit diagnostic must retain the server delay"
    );
    assert_eq!(
        requests.load(Ordering::SeqCst),
        1,
        "a rate limit is not retried blindly"
    );
    join.shutdown().await;
}
#[tokio::test]
async fn run_payload_retries_missing_data() {
    let responses = vec![
        "{}".to_string(),
        serde_json::json!({"data": {"x": 1}}).to_string(),
    ];
    let TestClient { client, join, .. } = start_server(responses);
    let result: serde_json::Value = client
        .run_payload(&payload_for("RetryOp"), "RetryOp")
        .await
        .expect("success");
    assert_eq!(
        result,
        serde_json::json!({"x": 1}),
        "retry should return successful data"
    );
    join.shutdown().await;
}
#[tokio::test]
async fn run_payload_retries_on_5xx_then_succeeds() {
    let specs = vec![
        RespSpec {
            status: StatusCode::BAD_GATEWAY,
            body: "<html>bad gateway</html>".into(),
        },
        RespSpec {
            status: StatusCode::OK,
            body: serde_json::json!({"data": {"x": 1}}).to_string(),
        },
    ];
    let TestClient { client, join, .. } = start_server_sequence(specs);
    let result: Value = client
        .run_payload(&payload_for("OkAfter"), "OkAfter")
        .await
        .expect("ok");
    assert_eq!(
        result,
        serde_json::json!({"x": 1}),
        "retry should return successful data"
    );
    join.shutdown().await;
}
#[tokio::test]
async fn run_payload_retries_html_5xx_then_succeeds() {
    let script = vec![
        ScriptedResp {
            status: StatusCode::BAD_GATEWAY,
            body: "<html>bad gateway</html>".into(),
            content_type: "text/html; charset=utf-8",
        },
        ScriptedResp {
            status: StatusCode::OK,
            body: serde_json::json!({"data": {"x": 1}}).to_string(),
            content_type: "application/json; charset=utf-8",
        },
    ];
    let (client, join, hits) = start_server_scripted(script);
    let result: Value = client
        .run_payload(&payload_for("HtmlRetry"), "HtmlRetry")
        .await
        .expect("success after retry");
    assert_eq!(
        result,
        serde_json::json!({"x": 1}),
        "retry should return successful data"
    );
    assert!(hits.load(Ordering::SeqCst) >= 2, "expected at least 2 hits");
    join.shutdown().await;
}
// NOTE: the string-based `fetch_page` and its non-object-variables guard were
// removed with the `run_query` surface; typed `Variables` structs are objects
// by construction, so that failure mode no longer exists. Cursor handling is
// characterized by `paginate_operation_sends_cursor_in_request_variables` in
// the pagination test module, including its `overwrites_stale_cursor` case,
// which asserts the cursor on the wire exactly as the retired `fetch_page`
// tests did.

#[tokio::test]
async fn run_payload_retains_status_when_response_body_times_out() {
    let requests = Arc::new(AtomicUsize::new(0));
    let server_requests = Arc::clone(&requests);
    let (address, server_task) = serve_loopback(move |_request| {
        let requests = Arc::clone(&server_requests);
        async move {
            requests.fetch_add(1, Ordering::SeqCst);
            let delayed = futures::stream::once(async {
                tokio::time::sleep(Duration::from_millis(500)).await;
                Ok::<_, Infallible>(Frame::data(Bytes::from_static(b"{}")))
            });
            Response::builder()
                .status(StatusCode::SERVICE_UNAVAILABLE)
                .body(StreamBody::new(delayed))
                .expect("build delayed response")
        }
    })
    .expect("bind response body fixture");
    let retry = RetryConfig {
        attempts: 1,
        base_delay: Duration::from_millis(1),
        request_timeout: Duration::from_millis(100),
        jitter: false,
    };
    let client =
        GraphQLClient::with_endpoint_retry("token", format!("http://{address}"), None, retry)
            .expect("create client");

    let error = client
        .run_payload::<Value>(&payload_for("SlowBody"), "SlowBody")
        .await
        .expect_err("body collection times out");

    assert!(
        matches!(error, VkError::RequestContext { .. }),
        "timed-out body should keep request context"
    );
    let diagnostic = error.to_string();
    for expected in ["SlowBody", "status 503", "request timed out after"] {
        assert!(diagnostic.contains(expected), "{diagnostic}");
    }
    assert_eq!(
        requests.load(Ordering::SeqCst),
        2,
        "one retry should follow the timed-out body"
    );
    server_task.shutdown().await;
}
