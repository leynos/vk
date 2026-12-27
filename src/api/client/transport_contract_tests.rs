//! Loopback request-contract tests for the GraphQL HTTP transport.

use super::tests::{body, loopback_retry, start_loopback_server, stop_loopback_server};
use crate::api::GraphQLClient;
use http_body_util::BodyExt;
use hyper::{Method, Request, Response, body::Incoming};
use serde_json::{Value, json};
use std::{
    convert::Infallible,
    sync::{Arc, Mutex},
};
use tokio::{sync::oneshot, time::Duration};

#[derive(Debug)]
struct CapturedRequest {
    method: Method,
    path: String,
    content_type: Option<String>,
    user_agent: Option<String>,
    version: Option<String>,
    accept: Option<String>,
    authorization: Option<String>,
    payload: Value,
}

impl CapturedRequest {
    /// Read a loopback request into the fields asserted by the contract test.
    async fn from_request(request: Request<Incoming>) -> Self {
        let (parts, body) = request.into_parts();
        let payload =
            serde_json::from_slice(&body.collect().await.expect("read request body").to_bytes())
                .expect("parse request JSON");
        Self {
            method: parts.method,
            path: parts.uri.path().to_string(),
            content_type: parts
                .headers
                .get("content-type")
                .and_then(|value| value.to_str().ok())
                .map(str::to_string),
            version: parts
                .headers
                .get("x-github-api-version")
                .and_then(|value| value.to_str().ok())
                .map(str::to_owned),
            user_agent: parts
                .headers
                .get("user-agent")
                .and_then(|value| value.to_str().ok())
                .map(str::to_string),
            accept: parts
                .headers
                .get("accept")
                .and_then(|value| value.to_str().ok())
                .map(str::to_string),
            authorization: parts
                .headers
                .get("authorization")
                .and_then(|value| value.to_str().ok())
                .map(str::to_string),
            payload,
        }
    }
}

/// Assert the bounded request shape sent to a loopback endpoint override.
fn assert_graphql_request_contract(captured: &CapturedRequest) {
    assert_eq!(captured.method, Method::POST, "GraphQL uses POST");
    assert_eq!(
        captured.path, "/graphql-test",
        "client should use the overridden endpoint"
    );
    assert_eq!(
        captured.content_type.as_deref(),
        Some("application/json"),
        "request should carry JSON content type"
    );
    assert_eq!(
        captured.user_agent.as_deref(),
        Some(concat!("vk/", env!("CARGO_PKG_VERSION"))),
        "identify this release"
    );
    assert_eq!(
        captured.version.as_deref(),
        Some("2022-11-28"),
        "pin the API version"
    );
    assert_eq!(
        captured.accept.as_deref(),
        Some("application/vnd.github+json"),
        "request should negotiate GitHub JSON"
    );
    assert_eq!(
        captured.authorization.as_deref(),
        Some("Bearer test-token"),
        "request should send the supplied token"
    );
    assert_eq!(
        captured.payload,
        json!({
            "query": "query RequestContract($id: ID!) { viewer { login } }",
            "variables": {"id": "42"},
            "operationName": "RequestContract",
        }),
        "request payload should match the typed operation"
    );
}

#[tokio::test]
async fn transport_posts_graphql_contract_to_the_endpoint_override() {
    let (capture_sender, capture_receiver) = oneshot::channel();
    let capture_sender = Arc::new(Mutex::new(Some(capture_sender)));
    let (address, server_task) = start_loopback_server(move |request| {
        let capture_sender = Arc::clone(&capture_sender);
        async move {
            let captured = CapturedRequest::from_request(request).await;
            capture_sender
                .lock()
                .expect("lock capture sender")
                .take()
                .expect("capture one request")
                .send(captured)
                .expect("receive captured request");
            Ok::<_, Infallible>(Response::new(body(
                json!({"data": {"viewer": {"login": "octocat"}}}).to_string(),
            )))
        }
    });
    let endpoint = format!("http://{address}/graphql-test");
    let client = GraphQLClient::with_endpoint_retry(
        "test-token",
        endpoint,
        None,
        loopback_retry(Duration::from_secs(1)),
    )
    .expect("build GraphQL client");
    let payload = json!({
        "query": "query RequestContract($id: ID!) { viewer { login } }",
        "variables": {"id": "42"},
        "operationName": "RequestContract",
    });
    let result: Value = client
        .run_payload(&payload, "RequestContract")
        .await
        .expect("execute GraphQL query");
    let captured = capture_receiver.await.expect("receive capture");
    stop_loopback_server(server_task).await;
    assert_eq!(
        result,
        json!({"viewer": {"login": "octocat"}}),
        "response should decode the viewer"
    );
    assert_graphql_request_contract(&captured);
}
