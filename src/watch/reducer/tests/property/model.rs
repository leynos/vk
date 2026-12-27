//! The property's independent model: what a driver could know from the
//! effects it has seen, without reading the reducer's state.

use proptest::prelude::*;
use proptest::test_runner::TestCaseError;

use super::super::{fetched, finished};
use super::generate::{Action, Addressee};
use crate::watch::reducer::{Effect, Input, Purpose, Ticket, WatchState};
use crate::watch::snapshot::{Base, Completeness, Requirement, Snapshot};
use crate::watch::verdict::{Evaluation, evaluate};

/// What the driver knows from effects alone.
#[derive(Debug, Default)]
pub(super) struct DriverModel {
    /// Outstanding request, from the most recent `Fetch` effect.
    pub(super) awaited: Option<(Ticket, Purpose)>,
    /// Whether the observation follows a moved head.
    pub(super) follows_head: bool,
    /// Head the observation is bound to: the first delivered head when
    /// pinned, the most recently delivered one when following.
    pub(super) pinned: Option<String>,
    /// What the previous snapshot delivered to an awaited request was about,
    /// when it was complete.
    pub(super) previous: Option<Subject>,
    /// Number of times a delivered snapshot reported a new head.
    pub(super) head_moves: u32,
    /// Whether a `Finish` effect has been seen.
    pub(super) is_finished: bool,
}

/// What a verdict is about: a second read confirms a first only when the
/// two agree on all of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Subject {
    /// Head the evidence belongs to.
    head: String,
    /// Base the pull request would merge into.
    base: Base,
    /// What the evidence means.
    evaluation: Evaluation,
    /// Names of the checks judged, sorted.
    evidence: Vec<String>,
    /// The requirements they were selected by.
    requirements: Option<Vec<Requirement>>,
}

impl Subject {
    /// Whether `snapshot` is of the same head on a different base.
    pub(super) fn is_rebased_by(&self, snapshot: &Snapshot) -> bool {
        self.head == snapshot.head_sha.as_str() && self.base != snapshot.base
    }

    /// The subject of `snapshot`.
    pub(super) fn of(snapshot: &Snapshot) -> Self {
        let mut evidence: Vec<String> = snapshot
            .checks
            .iter()
            .map(|check| check.name.clone())
            .collect();
        evidence.sort();
        Self {
            head: snapshot.head_sha.to_string(),
            base: snapshot.base.clone(),
            evaluation: evaluate(&snapshot.checks),
            evidence,
            requirements: snapshot.requirements.clone(),
        }
    }
}

/// A ticket that can never be outstanding.
const NEVER_ISSUED: Ticket = Ticket(u64::MAX);

/// One step of a generated sequence, as the checks see it.
pub(super) struct Step<'a> {
    /// Action the driver took.
    pub(super) action: &'a Action,
    /// State before the step.
    pub(super) before: &'a WatchState,
    /// State after the step.
    pub(super) after: &'a WatchState,
    /// Effects the step produced.
    pub(super) effects: &'a [Effect],
    /// Snapshot delivered to the awaited request, if any.
    pub(super) delivered: Option<&'a Snapshot>,
}

impl Step<'_> {
    /// Whether the action answered a request that was not outstanding.
    pub(super) const fn is_stale(&self) -> bool {
        matches!(
            self.action,
            Action::Respond(Addressee::Stale, _) | Action::Fail(Addressee::Stale, _)
        )
    }

    /// Whether the action answered the outstanding request.
    pub(super) const fn answers_awaited(&self) -> bool {
        self.delivered.is_some() || matches!(self.action, Action::Fail(Addressee::Awaited, _))
    }

    /// Whether the step issued a request.
    pub(super) fn issues_request(&self) -> bool {
        self.effects
            .iter()
            .any(|effect| matches!(effect, Effect::Fetch { .. }))
    }
}

impl DriverModel {
    /// Record what the driver learns from one step.
    pub(super) fn advance(&mut self, step: &Step<'_>) -> Result<(), TestCaseError> {
        if step.answers_awaited() {
            self.awaited = None;
        }
        if let Some(delivered) = step.delivered {
            self.bind(&delivered.head_sha);
            self.previous =
                (delivered.completeness == Completeness::Complete).then(|| Subject::of(delivered));
        }
        if step.issues_request() {
            prop_assert!(
                self.awaited.is_none(),
                "a request was issued while one was outstanding"
            );
            self.awaited = Some(fetched(step.effects));
        }
        self.is_finished |= finished(step.effects).is_some();
        Ok(())
    }
}

impl DriverModel {
    /// Record the head a delivered snapshot reports.
    fn bind(&mut self, head: &str) {
        let is_moved = self.pinned.as_ref().is_some_and(|pinned| pinned != head);
        if is_moved {
            self.head_moves += 1;
        }
        if self.pinned.is_none() || self.follows_head {
            self.pinned = Some(head.to_owned());
        }
    }
}

/// Turn an action into an input, and report the snapshot it delivers to the
/// awaited request, if any.
pub(super) fn resolve(action: &Action, model: &DriverModel) -> (Input, Option<Snapshot>) {
    let ticket_for = |addressee: Addressee| match (addressee, model.awaited) {
        (Addressee::Awaited, Some((ticket, _))) => ticket,
        _ => NEVER_ISSUED,
    };
    match action {
        Action::Start => (Input::Start, None),
        Action::Tick => (Input::TickElapsed, None),
        Action::Deadline => (Input::DeadlineExpired, None),
        Action::Cancel => (Input::Cancelled, None),
        Action::Respond(addressee, snapshot) => {
            let ticket = ticket_for(*addressee);
            let is_delivered = ticket != NEVER_ISSUED && !model.is_finished;
            (
                Input::Snapshot {
                    ticket,
                    snapshot: snapshot.clone(),
                },
                is_delivered.then(|| snapshot.clone()),
            )
        }
        Action::Fail(addressee, failure) => (
            Input::FetchFailed {
                ticket: ticket_for(*addressee),
                failure: *failure,
            },
            None,
        ),
    }
}
