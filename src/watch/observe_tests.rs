//! Tests for the observation driver, on a fake clock that advances only when
//! the driver sleeps: pacing and deadlines are measured exactly, with no waits.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::future::{pending, poll_fn};
use std::io;
use std::pin::pin;
use std::task::Poll;
use std::time::Duration;

use chrono::{DateTime, Utc};
use rstest::rstest;

use super::{Limits, ProgressSink, observe};
use crate::watch::clock::Clock as _;
use crate::watch::clock::fake::FakeClock;
use crate::watch::reducer::{Blocking, FetchFailure, Outcome, Progress, Stop, Verdict};
use crate::watch::snapshot::{
    CheckKind, CheckRecord, CheckState, Completeness, Counts, PrState, Snapshot, SnapshotSource,
};

/// Head commit used by every case.
const HEAD: &str = "1111111111111111111111111111111111111111";

/// A complete, open snapshot of `HEAD` with one check per state.
fn snapshot(states: &[CheckState]) -> Snapshot {
    Snapshot {
        head_sha: HEAD.to_owned(),
        pr_state: PrState::Open,
        checks: states
            .iter()
            .map(|state| CheckRecord {
                name: "check".to_owned(),
                kind: CheckKind::CheckRun,
                state: state.clone(),
                url: None,
                app: None,
            })
            .collect(),
        completeness: Completeness::Complete,
        observed_at: DateTime::<Utc>::UNIX_EPOCH,
    }
}

/// One scripted answer to a fetch.
enum Answer {
    /// Return this result.
    Now(Result<Snapshot, FetchFailure>),
    /// Never return.
    Hang,
}

/// Answers fetches from a script, repeating the last answer when it runs out.
struct ScriptedSource {
    /// Answers not yet given.
    script: RefCell<VecDeque<Answer>>,
    /// Result repeated after the script is exhausted.
    fallback: Result<Snapshot, FetchFailure>,
    /// Number of fetches started.
    fetches: Cell<u32>,
}

impl ScriptedSource {
    /// Answer with `script`, then with `fallback` forever.
    fn new(script: Vec<Answer>, fallback: Result<Snapshot, FetchFailure>) -> Self {
        Self {
            script: RefCell::new(script.into()),
            fallback,
            fetches: Cell::new(0),
        }
    }
}

impl SnapshotSource for ScriptedSource {
    async fn fetch(&self) -> Result<Snapshot, FetchFailure> {
        self.fetches.set(self.fetches.get() + 1);
        let answer = self.script.borrow_mut().pop_front();
        match answer {
            Some(Answer::Now(result)) => result,
            Some(Answer::Hang) => pending().await,
            None => self.fallback.clone(),
        }
    }
}

/// Records progress, optionally failing like a closed pipe.
#[derive(Default)]
struct RecordingSink {
    /// Progress received.
    seen: Vec<Progress>,
    /// Fail every write.
    is_broken: bool,
}

impl ProgressSink for RecordingSink {
    fn report(&mut self, progress: &Progress) -> io::Result<()> {
        if self.is_broken {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        self.seen.push(progress.clone());
        Ok(())
    }
}

/// Limits with a one-minute poll interval and the given deadline.
fn limits(deadline: Duration) -> Limits {
    Limits {
        expected_head: None,
        deadline,
        poll_min: Duration::from_secs(60),
        poll_max: Duration::from_secs(120),
    }
}

/// What an observation that nobody cancelled produced.
struct Observed {
    /// How the observation ended.
    outcome: Outcome,
    /// Fake time that passed.
    elapsed: Duration,
    /// Progress reported along the way.
    progress: Vec<Progress>,
}

/// Observe `source` until it finishes or `deadline` expires.
async fn observe_uncancelled(source: &ScriptedSource, deadline: Duration) -> Observed {
    let clock = FakeClock::new();
    let mut sink = RecordingSink::default();
    let outcome = observe(limits(deadline), source, &clock, pin!(pending()), &mut sink).await;
    Observed {
        outcome,
        elapsed: clock.elapsed(),
        progress: sink.seen,
    }
}

/// Pending answer.
fn pending_answer() -> Answer {
    Answer::Now(Ok(snapshot(&[CheckState::Pending])))
}

#[rstest]
#[case::satisfied(CheckState::Success, Verdict::Satisfied)]
#[case::failed(CheckState::Failure, Verdict::Failed)]
#[tokio::test]
async fn polls_until_checks_finish_then_verifies(
    #[case] terminal: CheckState,
    #[case] expected: Verdict,
) {
    let source = ScriptedSource::new(vec![pending_answer()], Ok(snapshot(&[terminal])));

    let observed = observe_uncancelled(&source, Duration::from_secs(3600)).await;
    let outcome = observed.outcome;

    assert!(
        matches!(&outcome, Outcome::Completed { verdict, .. } if *verdict == expected),
        "unexpected outcome: {outcome:?}"
    );
    assert_eq!(
        source.fetches.get(),
        3,
        "one pending read, one terminal read, and one verification"
    );
    assert_eq!(
        observed.elapsed,
        Duration::from_secs(60),
        "exactly one pacing interval separates the routine reads"
    );
    let pending_counts = Counts {
        satisfied: 0,
        failed: 0,
        pending: 1,
        unknown: 0,
    };
    assert_eq!(
        observed.progress.get(..3),
        Some(
            [
                Progress::Pinned {
                    head_sha: HEAD.to_owned()
                },
                Progress::Counts(pending_counts),
                Progress::Blocked(Blocking::ChecksPending),
            ]
            .as_slice()
        ),
        "progress names the revision, the tally, and the reason for waiting"
    );
}

#[tokio::test]
async fn the_deadline_ends_a_pending_observation_on_time() {
    let source = ScriptedSource::new(Vec::new(), Ok(snapshot(&[CheckState::Pending])));

    let observed = observe_uncancelled(&source, Duration::from_secs(150)).await;
    let outcome = observed.outcome;

    let Outcome::Stopped(Stop::Timeout { last, blocking }) = outcome else {
        panic!("expected a timeout, got {outcome:?}");
    };
    assert_eq!(
        blocking,
        Blocking::ChecksPending,
        "the blocking reason is kept"
    );
    assert_eq!(
        last.map(|snapshot| snapshot.head_sha),
        Some(HEAD.to_owned()),
        "the last observation is kept"
    );
    assert_eq!(
        observed.elapsed,
        Duration::from_secs(150),
        "the final pause is clipped to the deadline rather than overrunning it"
    );
    assert_eq!(source.fetches.get(), 3, "reads at 0 s, 60 s, and 120 s");
}

#[tokio::test]
async fn the_deadline_interrupts_a_read_that_never_returns() {
    let source = ScriptedSource::new(vec![Answer::Hang], Ok(snapshot(&[])));

    let observed = observe_uncancelled(&source, Duration::from_secs(90)).await;
    let outcome = observed.outcome;

    assert!(
        matches!(
            &outcome,
            Outcome::Stopped(Stop::Timeout {
                last: None,
                blocking: Blocking::Starting
            })
        ),
        "a hung first read times out with nothing observed: {outcome:?}"
    );
    assert_eq!(
        observed.elapsed,
        Duration::from_secs(90),
        "stopped at the deadline"
    );
}

#[tokio::test]
async fn a_transient_failure_is_retried_after_a_pause() {
    let source = ScriptedSource::new(
        vec![Answer::Now(Err(FetchFailure::Transient))],
        Ok(snapshot(&[CheckState::Success])),
    );

    let observed = observe_uncancelled(&source, Duration::from_secs(3600)).await;
    let outcome = observed.outcome;

    assert!(
        matches!(
            &outcome,
            Outcome::Completed {
                verdict: Verdict::Satisfied,
                ..
            }
        ),
        "the observation recovers: {outcome:?}"
    );
    assert_eq!(
        observed.elapsed,
        Duration::from_secs(60),
        "one pause before the retry"
    );
}

#[rstest]
#[case::denied(FetchFailure::AccessDenied, Stop::AccessDenied)]
#[case::protocol(FetchFailure::Protocol, Stop::Protocol)]
#[tokio::test]
async fn a_permanent_failure_stops_without_retrying(
    #[case] failure: FetchFailure,
    #[case] expected: Stop,
) {
    let source = ScriptedSource::new(vec![Answer::Now(Err(failure))], Ok(snapshot(&[])));

    let observed = observe_uncancelled(&source, Duration::from_secs(3600)).await;
    let outcome = observed.outcome;

    assert_eq!(outcome, Outcome::Stopped(expected), "unexpected outcome");
    assert_eq!(
        source.fetches.get(),
        1,
        "a permanent failure is not retried"
    );
}

#[tokio::test]
async fn cancellation_stops_before_any_request() {
    let source = ScriptedSource::new(Vec::new(), Ok(snapshot(&[CheckState::Success])));
    let clock = FakeClock::new();
    let mut sink = RecordingSink::default();

    let outcome = observe(
        limits(Duration::from_secs(3600)),
        &source,
        &clock,
        pin!(std::future::ready(())),
        &mut sink,
    )
    .await;

    assert_eq!(outcome, Outcome::Stopped(Stop::Interrupted), "cancelled");
    assert_eq!(
        source.fetches.get(),
        0,
        "a cancelled observation issues no request"
    );
}

#[tokio::test]
async fn cancellation_during_a_pause_stops_without_another_read() {
    let source = ScriptedSource::new(Vec::new(), Ok(snapshot(&[CheckState::Pending])));
    let clock = FakeClock::new();
    let mut sink = RecordingSink::default();
    // Becomes ready once the first read has started, so it is first seen
    // while the driver is pacing.
    let cancel = poll_fn(|_| {
        if source.fetches.get() >= 1 {
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    });

    let outcome = observe(
        limits(Duration::from_secs(3600)),
        &source,
        &clock,
        pin!(cancel),
        &mut sink,
    )
    .await;

    assert_eq!(outcome, Outcome::Stopped(Stop::Interrupted), "cancelled");
    assert_eq!(source.fetches.get(), 1, "no read follows cancellation");
    assert_eq!(
        clock.elapsed(),
        Duration::ZERO,
        "the pause is abandoned at once"
    );
}

#[tokio::test]
async fn a_closed_output_stream_cancels_the_observation() {
    let source = ScriptedSource::new(Vec::new(), Ok(snapshot(&[CheckState::Pending])));
    let clock = FakeClock::new();
    let mut sink = RecordingSink {
        is_broken: true,
        ..RecordingSink::default()
    };

    let outcome = observe(
        limits(Duration::from_secs(3600)),
        &source,
        &clock,
        pin!(pending()),
        &mut sink,
    )
    .await;

    assert_eq!(
        outcome,
        Outcome::Stopped(Stop::Interrupted),
        "nobody is reading, so no further requests are spent"
    );
    assert_eq!(
        source.fetches.get(),
        1,
        "observation stops at the first failed write"
    );
}

#[tokio::test]
async fn an_expected_head_that_does_not_match_is_superseded() {
    let source = ScriptedSource::new(Vec::new(), Ok(snapshot(&[CheckState::Success])));
    let clock = FakeClock::new();
    let mut sink = RecordingSink::default();
    let pinned = "2".repeat(40);
    let limits = Limits {
        expected_head: Some(pinned.clone()),
        ..limits(Duration::from_secs(3600))
    };

    let outcome = observe(limits, &source, &clock, pin!(pending()), &mut sink).await;

    assert_eq!(
        outcome,
        Outcome::Stopped(Stop::Superseded {
            pinned,
            found: HEAD.to_owned()
        }),
        "a passing head that is not the expected one is never a pass"
    );
}
