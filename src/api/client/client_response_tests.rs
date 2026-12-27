//! Response-classification tests for the GraphQL client.

use super::{
    GraphQlError,
    tests::{TestClient, start_server_with_status},
};
use ::http::StatusCode;
use rstest::rstest;
use serde_json::Value;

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
    HttpStatus { fragments: [&'static str; 2] },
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
    expected: Expected::HttpStatus {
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
        "data": {"viewer": null},
        "errors": [{ "type": "RATE_LIMITED", "message": "Temporarily limited" },
                   {"type": "FORBIDDEN", "message": "Hidden", "path": ["viewer"]}]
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
    let TestClient { client, join, .. } = start_server_with_status(responses, status);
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
            GraphQlError::MissingData { .. } => {
                let diagnostic = error.to_string();
                for fragment in fragments {
                    assert!(diagnostic.contains(fragment), "{diagnostic}");
                }
            }
            other => panic!("unexpected error: {other:?}"),
        },
        Expected::ApiErrors { fragment } => match error {
            GraphQlError::ApiErrors { errors, .. } => assert!(
                errors.iter().any(|e| e.message.contains(fragment)),
                "{errors:?}"
            ),
            other => panic!("unexpected error: {other:?}"),
        },
        Expected::HttpStatus { fragments } => match &error {
            GraphQlError::HttpStatus { .. } => {
                let diagnostic = error.to_string();
                for fragment in fragments {
                    assert!(diagnostic.contains(fragment), "{diagnostic}");
                }
            }
            other => panic!("unexpected error: {other:?}"),
        },
        Expected::RateLimited { status } => check_limit(error, status),
    }
    join.shutdown().await;
}

#[tokio::test]
async fn partial_data_is_discarded_with_structured_error_details() {
    let body = serde_json::json!({
        "data": { "viewer": { "login": "visible" } },
        "errors": [{
            "type": "FORBIDDEN",
            "message": "field hidden",
            "path": ["viewer", "email"],
            "extensions": { "code": "FORBIDDEN" }
        }]
    })
    .to_string();
    let TestClient { client, join, .. } = start_server_with_status(vec![body], StatusCode::OK);
    let payload = serde_json::json!({
        "query": "query PartialData { viewer { login email } }",
        "variables": {},
        "operationName": "PartialData"
    });
    let error = client
        .run_payload::<Value>(&payload, "PartialData")
        .await
        .expect_err("partial data with GraphQL errors must not be treated as success");
    let GraphQlError::ApiErrors { errors, has_data } = error else {
        panic!("expected structured GraphQL errors");
    };
    assert!(has_data, "partial data presence must be retained");
    assert_eq!(errors.len(), 1, "one error must be retained");
    let problem = errors.first().expect("one GraphQL problem");
    assert_eq!(
        problem.kind.as_deref(),
        Some("FORBIDDEN"),
        "error kind must survive decoding"
    );
    assert_eq!(
        problem.message, "field hidden",
        "error message must survive decoding"
    );
    assert_eq!(
        problem.path.as_ref().and_then(|path| path.get(1)),
        Some(&Value::String("email".into())),
        "error path must survive decoding"
    );
    assert_eq!(
        problem
            .extensions
            .as_ref()
            .and_then(|fields| fields.get("code")),
        Some(&Value::String("FORBIDDEN".into())),
        "error extensions must survive decoding"
    );
    join.shutdown().await;
}

/// Check both retry status and the mixed GraphQL response.
fn check_limit(error: GraphQlError, status: u16) {
    match error {
        GraphQlError::RateLimit {
            status: limit_status,
            errors,
            has_data,
            ..
        } => {
            if status == 200 {
                assert!(has_data, "mixed error response must report partial data");
                assert_eq!(errors.len(), 2, "both GraphQL problems must survive");
                assert_eq!(
                    errors.last().and_then(|e| e.kind.as_deref()),
                    Some("FORBIDDEN"),
                    "retain the second problem"
                );
            }
            assert_eq!(
                limit_status, status,
                "rate-limit error must retain HTTP status"
            );
        }
        other => panic!("unexpected error: {other:?}"),
    }
}

#[tokio::test]
async fn malformed_html_cannot_expose_prefixed_data_in_debug_output() {
    let response = r#"<html>{"data":{"private":"discarded-marker"}}"#;
    let TestClient { client, join, .. } =
        crate::test_utils::test_http::start_scripted_with_fallback(
            vec![],
            crate::test_utils::scripted_http::ScriptedReply::json(200, response.to_owned()),
        );
    let error = client
        .run_payload::<Value>(&super::tests::payload_for("Probe"), "Probe")
        .await
        .expect_err("HTML-prefixed data must fail decoding");
    join.shutdown().await;
    assert!(
        matches!(&error, GraphQlError::MalformedEnvelope { .. }),
        "a malformed envelope must retain its typed failure, got {error:?}"
    );
    assert!(
        !format!("{error:?}").contains("discarded-marker"),
        "discarded data must not appear in the debug diagnostic"
    );
}
