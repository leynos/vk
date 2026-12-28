//! Driver tests for an observation with an event stream beside it.

use std::collections::VecDeque;
use std::future::pending;
use std::pin::pin;
use std::time::Duration;

use rstest::rstest;

use super::{Answer, RecordingSink, ScriptedSource, limits, snapshot};
use crate::watch::clock::Clock as _;
use crate::watch::clock::fake::FakeClock;
use crate::watch::observe::{Feeds, Hints, Limits, Observation, SAFETY_MIN, observe};
use crate::watch::reducer::{
    Outcome, Progress, Stop, StreamLoss, StreamPolicy, StreamSignal, Transport, Verdict,
};
use crate::watch::snapshot::{CheckState, Snapshot};
use crate::watch::telemetry::recorded;

/// Delivers each signal once the source has been asked for a number of reads.
struct ScriptedHints<'a> {
    /// Signals not yet delivered, each with the reads it waits for.
    script: VecDeque<(u32, StreamSignal)>,
    /// The source whose reads are counted.
    source: &'a ScriptedSource,
}

impl Hints for ScriptedHints<'_> {
    async fn next(&mut self) -> StreamSignal {
        match self.script.front() {
            Some((reads, _)) if *reads <= self.source.requested.get() => {}
            _ => pending().await,
        }
        match self.script.pop_front() {
            Some((_, signal)) => signal,
            None => pending().await,
        }
    }
}

/// What one observation with a stream did.
struct Observed {
    /// How it ended.
    observation: Observation,
    /// Monotonic time it took.
    elapsed: Duration,
    /// Progress it reported.
    progress: Vec<Progress>,
}

/// Observe `source` under `policy`, delivering `script` beside it.
async fn observe_with(
    source: &ScriptedSource,
    policy: StreamPolicy,
    script: &[(u32, StreamSignal)],
) -> Observed {
    let clock = FakeClock::new();
    let mut sink = RecordingSink::default();
    let mut hints = ScriptedHints {
        script: script.iter().copied().collect(),
        source,
    };
    let limits = Limits {
        stream: policy,
        ..limits(Duration::from_secs(3600))
    };
    let observation = observe(
        limits,
        Feeds {
            source,
            hints: &mut hints,
            clock: &clock,
        },
        pin!(pending()),
        &mut sink,
    )
    .await;
    Observed {
        observation,
        elapsed: clock.elapsed(),
        progress: sink.seen,
    }
}

/// A snapshot with one pending check.
fn waiting() -> Snapshot {
    snapshot(&[CheckState::Pending])
}

/// A snapshot with one passing check.
fn passing() -> Snapshot {
    snapshot(&[CheckState::Success])
}

/// Whether the observation ended with a satisfied verdict.
fn is_satisfied(observation: &Observation) -> bool {
    matches!(
        observation.outcome,
        Outcome::Completed {
            verdict: Verdict::Satisfied,
            ..
        }
    )
}

#[tokio::test]
async fn nothing_is_read_until_the_stream_has_spoken() {
    let source = ScriptedSource::new(Vec::new(), Ok(passing()));
    let limits = Limits {
        stream: StreamPolicy::Preferred,
        ..limits(Duration::from_secs(600))
    };
    let clock = FakeClock::new();
    let mut hints = ScriptedHints {
        script: VecDeque::new(),
        source: &source,
    };

    let observation = observe(
        limits,
        Feeds {
            source: &source,
            hints: &mut hints,
            clock: &clock,
        },
        pin!(pending()),
        &mut RecordingSink::default(),
    )
    .await;

    assert!(
        matches!(
            observation.outcome,
            Outcome::Stopped(Stop::Timeout { last: None, .. })
        ),
        "a listener that never answers is bounded by the deadline: {observation:?}"
    );
    assert_eq!(source.fetches.get(), 0, "no read precedes the attachment");
}

#[tokio::test]
async fn an_attached_stream_stretches_the_pause_to_the_safety_interval() {
    let source = ScriptedSource::new(vec![Answer::Now(Ok(waiting()))], Ok(passing()));

    let observed = observe_with(
        &source,
        StreamPolicy::Preferred,
        &[(0, StreamSignal::Attached)],
    )
    .await;

    assert!(is_satisfied(&observed.observation), "the checks pass");
    assert_eq!(
        observed.elapsed, SAFETY_MIN,
        "with every check covered by events, polling is only a safety net"
    );
    assert_eq!(
        observed.observation.transport,
        Transport::Sse,
        "the transport in use is reported with the verdict"
    );
}

#[tokio::test]
async fn an_event_ends_the_pause_at_once() {
    let source = ScriptedSource::new(vec![Answer::Now(Ok(waiting()))], Ok(passing()));

    let observed = observe_with(
        &source,
        StreamPolicy::Preferred,
        &[(0, StreamSignal::Attached), (1, StreamSignal::Hint)],
    )
    .await;

    assert!(is_satisfied(&observed.observation), "the checks pass");
    assert_eq!(
        observed.elapsed,
        Duration::ZERO,
        "the event, not the timer, caused the next read"
    );
    assert_eq!(
        source.fetches.get(),
        3,
        "the pending read, the read the event caused, and its verification"
    );
}

#[tokio::test]
async fn an_event_that_overtakes_verification_costs_two_more_reads_before_a_verdict() {
    // The event is waiting when the verification's answer arrives: the
    // answer must not be believed ahead of it.
    let source = ScriptedSource::new(Vec::new(), Ok(passing()));

    let observed = observe_with(
        &source,
        StreamPolicy::Preferred,
        &[(0, StreamSignal::Attached), (2, StreamSignal::Hint)],
    )
    .await;

    assert!(is_satisfied(&observed.observation), "the checks pass");
    assert_eq!(
        source.fetches.get(),
        4,
        "the overtaken verification is discarded; a fresh read proposes and another confirms"
    );
}

#[rstest]
#[case::not_enabled(
    StreamSignal::Unavailable(StreamLoss::NotEnabled),
    StreamLoss::NotEnabled
)]
#[case::disconnected(
    StreamSignal::Detached(StreamLoss::Disconnected),
    StreamLoss::Disconnected
)]
#[tokio::test]
async fn without_a_stream_a_preferred_watch_polls_and_says_why(
    #[case] signal: StreamSignal,
    #[case] loss: StreamLoss,
) {
    let source = ScriptedSource::new(vec![Answer::Now(Ok(waiting()))], Ok(passing()));

    let observed = observe_with(&source, StreamPolicy::Preferred, &[(0, signal)]).await;

    assert!(is_satisfied(&observed.observation), "the checks pass");
    assert_eq!(
        observed.elapsed,
        Duration::from_secs(60),
        "the pause is the polling interval"
    );
    assert_eq!(
        observed.progress.first(),
        Some(&Progress::Transport {
            mode: Transport::Poll,
            reason: Some(loss)
        }),
        "the reason for polling is the first thing reported"
    );
    assert_eq!(observed.observation.transport, Transport::Poll, "polled");
}

#[tokio::test]
async fn a_required_stream_that_cannot_be_had_ends_the_watch_without_a_read() {
    let source = ScriptedSource::new(Vec::new(), Ok(passing()));

    let observed = observe_with(
        &source,
        StreamPolicy::Required,
        &[(0, StreamSignal::Unavailable(StreamLoss::NotEnabled))],
    )
    .await;

    assert_eq!(
        observed.observation.outcome,
        Outcome::Stopped(Stop::StreamUnavailable(StreamLoss::NotEnabled)),
        "a passing pull request is not reported through a transport that was refused"
    );
    assert_eq!(source.fetches.get(), 0, "nothing is read");
}

#[tokio::test]
async fn attachments_after_the_first_are_counted_as_reconnects() {
    // Each change of stream status causes one read; the checks stay
    // pending until every signal has been heard.
    let still_waiting = (0..4).map(|_| Answer::Now(Ok(waiting()))).collect();
    let source = ScriptedSource::new(still_waiting, Ok(passing()));
    let lost = StreamSignal::Detached(StreamLoss::Disconnected);

    let observed = observe_with(
        &source,
        StreamPolicy::Preferred,
        &[
            (0, StreamSignal::Attached),
            (1, lost),
            (2, StreamSignal::Attached),
            (3, lost),
            (4, StreamSignal::Attached),
        ],
    )
    .await;

    assert!(is_satisfied(&observed.observation), "the checks pass");
    assert_eq!(
        observed.observation.reconnects, 2,
        "the first attachment is not a reconnect; the two after it are"
    );
}

#[tokio::test]
async fn every_stream_signal_the_driver_hears_is_counted() {
    let source = ScriptedSource::new(vec![Answer::Now(Ok(waiting()))], Ok(passing()));

    let mut counted = recorded("vk.watch.stream.signals.total", || {
        observe_with(
            &source,
            StreamPolicy::Preferred,
            &[(0, StreamSignal::Attached), (1, StreamSignal::Hint)],
        )
    })
    .await;
    counted.sort();

    assert_eq!(
        counted,
        [
            (
                vec!["signal=attached".to_owned(), "reason=none".to_owned()],
                1
            ),
            (vec!["signal=hint".to_owned(), "reason=none".to_owned()], 1),
        ],
        "each signal is counted once, with only bounded labels"
    );
}

#[rstest]
#[case::unavailable_preferred(
    StreamPolicy::Preferred,
    &[(0, StreamSignal::Unavailable(StreamLoss::NotEnabled))],
    &["reason=event_streams_not_enabled"]
)]
#[case::unavailable_required_ends_instead(
    StreamPolicy::Required,
    &[(0, StreamSignal::Unavailable(StreamLoss::NotEnabled))],
    &[]
)]
#[case::detached_required_polls_while_retrying(
    StreamPolicy::Required,
    &[(0, StreamSignal::Detached(StreamLoss::Disconnected))],
    &["reason=event_stream_disconnected"]
)]
#[case::second_loss_while_polling(
    StreamPolicy::Preferred,
    &[
        (0, StreamSignal::Detached(StreamLoss::Disconnected)),
        (1, StreamSignal::Unavailable(StreamLoss::NotEnabled)),
    ],
    &["reason=event_stream_disconnected"]
)]
#[tokio::test]
async fn only_a_change_to_polling_counts_a_fallback(
    #[case] policy: StreamPolicy,
    #[case] script: &[(u32, StreamSignal)],
    #[case] expected: &[&str],
) {
    let source = ScriptedSource::new(vec![Answer::Now(Ok(waiting()))], Ok(passing()));

    let counted = recorded("vk.watch.stream.fallbacks.total", || {
        observe_with(&source, policy, script)
    })
    .await;

    let expected_events: Vec<_> = expected
        .iter()
        .map(|label| (vec![(*label).to_owned()], 1))
        .collect();
    assert_eq!(
        counted, expected_events,
        "a fallback is counted once, when polling begins after a loss"
    );
}
