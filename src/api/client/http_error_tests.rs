//! Completed and delayed HTTP error contracts at the GraphQL client boundary.

use super::tests::{create_test_server, payload_for, start_server_with_status};
use crate::api::GraphQlError;
use bytes::Bytes;
use rstest::rstest;
use serde_json::Value;
use std::convert::Infallible;
use std::sync::atomic::Ordering;
use third_wheel::hyper::{Body, Response, StatusCode};
use tokio::time::Duration;

/// Run one completed error response and release its loopback server.
async fn run_completed_error(
    status: StatusCode,
    body: String,
    retry_after: Option<&'static str>,
    operation: &str,
) -> (GraphQlError, usize) {
    let (client, join, requests) = create_test_server(move |_| {
        let body = body.clone();
        async move {
            let mut response = Response::builder().status(status);
            if let Some(wait) = retry_after {
                response = response.header("retry-after", wait);
            }
            Ok::<_, Infallible>(
                response
                    .body(Body::from(body))
                    .expect("valid error response"),
            )
        }
    });
    let error = client
        .run_payload::<Value>(&payload_for(operation), operation)
        .await
        .expect_err("completed HTTP error must fail");
    let request_count = requests.load(Ordering::SeqCst);
    join.abort();
    let _ = join.await;
    (error, request_count)
}

#[rstest]
#[case::bad_request(StatusCode::BAD_REQUEST)]
#[case::unprocessable(StatusCode::UNPROCESSABLE_ENTITY)]
#[tokio::test]
async fn completed_client_error_retains_graphql_problems(#[case] status: StatusCode) {
    let body = serde_json::json!({
        "data": {"private": "do-not-display"},
        "errors": [{
            "type": "FORBIDDEN",
            "message": "visible problem marker",
            "path": ["private"],
            "extensions": {"code": "DENIED"}
        }]
    })
    .to_string();
    let (error, requests) = run_completed_error(status, body, None, "FailedQuery").await;
    assert_completed_http_error(error, status);
    assert_eq!(requests, 1, "permanent HTTP errors must not retry");
}

/// Check the public typed details and the redacted command-facing message.
fn assert_completed_http_error(error: GraphQlError, status: StatusCode) {
    let GraphQlError::HttpStatus {
        status: actual,
        message,
        details,
    } = error
    else {
        panic!("non-success HTTP response must retain status");
    };
    assert_eq!(actual, status.as_u16(), "HTTP status must survive decoding");
    let details = details.expect("completed GraphQL errors must remain structured");
    assert!(details.has_data, "partial data must be marked as discarded");
    assert_eq!(
        details.errors.len(),
        1,
        "one structured problem must survive"
    );
    let problem = details.errors.first().expect("one structured problem");
    assert_eq!(
        problem.kind.as_deref(),
        Some("FORBIDDEN"),
        "problem kind must survive"
    );
    assert_eq!(
        problem.path.as_ref(),
        Some(&vec![Value::from("private")]),
        "problem path must survive"
    );
    assert_eq!(
        problem
            .extensions
            .as_ref()
            .and_then(|fields| fields.get("code")),
        Some(&Value::from("DENIED")),
        "problem extensions must survive"
    );
    assert!(
        message.contains("visible problem marker"),
        "completed GraphQL errors must remain visible: {message}"
    );
    assert!(
        message.contains("partial data discarded"),
        "partial data must be announced: {message}"
    );
    assert!(
        !message.contains("do-not-display"),
        "partial response data must not enter the diagnostic: {message}"
    );
}

#[tokio::test]
async fn completed_plain_400_keeps_a_bounded_body_snippet() {
    let fixture = start_server_with_status(
        vec![r#"{"message":"plain diagnostic marker"}"#.to_owned()],
        StatusCode::BAD_REQUEST,
    );
    let error = fixture
        .client
        .run_payload::<Value>(&payload_for("PlainFailure"), "PlainFailure")
        .await
        .expect_err("plain 400 must fail");
    let GraphQlError::HttpStatus {
        message, details, ..
    } = error
    else {
        panic!("plain 400 must retain its HTTP status");
    };
    assert!(
        details.is_none(),
        "plain JSON is not a GraphQL error envelope"
    );
    assert!(
        message.contains("plain diagnostic marker"),
        "completed 400 body snippet must survive: {message}"
    );
    fixture.join.abort();
    let _ = fixture.join.await;
}

#[tokio::test]
async fn completed_graphql_error_bounds_display_without_truncating_typed_details() {
    let long_message = "x".repeat(1_200);
    let body = serde_json::json!({"errors": [{"message": long_message}]}).to_string();
    let fixture = start_server_with_status(vec![body], StatusCode::UNPROCESSABLE_ENTITY);
    let error = fixture
        .client
        .run_payload::<Value>(&payload_for("LongFailure"), "LongFailure")
        .await
        .expect_err("long GraphQL error must fail");
    let GraphQlError::HttpStatus {
        message, details, ..
    } = error
    else {
        panic!("completed 422 must retain its HTTP status");
    };
    let details = details.expect("structured GraphQL errors must survive");
    assert_eq!(
        details.errors.first().map(|problem| problem.message.len()),
        Some(1_200),
        "typed errors retain the complete problem message"
    );
    assert!(
        message.len() < 1_100,
        "displayed error and body snippets must be bounded: {} bytes",
        message.len()
    );
    fixture.join.abort();
    let _ = fixture.join.await;
}

/// Delay body bytes after headers to exercise the explicit 403 classification window.
fn delayed_forbidden_body(delay: Duration) -> Body {
    Body::wrap_stream(futures::stream::once(async move {
        tokio::time::sleep(delay).await;
        Ok::<_, std::io::Error>(Bytes::from_static(
            br#"{"message":"You have exceeded a secondary rate limit"}"#,
        ))
    }))
}

#[tokio::test(start_paused = true)]
async fn delayed_body_only_403_does_not_guess_a_rate_limit() {
    let (mut client, join, requests) = create_test_server(move |_| async move {
        Ok::<_, Infallible>(
            Response::builder()
                .status(StatusCode::FORBIDDEN)
                .body(delayed_forbidden_body(Duration::from_millis(350)))
                .expect("valid delayed response"),
        )
    });
    client.retry.request_timeout = Duration::from_secs(2);
    let error = client
        .run_payload::<Value>(&payload_for("DelayedForbidden"), "DelayedForbidden")
        .await
        .expect_err("body later than classification window must fail");
    assert!(
        matches!(&error, GraphQlError::HttpStatus { status: 403, .. }),
        "late body must remain a permanent 403: {error:?}"
    );
    assert!(
        error
            .to_string()
            .contains("rate-limit classification incomplete"),
        "unavailable body must leave classification explicit: {error}"
    );
    assert_eq!(
        requests.load(Ordering::SeqCst),
        1,
        "unclassified 403 must not retry"
    );
    join.abort();
    let _ = join.await;
}

#[tokio::test]
async fn completed_503_wait_keeps_structured_errors_without_partial_data_in_text() {
    let body = serde_json::json!({
        "data": {"private": "secret-503-data"},
        "errors": [{
            "type": "FORBIDDEN",
            "message": "server-side denial",
            "path": ["private"],
            "extensions": {"code": "DENIED"}
        }]
    })
    .to_string();
    let (error, requests) = run_completed_error(
        StatusCode::SERVICE_UNAVAILABLE,
        body,
        Some("60"),
        "ServerWait",
    )
    .await;
    assert_completed_server_wait(error);
    assert_eq!(requests, 1, "out-of-budget wait must not retry");
}

/// Check that server-directed waits retain details without disclosing data.
fn assert_completed_server_wait(error: GraphQlError) {
    let GraphQlError::ServerRetryAfter {
        status,
        retry_after,
        context,
        details,
    } = &error
    else {
        panic!("a completed 503 with a wait must retain its typed wait: {error:?}");
    };
    assert_eq!(*status, 503, "server refusal status must survive");
    assert_eq!(
        *retry_after,
        Duration::from_secs(60),
        "server wait must survive"
    );
    assert!(
        context.contains("partial data discarded"),
        "partial data must be announced: {context}"
    );
    assert!(
        !context.contains("secret-503-data"),
        "discarded partial data must not enter the diagnostic: {context}"
    );
    let details = details
        .as_ref()
        .expect("completed body retains GraphQL details");
    assert!(details.has_data, "partial data presence must survive");
    let problem = details.errors.first().expect("one structured problem");
    assert_eq!(
        problem.kind.as_deref(),
        Some("FORBIDDEN"),
        "error kind must survive"
    );
    assert_eq!(
        problem.message, "server-side denial",
        "error message must survive"
    );
    assert_eq!(
        problem.path.as_ref(),
        Some(&vec![Value::from("private")]),
        "error path must survive"
    );
    assert_eq!(
        problem
            .extensions
            .as_ref()
            .and_then(|fields| fields.get("code")),
        Some(&Value::from("DENIED")),
        "extensions must survive"
    );
    let command_diagnostic = crate::VkError::from(error).to_string();
    assert!(
        command_diagnostic.contains("partial data discarded"),
        "command must announce partial data: {command_diagnostic}"
    );
    assert!(
        !command_diagnostic.contains("secret-503-data"),
        "command must omit partial data: {command_diagnostic}"
    );
}
