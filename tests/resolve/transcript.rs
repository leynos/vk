//! Transcript tests for `vk resolve` with the REST reply path enabled.
//!
//! These verify that the shared GraphQL client builder records the thread
//! lookup and resolve mutation around a successful REST reply, and that a
//! transcript creation failure falls back to an unrecorded client.

use super::run_reply_flow_with_args;
use crate::transcript_support::{assert_transcript_operations, read_transcript, transcript_exists};
use hyper::StatusCode;
use serde_json::Value;

const EXPECTED_CALLS: &[&str] = &[
    "POST /graphql",
    "POST /repos/o/r/pulls/83/comments/1/replies",
    "POST /graphql",
];
const LOOKUP_AND_REPLY: &[&str] = &[
    "POST /graphql",
    "POST /repos/o/r/pulls/83/comments/1/replies",
];
const EXPECTED_OPERATIONS: &[&str] = &["ThreadForCommentQuery", "ResolveReviewThreadMutation"];

#[tokio::test]
async fn resolve_records_graphql_transcript_after_reply() {
    let directory = tempfile::tempdir().expect("create transcript directory");
    let transcript = directory.path().join("graphql.jsonl");
    let transcript_arg = transcript
        .to_str()
        .expect("UTF-8 transcript path")
        .to_owned();
    let (calls, stdout, stderr, status) = run_reply_flow_with_args(
        StatusCode::OK,
        "",
        vec!["--transcript".to_owned(), transcript_arg],
        None,
    )
    .await;
    let stderr_text = String::from_utf8_lossy(&stderr);

    assert!(
        status.success(),
        "status: {status:?}, stderr: {stderr_text}"
    );
    assert!(
        stdout.is_empty(),
        "unexpected stdout: {}",
        String::from_utf8_lossy(&stdout)
    );
    assert!(stderr.is_empty(), "unexpected stderr: {stderr_text}");
    assert_eq!(
        calls.as_slice(),
        EXPECTED_CALLS,
        "unexpected request sequence"
    );

    let entries = read_transcript(&transcript).expect("read transcript");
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
    let transcript_arg = transcript
        .to_str()
        .expect("UTF-8 transcript path")
        .to_owned();
    let (calls, stdout, stderr, status) = run_reply_flow_with_args(
        StatusCode::OK,
        "",
        vec!["--transcript".to_owned(), transcript_arg],
        Some("warn"),
    )
    .await;
    let stderr_text = String::from_utf8_lossy(&stderr);

    assert!(
        status.success(),
        "status: {status:?}, stderr: {stderr_text}"
    );
    assert!(
        stdout.is_empty(),
        "unexpected stdout: {}",
        String::from_utf8_lossy(&stdout)
    );
    assert!(
        stderr_text.contains("failed to create transcript"),
        "stderr: {stderr_text}"
    );
    assert_eq!(
        calls.as_slice(),
        EXPECTED_CALLS,
        "resolution must continue without a transcript"
    );
    let error = transcript_exists(&transcript)
        .expect_err("resolution must leave the missing parent directory absent");
    assert_eq!(
        error.kind(),
        std::io::ErrorKind::NotFound,
        "only the deliberately missing parent may prevent transcript lookup"
    );
}

#[tokio::test]
async fn resolve_fatal_reply_records_only_the_lookup() {
    let directory = tempfile::tempdir().expect("create transcript directory");
    let transcript = directory.path().join("graphql.jsonl");
    let transcript_arg = transcript
        .to_str()
        .expect("UTF-8 transcript path")
        .to_owned();
    let (calls, stdout, stderr, status) = run_reply_flow_with_args(
        StatusCode::INTERNAL_SERVER_ERROR,
        "",
        vec!["--transcript".to_owned(), transcript_arg],
        None,
    )
    .await;
    let stderr_text = String::from_utf8_lossy(&stderr);

    assert!(
        !status.success(),
        "a fatal reply must fail the command; stderr: {stderr_text}"
    );
    assert!(
        stdout.is_empty(),
        "unexpected stdout: {}",
        String::from_utf8_lossy(&stdout)
    );
    assert!(
        stderr_text.contains("replies") && stderr_text.contains("500"),
        "stderr: {stderr_text}"
    );
    assert_eq!(
        calls.as_slice(),
        LOOKUP_AND_REPLY,
        "GraphQL must not run after a fatal reply"
    );
    assert_transcript_operations(
        &read_transcript(&transcript).expect("read transcript"),
        &["ThreadForCommentQuery"],
    );
}
