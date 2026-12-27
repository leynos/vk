//! GraphQL-only transcript tests for `vk resolve`.
//!
//! These run in the default feature configuration, without the REST reply
//! path, and verify that `--transcript` and `VK_TRANSCRIPT` record both
//! GraphQL operations and that transcript creation failure falls back to an
//! unrecorded client.

use http_body_util::Full;
use hyper::{Response, StatusCode, header::CONTENT_TYPE};
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::{Arc, Mutex};

use transcript_support::{
    assert_transcript_operations, isolated_vk_command, read_transcript, transcript_exists,
};
use utils::start_mitm;
use vk_test_support::transcript as transcript_support;
use vk_test_support::utils;

const RESOLVE_URL: &str = "https://github.com/o/r/pull/83#discussion_r1";
const EXPECTED_OPERATIONS: &[&str] = &["ThreadForCommentQuery", "ResolveReviewThreadMutation"];
const EXPECTED_CALLS: &[&str] = &["POST /graphql", "POST /graphql"];

/// Select how the child process receives the transcript path.
enum TranscriptSetting {
    Flag(PathBuf),
    Env(PathBuf),
    Unset,
}

impl TranscriptSetting {
    /// Configure the child process with this transcript setting.
    fn configure(self, command: &mut Command) {
        command.env_remove("VK_TRANSCRIPT");
        match self {
            Self::Flag(path) => {
                command.arg("--transcript").arg(path);
            }
            Self::Env(path) => {
                command.env("VK_TRANSCRIPT", path);
            }
            Self::Unset => {}
        }
    }
}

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

/// Run `vk resolve` with the supplied transcript setting against the stub.
async fn run_resolve(
    setting: TranscriptSetting,
    extra_args: &'static [&'static str],
    rust_log: Option<&'static str>,
) -> (Output, Vec<String>) {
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
    let sandbox = tempfile::tempdir().expect("create config sandbox");
    let output = tokio::task::spawn_blocking(move || {
        let mut command = isolated_vk_command(addr, sandbox.path()).expect("locate vk");
        if let Some(filter) = rust_log {
            command.env("RUST_LOG", filter);
        }
        setting.configure(&mut command);
        command.args(["resolve", RESOLVE_URL]);
        command.args(extra_args);
        command.output().expect("run command")
    })
    .await
    .expect("spawn blocking");
    shutdown.shutdown().await;
    let calls = calls.lock().expect("lock request log").clone();
    (output, calls)
}

/// Assert the recorded transcript has both GraphQL operations and outcomes.
fn assert_recorded_transcript(path: &Path) {
    let entries = read_transcript(path).expect("read transcript");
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

/// Assert successful resolve output and request sequence.
fn assert_successful_resolve(output: &Output, calls: &[String]) {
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
    assert_eq!(calls, EXPECTED_CALLS, "unexpected request sequence");
}

#[tokio::test]
async fn resolve_records_graphql_transcript_from_flag() {
    let directory = tempfile::tempdir().expect("create transcript directory");
    let transcript = directory.path().join("graphql.jsonl");
    let (output, calls) = run_resolve(TranscriptSetting::Flag(transcript.clone()), &[], None).await;

    assert_successful_resolve(&output, &calls);
    assert_recorded_transcript(&transcript);
}

#[tokio::test]
async fn resolve_records_graphql_transcript_from_environment() {
    let directory = tempfile::tempdir().expect("create transcript directory");
    let transcript = directory.path().join("graphql.jsonl");
    let (output, calls) = run_resolve(TranscriptSetting::Env(transcript.clone()), &[], None).await;

    assert_successful_resolve(&output, &calls);
    assert_recorded_transcript(&transcript);
}

#[tokio::test]
async fn resolve_succeeds_without_a_configured_transcript() {
    let (output, calls) = run_resolve(TranscriptSetting::Unset, &[], None).await;

    assert_successful_resolve(&output, &calls);
}

#[tokio::test]
#[rstest::rstest]
#[case::without_rust_log(None, false)]
#[case::with_warn_filter(Some("warn"), true)]
async fn resolve_continues_when_transcript_cannot_be_created(
    #[case] rust_log: Option<&'static str>,
    #[case] expects_warning: bool,
) {
    let directory = tempfile::tempdir().expect("create transcript directory");
    let transcript = directory.path().join("missing").join("graphql.jsonl");
    let (output, calls) =
        run_resolve(TranscriptSetting::Flag(transcript.clone()), &[], rust_log).await;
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
    if expects_warning {
        assert!(
            stderr.contains("failed to create transcript"),
            "stderr: {stderr}"
        );
    } else {
        assert!(
            stderr.is_empty(),
            "default log filter should hide WARN events; stderr: {stderr}"
        );
    }
    assert_eq!(
        calls, EXPECTED_CALLS,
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

#[cfg(not(feature = "unstable-rest-resolve"))]
#[tokio::test]
async fn unsupported_reply_fails_before_any_request() {
    let (output, calls) = run_resolve(TranscriptSetting::Unset, &["-m", "done"], None).await;
    assert_eq!(
        output.status.code(),
        Some(2),
        "unsupported option must be a usage error"
    );
    assert!(calls.is_empty(), "unexpected requests: {calls:?}");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("vk reply"),
        "the diagnostic should identify the supported alternative"
    );
}
