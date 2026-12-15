//! Tests for the JSON Lines progress stream.

use chrono::{DateTime, Utc};
use serde_json::{Value, json};

use super::{StreamContext, StreamProgress};
use crate::watch::observe::ProgressSink;
use crate::watch::reducer::{Blocking, Progress, StreamLoss, Transport};
use crate::watch::snapshot::{CheckChange, CheckKind, CheckState, Counts, IncompleteReason};

/// Head most cases report.
const HEAD: &str = "1111111111111111111111111111111111111111";

/// What a stream wrote: its parsed lines and the next sequence number.
struct Written {
    /// One JSON value per line.
    records: Vec<Value>,
    /// Sequence the terminal result must carry.
    next_sequence: u64,
}

/// Stream `events` with at most `limit` change records per read.
fn stream(limit: usize, events: &[Progress]) -> Written {
    let mut buffer = Vec::new();
    let context = StreamContext {
        target_kind: "pull_request",
        target_url: "https://github.com/octo/widgets/pull/7",
        limit,
        now: || DateTime::<Utc>::UNIX_EPOCH,
    };
    let mut sink = StreamProgress::new(&mut buffer, context);
    for event in events {
        sink.report(event).expect("writing to memory succeeds");
    }
    let next_sequence = sink.next_sequence();
    let text = String::from_utf8(buffer).expect("output is UTF-8");
    assert!(
        text.is_empty() || text.ends_with('\n'),
        "every record is newline-terminated: {text:?}"
    );
    Written {
        records: text
            .lines()
            .map(|line| serde_json::from_str(line).expect("each line is one JSON document"))
            .collect(),
        next_sequence,
    }
}

/// A change of the check run `name`.
fn change(name: &str, from: Option<CheckState>, to: Option<CheckState>) -> CheckChange {
    CheckChange {
        name: name.to_owned(),
        kind: CheckKind::CheckRun,
        from,
        to,
    }
}

/// A tally with `pending` running checks and `satisfied` passing ones.
fn tally(satisfied: usize, pending: usize) -> Counts {
    Counts {
        satisfied,
        pending,
        ..Counts::default()
    }
}

/// The first read of `HEAD`: pinned, then a tally with nothing to compare.
fn first_read() -> Vec<Progress> {
    vec![
        Progress::Pinned {
            head_sha: HEAD.to_owned(),
            attempt: None,
        },
        Progress::Checks {
            counts: tally(0, 1),
            changes: Vec::new(),
        },
        Progress::Blocked(Blocking::ChecksPending),
    ]
}

#[test]
fn a_watch_streams_what_changed_in_sequence() {
    let mut events = first_read();
    events.push(Progress::Checks {
        counts: tally(1, 0),
        changes: vec![change(
            "build",
            Some(CheckState::Pending),
            Some(CheckState::Success),
        )],
    });
    events.push(Progress::Blocked(Blocking::Verifying));

    let written = stream(50, &events);

    let rendered: Vec<String> = written.records.iter().map(Value::to_string).collect();
    insta::assert_snapshot!("stream_records", rendered.join("\n"));
    assert_eq!(
        written.next_sequence, 4,
        "the result record continues the sequence"
    );
}

#[test]
fn sequence_numbers_are_contiguous_from_zero() {
    let mut events = first_read();
    events.push(Progress::HeadChanged {
        from: HEAD.to_owned(),
        to: "2".repeat(40),
    });
    events.push(Progress::Blocked(Blocking::UpstreamUnavailable));

    let written = stream(50, &events);

    let sequences: Vec<Option<u64>> = written
        .records
        .iter()
        .map(|record| record.get("sequence").and_then(Value::as_u64))
        .collect();
    let expected: Vec<Option<u64>> = (0..written.next_sequence).map(Some).collect();
    assert_eq!(sequences, expected, "a consumer can detect a missing line");
}

#[test]
fn a_tally_after_a_move_names_the_new_head() {
    let moved = "2".repeat(40);
    let written = stream(
        50,
        &[
            Progress::Pinned {
                head_sha: HEAD.to_owned(),
                attempt: None,
            },
            Progress::HeadChanged {
                from: HEAD.to_owned(),
                to: moved.clone(),
            },
            Progress::Checks {
                counts: tally(1, 0),
                changes: Vec::new(),
            },
        ],
    );

    let last = written.records.last().expect("a tally was written");
    assert_eq!(
        (last.get("event"), last.get("head_sha")),
        (Some(&json!("snapshot")), Some(&json!(moved))),
        "evidence is always labelled with the head it belongs to: {last}"
    );
}

#[test]
fn change_records_are_bounded_and_the_tally_says_so() {
    let changes: Vec<CheckChange> = (0..5)
        .map(|index| change(&format!("job-{index}"), None, Some(CheckState::Pending)))
        .collect();
    let written = stream(
        2,
        &[Progress::Checks {
            counts: tally(0, 5),
            changes,
        }],
    );

    let events: Vec<&Value> = written
        .records
        .iter()
        .filter_map(|record| record.get("event"))
        .collect();
    assert_eq!(
        events,
        [
            &json!("check_changed"),
            &json!("check_changed"),
            &json!("snapshot")
        ],
        "at most the limit of change records precede the tally"
    );
    assert_eq!(
        written
            .records
            .last()
            .and_then(|tally| tally.get("check_changes")),
        Some(&json!({ "total": 5, "returned": 2, "truncated": true })),
        "the tally reports what was left out"
    );
}

#[rstest::rstest]
#[case::upstream(Blocking::UpstreamUnavailable, Some("upstream_unavailable"))]
#[case::partial(
    Blocking::EvidenceIncomplete(IncompleteReason::InconsistentRead),
    Some("evidence_incomplete")
)]
#[case::running(Blocking::ChecksPending, None)]
#[case::no_checks(Blocking::NoChecks, None)]
#[case::verifying(Blocking::Verifying, None)]
fn only_a_read_that_must_be_repeated_is_deferred(
    #[case] blocking: Blocking,
    #[case] reason: Option<&str>,
) {
    let written = stream(50, &[Progress::Blocked(blocking)]);

    let reasons: Vec<Option<&str>> = written
        .records
        .iter()
        .map(|record| record.get("reason").and_then(Value::as_str))
        .collect();
    let expected: Vec<Option<&str>> = reason.into_iter().map(Some).collect();
    assert_eq!(
        reasons, expected,
        "ordinary waiting is not news; a repeated read is: {:?}",
        written.records
    );
}

#[test]
fn hostile_names_stay_inside_one_json_string() {
    let written = stream(
        50,
        &[Progress::Checks {
            counts: tally(0, 1),
            changes: vec![change(
                "evil\n{\"event\":\"result\"}",
                None,
                Some(CheckState::Pending),
            )],
        }],
    );

    assert_eq!(
        written.records.len(),
        2,
        "a newline in a check name cannot forge a record"
    );
    assert_eq!(
        written
            .records
            .first()
            .and_then(|record| record.pointer("/check/name")),
        Some(&json!("evil\n{\"event\":\"result\"}")),
        "the name survives intact as data"
    );
}

/// A change of transport.
const fn transport(mode: Transport, reason: Option<StreamLoss>) -> Progress {
    Progress::Transport { mode, reason }
}

#[test]
fn a_stream_starts_by_naming_its_transport_and_why_it_polls() {
    let mut events = vec![transport(Transport::Poll, Some(StreamLoss::NotEnabled))];
    events.extend(first_read());

    let written = stream(50, &events);

    let started = written.records.first().expect("a first record");
    assert_eq!(
        (
            started.get("event"),
            started.get("transport"),
            started.get("transport_reason")
        ),
        (
            Some(&json!("started")),
            Some(&json!("poll")),
            Some(&json!("event_streams_not_enabled"))
        ),
        "the reason for polling is a stable code on the first record"
    );
    assert_eq!(
        written.next_sequence, 2,
        "a transport known before the first record is not a record of its own"
    );
}

#[test]
fn a_stream_that_listens_gives_no_reason() {
    let mut events = vec![transport(Transport::Sse, None)];
    events.extend(first_read());

    let written = stream(50, &events);

    let started = written.records.first().expect("a first record");
    assert_eq!(
        (started.get("transport"), started.get("transport_reason")),
        (Some(&json!("sse")), None),
        "an absent reason is an absent field, not a null"
    );
}

#[test]
fn a_later_change_of_transport_is_a_record_in_sequence() {
    let mut events = vec![transport(Transport::Sse, None)];
    events.extend(first_read());
    events.push(transport(Transport::Poll, Some(StreamLoss::Disconnected)));
    events.push(transport(Transport::Hybrid, None));

    let written = stream(50, &events);

    let changes: Vec<&Value> = written
        .records
        .iter()
        .filter(|record| record.get("event") == Some(&json!("transport_changed")))
        .collect();
    assert_eq!(
        changes
            .iter()
            .map(|record| (
                record.get("sequence").and_then(Value::as_u64),
                record.get("transport").and_then(Value::as_str),
                record.get("reason").and_then(Value::as_str),
            ))
            .collect::<Vec<_>>(),
        [
            (Some(2), Some("poll"), Some("event_stream_disconnected")),
            (Some(3), Some("hybrid"), None)
        ],
        "each change says what the transport is now and why: {:?}",
        written.records
    );
}

#[test]
fn a_long_silence_is_broken_by_a_heartbeat_even_before_the_start() {
    let minutes = |count: u64| std::time::Duration::from_secs(count * 60);
    let mut buffer = Vec::new();
    let context = StreamContext {
        target_kind: "pull_request",
        target_url: "https://github.com/octo/widgets/pull/7",
        limit: 5,
        now: || DateTime::<Utc>::UNIX_EPOCH,
    };
    let mut sink = StreamProgress::new(&mut buffer, context);
    for minute in [0, 6] {
        sink.idle(minutes(minute))
            .expect("writing to memory succeeds");
    }
    for event in first_read() {
        sink.report(&event).expect("writing to memory succeeds");
    }
    for minute in [7, 9, 12, 13] {
        sink.idle(minutes(minute))
            .expect("writing to memory succeeds");
    }
    let next_sequence = sink.next_sequence();
    let text = String::from_utf8(buffer).expect("output is UTF-8");
    let records: Vec<Value> = text
        .lines()
        .map(|line| serde_json::from_str(line).expect("each line is one JSON document"))
        .collect();
    let events: Vec<&str> = records
        .iter()
        .filter_map(|record| record["event"].as_str())
        .collect();
    assert_eq!(
        events,
        ["heartbeat", "started", "snapshot", "heartbeat"],
        "a heartbeat for each five minutes of silence, before the first read too: {text}"
    );
    assert_eq!(
        records
            .last()
            .map(|record| (&record["sequence"], &record["elapsed_seconds"])),
        Some((&json!(3), &json!(720))),
        "a heartbeat takes its place in the sequence and says how long the watch has run"
    );
    assert_eq!(next_sequence, 4, "the result follows the heartbeat");
}
