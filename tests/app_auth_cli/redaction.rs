//! Process tests for redacting App error output and transcripts.

use serde_json::json;

use super::stub_github::STUB_TOKEN;
use super::support::{Harness, assert_no_app_secrets, read_file};

#[test]
fn graphql_error_echoing_token_is_redacted_from_output_and_transcript() {
    let harness = Harness::new();
    harness
        .github
        .enqueue_graphql(&json!({ "errors": [{ "message": format!("echoed {STUB_TOKEN}") }] }));
    let transcript = harness.sandbox.home().join("graphql.jsonl");
    let transcript_arg = transcript.to_str().expect("transcript path is UTF-8");

    let run = harness.run(&[
        "--transcript",
        transcript_arg,
        "issue",
        "https://github.com/leynos/example/issues/42",
    ]);

    assert_ne!(run.code, 0, "the GraphQL error fails the command: {run:?}");
    assert!(
        run.stderr.contains("GraphQL error"),
        "the error names the GraphQL failure: {}",
        run.stderr
    );
    assert_no_app_secrets(&harness, &run.stderr);
    let recorded =
        read_file(camino::Utf8Path::from_path(&transcript).expect("sandbox path is UTF-8"))
            .expect("transcript is written");
    assert_no_app_secrets(&harness, &recorded);
    assert!(
        !recorded.contains("\"response\"") && !recorded.contains("\"request\""),
        "App transcripts omit bodies and requests: {recorded}"
    );
}
