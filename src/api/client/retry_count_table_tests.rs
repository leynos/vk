//! Request counts for each GraphQL retry failure class.

use super::GraphQLClient;
use super::tests::{create_test_server, payload_for};
use crate::VkError;
use crate::api::RetryConfig;
use crate::bounded_http::MAX_RESPONSE_BODY_BYTES;
use bytes::Bytes;
use http_body_util::{BodyExt as _, Full, StreamBody, combinators::UnsyncBoxBody};
use hyper::{Response, StatusCode, body::Frame};
use rstest::rstest;
use serde_json::Value;
use std::convert::Infallible;
use std::sync::atomic::Ordering;
use tokio::time::Duration;

#[derive(Clone, Copy, Debug)]
enum FailureCase {
    Unauthorized,
    Forbidden,
    NotFound,
    Server,
    Limited429,
    Limited403,
    Oversized,
    Build,
    Connection,
    Timeout,
    Mutation,
}

fn response(case: FailureCase) -> Response<UnsyncBoxBody<Bytes, std::io::Error>> {
    let full = |bytes: Bytes| {
        Full::new(bytes)
            .map_err(|never| match never {})
            .boxed_unsync()
    };
    let (status, body) = match case {
        FailureCase::Unauthorized => (StatusCode::UNAUTHORIZED, full(Bytes::from_static(b"{}"))),
        FailureCase::Forbidden => (StatusCode::FORBIDDEN, full(Bytes::from_static(b"{}"))),
        FailureCase::NotFound => (StatusCode::NOT_FOUND, full(Bytes::from_static(b"{}"))),
        FailureCase::Server | FailureCase::Mutation => {
            (StatusCode::BAD_GATEWAY, full(Bytes::from_static(b"{}")))
        }
        FailureCase::Limited429 => (
            StatusCode::TOO_MANY_REQUESTS,
            full(Bytes::from_static(b"{}")),
        ),
        FailureCase::Limited403 => (
            StatusCode::FORBIDDEN,
            full(Bytes::from_static(
                br#"{"message":"You have exceeded a secondary rate limit"}"#,
            )),
        ),
        FailureCase::Oversized => (
            StatusCode::OK,
            full(Bytes::from(vec![b'x'; MAX_RESPONSE_BODY_BYTES + 1])),
        ),
        FailureCase::Timeout => (
            StatusCode::OK,
            StreamBody::new(futures::stream::pending::<
                Result<Frame<Bytes>, std::io::Error>,
            >())
            .boxed_unsync(),
        ),
        FailureCase::Build | FailureCase::Connection => {
            (StatusCode::OK, full(Bytes::from_static(b"{}")))
        }
    };
    Response::builder()
        .status(status)
        .body(body)
        .expect("valid response")
}

fn retry_config() -> RetryConfig {
    RetryConfig {
        attempts: 1,
        base_delay: Duration::from_millis(1),
        request_timeout: Duration::from_millis(100),
        jitter: false,
    }
}

async fn counted_http_failure(case: FailureCase) -> (VkError, usize) {
    let (mut client, join, requests) =
        create_test_server(move |_| async move { Ok::<_, Infallible>(response(case)) });
    client.retry = retry_config();
    let payload = if matches!(case, FailureCase::Mutation) {
        serde_json::json!({
            "query": "mutation ResolveReviewThreadMutation { __typename }",
            "operationName": "ResolveReviewThreadMutation",
            "variables": {}
        })
    } else {
        payload_for("CountedFailure")
    };
    let operation = if matches!(case, FailureCase::Mutation) {
        "ResolveReviewThreadMutation"
    } else {
        "CountedFailure"
    };
    let error = client
        .run_payload::<Value>(&payload, operation)
        .await
        .expect_err("failure case must stop");
    let count = requests.load(Ordering::SeqCst);
    join.shutdown().await;
    (error, count)
}

async fn counted_connection_failure() -> (VkError, usize) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind loopback listener");
    let address = listener.local_addr().expect("bound address");
    let accepted = tokio::spawn(async move {
        let mut count = 0;
        while count < 2 {
            let (connection, _) = listener.accept().await.expect("accept request");
            drop(connection);
            count += 1;
        }
        count
    });
    let client = GraphQLClient::with_endpoint_retry(
        "token",
        format!("http://{address}"),
        None,
        retry_config(),
    )
    .expect("build client");
    let error = client
        .run_payload::<Value>(&payload_for("ConnectionFailure"), "ConnectionFailure")
        .await
        .expect_err("closed connections must fail");
    let count = tokio::time::timeout(Duration::from_secs(2), accepted)
        .await
        .expect("both requests must arrive")
        .expect("accept task must finish");
    (error, count)
}

#[rstest]
#[case::unauthorized(FailureCase::Unauthorized, 1)]
#[case::forbidden(FailureCase::Forbidden, 1)]
#[case::not_found(FailureCase::NotFound, 1)]
#[case::server(FailureCase::Server, 2)]
#[case::rate_429(FailureCase::Limited429, 1)]
#[case::rate_403(FailureCase::Limited403, 1)]
#[case::body_limit(FailureCase::Oversized, 1)]
#[case::build(FailureCase::Build, 0)]
#[case::connection(FailureCase::Connection, 2)]
#[case::timeout(FailureCase::Timeout, 2)]
#[case::mutation(FailureCase::Mutation, 1)]
#[tokio::test]
async fn failure_class_has_expected_request_count(
    #[case] case: FailureCase,
    #[case] expected_requests: usize,
) {
    if matches!(case, FailureCase::Build) {
        // Invalid destinations are rejected before a client or a listener exists.
        let result = GraphQLClient::with_endpoint_retry(
            "token",
            "ftp://invalid/graphql",
            None,
            retry_config(),
        );
        assert!(
            matches!(result, Err(VkError::InvalidEndpoint)),
            "invalid endpoint must fail during construction"
        );
        return;
    }
    let (error, requests) = if matches!(case, FailureCase::Connection) {
        counted_connection_failure().await
    } else {
        counted_http_failure(case).await
    };
    assert_eq!(
        requests, expected_requests,
        "wrong number of requests for {case:?}: {error:?}"
    );
    if matches!(case, FailureCase::Unauthorized) {
        assert!(
            error.to_string().contains("authentication"),
            "401 must name authentication: {error}"
        );
    }
}
