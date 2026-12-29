//! Generators for the reducer property: driver actions and the snapshots
//! they deliver.

use proptest::prelude::*;

use super::super::{HEAD, OTHER_HEAD, snapshot};
use crate::watch::reducer::FetchFailure;
use crate::watch::snapshot::{Base, CheckState, Completeness, IncompleteReason, PrState, Snapshot};

/// How a generated response is addressed.
#[derive(Debug, Clone, Copy)]
pub(super) enum Addressee {
    /// The request the driver is waiting for.
    Awaited,
    /// A ticket that is not outstanding.
    Stale,
}

/// One generated driver action.
#[derive(Debug, Clone)]
pub(super) enum Action {
    Start,
    Tick,
    Deadline,
    Cancel,
    Respond(Addressee, Snapshot),
    Fail(Addressee, FetchFailure),
}

/// Generate any check state.
fn check_state() -> impl Strategy<Value = CheckState> {
    prop_oneof![
        6 => Just(CheckState::Success),
        1 => Just(CheckState::Neutral),
        1 => Just(CheckState::Skipped),
        2 => Just(CheckState::Pending),
        2 => Just(CheckState::Failure),
        1 => Just(CheckState::Unknown),
    ]
}

/// Generate the checks of one snapshot.
///
/// A verdict needs two consecutive reads that mean the same thing about the
/// same checks, which independent states and sizes rarely produce. Most collections are therefore built
/// from a chosen meaning (all satisfying, or satisfying plus one decisive
/// state), with arbitrary mixes kept for the combinations nobody listed.
fn check_states() -> impl Strategy<Value = Vec<CheckState>> {
    let satisfying = || {
        prop_oneof![
            Just(CheckState::Success),
            Just(CheckState::Neutral),
            Just(CheckState::Skipped),
        ]
    };
    let satisfying_plus = |decisive: CheckState| {
        proptest::collection::vec(satisfying(), 1..2).prop_map(move |mut states| {
            states.push(decisive);
            states
        })
    };
    prop_oneof![
        5 => proptest::collection::vec(satisfying(), 2..3),
        4 => satisfying_plus(CheckState::Failure),
        2 => satisfying_plus(CheckState::Pending),
        1 => satisfying_plus(CheckState::Unknown),
        1 => Just(Vec::new()),
        3 => proptest::collection::vec(check_state(), 0..4),
    ]
}

/// Generate a snapshot: usually of `HEAD` on one base, complete and open.
fn any_snapshot() -> impl Strategy<Value = Snapshot> {
    (
        (
            prop_oneof![4 => Just(HEAD), 1 => Just(OTHER_HEAD)],
            prop_oneof![12 => Just("b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1"), 1 => Just("b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2")],
        ),
        check_states(),
        prop_oneof![
            12 => Just(Completeness::Complete),
            1 => Just(Completeness::Incomplete(IncompleteReason::InconsistentRead)),
            1 => Just(Completeness::Incomplete(IncompleteReason::CollectionLimit)),
        ],
        prop_oneof![12 => Just(PrState::Open), 1 => Just(PrState::Merged)],
    )
        .prop_map(
            |((head, base_sha), states, completeness, pr_state)| Snapshot {
                pr_state,
                completeness,
                base: Base {
                    ref_name: "main".to_owned(),
                    sha: Some(
                        crate::watch::plan::CommitSha::parse(base_sha)
                            .expect("valid base SHA fixture"),
                    ),
                },
                ..snapshot(head, &states)
            },
        )
}

/// Generate one action; responses dominate so sequences make progress.
pub(super) fn action() -> impl Strategy<Value = Action> {
    let addressee = prop_oneof![5 => Just(Addressee::Awaited), 1 => Just(Addressee::Stale)];
    let failure = prop_oneof![
        3 => Just(FetchFailure::Transient),
        1 => Just(FetchFailure::AccessDenied),
        1 => Just(FetchFailure::Protocol),
    ];
    prop_oneof![
        2 => Just(Action::Start),
        6 => Just(Action::Tick),
        1 => Just(Action::Deadline),
        1 => Just(Action::Cancel),
        24 => (addressee.clone(), any_snapshot()).prop_map(|(to, snap)| Action::Respond(to, snap)),
        2 => (addressee, failure).prop_map(|(to, failure)| Action::Fail(to, failure)),
    ]
}
