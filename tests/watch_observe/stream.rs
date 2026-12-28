//! Process-level tests for the `--json --stream` progress contract.

use insta::assert_snapshot;
use rstest::rstest;
use serde_json::{Value, json};

use super::watch_support::{WatchRun, field};
use super::{HEAD, Harness, harness};

/// Parse stdout as JSON Lines.
fn records(run: &WatchRun) -> Vec<Value> {
    assert!(
        run.stdout.is_empty() || run.stdout.ends_with('\n'),
        "every record is newline-terminated: {:?}",
        run.stdout
    );
    run.stdout
        .lines()
        .map(|line| serde_json::from_str(line).expect("each stdout line is one JSON document"))
        .collect()
}

/// Whether `record` is a terminal result.
fn is_result(record: &Value) -> bool {
    field(record, "kind") == "vk.watch.result"
}

/// Render records for a snapshot, with wall-clock timestamps replaced.
fn without_timestamps(records: &[Value]) -> String {
    let rendered: Vec<String> = records
        .iter()
        .cloned()
        .map(|mut record| {
            if let Some(observed_at) = record.get_mut("observed_at") {
                *observed_at = json!("[observed_at]");
            }
            record.to_string()
        })
        .collect();
    rendered.join("\n")
}

#[rstest]
fn a_stream_reports_progress_and_ends_with_the_result(
    #[from(harness)] harness_result: std::io::Result<Harness>,
) -> anyhow::Result<()> {
    let harness = harness_result?;
    harness
        .github
        .enqueue_checks(HEAD, &[("build", "IN_PROGRESS", None)]);
    harness
        .github
        .enqueue_checks(HEAD, &[("build", "COMPLETED", Some("SUCCESS"))]);

    let run = harness.watch(&["--json", "--stream", "--timeout", "30s"])?;

    anyhow::ensure!(run.code == 0, "a satisfied verdict exits with 0: {run:?}");
    anyhow::ensure!(
        run.stderr.is_empty(),
        "a completed stream writes nothing to stderr"
    );
    let records = records(&run);
    let sequences: Vec<Option<u64>> = records
        .iter()
        .map(|record| record.get("sequence").and_then(Value::as_u64))
        .collect();
    let expected: Vec<Option<u64>> = (0..).take(records.len()).map(Some).collect();
    anyhow::ensure!(sequences == expected, "sequence numbers are contiguous");
    let (result, progress) = records.split_last().expect("the stream is not empty");
    anyhow::ensure!(
        is_result(result) && !progress.iter().any(is_result),
        "exactly one result, and it is last: {records:?}"
    );
    anyhow::ensure!(
        field(result, "verdict") == "satisfied",
        "the terminal record carries the verdict: {result}"
    );
    assert_snapshot!("watch_stream_progress", without_timestamps(progress));
    Ok(())
}

#[rstest]
fn a_stream_without_a_verdict_ends_with_a_diagnostic_on_stderr(
    #[from(harness)] harness_result: std::io::Result<Harness>,
) -> anyhow::Result<()> {
    let harness = harness_result?;
    harness
        .github
        .enqueue_checks(HEAD, &[("build", "IN_PROGRESS", None)]);

    let run = harness.watch(&["--json", "--stream", "--timeout", "3s"])?;

    anyhow::ensure!(run.code == 8, "the deadline expired: {run:?}");
    let records = records(&run);
    anyhow::ensure!(
        !records.is_empty() && !records.iter().any(is_result),
        "progress already written stays valid, and no record claims a verdict: {records:?}"
    );
    let document = run.stderr_document();
    anyhow::ensure!(
        field(&document, "code") == "timeout",
        "unexpected diagnostic: {document}"
    );
    Ok(())
}

#[rstest]
fn stream_requires_json(
    #[from(harness)] harness_result: std::io::Result<Harness>,
) -> anyhow::Result<()> {
    let harness = harness_result?;
    let run = harness.watch(&["--stream"])?;

    anyhow::ensure!(run.code == 2, "--stream alone is a usage error: {run:?}");
    anyhow::ensure!(
        run.stdout.is_empty(),
        "a usage error writes nothing to stdout"
    );
    anyhow::ensure!(
        run.stderr.contains("--json"),
        "the message names the missing option: {}",
        run.stderr
    );
    anyhow::ensure!(
        harness.github.requests().is_empty(),
        "a usage error is reported before any request"
    );
    Ok(())
}
