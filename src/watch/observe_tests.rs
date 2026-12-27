//! Tests for the observation driver, on a fake clock that advances only when
//! the driver sleeps: pacing and deadlines are measured exactly, with no waits.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::future::pending;
use std::io;
use std::pin::pin;
use std::time::Duration;

use chrono::{DateTime, Utc};
use rstest::rstest;

use super::{Feeds, Limits, NoHints, ProgressSink, observe};
use crate::github_app::clock::Clock as _;
use crate::github_app::clock::fake::FakeClock;
use crate::watch::reducer::{
    Blocking, FetchFailure, HeadPolicy, Outcome, Progress, Stop, StreamPolicy, Verdict,
};
use crate::watch::snapshot::{
    Base, CheckKind, CheckRecord, CheckState, Completeness, Counts, PrState, Snapshot,
    SnapshotSource,
};

#[path = "observe_tests/cancel.rs"]
mod cancel;
#[path = "observe_tests/hints.rs"]
mod hints;
#[path = "observe_tests/revision.rs"]
mod revision;

/// Head commit used by most cases.
const HEAD: &str = "1111111111111111111111111111111111111111";

/// A complete, open snapshot of `HEAD` with one check per state.
fn snapshot(states: &[CheckState]) -> Snapshot {
    Snapshot {
        requirements: None,
        head_sha: crate::watch::plan::CommitSha::parse(HEAD).expect("valid test SHA"),
        pr_state: PrState::Open,
        base: Base::default(),
        attempt: None,
        jobs: Vec::new(),
        checks: states
            .iter()
            .map(|state| CheckRecord {
                name: "check".to_owned(),
                kind: CheckKind::CheckRun,
                state: *state,
                url: None,
                app: None,
                app_id: None,
                is_required: None,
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
    /// Number of fetches asked for, whether or not they were started.
    requested: Cell<u32>,
}

impl ScriptedSource {
    /// Answer with `script`, then with `fallback` forever.
    fn new(script: Vec<Answer>, fallback: Result<Snapshot, FetchFailure>) -> Self {
        Self {
            script: RefCell::new(script.into()),
            fallback,
            fetches: Cell::new(0),
            requested: Cell::new(0),
        }
    }
}

impl SnapshotSource for ScriptedSource {
    /// Asking is counted apart from starting, so that a scripted signal can
    /// be waiting before the answer to the read it follows.
    fn fetch(&self) -> impl Future<Output = Result<Snapshot, FetchFailure>> {
        self.requested.set(self.requested.get() + 1);
        async move {
            self.fetches.set(self.fetches.get() + 1);
            let answer = self.script.borrow_mut().pop_front();
            match answer {
                Some(Answer::Now(result)) => result,
                Some(Answer::Hang) => pending().await,
                None => self.fallback.clone(),
            }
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
    /// Times at which the driver said it was about to wait.
    idle_at: Vec<Duration>,
}

impl ProgressSink for RecordingSink {
    fn report(&mut self, progress: &Progress) -> io::Result<()> {
        if self.is_broken {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        self.seen.push(progress.clone());
        Ok(())
    }

    fn idle(&mut self, elapsed: Duration) -> io::Result<()> {
        self.idle_at.push(elapsed);
        Ok(())
    }
}

/// Limits with a one-minute poll interval and the given deadline.
fn limits(deadline: Duration) -> Limits {
    Limits {
        head_policy: HeadPolicy::Pin(None),
        expected_attempt: None,
        stream: StreamPolicy::Off,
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
    /// Times at which the sink was told the driver was about to wait.
    idle_at: Vec<Duration>,
}

/// Observe `source` until it finishes or `deadline` expires.
async fn observe_uncancelled(source: &ScriptedSource, deadline: Duration) -> Observed {
    let clock = FakeClock::new();
    let mut sink = RecordingSink::default();
    let outcome = observe(
        limits(deadline),
        Feeds {
            source,
            hints: &mut NoHints,
            clock: &clock,
        },
        pin!(pending()),
        &mut sink,
    )
    .await
    .outcome;
    Observed {
        outcome,
        elapsed: clock.elapsed(),
        progress: sink.seen,
        idle_at: sink.idle_at,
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
                    head_sha: HEAD.to_owned(),
                    attempt: None,
                },
                Progress::Checks {
                    counts: pending_counts,
                    changes: Vec::new()
                },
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
        last.map(|snapshot| snapshot.head_sha.to_string()),
        Some(HEAD.to_owned()),
        "the last observation is kept"
    );
    assert_eq!(
        observed.elapsed,
        Duration::from_secs(150),
        "the final pause is clipped to the deadline rather than overrunning it"
    );
    assert_eq!(source.fetches.get(), 3, "reads at 0 s, 60 s, and 120 s");
    let seconds: Vec<u64> = observed.idle_at.iter().map(Duration::as_secs).collect();
    assert_eq!(
        (seconds.first(), seconds.last()),
        (Some(&0), Some(&120)),
        "the sink hears the time before every wait, so it can break a long silence: {seconds:?}"
    );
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
#[case::signing(FetchFailure::Signing, Stop::Signing)]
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
