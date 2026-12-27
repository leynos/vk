//! Driver tests for cancellation and a closed output stream.

use std::future::{pending, poll_fn};
use std::pin::pin;
use std::task::Poll;
use std::time::Duration;

use super::{RecordingSink, ScriptedSource, limits, snapshot};
use crate::github_app::clock::Clock as _;
use crate::github_app::clock::fake::FakeClock;
use crate::watch::observe::{Feeds, NoHints, observe};
use crate::watch::reducer::{Outcome, Stop};
use crate::watch::snapshot::CheckState;

#[tokio::test]
async fn cancellation_stops_before_any_request() {
    let source = ScriptedSource::new(Vec::new(), Ok(snapshot(&[CheckState::Success])));
    let clock = FakeClock::new();
    let mut sink = RecordingSink::default();

    let outcome = observe(
        limits(Duration::from_secs(3600)),
        Feeds {
            source: &source,
            hints: &mut NoHints,
            clock: &clock,
        },
        pin!(std::future::ready(())),
        &mut sink,
    )
    .await
    .outcome;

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
        Feeds {
            source: &source,
            hints: &mut NoHints,
            clock: &clock,
        },
        pin!(cancel),
        &mut sink,
    )
    .await
    .outcome;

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
        Feeds {
            source: &source,
            hints: &mut NoHints,
            clock: &clock,
        },
        pin!(pending()),
        &mut sink,
    )
    .await
    .outcome;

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

#[test]
fn a_read_that_finishes_after_the_deadline_gives_no_verdict() {
    use crate::watch::observe::{Woke, input_from};
    use crate::watch::reducer::Input;

    let late = input_from(
        Woke::Read(Ok(snapshot(&[CheckState::Success]))),
        &mut None,
        true,
    );

    assert!(
        matches!(late, Some(Input::DeadlineExpired)),
        "evidence that arrives once the time is up ends the watch as a timeout"
    );
}

#[tokio::test]
async fn a_failed_write_does_not_lose_a_verdict_already_reached() {
    // The first snapshot cannot be classified, so its progress and the
    // stop arrive in one batch; the write of the progress then fails.
    let source = ScriptedSource::new(Vec::new(), Ok(snapshot(&[CheckState::Unknown])));
    let clock = FakeClock::new();
    let mut sink = RecordingSink {
        is_broken: true,
        ..RecordingSink::default()
    };

    let outcome = observe(
        limits(Duration::from_secs(3600)),
        Feeds {
            source: &source,
            hints: &mut NoHints,
            clock: &clock,
        },
        pin!(pending()),
        &mut sink,
    )
    .await
    .outcome;

    assert_eq!(
        outcome,
        Outcome::Stopped(Stop::Unclassifiable),
        "the observation ends with what the reducer had already decided"
    );
}
