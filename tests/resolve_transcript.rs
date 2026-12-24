//! GraphQL-only transcript tests for `vk resolve`.
//!
//! These run in the default feature configuration, without the REST reply
//! path, and verify that `--transcript` records both GraphQL operations and
//! that transcript creation failure falls back to an unrecorded client.

use http_body_util::Full;
use hyper::{Response, StatusCode, header::CONTENT_TYPE};
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::path::Path;
use std::process::Output;
use std::sync::{Arc, Mutex};

#[path = "support/transcript.rs"]
mod transcript_support;
mod utils;
use transcript_support::{assert_transcript_operations, read_transcript};
use utils::{start_mitm, vk_cmd};

const RESOLVE_URL: &str = "https://github.com/o/r/pull/83#discussion_r1";
const EXPECTED_OPERATIONS: &[&str] = &["ThreadForCommentQuery", "ResolveReviewThreadMutation"];

/// GraphQL responses for the thread lookup followed by the resolve mutation.
fn scripted_responses() -> Vec<String> {
    vec![
        json!({
            "data": {
                "repository": {
                    "pullRequest": {
                        "reviewThreads": {
                            "pageInfo": {"endCursor": null, "hasNextPage": false},
                            "nodes": [{
                                "id": "t",
                                "comments": {
                                    "nodes": [{"fullDatabaseId": "1"}],
                                    "pageInfo": {"endCursor": null, "hasNextPage": false}
                                }
                            }]
                        }
                    }
                }
            }
        })
        .to_string(),
        json!({"data": {"resolveReviewThread": {"clientMutationId": null}}}).to_string(),
    ]
}

/// Run `vk resolve` with a transcript path against the GraphQL stub.
async fn run_resolve(transcript: &Path, rust_log: Option<&'static str>) -> (Output, Vec<String>) {
    let (addr, handler, shutdown) = start_mitm().await.expect("start server");
    let calls = Arc::new(Mutex::new(Vec::<String>::new()));
    let recorded = Arc::clone(&calls);
    let responses = Arc::new(Mutex::new(VecDeque::from(scripted_responses())));
    let responses_clone = Arc::clone(&responses);
    *handler.lock().expect("lock handler") = Box::new(move |request| {
        recorded.lock().expect("lock request log").push(format!(
            "{} {}",
            request.method(),
            request.uri().path()
        ));
        let body = responses_clone
            .lock()
            .expect("lock scripted responses")
            .pop_front()
            .expect("scripted response");
        Response::builder()
            .status(StatusCode::OK)
            .header(CONTENT_TYPE, "application/json")
            .body(Full::from(body))
            .expect("build GraphQL response")
    });
    let transcript_arg = transcript
        .to_str()
        .expect("UTF-8 transcript path")
        .to_owned();
    let output = tokio::task::spawn_blocking(move || {
        let mut command = vk_cmd(addr);
        if let Some(filter) = rust_log {
            command.env("RUST_LOG", filter);
        }
        command
            .args([
                "--transcript",
                transcript_arg.as_str(),
                "resolve",
                RESOLVE_URL,
            ])
            .output()
            .expect("run command")
    })
    .await
    .expect("spawn blocking");
    shutdown.shutdown().await;
    let calls = calls.lock().expect("lock request log").clone();
    (output, calls)
}

#[tokio::test]
async fn resolve_records_graphql_transcript() {
    let directory = tempfile::tempdir().expect("create transcript directory");
    let transcript = directory.path().join("graphql.jsonl");
    let (output, calls) = run_resolve(&transcript, None).await;
    let stderr = String::from_utf8_lossy(&output.stderr);

    assert!(
        output.status.success(),
        "status: {:?}, stderr: {stderr}",
        output.status
    );
    assert!(
        output.stdout.is_empty(),
        "unexpected stdout: {}",
        String::from_utf8_lossy(&output.stdout)
    );
    assert!(output.stderr.is_empty(), "unexpected stderr: {stderr}");
    assert_eq!(
        calls.as_slice(),
        ["POST /graphql", "POST /graphql"],
        "unexpected request sequence"
    );

    let entries = read_transcript(&transcript);
    assert_transcript_operations(&entries, EXPECTED_OPERATIONS);
    let first = entries.first().expect("thread lookup transcript entry");
    assert_eq!(
        first
            .pointer("/request/operationName")
            .and_then(Value::as_str),
        Some("ThreadForCommentQuery"),
        "first transcript entry must record the thread lookup"
    );
    assert!(
        first
            .get("response")
            .and_then(Value::as_str)
            .is_some_and(|response| response.contains("reviewThreads")),
        "first transcript response must contain the thread lookup result: {first}"
    );
    let second = entries.get(1).expect("resolve mutation transcript entry");
    assert_eq!(
        second
            .pointer("/request/operationName")
            .and_then(Value::as_str),
        Some("ResolveReviewThreadMutation"),
        "second transcript entry must record the resolve mutation"
    );
    assert!(
        second
            .get("response")
            .and_then(Value::as_str)
            .is_some_and(|response| response.contains("resolveReviewThread")),
        "second transcript response must contain the resolve result: {second}"
    );
}

#[tokio::test]
async fn resolve_continues_when_transcript_cannot_be_created() {
    let directory = tempfile::tempdir().expect("create transcript directory");
    let transcript = directory.path().join("missing").join("graphql.jsonl");
    let (output, calls) = run_resolve(&transcript, Some("warn")).await;
    let stderr = String::from_utf8_lossy(&output.stderr);

    assert!(
        output.status.success(),
        "status: {:?}, stderr: {stderr}",
        output.status
    );
    assert!(
        output.stdout.is_empty(),
        "unexpected stdout: {}",
        String::from_utf8_lossy(&output.stdout)
    );
    assert!(
        stderr.contains("failed to create transcript"),
        "stderr: {stderr}"
    );
    assert_eq!(
        calls.as_slice(),
        ["POST /graphql", "POST /graphql"],
        "resolution must continue without a transcript"
    );
}
