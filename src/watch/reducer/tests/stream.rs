//! How the observation reacts to its event stream.
//!
//! The named cases follow the design's "attach, then observe" steps. The
//! property for `INV-dirty` is in `overtaken`.

use proptest::prelude::*;
use rstest::rstest;

use super::{HEAD, fetched, finished, snapshot};
use crate::watch::reducer::{
    Cadence, Effect, FetchFailure, HeadPolicy, Input, Outcome, Progress, Purpose, Stop, StreamLoss,
    StreamPolicy, StreamSignal, Transport, Verdict, WatchState,
};
use crate::watch::snapshot::{CheckKind, CheckState, Completeness, IncompleteReason, Snapshot};

/// A started observation that wants a stream as `policy` says.
fn started(policy: StreamPolicy) -> (WatchState, Vec<Effect>) {
    let mut state = WatchState::new(HeadPolicy::Pin(None)).with_stream(policy);
    let effects = state.step(Input::Start);
    (state, effects)
}

proptest! {
    #[test]
    fn generated_stream_transitions_preserve_fallback_and_attachment_counts(
        signals in prop::collection::vec(0u8..4, 0..80),
    ) {
        let (mut state, _) = started(StreamPolicy::Preferred);
        let mut attachments = 0u32;
        let mut was_polling = false;
        for choice in signals {
            let signal = match choice {
                0 => StreamSignal::Attached,
                1 => StreamSignal::Detached(StreamLoss::Disconnected),
                2 => StreamSignal::Unavailable(StreamLoss::NotEnabled),
                _ => StreamSignal::Hint,
            };
            attachments += u32::from(matches!(signal, StreamSignal::Attached));
            let (_, fallback) = state.step_with_fallback(Input::Stream(signal));
            let (transport, total) = state.transport_summary();
            prop_assert_eq!(total, attachments, "attachments track every accepted attach signal");
            if let Some((_, count)) = fallback {
                prop_assert_eq!(transport, Transport::Poll, "fallback enters polling");
                prop_assert!(!was_polling, "a changed reason while polling is not a new fallback");
                prop_assert_eq!(count, attachments, "fallback carries the attachment count");
            }
            was_polling = transport == Transport::Poll && (was_polling || fallback.is_some());
        }
    }
}

/// Send one stream signal.
fn signal(state: &mut WatchState, signal: StreamSignal) -> Vec<Effect> {
    state.step(Input::Stream(signal))
}

/// Answer the request `effects` made with `snapshot`.
fn answer(state: &mut WatchState, effects: &[Effect], snapshot: Snapshot) -> Vec<Effect> {
    let (ticket, _) = fetched(effects);
    state.step(Input::Snapshot { ticket, snapshot })
}

/// A snapshot with one passing check run.
fn passing() -> Snapshot {
    snapshot(HEAD, &[CheckState::Success])
}

/// A snapshot with one pending check run.
fn pending() -> Snapshot {
    snapshot(HEAD, &[CheckState::Pending])
}

/// A snapshot with one pending commit status, which no event announces.
fn pending_status() -> Snapshot {
    pending_of(CheckKind::Status)
}

/// A pending snapshot whose checks are all of `kind`.
fn pending_of(kind: CheckKind) -> Snapshot {
    let mut snapshot = pending();
    let crate::watch::snapshot::Evidence::PullRequest(records) = &mut snapshot.evidence else {
        panic!("fixture requires pull request checks")
    };
    for check in records {
        check.kind = kind;
    }
    snapshot
}

/// A pending snapshot that is missing part of its collection.
fn partial() -> Snapshot {
    Snapshot {
        completeness: Completeness::Incomplete(IncompleteReason::CollectionLimit),
        ..pending()
    }
}

/// The transports reported in `effects`, in order.
fn transports(effects: &[Effect]) -> Vec<(Transport, Option<StreamLoss>)> {
    effects
        .iter()
        .filter_map(|effect| match effect {
            Effect::Report(Progress::Transport { mode, reason }) => Some((*mode, *reason)),
            _ => None,
        })
        .collect()
}

/// Whether `effects` ask for a read.
fn reads(effects: &[Effect]) -> bool {
    effects
        .iter()
        .any(|effect| matches!(effect, Effect::Fetch { .. }))
}

#[test]
fn without_a_stream_the_first_read_is_immediate_and_signals_are_ignored() {
    let (mut state, effects) = started(StreamPolicy::Off);
    assert!(reads(&effects), "a polling watch reads at once");
    let before = state.clone();
    for ignored in [
        StreamSignal::Attached,
        StreamSignal::Hint,
        StreamSignal::Unavailable(StreamLoss::NotEnabled),
    ] {
        assert_eq!(
            signal(&mut state, ignored),
            [],
            "{ignored:?} means nothing to a polling watch"
        );
    }
    assert_eq!(state, before, "and changes nothing");
}

#[rstest]
#[case::preferred(StreamPolicy::Preferred)]
#[case::required(StreamPolicy::Required)]
fn the_first_read_waits_for_the_stream_to_attach(#[case] policy: StreamPolicy) {
    let (mut state, effects) = started(policy);
    assert_eq!(effects, [], "nothing is read before the stream has spoken");
    assert_eq!(
        signal(&mut state, StreamSignal::Hint),
        [],
        "an event before the first read invalidates nothing"
    );

    let effects = signal(&mut state, StreamSignal::Attached);

    assert!(reads(&effects), "attachment is followed by the first read");
    assert_eq!(
        transports(&effects),
        [],
        "the transport is not told until a read shows what the stream covers"
    );
}

#[rstest]
#[case::covered(passing(), Transport::Sse)]
#[case::commit_status(pending_status(), Transport::Hybrid)]
#[case::nothing_reported_yet(pending_of(CheckKind::Expected), Transport::Hybrid)]
#[case::partial_collection(partial(), Transport::Hybrid)]
fn the_first_read_decides_between_sse_and_hybrid(
    #[case] first: Snapshot,
    #[case] expected: Transport,
) {
    let (mut state, _) = started(StreamPolicy::Preferred);
    let request = signal(&mut state, StreamSignal::Attached);

    let effects = answer(&mut state, &request, first);

    assert_eq!(
        effects.first(),
        Some(&Effect::Report(Progress::Transport {
            mode: expected,
            reason: None
        })),
        "the transport is told before the head: {effects:?}"
    );
}

#[rstest]
#[case::covered(pending(), Cadence::Safety)]
#[case::commit_status(pending_status(), Cadence::Routine)]
fn only_a_stream_that_covers_every_check_earns_the_long_pause(
    #[case] first: Snapshot,
    #[case] expected: Cadence,
) {
    let (mut state, _) = started(StreamPolicy::Preferred);
    let request = signal(&mut state, StreamSignal::Attached);
    let effects = answer(&mut state, &request, first);
    assert_eq!(
        effects.last(),
        Some(&Effect::Wait(expected)),
        "unexpected pause: {effects:?}"
    );
}

#[test]
fn coverage_is_rechecked_on_every_read() {
    let (mut state, _) = started(StreamPolicy::Preferred);
    let request = signal(&mut state, StreamSignal::Attached);
    answer(&mut state, &request, pending());
    let request = state.step(Input::TickElapsed);

    let effects = answer(&mut state, &request, pending_status());

    assert_eq!(
        (transports(&effects), effects.last()),
        (
            vec![(Transport::Hybrid, None)],
            Some(&Effect::Wait(Cadence::Routine))
        ),
        "a commit status that appears later moves the watch to hybrid"
    );
}

#[test]
fn a_preferred_stream_that_cannot_be_had_falls_back_to_polling() {
    let (mut state, _) = started(StreamPolicy::Preferred);

    let effects = signal(
        &mut state,
        StreamSignal::Unavailable(StreamLoss::NotEnabled),
    );

    assert_eq!(
        transports(&effects),
        [(Transport::Poll, Some(StreamLoss::NotEnabled))],
        "the reason for polling is told"
    );
    assert!(reads(&effects), "and the watch reads at once");
    let effects = answer(&mut state, &effects, pending());
    assert_eq!(
        effects.last(),
        Some(&Effect::Wait(Cadence::Routine)),
        "without a stream the pause is the polling interval"
    );
}

#[rstest]
#[case::before_the_first_read(false)]
#[case::while_waiting(true)]
fn a_required_stream_that_cannot_be_had_ends_the_watch(#[case] has_read: bool) {
    let (mut state, _) = started(StreamPolicy::Required);
    if has_read {
        let request = signal(&mut state, StreamSignal::Attached);
        answer(&mut state, &request, pending());
    }

    let effects = signal(
        &mut state,
        StreamSignal::Unavailable(StreamLoss::SubscriptionLimit),
    );

    assert_eq!(
        finished(&effects),
        Some(&Outcome::Stopped(Stop::StreamUnavailable(
            StreamLoss::SubscriptionLimit
        ))),
        "polling would answer a question that was not asked"
    );
}

#[test]
fn a_required_stream_survives_a_disconnection() {
    let (mut state, _) = started(StreamPolicy::Required);
    let request = signal(&mut state, StreamSignal::Attached);
    answer(&mut state, &request, pending());

    let effects = signal(&mut state, StreamSignal::Detached(StreamLoss::Disconnected));

    assert_eq!(finished(&effects), None, "the listener is still trying");
    assert_eq!(
        transports(&effects),
        [(Transport::Poll, Some(StreamLoss::Disconnected))],
        "meanwhile the watch polls, and says so"
    );
    assert!(reads(&effects), "the long pause is ended by a read");
}

#[test]
fn an_event_while_waiting_reads_at_once() {
    let (mut state, _) = started(StreamPolicy::Preferred);
    let request = signal(&mut state, StreamSignal::Attached);
    answer(&mut state, &request, pending());

    let effects = signal(&mut state, StreamSignal::Hint);

    assert_eq!(
        fetched(&effects).1,
        Purpose::Routine,
        "an event is a reason to read, not evidence"
    );
}

#[test]
fn a_repeated_status_is_not_reported_or_read_again() {
    let (mut state, _) = started(StreamPolicy::Preferred);
    let lost = StreamSignal::Detached(StreamLoss::Disconnected);
    let request = signal(&mut state, lost);
    answer(&mut state, &request, pending());

    assert_eq!(
        signal(&mut state, lost),
        [],
        "each failed attempt to reattach is not news"
    );
}

#[rstest]
#[case::event(StreamSignal::Hint)]
#[case::attachment(StreamSignal::Attached)]
fn a_verification_that_was_overtaken_publishes_nothing(#[case] overtaking: StreamSignal) {
    let (mut state, _) = started(StreamPolicy::Preferred);
    let lost = StreamSignal::Detached(StreamLoss::Disconnected);
    let request = signal(&mut state, lost);
    let verification = answer(&mut state, &request, passing());
    assert_eq!(
        fetched(&verification).1,
        Purpose::Verification,
        "a passing read proposes a verdict"
    );

    signal(&mut state, overtaking);
    let effects = answer(&mut state, &verification, passing());

    assert_eq!(
        finished(&effects),
        None,
        "the confirming read may predate the change the stream announced"
    );
    assert_eq!(
        fetched(&effects).1,
        Purpose::Routine,
        "nor does it propose one: the read is simply made again"
    );
    let proposal = answer(&mut state, &effects, passing());
    assert_eq!(
        fetched(&proposal).1,
        Purpose::Verification,
        "an undisturbed read proposes the verdict afresh"
    );
    let effects = answer(&mut state, &proposal, passing());
    assert!(
        matches!(
            finished(&effects),
            Some(Outcome::Completed {
                verdict: Verdict::Satisfied,
                ..
            })
        ),
        "an undisturbed confirmation then publishes: {effects:?}"
    );
}

#[test]
fn an_overtaken_pending_read_is_repeated_without_a_pause() {
    let (mut state, _) = started(StreamPolicy::Preferred);
    let request = signal(&mut state, StreamSignal::Attached);
    signal(&mut state, StreamSignal::Hint);

    let effects = answer(&mut state, &request, pending());

    assert!(
        reads(&effects)
            && !effects
                .iter()
                .any(|effect| matches!(effect, Effect::Wait(_))),
        "the event may describe something the read missed: {effects:?}"
    );
    let effects = answer(&mut state, &effects, pending());
    assert_eq!(
        effects.last(),
        Some(&Effect::Wait(Cadence::Safety)),
        "one extra read, then the ordinary pause"
    );
}

#[test]
fn a_failed_read_that_was_overtaken_still_pauses() {
    let (mut state, _) = started(StreamPolicy::Preferred);
    let request = signal(&mut state, StreamSignal::Attached);
    signal(&mut state, StreamSignal::Hint);
    let (ticket, _) = fetched(&request);

    let effects = state.step(Input::FetchFailed {
        ticket,
        failure: FetchFailure::Transient,
    });

    assert!(
        matches!(effects.last(), Some(Effect::Wait(_))),
        "an event must not turn a failing API into a tight loop: {effects:?}"
    );
}
