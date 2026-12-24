//! Session tests for the JSON Lines progress stream.

use serde_json::{Value, json};

use super::{one_check, plan, run};
use crate::github_app::auth::fake::FakeProvider;
use crate::github_app::http::fake::FakeHttp;
use crate::watch::plan::OutputMode;

/// Parse stdout as JSON Lines.
fn records(stdout: &str) -> Vec<Value> {
    assert!(
        stdout.is_empty() || stdout.ends_with('\n'),
        "every record is newline-terminated: {stdout:?}"
    );
    stdout
        .lines()
        .map(|line| serde_json::from_str(line).expect("each line is one JSON document"))
        .collect()
}

/// The `event` of each record, or its `kind` when it has none.
fn labels(records: &[Value]) -> Vec<&str> {
    records
        .iter()
        .map(|record| {
            record
                .get("event")
                .or_else(|| record.get("kind"))
                .and_then(Value::as_str)
                .unwrap_or("?")
        })
        .collect()
}

#[tokio::test]
async fn a_completed_stream_ends_with_the_result_in_sequence() {
    let http = FakeHttp::default();
    http.reply(200, &one_check("IN_PROGRESS", None))
        .reply(200, &one_check("COMPLETED", Some("SUCCESS")))
        .reply(200, &one_check("COMPLETED", Some("SUCCESS")));

    let ran = run(
        &http,
        FakeProvider::issuing("ghs_a"),
        &plan(|args| {
            args.json = true;
            args.stream = true;
        }),
        OutputMode::Json,
    )
    .await;

    assert_eq!(ran.result, Ok(0), "a satisfied verdict exits with 0");
    let records = records(&ran.stdout);
    assert_eq!(
        labels(&records),
        [
            "started",
            "snapshot",
            "check_changed",
            "snapshot",
            "vk.watch.result"
        ],
        "progress is followed by exactly one terminal result"
    );
    let sequences: Vec<Option<u64>> = records
        .iter()
        .map(|record| record.get("sequence").and_then(Value::as_u64))
        .collect();
    assert_eq!(
        sequences,
        [Some(0), Some(1), Some(2), Some(3), Some(4)],
        "the result continues the stream's sequence"
    );
    assert_eq!(
        records.last().and_then(|result| result.get("verdict")),
        Some(&json!("satisfied")),
        "the terminal record carries the verdict"
    );
    let rendered: Vec<String> = records.iter().take(4).map(Value::to_string).collect();
    insta::assert_snapshot!("session_stream_progress", rendered.join("\n"));
}

#[tokio::test]
async fn a_stream_that_cannot_conclude_has_no_result_record() {
    let http = FakeHttp::default();
    for _ in 0..4 {
        http.reply(200, &one_check("IN_PROGRESS", None));
    }

    let ran = run(
        &http,
        FakeProvider::issuing("ghs_a"),
        &plan(|args| {
            args.json = true;
            args.stream = true;
            args.timeout = Some("90s".to_owned());
        }),
        OutputMode::Json,
    )
    .await;

    let diagnostic = ran.result.expect_err("the deadline expires");
    assert_eq!(diagnostic.class.exit_code(), 8, "timeout exit code");
    let records = records(&ran.stdout);
    assert_eq!(
        labels(&records),
        ["started", "snapshot"],
        "records already written stay valid, and nothing claims a verdict"
    );
}

#[tokio::test]
async fn a_single_result_carries_no_sequence() {
    let http = FakeHttp::default();
    http.reply(200, &one_check("COMPLETED", Some("SUCCESS")))
        .reply(200, &one_check("COMPLETED", Some("SUCCESS")));

    let ran = run(
        &http,
        FakeProvider::issuing("ghs_a"),
        &plan(|_| {}),
        OutputMode::Json,
    )
    .await;

    let records = records(&ran.stdout);
    assert_eq!(labels(&records), ["vk.watch.result"], "one document only");
    assert_eq!(
        records.first().and_then(|result| result.get("sequence")),
        None,
        "a result outside a stream has no place in one"
    );
}
