//! Named cases for revision identity: a moved head under each policy, and a
//! base that changes while the head stays put.

use super::{HEAD, OTHER_HEAD, fetched, finished, snapshot, started_under};
use crate::watch::reducer::{
    Cadence, Effect, HeadPolicy, Input, Outcome, Progress, Purpose, Verdict,
};
use crate::watch::snapshot::{Base, CheckState, Requirement, Snapshot};

/// A passing snapshot of `head`.
fn passing(head: &str) -> Snapshot {
    snapshot(head, &[CheckState::Success])
}

/// A passing snapshot of `HEAD` whose base branch points at `base_sha`.
fn passing_on_base(ref_name: &str, base_sha: &str) -> Snapshot {
    Snapshot {
        base: Base {
            ref_name: ref_name.to_owned(),
            sha: base_sha.to_owned(),
        },
        ..passing(HEAD)
    }
}

/// The report that the head moved from `HEAD` to `OTHER_HEAD`.
fn head_moved() -> Effect {
    Effect::Report(Progress::HeadChanged {
        from: HEAD.to_owned(),
        to: OTHER_HEAD.to_owned(),
    })
}

#[test]
fn a_followed_head_change_discards_the_candidate_and_starts_again() {
    let (mut state, effects) = started_under(HeadPolicy::Follow, passing(HEAD));
    let (ticket, purpose) = fetched(&effects);
    assert_eq!(
        purpose,
        Purpose::Verification,
        "the old head had a candidate"
    );

    // The read that would have confirmed the old head finds a new one.
    let result_effects = state.step(Input::Snapshot {
        ticket,
        snapshot: passing(OTHER_HEAD),
    });

    assert!(
        finished(&result_effects).is_none(),
        "a pass on the old head must not be published for the new one: {result_effects:?}"
    );
    assert!(
        result_effects.contains(&head_moved()),
        "the move is reported: {result_effects:?}"
    );
    assert!(
        !result_effects
            .iter()
            .any(|effect| matches!(effect, Effect::Report(Progress::Pinned { .. }))),
        "a move is not announced as a first pin: {result_effects:?}"
    );
    let (verify_ticket, verify_purpose) = fetched(&result_effects);
    assert_eq!(
        verify_purpose,
        Purpose::Verification,
        "the new head's own evidence proposes a candidate"
    );

    let verification_effects = state.step(Input::Snapshot {
        ticket: verify_ticket,
        snapshot: passing(OTHER_HEAD),
    });
    assert!(
        matches!(
            finished(&verification_effects),
            Some(Outcome::Completed { verdict: Verdict::Satisfied, snapshot })
                if snapshot.head_sha == OTHER_HEAD
        ),
        "the verdict is for the head now observed: {verification_effects:?}"
    );
}

#[test]
fn a_followed_head_with_running_checks_keeps_waiting() {
    let (mut state, effects) = started_under(HeadPolicy::Follow, passing(HEAD));
    let (ticket, _) = fetched(&effects);

    let read_effects = state.step(Input::Snapshot {
        ticket,
        snapshot: snapshot(OTHER_HEAD, &[CheckState::Pending]),
    });

    assert!(
        read_effects.contains(&head_moved()),
        "the move is reported: {read_effects:?}"
    );
    assert_eq!(
        read_effects.last(),
        Some(&Effect::Wait(Cadence::Routine)),
        "the new head's checks are awaited: {read_effects:?}"
    );
}

#[test]
fn a_followed_head_reports_its_counts_afresh() {
    let (mut state, effects) = started_under(HeadPolicy::Follow, passing(HEAD));
    let (ticket, _) = fetched(&effects);

    // Same tally as before, but for a different commit.
    let next_effects = state.step(Input::Snapshot {
        ticket,
        snapshot: passing(OTHER_HEAD),
    });

    assert!(
        next_effects
            .iter()
            .any(|effect| matches!(effect, Effect::Report(Progress::Checks { .. }))),
        "a tally for a new head is news even when the numbers match: {next_effects:?}"
    );
}

#[test]
fn a_later_read_reports_which_checks_changed() {
    let before = snapshot(HEAD, &[CheckState::Pending, CheckState::Pending]);
    let (mut state, effects) = started_under(HeadPolicy::Pin(None), before);
    assert!(
        effects.iter().any(|effect| matches!(
            effect,
            Effect::Report(Progress::Checks { changes, .. }) if changes.is_empty()
        )),
        "the first read has nothing to compare with: {effects:?}"
    );
    let (ticket, _) = fetched(&state.step(Input::TickElapsed));

    let result_effects = state.step(Input::Snapshot {
        ticket,
        snapshot: snapshot(HEAD, &[CheckState::Pending, CheckState::Failure]),
    });

    let changed: Vec<&str> = result_effects
        .iter()
        .filter_map(|effect| match effect {
            Effect::Report(Progress::Checks { changes, .. }) => Some(changes),
            _ => None,
        })
        .flatten()
        .map(|change| change.name.as_str())
        .collect();
    assert_eq!(changed, ["check-1"], "only the check that moved is named");
}

#[test]
fn a_read_that_finds_nothing_new_reports_no_tally() {
    let pending = || snapshot(HEAD, &[CheckState::Pending]);
    let (mut state, _) = started_under(HeadPolicy::Pin(None), pending());
    let (ticket, _) = fetched(&state.step(Input::TickElapsed));

    let effects = state.step(Input::Snapshot {
        ticket,
        snapshot: pending(),
    });

    assert_eq!(
        effects,
        [Effect::Wait(Cadence::Routine)],
        "a quiet read produces no progress at all"
    );
}

/// A passing snapshot of `HEAD` on `main` whose only evidence is the check
/// `name`, selected by a requirement for it that is bound to `app_id`.
fn passing_required(name: &str, app_id: Option<u64>) -> Snapshot {
    let mut snapshot = passing_on_base("main", "b1");
    for check in &mut snapshot.checks {
        name.clone_into(&mut check.name);
    }
    snapshot.requirements = Some(vec![Requirement {
        context: name.to_owned(),
        app_id,
    }]);
    snapshot
}

/// `snapshot` with its base changed to `ref_name` at `sha`, and nothing else.
fn on_base(snapshot: Snapshot, ref_name: &str, sha: &str) -> Snapshot {
    Snapshot {
        base: Base {
            ref_name: ref_name.to_owned(),
            sha: sha.to_owned(),
        },
        ..snapshot
    }
}

#[rstest::rstest]
#[case::retargeted(on_base(passing_required("build", None), "release", "b1"))]
#[case::base_moved(on_base(passing_required("build", None), "main", "b2"))]
#[case::requirement_replaced(passing_required("deploy", None))]
#[case::requirement_rebound(passing_required("build", Some(15_368)))]
fn a_change_of_subject_during_verification_is_not_published(#[case] changed: Snapshot) {
    let first = passing_required("build", None);
    let (mut state, effects) = started_under(HeadPolicy::Pin(None), first);
    let (ticket, _) = fetched(&effects);

    let snapshot_effects = state.step(Input::Snapshot {
        ticket,
        snapshot: changed.clone(),
    });

    assert!(
        finished(&snapshot_effects).is_none(),
        "a verdict must not straddle a change of base or of evidence: {snapshot_effects:?}"
    );
    let (next_ticket, purpose) = fetched(&snapshot_effects);
    assert_eq!(
        purpose,
        Purpose::Verification,
        "the new subject is confirmed by a read of its own"
    );

    let result_effects = state.step(Input::Snapshot {
        ticket: next_ticket,
        snapshot: changed,
    });
    assert!(
        matches!(
            finished(&result_effects),
            Some(Outcome::Completed {
                verdict: Verdict::Satisfied,
                ..
            })
        ),
        "two agreeing reads of one subject publish: {result_effects:?}"
    );
}
