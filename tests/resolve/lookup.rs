//! Verify that lookup failures prevent both reply and resolution writes.

use super::*;

/// Reject an absent comment before attempting either write.
#[tokio::test]
#[rstest::rstest]
#[case::absent(r#"{"data":{"repository":{"pullRequest":{"reviewThreads":{"pageInfo":{"endCursor":null,"hasNextPage":false},"nodes":[]}}}}}"#, 3, "comment 1 not found")]
#[case::lookup_error(r#"{"errors":[{"message":"lookup denied"}]}"#, 1, "lookup denied")]
async fn resolve_lookup_failure_prevents_writes(
    #[case] lookup_response: &'static str,
    #[case] expected_code: i32,
    #[case] diagnostic: &str,
) {
    let (addr, handler, shutdown) = start_mitm_capture().await.expect("start server");
    let calls = Arc::new(Mutex::new(Vec::<String>::new()));
    let clone = Arc::clone(&calls);
    *handler.lock().expect("lock handler") = Box::new(move |req| {
        clone
            .lock()
            .expect("lock calls")
            .push(format!("{} {}", req.method(), req.uri().path()));
        let (status, body) = if req.uri().path().ends_with("/replies") {
            assert_reply_request(req);
            (StatusCode::NOT_FOUND, r#"{"message":"Not Found"}"#)
        } else if req.uri().path() == "/graphql" {
            (StatusCode::OK, lookup_response)
        } else {
            (StatusCode::OK, "{}")
        };
        Response::builder()
            .status(status)
            .header(CONTENT_TYPE, "application/json")
            .body(Full::from(body))
            .expect("response")
    });
    let sandbox = tempfile::tempdir().expect("create config sandbox");
    let output = tokio::task::spawn_blocking(move || {
        isolated_vk_command(addr, sandbox.path())
            .args([
                "resolve",
                "https://github.com/o/r/pull/83#discussion_r1",
                "-m",
                "done",
            ])
            .output()
            .expect("run command")
    })
    .await
    .expect("spawn blocking");
    shutdown.shutdown().await;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stdout.is_empty(), "unexpected stdout: {stdout}");
    assert_eq!(
        output.status.code(),
        Some(expected_code),
        "lookup failure must have the expected exit code; stderr: {stderr}"
    );
    assert!(
        predicate::str::contains(diagnostic).eval(&stderr),
        "stderr: {stderr}"
    );
    assert_eq!(
        calls.lock().expect("lock calls").as_slice(),
        ["POST /graphql"],
        "a missing comment must not trigger a reply or mutation"
    );
}
