//! Verify shared scripted HTTP fixtures through a real loopback request.

use vk::test_utils::scripted_http;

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

/// A responder assertion must fail the test even when the client sees only EOF.
#[tokio::test]
#[should_panic(expected = "responder invariant")]
async fn shutdown_propagates_responder_panics() {
    let (address, server) = scripted_http::serve_loopback(|request| async move {
        assert_eq!(request.method(), "POST", "responder invariant");
        hyper::Response::new(Full::new(Bytes::new()))
    })
    .expect("start asserting responder");
    let client: Client<_, Full<Bytes>> = Client::builder(TokioExecutor::new()).build_http();
    let _response = client
        .get(format!("http://{address}").parse().expect("listener URI"))
        .await;
    server.shutdown().await;
}

/// Invalid requests retain their ordinal and cannot receive a scripted success.
#[rstest]
#[case::invalid(1, 400)]
#[case::oversized(1_048_577, 413)]
#[tokio::test]
async fn capture_rejects_invalid_json(#[case] size: usize, #[case] status: u16) {
    let server = scripted_http::ScriptedServer::start(vec![]).expect("start capture");
    let client: Client<_, Full<Bytes>> = Client::builder(TokioExecutor::new()).build_http();
    let request = Request::post(server.url())
        .body(Full::new(Bytes::from(vec![b'x'; size])))
        .expect("build request");
    let response = client.request(request).await.expect("capture response");
    assert_eq!(response.status().as_u16(), status, "capture error status");
    assert_eq!(
        server.requests(),
        vec![serde_json::Value::Null],
        "failed request keeps its slot"
    );
    server.shutdown().await;
}

/// A later body can finish first without taking the earlier request's slot.
#[tokio::test]
async fn capture_preserves_arrival_order() -> std::io::Result<()> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpStream;
    let server = scripted_http::ScriptedServer::start(vec![])?;
    let mut first = TcpStream::connect(server.address).await?;
    let head =
        b"POST / HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\nContent-Length: 1\r\n\r\n";
    first.write_all(head).await?;
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while server.hits() == 0 {
            tokio::task::yield_now().await;
        }
        let mut second = TcpStream::connect(server.address).await?;
        second.write_all(head).await?;
        second.write_all(b"2").await?;
        second.read_to_end(&mut Vec::new()).await?;
        first.write_all(b"1").await?;
        first.read_to_end(&mut Vec::new()).await?;
        Ok::<_, std::io::Error>(())
    })
    .await??;
    assert_eq!(
        server.requests(),
        [serde_json::json!(1), serde_json::json!(2)],
        "capture order follows request headers"
    );
    server.shutdown().await;
    Ok(())
}

/// The documented configuration workflow serves every query the command needs.
#[rstest]
#[tokio::test]
async fn configuration_example_reads_repository_from_file() {
    use std::io::Write as _;

    let directory = tempfile::tempdir().expect("create isolated configuration directory");
    let mut config_file = tempfile::NamedTempFile::new_in(directory.path())
        .expect("create selected configuration file");
    writeln!(config_file, "repo = \"leynos/vk\"").expect("write repository setting");
    let server = scripted_http::ScriptedServer::start(vec![
        scripted_http::ScriptedReply::json(
            200,
            include_str!("fixtures/review_threads_multiple_files.json"),
        ),
        scripted_http::ScriptedReply::json(200, include_str!("fixtures/reviews_empty.json")),
    ])
    .expect("start configuration example listener");
    let mut command = assert_cmd::Command::new(assert_cmd::cargo::cargo_bin!("vk"));
    command
        .timeout(std::time::Duration::from_secs(30))
        .env_clear()
        .env("HOME", directory.path())
        .env("XDG_CONFIG_HOME", directory.path())
        .env("XDG_CONFIG_DIRS", directory.path())
        .env("GITHUB_GRAPHQL_URL", server.url())
        .env("GITHUB_TOKEN", "dummy_token")
        .current_dir(directory.path())
        .arg("--config-path")
        .arg(config_file.path())
        .args(["pr", "1"]);
    let output = tokio::task::spawn_blocking(move || command.output())
        .await
        .expect("join configuration example command")
        .expect("run configuration example command");
    let hits = server.hits();
    let requests = server.requests();
    server.shutdown().await;

    assert!(
        output.status.success(),
        "configuration command failed: {output:?}"
    );
    assert_eq!(
        hits, 2,
        "non-empty threads require a separate reviews query"
    );
    for request in requests {
        assert_eq!(
            request
                .pointer("/variables/owner")
                .and_then(serde_json::Value::as_str),
            Some("leynos"),
            "the request must use the configured repository owner"
        );
        assert_eq!(
            request
                .pointer("/variables/name")
                .and_then(serde_json::Value::as_str),
            Some("vk"),
            "the request must use the configured repository name"
        );
    }
    assert!(
        String::from_utf8_lossy(&output.stdout).contains("src/lib.rs"),
        "the command must render the scripted non-empty review threads: {output:?}"
    );
}
