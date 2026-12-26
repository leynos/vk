//! Named cases for each row of the terminal-verdict table.

use rstest::rstest;

use super::{HEAD, OTHER_HEAD, fetched, finished, snapshot, started_with};
use crate::watch::budget::DeferralReason;
use crate::watch::reducer::{
    Blocking, Cadence, Effect, FetchFailure, HeadPolicy, Input, Outcome, PolicyLoss, Progress,
    Purpose, Stop, Verdict, WatchState,
};
use crate::watch::snapshot::{CheckState, Completeness, IncompleteReason, PrState, Snapshot};

#[rstest]
#[case::satisfied(&[CheckState::Success, CheckState::Skipped], Verdict::Satisfied)]
#[case::failed(&[CheckState::Success, CheckState::Failure], Verdict::Failed)]
fn a_terminal_candidate_is_verified_before_it_is_published(
    #[case] states: &[CheckState],
    #[case] verdict: Verdict,
) {
    let (mut state, effects) = started_with(None, snapshot(HEAD, states));
    assert!(
        finished(&effects).is_none(),
        "a routine snapshot must not publish a verdict: {effects:?}"
    );
    let (ticket, purpose) = fetched(&effects);
    assert_eq!(purpose, Purpose::Verification, "a candidate is re-read");
    let effects = state.step(Input::Snapshot {
        ticket,
        snapshot: snapshot(HEAD, states),
    });
    assert!(
        matches!(
            finished(&effects),
            Some(Outcome::Completed { verdict: published, .. }) if *published == verdict
        ),
        "verification publishes {verdict:?}: {effects:?}"
    );
}

#[test]
fn a_verification_that_disagrees_is_not_published() {
    let (mut state, effects) = started_with(None, snapshot(HEAD, &[CheckState::Success]));
    let (ticket, _) = fetched(&effects);
    let effects = state.step(Input::Snapshot {
        ticket,
        snapshot: snapshot(HEAD, &[CheckState::Success, CheckState::Pending]),
    });
    assert!(
        finished(&effects).is_none() && effects.contains(&Effect::Wait(Cadence::Routine)),
        "a new pending check returns the observation to waiting: {effects:?}"
    );
}

#[rstest]
#[case::no_checks(&[], Blocking::NoChecks)]
#[case::running(&[CheckState::Success, CheckState::Pending], Blocking::ChecksPending)]
fn pending_evidence_waits_and_names_the_reason(
    #[case] states: &[CheckState],
    #[case] blocking: Blocking,
) {
    let (_, effects) = started_with(None, snapshot(HEAD, states));
    assert!(
        effects.contains(&Effect::Report(Progress::Blocked(blocking))),
        "the blocking reason is reported: {effects:?}"
    );
    assert_eq!(
        effects.last(),
        Some(&Effect::Wait(Cadence::Routine)),
        "observation paces"
    );
}

#[test]
fn an_unexpected_head_is_superseded() {
    let (_, effects) = started_with(Some(HEAD), snapshot(OTHER_HEAD, &[CheckState::Success]));
    assert_eq!(
        finished(&effects),
        Some(&Outcome::Stopped(Stop::Superseded {
            pinned: HEAD.to_owned(),
            found: OTHER_HEAD.to_owned(),
        })),
        "a head other than --expect-head is superseded"
    );
}

#[test]
fn a_head_change_after_pinning_is_superseded() {
    let (mut state, effects) = started_with(None, snapshot(HEAD, &[CheckState::Pending]));
    assert_eq!(
        effects.last(),
        Some(&Effect::Wait(Cadence::Routine)),
        "observation paces"
    );
    let (ticket, _) = fetched(&state.step(Input::TickElapsed));
    let effects = state.step(Input::Snapshot {
        ticket,
        snapshot: snapshot(OTHER_HEAD, &[CheckState::Success]),
    });
    assert!(
        matches!(
            finished(&effects),
            Some(Outcome::Stopped(Stop::Superseded { .. }))
        ),
        "the default policy pins the first head: {effects:?}"
    );
}

#[rstest]
#[case::limit(IncompleteReason::CollectionLimit, true)]
#[case::inconsistent(IncompleteReason::InconsistentRead, false)]
#[case::stale(IncompleteReason::StaleRollup, false)]
#[case::merge_commit(IncompleteReason::MergeCommitStatuses, true)]
fn incomplete_evidence_never_satisfies(#[case] reason: IncompleteReason, #[case] is_final: bool) {
    let partial = Snapshot {
        completeness: Completeness::Incomplete(reason),
        ..snapshot(HEAD, &[CheckState::Success])
    };
    let (_, effects) = started_with(None, partial);
    let outcome = finished(&effects);
    assert!(
        !matches!(outcome, Some(Outcome::Completed { .. })),
        "partial evidence must not produce a verdict: {effects:?}"
    );
    assert_eq!(
        outcome.is_some(),
        is_final,
        "only a permanent gap ends the observation: {effects:?}"
    );
}

#[rstest]
#[case::closed(PrState::Closed)]
#[case::merged(PrState::Merged)]
fn a_closed_pull_request_with_unresolved_checks_stops(#[case] pr_state: PrState) {
    let closed = Snapshot {
        pr_state,
        ..snapshot(HEAD, &[CheckState::Pending])
    };
    let (_, effects) = started_with(None, closed);
    assert_eq!(
        finished(&effects),
        Some(&Outcome::Stopped(Stop::TargetClosed(pr_state))),
        "closure is reported, not treated as a pass"
    );
}

#[test]
fn an_unclassifiable_conclusion_stops() {
    let (_, effects) = started_with(None, snapshot(HEAD, &[CheckState::Unknown]));
    assert_eq!(
        finished(&effects),
        Some(&Outcome::Stopped(Stop::Unclassifiable)),
        "an unknown conclusion cannot be read as success"
    );
}

#[rstest]
#[case::transient(FetchFailure::Transient, None)]
#[case::denied(FetchFailure::AccessDenied, Some(Stop::AccessDenied))]
#[case::signing(FetchFailure::Signing, Some(Stop::Signing))]
#[case::local(FetchFailure::InvalidRequest, Some(Stop::InvalidRequest))]
#[case::protocol(FetchFailure::Protocol, Some(Stop::Protocol))]
#[case::policy(
    FetchFailure::Requirements(PolicyLoss::ProtectionInaccessible),
    Some(Stop::RequirementsUnavailable(PolicyLoss::ProtectionInaccessible))
)]
#[case::no_policy(FetchFailure::NoRequiredChecks, Some(Stop::NoRequiredChecks))]
fn fetch_failures_are_classified(#[case] failure: FetchFailure, #[case] stop: Option<Stop>) {
    let mut state = WatchState::new(HeadPolicy::Pin(None));
    let (ticket, _) = fetched(&state.step(Input::Start));
    let effects = state.step(Input::FetchFailed { ticket, failure });
    assert_eq!(
        finished(&effects),
        stop.map(Outcome::Stopped).as_ref(),
        "unexpected handling of {failure:?}: {effects:?}"
    );
}

#[test]
fn a_deferred_read_is_waited_out_and_named_if_the_deadline_comes() {
    let reason = crate::watch::budget::Deferral {
        reason: DeferralReason::Reserve,
        until: None,
    };
    let mut state = WatchState::new(HeadPolicy::Pin(None));
    let (ticket, _) = fetched(&state.step(Input::Start));

    let effects = state.step(Input::FetchFailed {
        ticket,
        failure: FetchFailure::Deferred(reason),
    });

    assert_eq!(
        effects,
        [
            Effect::Report(Progress::Blocked(Blocking::Deferred(reason))),
            Effect::Wait(Cadence::Routine)
        ],
        "a deferral is reported and waited out; it is not a failure of the target"
    );
    let (ticket, _) = fetched(&state.step(Input::TickElapsed));
    let effects = state.step(Input::FetchFailed {
        ticket,
        failure: FetchFailure::Deferred(reason),
    });
    assert_eq!(
        effects,
        [Effect::Wait(Cadence::Routine)],
        "an unchanged reason is not reported again"
    );
    assert_eq!(
        finished(&state.step(Input::DeadlineExpired)),
        Some(&Outcome::Stopped(Stop::Timeout {
            last: None,
            blocking: Blocking::Deferred(reason),
        })),
        "the timeout names what held the reads back"
    );
}

#[test]
fn a_timeout_carries_the_last_snapshot_and_blocking_reason() {
    let pending = snapshot(HEAD, &[CheckState::Pending]);
    let (mut state, _) = started_with(None, pending.clone());
    let effects = state.step(Input::DeadlineExpired);
    assert_eq!(
        finished(&effects),
        Some(&Outcome::Stopped(Stop::Timeout {
            last: Some(Box::new(pending)),
            blocking: Blocking::ChecksPending,
        })),
        "the timeout reports what was last seen and why it waited"
    );
}

#[test]
fn an_incomplete_read_is_neither_reported_nor_remembered() {
    let complete = snapshot(HEAD, &[CheckState::Pending]);
    let (mut state, _) = started_with(None, complete.clone());
    let (ticket, _) = fetched(&state.step(Input::TickElapsed));
    let partial = Snapshot {
        completeness: Completeness::Incomplete(IncompleteReason::InconsistentRead),
        ..snapshot(HEAD, &[CheckState::Success, CheckState::Pending])
    };
    let effects = state.step(Input::Snapshot {
        ticket,
        snapshot: partial,
    });
    assert!(
        !effects
            .iter()
            .any(|effect| matches!(effect, Effect::Report(Progress::Checks { .. }))),
        "checks no policy selected are not reported as progress: {effects:?}"
    );
    assert_eq!(
        finished(&state.step(Input::DeadlineExpired)),
        Some(&Outcome::Stopped(Stop::Timeout {
            last: Some(Box::new(complete)),
            blocking: Blocking::EvidenceIncomplete(IncompleteReason::InconsistentRead),
        })),
        "a timeout counts the last complete read, not the partial one"
    );
}

#[test]
fn a_complete_read_after_a_partial_first_read_is_reported_once() {
    let partial = Snapshot {
        completeness: Completeness::Incomplete(IncompleteReason::InconsistentRead),
        ..snapshot(HEAD, &[CheckState::Pending, CheckState::Success])
    };
    let (mut state, effects) = started_with(None, partial);
    assert!(
        !effects
            .iter()
            .any(|effect| matches!(effect, Effect::Report(Progress::Checks { .. }))),
        "a partial first read reports its head but no checks: {effects:?}"
    );
    let (ticket, _) = fetched(&state.step(Input::TickElapsed));
    let effects = state.step(Input::Snapshot {
        ticket,
        snapshot: snapshot(HEAD, &[CheckState::Pending]),
    });
    let reports: Vec<_> = effects
        .iter()
        .filter_map(|effect| match effect {
            Effect::Report(progress @ (Progress::Checks { .. } | Progress::Pinned { .. })) => {
                Some(progress)
            }
            _ => None,
        })
        .collect();
    assert!(
        matches!(reports.as_slice(), [Progress::Checks { changes, .. }] if changes.is_empty()),
        "the first complete read is reported in full, without a second pin: {reports:?}"
    );
}
