//! Response-classification tests for the GraphQL client.

use super::{
    VkError,
    tests::{TestClient, start_server_with_status},
};
use rstest::rstest;
use serde_json::Value;
use third_wheel::hyper::StatusCode;

#[derive(Debug)]
struct TestCase {
    responses: Vec<String>,
    status: StatusCode,
    operation: &'static str,
    expected: Expected,
}

#[derive(Debug)]
enum Expected {
    EmptyResponse { fragments: [&'static str; 3] },
    ApiErrors { fragment: &'static str },
    RequestContext { fragments: [&'static str; 2] },
    RateLimited { status: u16 },
}

#[rstest]
#[case(TestCase {
    responses: vec![],
    status: StatusCode::OK,
    operation: "query EmptyOp { }",
    expected: Expected::EmptyResponse {
        fragments: ["status 200", "EmptyOp", "{}"],
    },
})]
#[case(TestCase {
    responses: vec![],
    status: StatusCode::INTERNAL_SERVER_ERROR,
    operation: "query FailOp { }",
    expected: Expected::RequestContext {
        fragments: ["status 500", "body snippet: {}"],
    },
})]
#[case({
    let error_response = serde_json::json!({
        "errors": [
            { "message": "Something went wrong", "locations": [{ "line": 1, "column": 2 }] }
        ]
    })
    .to_string();
    TestCase {
        responses: vec![error_response],
        status: StatusCode::OK,
        operation: "query ErrOp { }",
        expected: Expected::ApiErrors {
            fragment: "Something went wrong",
        },
    }
})]
#[case(TestCase {
    responses: vec![],
    status: StatusCode::TOO_MANY_REQUESTS,
    operation: "query RateLimited { }",
    expected: Expected::RateLimited { status: 429 },
})]
#[case(TestCase {
    responses: vec![serde_json::json!({
        "message": "You have exceeded a secondary rate limit"
    }).to_string()],
    status: StatusCode::FORBIDDEN,
    operation: "query SecondaryLimit { }",
    expected: Expected::RateLimited { status: 403 },
})]
#[case(TestCase {
    responses: vec![serde_json::json!({
        "errors": [{ "type": "RATE_LIMITED", "message": "Temporarily limited" }]
    }).to_string()],
    status: StatusCode::OK,
    operation: "query GraphQlLimit { }",
    expected: Expected::RateLimited { status: 200 },
})]
#[tokio::test]
async fn run_payload_reports_details(#[case] case: TestCase) {
    let TestCase {
        responses,
        status,
        operation,
        expected,
    } = case;
    let TestClient { client, join } = start_server_with_status(responses, status);
    let operation_name = operation
        .split_whitespace()
        .nth(1)
        .expect("named query operation");
    let payload = serde_json::json!({
        "query": operation,
        "variables": {},
        "operationName": operation_name,
    });
    let error = client
        .run_payload::<Value>(&payload, operation_name)
        .await
        .expect_err("response should fail");
    match expected {
        Expected::EmptyResponse { fragments } => match &error {
            VkError::EmptyResponse { .. } => {
                let diagnostic = error.to_string();
                for fragment in fragments {
                    assert!(diagnostic.contains(fragment), "{diagnostic}");
                }
            }
            other => panic!("unexpected error: {other:?}"),
        },
        Expected::ApiErrors { fragment } => match error {
            VkError::ApiErrors(message) => assert!(message.contains(fragment), "{message}"),
            other => panic!("unexpected error: {other:?}"),
        },
        Expected::RequestContext { fragments } => match &error {
            VkError::RequestContext { .. } => {
                let diagnostic = error.to_string();
                for fragment in fragments {
                    assert!(diagnostic.contains(fragment), "{diagnostic}");
                }
            }
            other => panic!("unexpected error: {other:?}"),
        },
        Expected::RateLimited { status } => match error {
            VkError::RequestContext { source, .. } => {
                let limit = source
                    .downcast_ref::<crate::github_rate_limit::RateLimitError>()
                    .expect("rate-limit source must be typed");
                assert_eq!(
                    limit.status, status,
                    "rate-limit error must retain HTTP status"
                );
            }
            other => panic!("unexpected error: {other:?}"),
        },
    }
    join.abort();
    let _ = join.await;
}

#[test]
fn stopped_response_emits_one_rate_limit_counter() {
    use metrics::{Key, Label};
    use metrics_util::{
        MetricKind,
        debugging::{DebugValue, DebuggingRecorder},
    };
    let recorder = DebuggingRecorder::new();
    let snapshotter = recorder.snapshotter();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("test runtime");
    metrics::with_local_recorder(&recorder, || {
        runtime.block_on(async {
        let TestClient { client, join } = start_server_with_status(vec!["{}".to_owned()], StatusCode::TOO_MANY_REQUESTS);
        let payload = serde_json::json!({"query": "query Limit { viewer { login } }", "variables": {}, "operationName": "Limit"});
        let outcome = client.run_payload::<Value>(&payload, "Limit").await;
        join.abort();
        let _ = join.await;
        assert!(outcome.is_err(), "rate-limited response must stop the command");
        });
    });
    let key = metrics_util::CompositeKey::new(
        MetricKind::Counter,
        Key::from_parts(
            "vk.api.graphql.rate_limit.total",
            vec![
                Label::new("adapter", "graphql"),
                Label::new("kind", "unspecified"),
                Label::new("outcome", "stopped"),
            ],
        ),
    );
    assert!(
        snapshotter
            .snapshot()
            .into_vec()
            .iter()
            .any(|(recorded, _, _, value)| {
                recorded == &key && matches!(value, DebugValue::Counter(1))
            }),
        "a real stopped response must increment the rate-limit counter exactly once"
    );
}
