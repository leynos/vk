//! Tests for the observation state machine.
//!
//! `named` documents the design's terminal-verdict table case by case, and
//! `revision` the rows about a moved head or base, and `attempt` those about
//! workflow runs, and `stream` the rules for an event stream.
//! `property` drives generated input sequences and checks each effect against
//! a model that tracks only what the driver could know from earlier effects.

mod attempt;
mod named;
mod overtaken;
mod property;
mod revision;
mod stream;

use chrono::{DateTime, Utc};

use super::{Effect, HeadPolicy, Input, Outcome, Purpose, Ticket, WatchState};
use crate::watch::snapshot::{
    Base, CheckKind, CheckRecord, CheckState, Completeness, PrState, Snapshot,
};
/// Head used by most cases.
pub(super) const HEAD: &str = "1111111111111111111111111111111111111111";
/// A different head.
pub(super) const OTHER_HEAD: &str = "2222222222222222222222222222222222222222";

/// Build a snapshot of `head` with one check per state.
pub(super) fn snapshot(head: &str, states: &[CheckState]) -> Snapshot {
    Snapshot {
        requirements: None,
        head_sha: crate::watch::plan::CommitSha::parse(head).expect("valid test SHA"),
        pr_state: PrState::Open,
        base: Base::default(),
        attempt: None,
        jobs: Vec::new(),
        checks: states
            .iter()
            .enumerate()
            .map(|(index, state)| CheckRecord {
                name: format!("check-{index}"),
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

/// The ticket of the single `Fetch` effect in `effects`.
pub(super) fn fetched(effects: &[Effect]) -> (Ticket, Purpose) {
    effects
        .iter()
        .find_map(|effect| match effect {
            Effect::Fetch { ticket, purpose } => Some((*ticket, *purpose)),
            _ => None,
        })
        .expect("the effects include a fetch")
}

/// The outcome of the `Finish` effect in `effects`, if any.
pub(super) fn finished(effects: &[Effect]) -> Option<&Outcome> {
    effects.iter().find_map(|effect| match effect {
        Effect::Finish(outcome) => Some(outcome),
        _ => None,
    })
}

/// Start an observation pinned to `expected`, if any, and answer its first
/// request with `first`.
pub(super) fn started_with(expected: Option<&str>, first: Snapshot) -> (WatchState, Vec<Effect>) {
    started_under(
        HeadPolicy::Pin(
            expected.map(|sha| crate::watch::plan::CommitSha::parse(sha).expect("valid test SHA")),
        ),
        first,
    )
}

/// Start an observation under `policy` and answer its first request.
pub(super) fn started_under(policy: HeadPolicy, first: Snapshot) -> (WatchState, Vec<Effect>) {
    let mut state = WatchState::new(policy);
    let (ticket, purpose) = fetched(&state.step(Input::Start));
    assert_eq!(purpose, Purpose::Routine, "the first read is routine");
    let effects = state.step(Input::Snapshot {
        ticket,
        snapshot: first,
    });
    (state, effects)
}
