//! Process-level tests for a watch that listens to an event stream.
//!
//! With a stream attached and every check covered by events, a watch
//! polls only every few minutes. These tests give each watch a deadline
//! far shorter than that pause, so a watch that ignored the stream would
//! time out instead of passing.

use rstest::rstest;
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read};
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use super::stub_github::StreamStep;
use super::watch_support::{PR_URL, WatchRun, field};
use super::{HEAD, Harness, harness};

/// Path of the request that creates a subscription.
const SUBSCRIPTIONS: &str = "/event-subscriptions";
/// Path of the stream opened for the stub subscription.
const STREAM_PATH: &str = "/event-subscriptions/sub_stub/events";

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

/// Release the scripted disconnect only after the first progress line arrives.
fn watch_until_started_then_disconnect(harness: &Harness, signal: &AtomicBool) -> WatchRun {
    let mut command =
        harness
            .sandbox
            .command(&["watch", PR_URL, "--json", "--stream", "--timeout", "20s"]);
    let mut child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("start vk watch");
    let stdout = child.stdout.take().expect("capture watch stdout");
    let mut reader = BufReader::new(stdout);
    let mut bytes = Vec::new();
    let first_read = reader.read_until(b'\n', &mut bytes);
    let first_record = serde_json::from_slice::<Value>(&bytes);
    // Signal even on a read or parse failure, so the stream worker can finish.
    signal.store(true, Ordering::SeqCst);
    let remaining = reader.read_to_end(&mut bytes);
    let mut output = child.wait_with_output().expect("wait for vk watch");
    first_read.expect("read the first progress line");
    remaining.expect("read the remaining progress lines");
    let first_record = first_record.expect("the first progress line is JSON");
    assert_eq!(
        (
            field(&first_record, "event"),
            field(&first_record, "transport")
        ),
        (&json!("started"), &json!("sse")),
        "the stream was still attached when the first record was flushed: {first_record}"
    );
    output.stdout = bytes;
    WatchRun::from_output(output)
}

#[rstest]
fn an_event_ends_the_wait_long_before_the_next_poll(harness: Harness) {
    pending_then_passing(&harness);
    harness
        .github
        .stream_events(&[StreamStep::EventAfterReads(1)]);

    let run = harness.watch(&["--json", "--timeout", "20s"]);

    assert_eq!(
        run.code, 0,
        "the event, not a poll minutes away, caused the next read: {run:?}"
    );
    let document = run.stdout_document();
    assert_eq!(
        (field(&document, "verdict"), field(&document, "transport")),
        (&json!("satisfied"), &json!("sse")),
        "the result names the transport in use: {document}"
    );
    let paths = paths(&harness);
    let stream_at = paths
        .iter()
        .position(|path| path == "GET /event-subscriptions/sub_stub/events");
    let first_read_at = paths.iter().position(|path| path == "POST /graphql");
    assert!(
        stream_at.is_some() && stream_at < first_read_at,
        "the stream is attached before the first read, so no change falls between: {paths:?}"
    );
    assert!(
        paths.iter().all(|path| !path.contains("elsewhere")),
        "the address in the subscription reply is never requested: {paths:?}"
    );
}

#[rstest]
fn an_account_outside_the_preview_is_polled_and_asked_only_once(harness: Harness) {
    pending_then_passing(&harness);

    let first = harness.watch(&["--json", "--timeout", "20s"]);
    let second = harness.watch(&["--json", "--timeout", "20s"]);

    for run in [&first, &second] {
        assert_eq!(run.code, 0, "the checks pass by polling: {run:?}");
        assert_eq!(
            field(&run.stdout_document(), "transport"),
            "poll",
            "the result says the watch polled"
        );
    }
    assert_eq!(
        subscription_requests(&harness),
        1,
        "the second watch remembers what the first was told: {:?}",
        paths(&harness)
    );
}

#[rstest]
fn a_polling_watch_does_not_ask_for_a_stream(harness: Harness) {
    pending_then_passing(&harness);
    harness.github.stream_events(&[]);

    let run = harness.watch(&["--json", "--transport", "poll", "--timeout", "20s"]);

    assert_eq!(run.code, 0, "the checks pass: {run:?}");
    assert_eq!(
        field(&run.stdout_document(), "transport"),
        "poll",
        "--transport poll polls even where a stream could be had"
    );
    assert_eq!(subscription_requests(&harness), 0, "and asks for none");
}

#[rstest]
fn a_required_stream_that_is_refused_gives_no_verdict(harness: Harness) {
    harness
        .github
        .enqueue_checks(HEAD, &[("build", "COMPLETED", Some("SUCCESS"))]);

    let run = harness.watch(&["--json", "--transport", "sse", "--timeout", "20s"]);

    assert_eq!(
        run.code, 5,
        "the transport asked for is unavailable: {run:?}"
    );
    assert_eq!(
        run.stdout, "",
        "a passing pull request is still not a verdict"
    );
    let document = run.stderr_document();
    assert_eq!(
        field(&document, "code"),
        "transport_unavailable",
        "unexpected diagnostic: {document}"
    );
    assert!(
        field(&document, "message")
            .as_str()
            .is_some_and(|message| message.contains("event_streams_not_enabled")),
        "the reason is named: {document}"
    );
    assert_eq!(
        harness.github.graphql_requests(),
        0,
        "nothing is read through a transport that was refused"
    );
}

#[rstest]
fn a_required_stream_that_attaches_gives_a_verdict(harness: Harness) {
    pending_then_passing(&harness);
    harness
        .github
        .stream_events(&[StreamStep::EventAfterReads(1)]);

    let run = harness.watch(&["--json", "--transport", "sse", "--timeout", "20s"]);

    assert_eq!(run.code, 0, "the stream asked for was had: {run:?}");
    assert_eq!(
        field(&run.stdout_document(), "transport"),
        "sse",
        "and the result says so"
    );
}

#[rstest]
fn a_stream_that_drops_is_reported_and_the_watch_goes_on_by_polling(harness: Harness) {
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
    let disconnect = Arc::new(AtomicBool::new(false));
    harness.github.stream_events_with_close_gate(
        &[
            StreamStep::EventAfterReads(1),
            StreamStep::CloseAfterReads(2),
        ],
        Some(Arc::clone(&disconnect)),
    );

    let run = watch_until_started_then_disconnect(&harness, &disconnect);

    assert_eq!(
        run.code, 0,
        "losing the stream does not lose the verdict: {run:?}"
    );
    let records: Vec<Value> = run
        .stdout
        .lines()
        .map(|line| serde_json::from_str(line).expect("each stdout line is one JSON document"))
        .collect();
    let started = records.first().expect("a first record");
    assert_eq!(
        (field(started, "event"), field(started, "transport")),
        (&json!("started"), &json!("sse")),
        "the watch starts while the event stream is attached: {started}"
    );
    assert!(
        paths(&harness)
            .iter()
            .any(|path| path == &format!("GET {STREAM_PATH}")),
        "the watch opened the stream before it closed"
    );
    // The close gate makes the stream loss a later, distinct progress record.
    let lost = records
        .iter()
        .find(|record| field(record, "event") == "transport_changed")
        .expect("the stream disconnect is reported after the started record");
    assert_eq!(
        (field(lost, "transport"), field(lost, "reason")),
        (&json!("poll"), &json!("event_stream_disconnected")),
        "the record says what the transport is now and why: {lost}"
    );
    assert_eq!(
        records.last().map(|result| field(result, "verdict")),
        Some(&json!("satisfied")),
        "the terminal record carries the verdict"
    );
}

#[rstest]
fn a_person_is_told_the_watch_is_listening(harness: Harness) {
    pending_then_passing(&harness);
    harness
        .github
        .stream_events(&[StreamStep::EventAfterReads(1)]);

    let run = harness.watch(&["--timeout", "20s"]);

    assert_eq!(run.code, 0, "the checks pass: {run:?}");
    assert_eq!(
        run.stdout.lines().nth(1),
        Some("Listening for events from GitHub"),
        "the transcript says how changes are learned of: {}",
        run.stdout
    );
}

#[rstest]
fn a_reply_that_is_not_a_stream_is_never_read_as_one(harness: Harness) {
    pending_then_passing(&harness);
    harness.github.answer_streams_with_json();

    let run = harness.watch(&["--json", "--stream", "--timeout", "20s"]);

    assert_eq!(run.code, 0, "the watch polls instead: {run:?}");
    let started: Value = serde_json::from_str(run.stdout.lines().next().unwrap_or_default())
        .expect("the first line is a JSON document");
    assert_eq!(
        (
            field(&started, "transport"),
            field(&started, "transport_reason")
        ),
        (&json!("poll"), &json!("event_stream_protocol")),
        "a JSON body is a protocol fault, not an empty stream to reattach to: {started}"
    );
}
