//! Attempt-count regressions for incomplete GraphQL response bodies.

use super::GraphQLClient;
use super::tests::{create_test_server, payload_for};
use crate::api::{GraphQlError, RetryConfig};
use crate::bounded_http::MAX_RESPONSE_BODY_BYTES;
use bytes::Bytes;
use futures::StreamExt;
use http_body_util::{BodyExt as _, Full, StreamBody, combinators::UnsyncBoxBody};
use hyper::{Response, StatusCode, body::Frame};
use rstest::rstest;
use serde_json::Value;
use std::convert::Infallible;
use std::sync::atomic::Ordering;
use tokio::time::Duration;

/// Produce a body that fails after the server has sent its status and headers.
pub(super) fn failed_body(is_stalled: bool) -> UnsyncBoxBody<Bytes, std::io::Error> {
    if is_stalled {
        StreamBody::new(futures::stream::pending::<
            Result<Frame<Bytes>, std::io::Error>,
        >())
        .boxed_unsync()
    } else {
        let first =
            futures::stream::once(async { Ok::<Bytes, std::io::Error>(Bytes::from_static(b"{")) });
        let failure = futures::stream::once(async {
            tokio::time::sleep(Duration::from_millis(20)).await;
            Err::<Bytes, _>(std::io::Error::other("broken response body"))
        });
        StreamBody::new(first.chain(failure).map(|item| item.map(Frame::data))).boxed_unsync()
    }
}

#[rstest]
#[case::unauthorized_broken(StatusCode::UNAUTHORIZED, false)]
#[case::unauthorized_stalled(StatusCode::UNAUTHORIZED, true)]
#[case::forbidden_broken(StatusCode::FORBIDDEN, false)]
#[case::forbidden_stalled(StatusCode::FORBIDDEN, true)]
#[case::not_found_broken(StatusCode::NOT_FOUND, false)]
#[case::not_found_stalled(StatusCode::NOT_FOUND, true)]
#[tokio::test]
async fn incomplete_permanent_response_stops_after_one_request(
    #[case] status: StatusCode,
    #[case] is_stalled: bool,
) {
    let (mut client, join, requests) = create_test_server(move |_| async move {
        Ok::<_, Infallible>(
            Response::builder()
                .status(status)
                .body(failed_body(is_stalled))
                .expect("valid response"),
        )
    });
    client.retry.request_timeout = Duration::from_millis(200);
    let error = client
        .run_payload::<Value>(&payload_for("PermanentRead"), "PermanentRead")
        .await
        .expect_err("permanent response must stop");
    assert!(
        matches!(&error, GraphQlError::HttpStatus { status: code, .. } if *code == status.as_u16()),
        "the completed HTTP status must survive body failure: {error:?}"
    );
    if status == StatusCode::UNAUTHORIZED {
        assert!(
            error.to_string().contains("authentication"),
            "HTTP 401 must name authentication: {error}"
        );
    }
    assert_eq!(
        requests.load(Ordering::SeqCst),
        1,
        "permanent status must not retry"
    );
    join.shutdown().await;
}

#[rstest]
#[case::unauthorized(StatusCode::UNAUTHORIZED, "authentication")]
#[case::not_found(StatusCode::NOT_FOUND, "GitHub rejected")]
#[case::forbidden(StatusCode::FORBIDDEN, "rate-limit classification incomplete")]
#[case::bad_request(StatusCode::BAD_REQUEST, "GitHub rejected")]
#[case::unprocessable(StatusCode::UNPROCESSABLE_ENTITY, "GitHub rejected")]
#[tokio::test]
async fn stalled_permanent_body_reports_status_promptly(
    #[case] status: StatusCode,
    #[case] diagnostic: &str,
) {
    let (mut client, join, requests) = create_test_server(move |_| async move {
        Ok::<_, Infallible>(
            Response::builder()
                .status(status)
                .body(failed_body(true))
                .expect("valid response"),
        )
    });
    client.retry.request_timeout = Duration::from_secs(2);
    let error = tokio::time::timeout(
        Duration::from_millis(500),
        client.run_payload::<Value>(&payload_for("PermanentFailure"), "PermanentFailure"),
    )
    .await
    .expect("permanent status must be reported before the body deadline")
    .expect_err("permanent status must fail");
    assert!(
        matches!(&error, GraphQlError::HttpStatus {status:code,..} if *code == status.as_u16()),
        "permanent failure must retain the numeric status: {error:?}"
    );
    assert!(
        error.to_string().contains(diagnostic),
        "permanent status must retain its diagnostic: {error}"
    );
    if status == StatusCode::FORBIDDEN {
        assert!(
            !error.to_string().contains("timed out after 2s"),
            "403 classification must not claim the full request deadline: {error}"
        );
    }
    assert_eq!(
        requests.load(Ordering::SeqCst),
        1,
        "permanent status stops at once"
    );
    join.shutdown().await;
}

#[tokio::test]
async fn stalled_403_preserves_header_rate_limit_hint_promptly() {
    let (mut client, join, requests) = create_test_server(move |_| async move {
        Ok::<_, Infallible>(
            Response::builder()
                .status(StatusCode::FORBIDDEN)
                .header("retry-after", "60")
                .body(failed_body(true))
                .expect("valid response"),
        )
    });
    client.retry.request_timeout = Duration::from_secs(2);
    let error = tokio::time::timeout(
        Duration::from_millis(500),
        client.run_payload::<Value>(&payload_for("LimitedRead"), "LimitedRead"),
    )
    .await
    .expect("header-classified rate limit must finish promptly")
    .expect_err("long retry hint must stop within the wait budget");
    assert!(
        matches!(
            &error,
            GraphQlError::RateLimit {
                status: 403,
                retry_after_seconds: Some(60),
                ..
            }
        ),
        "the stalled 403 must preserve the header delay: {error:?}"
    );
    assert!(
        error.to_string().contains("retry after 60"),
        "header delay must survive body timeout: {error}"
    );
    assert_eq!(requests.load(Ordering::SeqCst), 1, "limit must not retry");
    join.shutdown().await;
}

#[rstest]
#[case::unauthorized(StatusCode::UNAUTHORIZED, "authentication")]
#[case::not_found(StatusCode::NOT_FOUND, "GitHub rejected")]
#[tokio::test]
async fn advertised_oversized_permanent_body_retains_both_diagnostics(
    #[case] status: StatusCode,
    #[case] status_diagnostic: &str,
) {
    let (client, join, requests) = create_test_server(move |_| async move {
        Ok::<_, Infallible>(
            Response::builder()
                .status(status)
                .header("content-length", MAX_RESPONSE_BODY_BYTES + 1)
                .body(super::transport::tests::body(vec![
                    b'x';
                    MAX_RESPONSE_BODY_BYTES
                        + 1
                ]))
                .expect("valid response"),
        )
    });
    let error = client
        .run_payload::<Value>(&payload_for("OversizedPermanent"), "OversizedPermanent")
        .await
        .expect_err("oversized permanent response must stop");
    assert!(
        matches!(&error, GraphQlError::HttpStatus {status:code,..} if *code == status.as_u16()),
        "permanent failure must retain the numeric status: {error:?}"
    );
    let diagnostic = error.to_string();
    assert!(
        diagnostic.contains(status_diagnostic) && diagnostic.contains("response body exceeds"),
        "HTTP status and advertised body limit must remain visible: {diagnostic}"
    );
    assert_eq!(
        requests.load(Ordering::SeqCst),
        1,
        "HTTP status stops at once"
    );
    join.shutdown().await;
}

#[tokio::test]
async fn oversized_rate_limit_response_stops_as_a_body_limit() {
    let (client, join, requests) = create_test_server(move |_| async move {
        Ok::<_, Infallible>(
            Response::builder()
                .status(StatusCode::TOO_MANY_REQUESTS)
                .header("retry-after", "0")
                .body(super::transport::tests::body(vec![
                    b'x';
                    MAX_RESPONSE_BODY_BYTES
                        + 1
                ]))
                .expect("valid response"),
        )
    });
    let error = client
        .run_payload::<Value>(&payload_for("OversizedLimitedRead"), "OversizedLimitedRead")
        .await
        .expect_err("body limit must take precedence over rate-limit retry");
    assert!(
        matches!(&error, GraphQlError::BodyLimit { .. }),
        "an oversized response must produce a body limit: {error:?}"
    );
    assert!(
        error.to_string().contains("response body exceeds"),
        "the size-limit diagnostic must survive: {error}"
    );
    assert_eq!(
        requests.load(Ordering::SeqCst),
        1,
        "body limit must not retry"
    );
    join.shutdown().await;
}

#[rstest]
#[case::internal_complete(StatusCode::INTERNAL_SERVER_ERROR, false)]
#[case::internal_broken(StatusCode::INTERNAL_SERVER_ERROR, true)]
#[case::gateway_complete(StatusCode::BAD_GATEWAY, false)]
#[case::gateway_broken(StatusCode::BAD_GATEWAY, true)]
#[case::unavailable_complete(StatusCode::SERVICE_UNAVAILABLE, false)]
#[case::unavailable_broken(StatusCode::SERVICE_UNAVAILABLE, true)]
#[tokio::test]
async fn server_refusal_retains_long_retry_hint_and_status(
    #[case] status: StatusCode,
    #[case] is_broken: bool,
) {
    let (client, join, requests) = create_test_server(move |_| async move {
        let body = if is_broken {
            failed_body(false)
        } else {
            Full::new(Bytes::from_static(b"{}"))
                .map_err(|never| match never {})
                .boxed_unsync()
        };
        Ok::<_, Infallible>(
            Response::builder()
                .status(status)
                .header("retry-after", "60")
                .body(body)
                .expect("valid response"),
        )
    });
    let error = client
        .run_payload::<Value>(&payload_for("UnavailableRead"), "UnavailableRead")
        .await
        .expect_err("wait exceeding budget must stop");
    let GraphQlError::ServerRetryAfter {
        status: actual_status,
        retry_after,
        ..
    } = &error
    else {
        panic!("server wait must retain a typed cause: {error:?}");
    };
    assert_eq!(
        *actual_status,
        status.as_u16(),
        "the source must retain the HTTP status"
    );
    assert_eq!(
        *retry_after,
        Duration::from_secs(60),
        "the wait must survive"
    );
    assert!(
        error.to_string().contains("60s"),
        "the wait must be visible: {error}"
    );
    assert_eq!(
        requests.load(Ordering::SeqCst),
        1,
        "wait beyond budget must not retry"
    );
    join.shutdown().await;
}

#[rstest]
#[case::internal(StatusCode::INTERNAL_SERVER_ERROR)]
#[case::gateway(StatusCode::BAD_GATEWAY)]
#[case::unavailable(StatusCode::SERVICE_UNAVAILABLE)]
#[tokio::test]
async fn server_refusal_with_zero_wait_retries_one_query(#[case] status: StatusCode) {
    let (client, join, requests) = create_test_server(move |attempt| async move {
        let response = if attempt == 0 {
            Response::builder()
                .status(status)
                .header("retry-after", "0")
                .body(super::transport::tests::body("{}"))
        } else {
            Response::builder().body(super::transport::tests::body(r#"{"data":{}}"#))
        };
        Ok::<_, Infallible>(response.expect("valid response"))
    });
    let data = client
        .run_payload::<Value>(&payload_for("UnavailableRead"), "UnavailableRead")
        .await
        .expect("bounded zero wait should retry once");
    assert_eq!(data, serde_json::json!({}), "second response must be used");
    assert_eq!(
        requests.load(Ordering::SeqCst),
        2,
        "one bounded retry is expected"
    );
    join.shutdown().await;
}

#[tokio::test]
async fn a_read_retries_one_refused_connection() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind loopback listener");
    let address = listener.local_addr().expect("bound address");
    let accepted = tokio::spawn(async move {
        for _ in 0..2 {
            let (connection, _) = listener.accept().await.expect("accept attempted request");
            drop(connection);
        }
        2
    });
    let client = GraphQLClient::with_endpoint_retry(
        "token",
        format!("http://{address}"),
        None,
        RetryConfig {
            attempts: 1,
            base_delay: Duration::from_millis(1),
            request_timeout: Duration::from_secs(1),
            jitter: false,
        },
    )
    .expect("build client");
    let error = client
        .run_payload::<Value>(&payload_for("RefusedRead"), "RefusedRead")
        .await
        .expect_err("closed connections must fail after bounded retry");
    assert!(
        matches!(&error, GraphQlError::Transport { .. }),
        "connection failure must retain request context: {error:?}"
    );
    let count = tokio::time::timeout(Duration::from_secs(2), accepted)
        .await
        .expect("both request attempts must reach the listener")
        .expect("accept task must finish");
    assert_eq!(count, 2, "one retry follows the first refused connection");
}
