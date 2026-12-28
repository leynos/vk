//! Process-level tests for a watch that listens to an event stream.
//!
//! With a stream attached and every check covered by events, a watch
//! polls only every few minutes. These tests give each watch a deadline
//! far shorter than that pause, so a watch that ignored the stream would
//! time out instead of passing.

use rstest::rstest;
use serde_json::{Value, json};

use super::stub_github::StreamStep;
use super::watch_support::field;
use super::{HEAD, Harness, harness};

/// Path of the request that creates a subscription.
const SUBSCRIPTIONS: &str = "/event-subscriptions";

/// The method and path of each request the stub received, in order.
fn paths(harness: &Harness) -> Vec<String> {
    harness
        .github
        .requests()
        .into_iter()
        .map(|request| format!("{} {}", request.method, request.path))
        .collect()
}

/// How many times a subscription was asked for.
fn subscription_requests(harness: &Harness) -> usize {
    harness
        .github
        .requests()
        .iter()
        .filter(|request| request.path == SUBSCRIPTIONS)
        .count()
}

/// Script a check that is running on the first read and passes afterwards.
fn pending_then_passing(harness: &Harness) {
    harness
        .github
        .enqueue_checks(HEAD, &[("build", "IN_PROGRESS", None)]);
    harness
        .github
        .enqueue_checks(HEAD, &[("build", "COMPLETED", Some("SUCCESS"))]);
}

#[rstest]
fn an_event_ends_the_wait_long_before_the_next_poll(
    #[from(harness)] harness_result: std::io::Result<Harness>,
) -> anyhow::Result<()> {
    let harness = harness_result?;
    pending_then_passing(&harness);
    harness
        .github
        .stream_events(&[StreamStep::EventAfterReads(1)]);

    let run = harness.watch(&["--json", "--timeout", "20s"])?;

    anyhow::ensure!(
        run.code == 0,
        "the event, not a poll minutes away, caused the next read: {run:?}"
    );
    let document = run.stdout_document();
    anyhow::ensure!(
        (field(&document, "verdict"), field(&document, "transport"))
            == (&json!("satisfied"), &json!("sse")),
        "the result names the transport in use: {document}"
    );
    let paths = paths(&harness);
    let stream_at = paths
        .iter()
        .position(|path| path == "GET /event-subscriptions/sub_stub/events");
    let first_read_at = paths.iter().position(|path| path == "POST /graphql");
    anyhow::ensure!(
        stream_at.is_some() && stream_at < first_read_at,
        "the stream is attached before the first read, so no change falls between: {paths:?}"
    );
    anyhow::ensure!(
        paths.iter().all(|path| !path.contains("elsewhere")),
        "the address in the subscription reply is never requested: {paths:?}"
    );
    Ok(())
}

#[rstest]
fn an_account_outside_the_preview_is_polled_and_asked_only_once(
    #[from(harness)] harness_result: std::io::Result<Harness>,
) -> anyhow::Result<()> {
    let harness = harness_result?;
    pending_then_passing(&harness);

    let first = harness.watch(&["--json", "--timeout", "20s"])?;
    let second = harness.watch(&["--json", "--timeout", "20s"])?;

    for run in [&first, &second] {
        anyhow::ensure!(run.code == 0, "the checks pass by polling: {run:?}");
        anyhow::ensure!(
            field(&run.stdout_document(), "transport") == "poll",
            "the result says the watch polled"
        );
    }
    anyhow::ensure!(
        subscription_requests(&harness) == 1,
        "the second watch remembers what the first was told: {:?}",
        paths(&harness)
    );
    Ok(())
}

#[rstest]
fn a_polling_watch_does_not_ask_for_a_stream(
    #[from(harness)] harness_result: std::io::Result<Harness>,
) -> anyhow::Result<()> {
    let harness = harness_result?;
    pending_then_passing(&harness);
    harness.github.stream_events(&[]);

    let run = harness.watch(&["--json", "--transport", "poll", "--timeout", "20s"])?;

    anyhow::ensure!(run.code == 0, "the checks pass: {run:?}");
    anyhow::ensure!(
        field(&run.stdout_document(), "transport") == "poll",
        "--transport poll polls even where a stream could be had"
    );
    anyhow::ensure!(subscription_requests(&harness) == 0, "and asks for none");
    Ok(())
}

#[rstest]
fn a_required_stream_that_is_refused_gives_no_verdict(
    #[from(harness)] harness_result: std::io::Result<Harness>,
) -> anyhow::Result<()> {
    let harness = harness_result?;
    harness
        .github
        .enqueue_checks(HEAD, &[("build", "COMPLETED", Some("SUCCESS"))]);

    let run = harness.watch(&["--json", "--transport", "sse", "--timeout", "20s"])?;

    anyhow::ensure!(
        run.code == 5,
        "the transport asked for is unavailable: {run:?}"
    );
    anyhow::ensure!(
        run.stdout.is_empty(),
        "a passing pull request is still not a verdict"
    );
    let document = run.stderr_document();
    anyhow::ensure!(
        field(&document, "code") == "transport_unavailable",
        "unexpected diagnostic: {document}"
    );
    anyhow::ensure!(
        field(&document, "message")
            .as_str()
            .is_some_and(|message| message.contains("event_streams_not_enabled")),
        "the reason is named: {document}"
    );
    anyhow::ensure!(
        harness.github.graphql_requests() == 0,
        "nothing is read through a transport that was refused"
    );
    Ok(())
}

#[rstest]
fn a_required_stream_that_attaches_gives_a_verdict(
    #[from(harness)] harness_result: std::io::Result<Harness>,
) -> anyhow::Result<()> {
    let harness = harness_result?;
    pending_then_passing(&harness);
    harness
        .github
        .stream_events(&[StreamStep::EventAfterReads(1)]);

    let run = harness.watch(&["--json", "--transport", "sse", "--timeout", "20s"])?;

    anyhow::ensure!(run.code == 0, "the stream asked for was had: {run:?}");
    anyhow::ensure!(
        field(&run.stdout_document(), "transport") == "sse",
        "and the result says so"
    );
    Ok(())
}

#[rstest]
fn a_stream_that_drops_is_reported_and_the_watch_goes_on_by_polling(
    #[from(harness)] harness_result: std::io::Result<Harness>,
) -> anyhow::Result<()> {
    let harness = harness_result?;
    // Running on the first two reads, so the watch is in its long pause
    // when the stream hangs up; only the loss can cause the third read.
    for _ in 0..2 {
        harness
            .github
            .enqueue_checks(HEAD, &[("build", "IN_PROGRESS", None)]);
    }
    harness
        .github
        .enqueue_checks(HEAD, &[("build", "COMPLETED", Some("SUCCESS"))]);
    harness.github.stream_events(&[
        StreamStep::EventAfterReads(1),
        StreamStep::CloseAfterReads(2),
    ]);

    let run = harness.watch(&["--json", "--stream", "--timeout", "20s"])?;

    anyhow::ensure!(
        run.code == 0,
        "losing the stream does not lose the verdict: {run:?}"
    );
    let records: Vec<Value> = run
        .stdout
        .lines()
        .map(|line| serde_json::from_str(line).expect("each stdout line is one JSON document"))
        .collect();
    let started = records.first().expect("a first record");
    anyhow::ensure!(
        (field(started, "event"), field(started, "transport"))
            == (&json!("started"), &json!("sse")),
        "the watch began by listening: {started}"
    );
    let lost = records
        .iter()
        .find(|record| field(record, "event") == "transport_changed")
        .expect("the loss of the stream is a record");
    anyhow::ensure!(
        (field(lost, "transport"), field(lost, "reason"))
            == (&json!("poll"), &json!("event_stream_disconnected")),
        "the record says what the transport is now and why: {lost}"
    );
    anyhow::ensure!(
        records.last().map(|result| field(result, "verdict")) == Some(&json!("satisfied")),
        "the terminal record carries the verdict"
    );
    Ok(())
}

#[rstest]
fn a_person_is_told_the_watch_is_listening(
    #[from(harness)] harness_result: std::io::Result<Harness>,
) -> anyhow::Result<()> {
    let harness = harness_result?;
    pending_then_passing(&harness);
    harness
        .github
        .stream_events(&[StreamStep::EventAfterReads(1)]);

    let run = harness.watch(&["--timeout", "20s"])?;

    anyhow::ensure!(run.code == 0, "the checks pass: {run:?}");
    anyhow::ensure!(
        run.stdout.lines().nth(1) == Some("Listening for events from GitHub"),
        "the transcript says how changes are learned of: {}",
        run.stdout
    );
    Ok(())
}

#[rstest]
fn a_reply_that_is_not_a_stream_is_never_read_as_one(
    #[from(harness)] harness_result: std::io::Result<Harness>,
) -> anyhow::Result<()> {
    let harness = harness_result?;
    pending_then_passing(&harness);
    harness.github.answer_streams_with_json();

    let run = harness.watch(&["--json", "--stream", "--timeout", "20s"])?;

    anyhow::ensure!(run.code == 0, "the watch polls instead: {run:?}");
    let started: Value = serde_json::from_str(run.stdout.lines().next().unwrap_or_default())
        .expect("the first line is a JSON document");
    anyhow::ensure!(
        (
            field(&started, "transport"),
            field(&started, "transport_reason")
        ) == (&json!("poll"), &json!("event_stream_protocol")),
        "a JSON body is a protocol fault, not an empty stream to reattach to: {started}"
    );
    Ok(())
}
