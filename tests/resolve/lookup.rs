//! Verify that a failed thread lookup prevents both reply and resolution writes.
//!
//! Cover named and generated failures: unmatched comments, GraphQL errors and
//! missing repository or pull request objects. A reply posted before a failed
//! lookup would be a public comment on a thread that `vk resolve` cannot then
//! resolve. The parent `tests/resolve.rs` harness supplies the capture server,
//! the isolated command and `assert_reply_request`, and builds this module only
//! with `unstable-rest-resolve`.

use super::*;
use proptest::prelude::*;
use proptest::test_runner::{Config, TestRunner};
use std::process::Output;

/// Run `vk resolve -m` against a lookup that answers `lookup_response`, and
/// return the output with every request the server received.
async fn resolve_with_lookup(lookup_response: String) -> (Output, Vec<String>) {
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
            (
                StatusCode::NOT_FOUND,
                r#"{"message":"Not Found"}"#.to_owned(),
            )
        } else if req.uri().path() == "/graphql" {
            (StatusCode::OK, lookup_response.clone())
        } else {
            (StatusCode::OK, "{}".to_owned())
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
    let calls = calls.lock().expect("lock calls").clone();
    (output, calls)
}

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
    let (output, calls) = resolve_with_lookup(lookup_response.to_owned()).await;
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
        calls,
        ["POST /graphql"],
        "a missing comment must not trigger a reply or mutation"
    );
}

/// A lookup answer that cannot yield the thread of comment 1.
fn failing_lookup() -> impl Strategy<Value = String> {
    let without_comment = proptest::collection::vec(2_u64.., 0..4).prop_map(|ids| {
        let threads: Vec<_> = ids
            .iter()
            .map(|id| {
                serde_json::json!({"id": "t", "comments": {
                    "nodes": [{"fullDatabaseId": id.to_string()}],
                    "pageInfo": {"endCursor": null, "hasNextPage": false},
                }})
            })
            .collect();
        serde_json::json!({"data": {"repository": {"pullRequest": {"reviewThreads": {
            "pageInfo": {"endCursor": null, "hasNextPage": false},
            "nodes": threads,
        }}}}})
        .to_string()
    });
    prop_oneof![
        without_comment,
        "[a-f]{1,12}".prop_map(|message| {
            serde_json::json!({"errors": [{"message": message}]}).to_string()
        }),
        Just(r#"{"data":{"repository":null}}"#.to_owned()),
        Just(r#"{"data":{"repository":{"pullRequest":null}}}"#.to_owned()),
    ]
}

/// No form of failed lookup may be followed by a write.
#[test]
fn no_failed_lookup_is_followed_by_a_write() {
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    // Each case starts the binary, so keep the sample small.
    let mut runner = TestRunner::new(Config {
        failure_persistence: None,
        ..Config::with_cases(24)
    });
    runner
        .run(&failing_lookup(), |lookup_response| {
            let (output, calls) = runtime.block_on(resolve_with_lookup(lookup_response));
            prop_assert!(!output.status.success(), "the command must fail");
            prop_assert_eq!(
                calls,
                ["POST /graphql"],
                "expected only the lookup, with no write"
            );
            Ok(())
        })
        .expect("every failed lookup must prevent writes");
}
