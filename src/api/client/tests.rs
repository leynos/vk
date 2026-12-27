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

fn start_server(responses: Vec<String>) -> Result<TestClient, Box<dyn std::error::Error>> {
    test_utils::start_server(responses)
}

pub(super) fn start_server_with_status(
    responses: Vec<String>,
    status: StatusCode,
) -> Result<TestClient, Box<dyn std::error::Error>> {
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

fn start_server_sequence(specs: Vec<RespSpec>) -> Result<TestClient, Box<dyn std::error::Error>> {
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
) -> Result<
    (
        GraphQLClient,
        vk::test_utils::scripted_http::Listener,
        Arc<AtomicUsize>,
    ),
    Box<dyn std::error::Error>,
> {
    let server = test_utils::test_http::start_scripted(
        script
            .into_iter()
            .map(|spec| ScriptedReply {
                status: spec.status,
                body: spec.body,
                content_type: spec.content_type,
            })
            .collect(),
    )?;
    Ok((server.client, server.join, server.hits))
}

/// Capture the body sent by a typed pagination operation.
pub(super) fn mock_server_with_capture() -> Result<TestClient, Box<dyn std::error::Error>> {
    test_utils::test_http::start_scripted(vec![ScriptedReply::json(200, r#"{"data":{}}"#)])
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
fn payload_for(op_name: &str) -> Value {
    serde_json::json!({
        "query": format!("query {op_name} {{ __typename }}"),
        "variables": {},
        "operationName": op_name,
    })
}
#[tokio::test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "Propagate setup errors and assert results"
)]
async fn run_payload_retries_missing_data() -> Result<(), Box<dyn std::error::Error>> {
    let responses = vec![
        "{}".to_owned(),
        serde_json::json!({"data": {"x": 1}}).to_string(),
    ];
    let TestClient { client, join, .. } = start_server(responses)?;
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

    Ok(())
}
#[tokio::test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "Propagate setup errors and assert results"
)]
async fn run_payload_retries_on_5xx_then_succeeds() -> Result<(), Box<dyn std::error::Error>> {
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
    let TestClient { client, join, .. } = start_server_sequence(specs)?;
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

    Ok(())
}
#[tokio::test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "Propagate setup errors and assert results"
)]
async fn run_payload_retries_html_5xx_then_succeeds() -> Result<(), Box<dyn std::error::Error>> {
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
    let (client, join, hits) = start_server_scripted(script)?;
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

    Ok(())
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
        let counter = Arc::clone(&server_requests);
        async move {
            counter.fetch_add(1, Ordering::SeqCst);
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
