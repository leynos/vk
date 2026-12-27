//! `INV-dirty` as a property: a read that an event or a change of stream
//! status overtook is never the basis of a verdict and is followed by
//! another read.

use proptest::prelude::*;
use proptest::strategy::ValueTree;
use proptest::test_runner::{TestCaseError, TestRunner};

use super::{HEAD, OTHER_HEAD, fetched, finished, snapshot};
use crate::watch::reducer::{
    Effect, FetchFailure, HeadPolicy, Input, Outcome, Progress, Purpose, StreamLoss, StreamPolicy,
    StreamSignal, Ticket, WatchState,
};
use crate::watch::snapshot::CheckState;

/// A started observation that prefers a stream.
fn started() -> WatchState {
    let mut state = WatchState::new(HeadPolicy::Pin(None)).with_stream(StreamPolicy::Preferred);
    state.step(Input::Start);
    state
}

/// Whether `effects` ask for a read.
fn reads(effects: &[Effect]) -> bool {
    effects
        .iter()
        .any(|effect| matches!(effect, Effect::Fetch { .. }))
}

/// One step a driver could take.
#[derive(Debug, Clone)]
enum Action {
    /// Answer the outstanding request with checks in this state.
    Answer(CheckState),
    /// Fail the outstanding request transiently.
    Fail,
    /// Let the pause elapse.
    Tick,
    /// Deliver a stream signal.
    Stream(StreamSignal),
}

/// Actions weighted so that verifications are often overtaken.
fn actions() -> impl Strategy<Value = Vec<Action>> {
    let action = prop_oneof![
        5 => Just(Action::Answer(CheckState::Success)),
        2 => Just(Action::Answer(CheckState::Pending)),
        1 => Just(Action::Answer(CheckState::Failure)),
        1 => Just(Action::Fail),
        2 => Just(Action::Tick),
        3 => Just(Action::Stream(StreamSignal::Hint)),
        1 => Just(Action::Stream(StreamSignal::Attached)),
        1 => Just(Action::Stream(StreamSignal::Detached(StreamLoss::Disconnected))),
    ];
    prop::collection::vec(action, 1..40)
}

/// What the property observed in one sequence.
#[derive(Debug, Default, Clone, Copy)]
struct Seen {
    /// Verifications answered after being overtaken.
    overtaken_verifications: u32,
    /// Verdicts published.
    verdicts: u32,
}

/// What a driver would know while it follows the reducer.
#[derive(Default)]
struct Model {
    /// The outstanding request.
    awaited: Option<(Ticket, Purpose)>,
    /// Whether a signal that invalidates that request arrived since.
    is_overtaken: bool,
    /// Whether the observation has finished.
    is_finished: bool,
    /// Whether the stream last said it was attached, once it has spoken.
    is_attached: Option<bool>,
    /// What the sequence exercised.
    seen: Seen,
}

impl Model {
    /// The input `action` stands for, or `None` when it answers a request
    /// that is not outstanding.
    fn input(&self, action: &Action) -> Option<Input> {
        let ticket = self.awaited.map(|(ticket, _)| ticket);
        match action {
            Action::Answer(check) => {
                let snapshot = snapshot(HEAD, std::slice::from_ref(check));
                ticket.map(|read_ticket| Input::Snapshot {
                    ticket: read_ticket,
                    snapshot,
                })
            }
            Action::Fail => {
                let failure = FetchFailure::Transient;
                ticket.map(|failed_ticket| Input::FetchFailed {
                    ticket: failed_ticket,
                    failure,
                })
            }
            Action::Tick => Some(Input::TickElapsed),
            Action::Stream(signal) => Some(Input::Stream(*signal)),
        }
    }

    /// The purpose of the outstanding request.
    fn purpose(&self) -> Option<Purpose> {
        self.awaited.map(|(_, purpose)| purpose)
    }

    /// Check what the reducer did with a snapshot it was given.
    fn judge(&mut self, effects: &[Effect]) -> Result<(), TestCaseError> {
        let is_verdict = matches!(finished(effects), Some(Outcome::Completed { .. }));
        if self.is_overtaken {
            prop_assert!(
                !is_verdict,
                "INV-dirty: an overtaken read published a verdict"
            );
            let proposes = effects.iter().any(|effect| {
                let purpose = Purpose::Verification;
                matches!(effect, Effect::Fetch { purpose: asked, .. } if *asked == purpose)
            });
            prop_assert!(!proposes, "INV-dirty: an overtaken read proposed a verdict");
            prop_assert!(
                self.is_finished || reads(effects),
                "INV-dirty: an overtaken read was not repeated: {:?}",
                effects
            );
            self.seen.overtaken_verifications +=
                u32::from(self.purpose() == Some(Purpose::Verification));
        }
        if is_verdict {
            prop_assert_eq!(
                self.purpose(),
                Some(Purpose::Verification),
                "a verdict follows a verification"
            );
            self.seen.verdicts += 1;
        }
        Ok(())
    }

    /// Whether `action` makes a read in flight unusable. An event always
    /// does; a status only when it is news. The listener never repeats a
    /// status without the opposite one between.
    fn invalidates(&mut self, action: &Action) -> bool {
        match action {
            Action::Stream(StreamSignal::Hint) => true,
            Action::Stream(StreamSignal::Attached) => self.is_attached.replace(true) != Some(true),
            Action::Stream(_) => self.is_attached.replace(false) != Some(false),
            Action::Answer(_) | Action::Fail | Action::Tick => false,
        }
    }

    /// Follow the requests the reducer made in `effects`.
    fn follow(&mut self, effects: &[Effect]) {
        self.is_finished |= finished(effects).is_some();
        let requested = effects.iter().find_map(|effect| match effect {
            Effect::Fetch { ticket, purpose } => Some((*ticket, *purpose)),
            _ => None,
        });
        if requested.is_some() {
            self.awaited = requested;
            self.is_overtaken = false;
        }
    }

    /// Apply one action to `state` and check `INV-dirty`.
    fn apply(&mut self, state: &mut WatchState, action: &Action) -> Result<(), TestCaseError> {
        let Some(input) = self.input(action) else {
            return Ok(());
        };
        let effects = state.step(input);
        let is_answer = matches!(action, Action::Answer(_) | Action::Fail);
        if matches!(action, Action::Answer(_)) {
            self.judge(&effects)?;
        }
        let is_invalidated = self.invalidates(action) && self.awaited.is_some();
        if is_answer {
            self.awaited = None;
            self.is_overtaken = false;
        } else {
            self.is_overtaken |= is_invalidated;
        }
        self.follow(&effects);
        Ok(())
    }
}

/// Run `actions` and check `INV-dirty` at every step.
fn check(actions: &[Action]) -> Result<Seen, TestCaseError> {
    let mut state = started();
    let mut model = Model::default();
    for action in actions {
        model.apply(&mut state, action)?;
    }
    Ok(model.seen)
}

proptest! {
    /// `INV-dirty` over generated interleavings of reads and stream signals.
    #[test]
    fn an_overtaken_read_never_decides(actions in actions()) {
        check(&actions)?;
    }
}

#[test]
fn generated_sequences_overtake_verifications_and_reach_verdicts() {
    let mut runner = TestRunner::deterministic();
    let mut total = Seen::default();
    for _ in 0..2000 {
        let sequence = actions()
            .new_tree(&mut runner)
            .expect("strategy generates a sequence")
            .current();
        let seen = check(&sequence).expect("the invariant holds");
        total.overtaken_verifications += seen.overtaken_verifications;
        total.verdicts += seen.verdicts;
    }
    assert!(
        total.overtaken_verifications > 100 && total.verdicts > 100,
        "the property must be exercised, not vacuous: {total:?}"
    );
}

/// Whether `effects` report a pin or checks, which only a trusted read may.
fn reports_a_read(effects: &[Effect]) -> bool {
    effects.iter().any(|effect| {
        matches!(
            effect,
            Effect::Report(Progress::Pinned { .. } | Progress::Checks { .. })
        )
    })
}

#[test]
fn an_overtaken_first_read_binds_and_reports_nothing() {
    let mut state = started();
    let (ticket, _) = fetched(&state.step(Input::Stream(StreamSignal::Attached)));
    state.step(Input::Stream(StreamSignal::Hint));

    let effects = state.step(Input::Snapshot {
        ticket,
        snapshot: snapshot(OTHER_HEAD, &[CheckState::Pending]),
    });
    assert!(
        !reports_a_read(&effects) && reads(&effects),
        "an overtaken read is discarded and repeated at once: {effects:?}"
    );
    let (next_ticket, _) = fetched(&effects);
    let reply_effects = state.step(Input::Snapshot {
        ticket: next_ticket,
        snapshot: snapshot(HEAD, &[CheckState::Pending]),
    });
    assert!(
        finished(&reply_effects).is_none()
            && reply_effects.contains(&Effect::Report(Progress::Pinned {
                head_sha: HEAD.to_owned(),
                attempt: None,
            })),
        "the fresh read, not the overtaken one, pins the head: {reply_effects:?}"
    );
}

#[test]
fn an_overtaken_read_of_another_head_does_not_end_a_pinned_watch() {
    let mut state = started();
    let (ticket, _) = fetched(&state.step(Input::Stream(StreamSignal::Attached)));
    state.step(Input::Snapshot {
        ticket,
        snapshot: snapshot(HEAD, &[CheckState::Pending]),
    });
    let (poll_ticket, _) = fetched(&state.step(Input::TickElapsed));
    state.step(Input::Stream(StreamSignal::Hint));

    let effects = state.step(Input::Snapshot {
        ticket: poll_ticket,
        snapshot: snapshot(OTHER_HEAD, &[CheckState::Pending]),
    });
    assert!(
        finished(&effects).is_none() && !reports_a_read(&effects) && reads(&effects),
        "a head seen only by an overtaken read supersedes nothing: {effects:?}"
    );
}
