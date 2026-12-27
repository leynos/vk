//! Request-count regressions for GraphQL retry policy at the HTTP boundary.

use super::tests::{create_test_server, payload_for};
use super::transport::tests::body;
use super::*;
use crate::bounded_http::MAX_RESPONSE_BODY_BYTES;
use http_body_util::{BodyExt, StreamBody};
use hyper::{Response, StatusCode};
use rstest::rstest;
use serde_json::Value;
use std::convert::Infallible;
use std::sync::atomic::Ordering;
use tokio::time::Duration;

#[rstest]
#[case::unauthorized(StatusCode::UNAUTHORIZED, 1)]
#[case::permission_denied(StatusCode::FORBIDDEN, 1)]
#[case::not_found(StatusCode::NOT_FOUND, 1)]
#[case::server_error(StatusCode::BAD_GATEWAY, 6)]
#[case::last_server_error(StatusCode::from_u16(599).expect("valid server status"), 6)]
#[case::extension_status(StatusCode::from_u16(600).expect("valid extension status"), 1)]
#[tokio::test]
async fn status_failures_have_bounded_attempt_counts(
    #[case] status: StatusCode,
    #[case] expected_requests: usize,
) {
    let (client, join, requests) = create_test_server(move |_| async move {
        Ok::<_, Infallible>(
            Response::builder()
                .status(status)
                .body(body("{}"))
                .expect("valid response"),
        )
    });
    let error = client
        .run_payload::<Value>(&payload_for("StatusFailure"), "StatusFailure")
        .await
        .expect_err("status must fail");
    assert_eq!(
        requests.load(Ordering::SeqCst),
        expected_requests,
        "wrong number of HTTP requests for {status}"
    );
    assert!(
        matches!(error, GraphQlError::HttpStatus { .. }),
        "completed HTTP failures need a typed status: {error:?}"
    );
    if status == StatusCode::UNAUTHORIZED {
        assert!(
            error.to_string().contains("authentication"),
            "HTTP 401 must explain the authentication failure: {error}"
        );
    }
    join.shutdown().await;
}

#[rstest]
#[case::secondary_429(StatusCode::TOO_MANY_REQUESTS)]
#[case::secondary_403(StatusCode::FORBIDDEN)]
#[case::graphql_200(StatusCode::OK)]
#[tokio::test]
async fn explicit_zero_delay_limit_retries_a_read_once(#[case] status: StatusCode) {
    let (client, join, requests) = create_test_server(move |attempt| async move {
        let mut response = Response::builder();
        if attempt == 0 {
            response = response.status(status).header("retry-after", "0");
        }
        let first_body = if status == StatusCode::OK {
            r#"{"errors":[{"type":"RATE_LIMITED"}]}"#
        } else {
            "{}"
        };
        Ok::<_, Infallible>(
            response
                .body(body(if attempt == 0 {
                    first_body
                } else {
                    r#"{"data":{}}"#
                }))
                .expect("valid response"),
        )
    });
    let data = client
        .run_payload::<Value>(&payload_for("RateLimitedRead"), "RateLimitedRead")
        .await
        .expect("zero-delay limit should retry the read");
    assert_eq!(data, serde_json::json!({}), "second response must be used");
    assert_eq!(
        requests.load(Ordering::SeqCst),
        2,
        "one server-directed retry is expected"
    );
    join.shutdown().await;
}

#[rstest]
#[case::no_hint(None, None, "retry delay unspecified")]
#[case::beyond_budget(Some("60"), Some(60), "retry after 60 seconds")]
#[tokio::test]
async fn a_rate_limit_without_a_bounded_hint_stops(
    #[case] hint: Option<&'static str>,
    #[case] expected_delay: Option<u64>,
    #[case] diagnostic: &str,
) {
    let (client, join, requests) = create_test_server(move |_| async move {
        let mut response = Response::builder().status(StatusCode::TOO_MANY_REQUESTS);
        if let Some(hint) = hint {
            response = response.header("retry-after", hint);
        }
        Ok::<_, Infallible>(response.body(body("{}")).expect("valid response"))
    });
    let error = client
        .run_payload::<Value>(&payload_for("LimitedRead"), "LimitedRead")
        .await
        .expect_err("unbounded limit must stop");
    assert!(
        matches!(&error, GraphQlError::RateLimit { status: 429, retry_after_seconds, .. } if *retry_after_seconds == expected_delay),
        "expected HTTP 429 with delay {expected_delay:?}: {error:?}"
    );
    assert!(
        error.to_string().contains(diagnostic),
        "rate-limit guidance must retain the server hint: {error}"
    );
    assert_eq!(
        requests.load(Ordering::SeqCst),
        1,
        "no unbounded rate-limit retry is allowed"
    );
    join.shutdown().await;
}

#[tokio::test]
async fn repeated_rate_limits_share_one_wait_budget() {
    let (mut client, join, requests) = create_test_server(move |attempt| async move {
        let mut response = Response::builder();
        if attempt < 2 {
            response = response
                .status(StatusCode::TOO_MANY_REQUESTS)
                .header("retry-after", "1");
        }
        Ok::<_, Infallible>(
            response
                .body(body(if attempt < 2 { "{}" } else { r#"{"data":{}}"# }))
                .expect("valid response"),
        )
    });
    client.retry.request_timeout = Duration::from_secs(1);
    let error = client
        .run_payload::<Value>(&payload_for("LimitedTwice"), "LimitedTwice")
        .await
        .expect_err("second delay exceeds the accumulated wait budget");
    assert!(
        matches!(
            &error,
            GraphQlError::RateLimit {
                status: 429,
                retry_after_seconds: Some(1),
                ..
            }
        ),
        "the second rate limit must retain the one-second delay: {error:?}"
    );
    assert!(
        error.to_string().contains("retry after 1"),
        "the final server delay must remain visible: {error}"
    );
    assert_eq!(
        requests.load(Ordering::SeqCst),
        2,
        "the second rate limit must not reset the wait budget"
    );
    join.shutdown().await;
}

#[tokio::test]
async fn an_oversized_response_is_not_retried() {
    let (client, join, requests) = create_test_server(move |_| async move {
        Ok::<_, Infallible>(
            Response::builder()
                .header("content-length", MAX_RESPONSE_BODY_BYTES + 1)
                .body(body(vec![b'x'; MAX_RESPONSE_BODY_BYTES + 1]))
                .expect("valid response"),
        )
    });
    let error = client
        .run_payload::<Value>(&payload_for("OversizedRead"), "OversizedRead")
        .await
        .expect_err("oversized body must stop");
    assert!(
        matches!(&error, GraphQlError::BodyLimit { .. }),
        "an oversized response must produce a body limit: {error:?}"
    );
    assert!(
        error.to_string().contains("response body exceeds"),
        "body limit must remain visible: {error}"
    );
    assert_eq!(
        requests.load(Ordering::SeqCst),
        1,
        "permanent body limit must not be retried"
    );
    join.shutdown().await;
}

#[rstest]
#[case::unparseable("not a valid URI")]
#[case::relative("/graphql")]
#[case::unsupported("ftp://127.0.0.1/graphql")]
#[tokio::test]
async fn an_invalid_endpoint_is_not_retried(#[case] endpoint: &str) {
    let result = GraphQLClient::with_endpoint_retry(
        "token",
        endpoint,
        None,
        crate::api::RetryConfig {
            attempts: 5,
            base_delay: Duration::from_secs(5),
            request_timeout: Duration::from_secs(1),
            jitter: false,
        },
    );
    assert!(
        matches!(result, Err(GraphQlError::InvalidEndpoint)),
        "malformed or relative destinations must fail before retry: {endpoint}"
    );
}

#[tokio::test]
async fn a_broken_body_is_retried_for_a_read() {
    let (client, join, requests) = create_test_server(move |attempt| async move {
        let response = if attempt == 0 {
            StreamBody::new(futures::stream::once(async {
                Err::<hyper::body::Frame<bytes::Bytes>, _>(std::io::Error::other(
                    "broken response body",
                ))
            }))
            .boxed_unsync()
        } else {
            body(r#"{"data":{}}"#)
                .map_err(|never| match never {})
                .boxed_unsync()
        };
        Ok::<_, Infallible>(Response::new(response))
    });
    let data = client
        .run_payload::<Value>(&payload_for("BrokenBodyRead"), "BrokenBodyRead")
        .await
        .expect("a broken read body should retry");
    assert_eq!(data, serde_json::json!({}), "second response must be used");
    assert_eq!(
        requests.load(Ordering::SeqCst),
        2,
        "body-read failure must retry once"
    );
    join.shutdown().await;
}

#[tokio::test]
async fn a_mutation_is_not_replayed_after_an_ambiguous_server_failure() {
    let (client, join, requests) = create_test_server(move |_| async move {
        Ok::<_, Infallible>(
            Response::builder()
                .status(StatusCode::BAD_GATEWAY)
                .body(body("{}"))
                .expect("valid response"),
        )
    });
    let payload = serde_json::json!({
        "query": "mutation ResolveReviewThreadMutation { __typename }",
        "operationName": "ResolveReviewThreadMutation",
        "variables": {}
    });
    let _ = client
        .run_payload::<Value>(&payload, "ResolveReviewThreadMutation")
        .await
        .expect_err("failed mutation must stop");
    assert_eq!(
        requests.load(Ordering::SeqCst),
        1,
        "an ambiguous write must never be replayed"
    );
    join.shutdown().await;
}
