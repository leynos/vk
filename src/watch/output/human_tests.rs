//! Tests for the human transcript.

use chrono::{DateTime, Duration as ChronoDuration, Utc};
use rstest::rstest;

use super::{HumanProgress, Style, Summary, write_header, write_summary};
use crate::watch::observe::ProgressSink;
use crate::watch::reducer::{Blocking, Progress, StreamLoss, Transport, Verdict};
use crate::watch::snapshot::{
    Base, CheckKind, CheckRecord, CheckState, Completeness, Counts, PrState, Snapshot,
};

/// A check with a details link.
fn check(name: &str, state: CheckState) -> CheckRecord {
    CheckRecord {
        name: name.to_owned(),
        kind: CheckKind::CheckRun,
        state,
        url: Some(format!("https://ci.example/{name}")),
        app: None,
        app_id: None,
        is_required: None,
    }
}

/// A complete snapshot of the given checks.
fn snapshot(checks: Vec<CheckRecord>) -> Snapshot {
    Snapshot {
        requirements: None,
        head_sha: "1234567890abcdef1234567890abcdef12345678".to_owned(),
        pr_state: PrState::Open,
        base: Base::default(),
        evidence: crate::watch::snapshot::Evidence::PullRequest(checks),
        completeness: Completeness::Complete,
        observed_at: DateTime::<Utc>::UNIX_EPOCH,
    }
}

/// Render a decorated summary four seconds after the snapshot.
fn render(verdict: Verdict, snapshot: &Snapshot, limit: usize, is_coloured: bool) -> String {
    render_in(Style::decorated(is_coloured), verdict, snapshot, limit)
}

/// Render a summary in `style`, four seconds after the snapshot.
fn render_in(style: Style, verdict: Verdict, snapshot: &Snapshot, limit: usize) -> String {
    let mut buffer = Vec::new();
    let summary = Summary {
        is_required: false,
        verdict,
        snapshot,
        limit,
        now: DateTime::<Utc>::UNIX_EPOCH + ChronoDuration::seconds(4),
        style,
    };
    write_summary(&mut buffer, &summary).expect("writing to memory succeeds");
    String::from_utf8(buffer).expect("output is UTF-8")
}

#[test]
fn progress_reads_as_an_append_only_transcript() {
    let mut buffer = Vec::new();
    write_header(&mut buffer, "https://github.com/octo/widgets/pull/7").expect("header");
    let mut sink = HumanProgress::new(&mut buffer);
    let events = [
        Progress::Pinned {
            head_sha: "1234567890abcdef1234567890abcdef12345678".to_owned(),
            attempt: None,
        },
        Progress::Checks {
            counts: Counts {
                satisfied: 2,
                failed: 0,
                pending: 3,
                unknown: 0,
            },
            changes: Vec::new(),
        },
        Progress::Blocked(Blocking::ChecksPending),
        Progress::Checks {
            counts: Counts {
                satisfied: 4,
                failed: 0,
                pending: 0,
                unknown: 1,
            },
            changes: Vec::new(),
        },
        Progress::Blocked(Blocking::Verifying),
    ];
    for event in &events {
        sink.report(event).expect("writing to memory succeeds");
    }
    insta::assert_snapshot!(String::from_utf8(buffer).expect("output is UTF-8"), @r"
    Watching https://github.com/octo/widgets/pull/7
    Revision 1234567890ab
    Checks: 2 satisfied, 0 failed, 3 pending
    Waiting: checks are still running
    Checks: 4 satisfied, 0 failed, 0 pending, 1 unknown
    Waiting: checks finished; confirming with a final read
    ");
}

#[test]
fn a_tally_is_not_repeated_until_it_changes_or_the_head_moves() {
    let tally = || Progress::Checks {
        counts: Counts {
            satisfied: 1,
            failed: 0,
            pending: 1,
            unknown: 0,
        },
        changes: Vec::new(),
    };
    let moved = Progress::HeadChanged {
        from: "1".repeat(40),
        to: "2".repeat(40),
    };
    let mut buffer = Vec::new();
    let mut sink = HumanProgress::new(&mut buffer);
    for event in [tally(), tally(), moved, tally()] {
        sink.report(&event).expect("writing to memory succeeds");
    }
    insta::assert_snapshot!(String::from_utf8(buffer).expect("output is UTF-8"), @"
    Checks: 1 satisfied, 0 failed, 1 pending
    Head moved from 111111111111 to 222222222222; starting again
    Checks: 1 satisfied, 0 failed, 1 pending
    ");
}

#[test]
fn a_moved_head_is_announced_with_both_revisions() {
    let mut buffer = Vec::new();
    HumanProgress::new(&mut buffer)
        .report(&Progress::HeadChanged {
            from: "1234567890abcdef1234567890abcdef12345678".to_owned(),
            to: "fedcba0987654321fedcba0987654321fedcba09".to_owned(),
        })
        .expect("writing to memory succeeds");
    insta::assert_snapshot!(
        String::from_utf8(buffer).expect("output is UTF-8"),
        @"Head moved from 1234567890ab to fedcba098765; starting again"
    );
}

#[test]
fn a_satisfied_summary_is_one_line() {
    let snapshot = snapshot(vec![
        check("build", CheckState::Success),
        check("docs", CheckState::Skipped),
    ]);
    insta::assert_snapshot!(render(Verdict::Satisfied, &snapshot, 50, false), @"
    ✔ CI satisfied for 1234567890ab: 2 satisfied, 0 failed, 0 pending (all observed checks; read 4s ago)
    ");
}

#[test]
fn a_failed_summary_links_failures_and_counts_the_hidden_ones() {
    let snapshot = snapshot(vec![
        check("build", CheckState::Success),
        check("lint", CheckState::Failure),
        check("test", CheckState::Failure),
        check("fuzz", CheckState::Failure),
    ]);
    insta::assert_snapshot!(render(Verdict::Failed, &snapshot, 2, false), @"
    ✖ CI failed for 1234567890ab: 1 satisfied, 3 failed, 0 pending (all observed checks; read 4s ago)
      ✖ lint  https://ci.example/lint
      ✖ test  https://ci.example/test
      … and 1 more failed checks
    ");
}

#[rstest]
#[case::satisfied(Verdict::Satisfied, &["CI satisfied for 1234567890ab:"])]
#[case::failed(Verdict::Failed, &["CI failed for 1234567890ab:", "lint"])]
fn a_plain_summary_is_words_only(#[case] verdict: Verdict, #[case] said: &[&str]) {
    let checks = ["lint", "test"].map(|name| check(name, CheckState::Failure));
    let shown = render_in(Style::PLAIN, verdict, &snapshot(checks.to_vec()), 1);
    let is_plain = shown.is_ascii() && !shown.contains('\x1b');
    let says_it = said.iter().all(|text| shown.contains(text));
    assert!(is_plain && says_it, "plain words, no symbols: {shown}");
}

#[test]
fn names_from_github_cannot_inject_terminal_control_sequences() {
    let mut hostile = check("evil\u{1b}[2J\nname", CheckState::Failure);
    hostile.url = Some("https://ci.example/\u{7}".to_owned());
    let text = render(Verdict::Failed, &snapshot(vec![hostile]), 50, false);
    assert!(
        !text.contains('\u{1b}') && !text.contains('\u{7}'),
        "control characters from GitHub must not reach the terminal: {text:?}"
    );
    assert_eq!(
        text.lines().count(),
        2,
        "an embedded newline cannot forge a line: {text:?}"
    );
}

#[test]
fn colour_only_decorates_the_headline() {
    let snapshot = snapshot(vec![check("build", CheckState::Success)]);
    let coloured = render(Verdict::Satisfied, &snapshot, 50, true);
    let plain = render(Verdict::Satisfied, &snapshot, 50, false);
    assert!(
        coloured.starts_with("\u{1b}[32m✔ CI satisfied\u{1b}[0m"),
        "the headline is coloured on request: {coloured:?}"
    );
    assert_eq!(
        coloured.replace("\u{1b}[32m", "").replace("\u{1b}[0m", ""),
        plain,
        "colour adds no information that the text lacks"
    );
}

/// A job record for run output.
fn job(name: &str, state: CheckState) -> CheckRecord {
    let mut record = check(name, state);
    record.kind = CheckKind::Job;
    record
}

/// A snapshot of a run on attempt 3 in `run_state` with the given jobs.
fn run_snapshot(run_state: CheckState, jobs: Vec<CheckRecord>) -> Snapshot {
    let run = CheckRecord {
        kind: CheckKind::WorkflowRun,
        url: Some("https://github.com/octo/widgets/actions/runs/42".to_owned()),
        ..check("CI", run_state)
    };
    Snapshot {
        evidence: crate::watch::snapshot::Evidence::run(3, run, jobs)
            .expect("test run evidence has one workflow run and only jobs"),
        ..snapshot(vec![])
    }
}
#[test]
fn a_run_summary_names_the_attempt_and_counts_its_jobs() {
    let jobs = vec![
        job("build", CheckState::Success),
        job("lint", CheckState::Failure),
    ];
    let snapshot = run_snapshot(CheckState::Success, jobs);
    let rendered = render(Verdict::Satisfied, &snapshot, 10, false);
    assert_eq!(
        rendered,
        concat!(
            "✔ CI satisfied for 1234567890ab, attempt 3: 1 satisfied, 1 failed, 0 pending ",
            "(jobs of the run; read 4s ago)\n"
        ),
        "a satisfied run lists no failures, even for a job it tolerates"
    );
}

#[test]
fn a_run_that_failed_without_a_failed_job_points_at_the_run() {
    let jobs = vec![job("build", CheckState::Success)];
    let snapshot = run_snapshot(CheckState::Failure, jobs);
    let rendered = render(Verdict::Failed, &snapshot, 10, false);
    assert!(
        rendered.ends_with("  ✖ CI  https://github.com/octo/widgets/actions/runs/42\n"),
        "the run itself explains the failure when no job does: {rendered}"
    );
}

#[test]
fn run_progress_is_worded_for_a_run() {
    let mut buffer = Vec::new();
    let mut sink = HumanProgress::new(&mut buffer);
    let events = [
        Progress::Blocked(Blocking::Starting),
        Progress::Pinned {
            head_sha: "1234567890abcdef1234567890abcdef12345678".to_owned(),
            attempt: Some(3),
        },
        Progress::Checks {
            counts: Counts {
                satisfied: 1,
                failed: 0,
                pending: 2,
                unknown: 0,
            },
            changes: Vec::new(),
        },
        Progress::Blocked(Blocking::ChecksPending),
        Progress::Blocked(Blocking::Verifying),
    ];
    for event in &events {
        sink.report(event).expect("writing to memory succeeds");
    }
    assert_eq!(
        String::from_utf8(buffer).expect("output is UTF-8"),
        concat!(
            "Waiting: reading from GitHub\n",
            "Revision 1234567890ab, attempt 3\n",
            "Jobs: 1 satisfied, 0 failed, 2 pending\n",
            "Waiting: the run is still in progress\n",
            "Waiting: the run finished; confirming with a final read\n",
        ),
        "a run transcript speaks of the attempt, its jobs, and the run"
    );
}

#[rstest]
#[case::listening(Transport::Sse, None, "Listening for events from GitHub\n")]
#[case::hybrid(
    Transport::Hybrid,
    None,
    "Listening for events from GitHub; commit statuses are polled\n"
)]
#[case::not_enabled(
    Transport::Poll,
    Some(StreamLoss::NotEnabled),
    "Polling: event streams are not enabled for this account\n"
)]
#[case::disconnected(
    Transport::Poll,
    Some(StreamLoss::Disconnected),
    "Polling: the event stream is disconnected\n"
)]
fn the_transport_is_said_in_one_line(
    #[case] mode: Transport,
    #[case] reason: Option<StreamLoss>,
    #[case] expected: &str,
) {
    let mut buffer = Vec::new();
    let mut sink = HumanProgress::new(&mut buffer);

    sink.report(&Progress::Transport { mode, reason })
        .expect("writing to memory succeeds");

    assert_eq!(
        String::from_utf8(buffer).expect("output is UTF-8"),
        expected,
        "a reader is told how changes are learned of, and why when it is by polling"
    );
}

/// A failed check carrying GitHub's marking.
fn failed(name: &str, is_required: bool) -> CheckRecord {
    CheckRecord {
        is_required: Some(is_required),
        ..check(name, CheckState::Failure)
    }
}

#[test]
fn a_failure_through_optional_checks_alone_is_said_to_be_so() {
    let snapshot = snapshot(vec![
        check("build", CheckState::Success),
        failed("preview", false),
    ]);
    insta::assert_snapshot!(render(Verdict::Failed, &snapshot, 5, false), @"
    ✖ CI failed for 1234567890ab: 1 satisfied, 1 failed, 0 pending (all observed checks; read 4s ago)
      ✖ preview  https://ci.example/preview
      None of the failed checks is required to merge; --required decides on those alone.
    ");
}

#[rstest]
#[case::a_required_failure(vec![failed("build", true), failed("preview", false)], true)]
#[case::an_unmarked_failure(
    vec![check("build", CheckState::Failure), failed("preview", false)],
    false
)]
fn no_such_claim_is_made_when_a_failure_is_or_may_be_required(
    #[case] checks: Vec<CheckRecord>,
    #[case] is_build_labelled: bool,
) {
    let text = render(Verdict::Failed, &snapshot(checks), 5, false);
    assert!(
        !text.contains("None of the failed checks"),
        "the note would mislead here: {text}"
    );
    assert_eq!(
        text.contains("build (required)"),
        is_build_labelled,
        "only a check marked required is labelled so: {text}"
    );
    assert!(
        text.contains("preview  https"),
        "an optional failure carries no label: {text}"
    );
}

#[test]
fn a_long_silence_is_broken_by_a_line_that_says_how_long_the_watch_has_run() {
    let minutes = |count: u64| std::time::Duration::from_secs(count * 60);
    let mut buffer = Vec::new();
    let mut sink = HumanProgress::new(&mut buffer);
    sink.report(&Progress::Blocked(Blocking::ChecksPending))
        .expect("progress");
    for minute in [1, 4, 6, 7, 11] {
        sink.idle(minutes(minute)).expect("idle");
    }
    let text = String::from_utf8(buffer).expect("output is UTF-8");
    insta::assert_snapshot!(text, @"
    Waiting: checks are still running
    Still watching after 6m
    Still watching after 11m
    ");
}
