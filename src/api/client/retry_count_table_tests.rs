//! Request counts for each GraphQL retry failure class.

use super::tests::{create_test_server, payload_for};
use super::{GraphQLClient, TransportFailure};
use crate::VkError;
use crate::api::RetryConfig;
use crate::bounded_http::MAX_RESPONSE_BODY_BYTES;
use bytes::Bytes;
use futures::FutureExt as _;
use metrics::{Key, Label, with_local_recorder};
use metrics_util::{
    MetricKind,
    debugging::{DebugValue, DebuggingRecorder},
};
use rstest::rstest;
use serde_json::Value;
use std::convert::Infallible;
use std::sync::atomic::Ordering;
use third_wheel::hyper::{Body, Response, StatusCode};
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

fn response(case: FailureCase) -> Response<Body> {
    let (status, body) = match case {
        FailureCase::Unauthorized => (StatusCode::UNAUTHORIZED, Body::from("{}")),
        FailureCase::Forbidden => (StatusCode::FORBIDDEN, Body::from("{}")),
        FailureCase::NotFound => (StatusCode::NOT_FOUND, Body::from("{}")),
        FailureCase::Server | FailureCase::Mutation => (StatusCode::BAD_GATEWAY, Body::from("{}")),
        FailureCase::Limited429 => (StatusCode::TOO_MANY_REQUESTS, Body::from("{}")),
        FailureCase::Limited403 => (
            StatusCode::FORBIDDEN,
            Body::from(r#"{"message":"You have exceeded a secondary rate limit"}"#),
        ),
        FailureCase::Oversized => (
            StatusCode::OK,
            Body::from(vec![b'x'; MAX_RESPONSE_BODY_BYTES + 1]),
        ),
        FailureCase::Timeout => (
            StatusCode::OK,
            Body::wrap_stream(futures::stream::pending::<Result<Bytes, std::io::Error>>()),
        ),
        FailureCase::Build | FailureCase::Connection => (StatusCode::OK, Body::from("{}")),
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

/// A local build failure emits one transport-attempt metric and sends nothing.
fn counted_build_failure() -> (VkError, usize) {
    let client =
        GraphQLClient::with_endpoint_retry("token", "ftp://invalid/graphql", None, retry_config())
            .expect("client stores endpoint until request construction");
    let recorder = DebuggingRecorder::new();
    let snapshotter = recorder.snapshotter();
    let payload = payload_for("InvalidEndpoint");
    let error = with_local_recorder(&recorder, || {
        client
            .run_payload::<Value>(&payload, "InvalidEndpoint")
            .now_or_never()
    })
    .expect("local build failure must finish before any network wait")
    .expect_err("unsupported endpoint must fail");
    let attempt = metrics_util::CompositeKey::new(
        MetricKind::Counter,
        Key::from_parts(
            "vk.api.graphql_transport.requests.total",
            vec![
                Label::new("outcome", "failure"),
                Label::new("status_class", "none"),
                Label::new("failure_category", "transport"),
            ],
        ),
    );
    assert!(
        snapshotter
            .snapshot()
            .into_vec()
            .iter()
            .any(|(key, _, _, value)| { *key == attempt && *value == DebugValue::Counter(1) }),
        "one local request-construction attempt must be recorded"
    );
    (error, 0)
}

async fn counted_http_failure(case: FailureCase) -> (VkError, usize) {
    if matches!(case, FailureCase::Build) {
        return counted_build_failure();
    }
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
    join.abort();
    let _ = join.await;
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
    if matches!(case, FailureCase::Build) {
        let VkError::RequestContext { source, .. } = error else {
            panic!("invalid endpoint must retain build context");
        };
        assert!(
            matches!(
                source.downcast_ref::<TransportFailure>(),
                Some(TransportFailure::Build(_))
            ),
            "invalid endpoint must fail during local construction"
        );
    }
}
