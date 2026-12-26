//! Verify shared scripted HTTP fixtures through a real loopback request.

use vk_test_support::scripted_http;

use http_body_util::{BodyExt, Full};
use hyper::{Request, body::Bytes};
use hyper_util::{client::legacy::Client, rt::TokioExecutor};
use rstest::rstest;

/// Each scripted request receives its corresponding response and is recorded.
#[rstest]
#[tokio::test]
async fn scripts_are_consumed_in_order() {
    let server = scripted_http::ScriptedServer::start(vec![
        scripted_http::ScriptedReply::json(200, r#"{"data":{"first":1}}"#),
        scripted_http::ScriptedReply::json(503, r#"{"error":"retry"}"#),
    ])
    .expect("start scripted server");
    let client: Client<_, Full<Bytes>> = Client::builder(TokioExecutor::new()).build_http();
    for (expected_status, expected_body) in [(200, "first"), (503, "retry"), (200, "{}")] {
        let request = Request::builder()
            .method("POST")
            .uri(server.url())
            .body(Full::new(Bytes::from_static(br#"{"query":"x"}"#)))
            .expect("build request");
        let reply = client.request(request).await.expect("receive response");
        assert_eq!(reply.status().as_u16(), expected_status, "scripted status");
        let bytes = reply
            .into_body()
            .collect()
            .await
            .expect("read body")
            .to_bytes();
        assert!(
            String::from_utf8_lossy(&bytes).contains(expected_body),
            "scripted body"
        );
    }
    assert_eq!(server.hits(), 3, "each request counted");
    assert_eq!(server.requests().len(), 3, "request bodies captured");
    server.shutdown().await;
}

/// Shutdown closes a pooled connection as well as the accept loop.
#[tokio::test]
async fn shutdown_closes_active_connections() {
    let server =
        scripted_http::ScriptedServer::start(vec![scripted_http::ScriptedReply::json(200, "{}")])
            .expect("start scripted server");
    let url = server.url();
    let client: Client<_, Full<Bytes>> = Client::builder(TokioExecutor::new()).build_http();
    let request = || {
        Request::builder()
            .uri(&url)
            .body(Full::new(Bytes::new()))
            .expect("build loopback request")
    };
    let first = client.request(request()).await.expect("first response");
    first
        .into_body()
        .collect()
        .await
        .expect("drain first response");
    server.shutdown().await;
    let after = tokio::time::timeout(std::time::Duration::from_secs(5), client.request(request()))
        .await
        .expect("request after shutdown should finish");
    assert!(
        after.is_err(),
        "shutdown should close the listener and pooled connection"
    );
}
