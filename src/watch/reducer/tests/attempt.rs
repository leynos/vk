//! Named cases for workflow run targets: the attempt an observation is bound
//! to, and a verdict that follows the run rather than its jobs.

use proptest::prelude::*;
use rstest::rstest;

use super::{HEAD, fetched, finished, snapshot};
use crate::watch::reducer::{
    Cadence, Effect, HeadPolicy, Input, Outcome, Progress, Purpose, Stop, Verdict, WatchState,
};
use crate::watch::snapshot::{CheckKind, CheckRecord, CheckState, Snapshot};

/// A job in `state`.
fn job(name: &str, state: CheckState) -> CheckRecord {
    CheckRecord {
        name: name.to_owned(),
        kind: CheckKind::Job,
        state,
        url: None,
        app: None,
        app_id: None,
        is_required: None,
    }
}

/// A snapshot of a run on `attempt` whose own state is `run_state`.
fn run_on(attempt: u64, run_state: CheckState, jobs: Vec<CheckRecord>) -> Snapshot {
    Snapshot {
        evidence: crate::watch::snapshot::Evidence::run(
            attempt,
            CheckRecord {
                kind: CheckKind::WorkflowRun,
                ..job("CI", run_state)
            },
            jobs,
        )
        .expect("test run evidence has one workflow run and only jobs"),
        ..snapshot(HEAD, &[])
    }
}

/// Start an observation that requires `expected` and answer its first read.
fn started(expected: Option<u64>, first: Snapshot) -> (WatchState, Vec<Effect>) {
    let mut state = WatchState::new(HeadPolicy::Pin(None)).expecting_attempt(expected);
    let (ticket, _) = fetched(&state.step(Input::Start));
    let effects = state.step(Input::Snapshot {
        ticket,
        snapshot: first,
    });
    (state, effects)
}

/// The stop that ended the observation, if it ended without a verdict.
fn stopped(effects: &[Effect]) -> Option<&Stop> {
    match finished(effects) {
        Some(Outcome::Stopped(stop)) => Some(stop),
        _ => None,
    }
}

#[test]
fn the_first_read_pins_the_attempt_it_finds() {
    let (_, effects) = started(None, run_on(2, CheckState::Pending, Vec::new()));
    assert!(
        effects.contains(&Effect::Report(Progress::Pinned {
            head_sha: HEAD.to_owned(),
            attempt: Some(2),
        })),
        "the pinned attempt is reported with the revision: {effects:?}"
    );
    assert!(
        finished(&effects).is_none(),
        "a running attempt is watched, not ended: {effects:?}"
    );
}

#[test]
fn a_rerun_supersedes_the_pinned_attempt() {
    let (mut state, effects) = started(None, run_on(1, CheckState::Pending, Vec::new()));
    assert_eq!(
        effects.last(),
        Some(&Effect::Wait(Cadence::Routine)),
        "the run is pending"
    );
    let (ticket, _) = fetched(&state.step(Input::TickElapsed));

    // The re-run passes, but it is not the execution that was being watched.
    let effects = state.step(Input::Snapshot {
        ticket,
        snapshot: run_on(2, CheckState::Success, Vec::new()),
    });

    assert_eq!(
        stopped(&effects),
        Some(&Stop::AttemptSuperseded {
            pinned: 1,
            found: 2
        }),
        "a newer attempt is never followed silently: {effects:?}"
    );
}

#[test]
fn a_rerun_between_candidate_and_verification_publishes_nothing() {
    let (mut state, effects) = started(None, run_on(1, CheckState::Success, Vec::new()));
    let (ticket, purpose) = fetched(&effects);
    assert_eq!(
        purpose,
        Purpose::Verification,
        "a pass proposes a candidate"
    );

    let effects = state.step(Input::Snapshot {
        ticket,
        snapshot: run_on(2, CheckState::Success, Vec::new()),
    });

    assert_eq!(
        stopped(&effects),
        Some(&Stop::AttemptSuperseded {
            pinned: 1,
            found: 2
        }),
        "the pass belonged to an attempt that is no longer current: {effects:?}"
    );
}

#[rstest]
#[case::already_rerun(1, 2)]
#[case::not_yet_reached(3, 2)]
fn an_attempt_named_by_the_target_must_be_the_current_one(#[case] named: u64, #[case] found: u64) {
    let (_, effects) = started(Some(named), run_on(found, CheckState::Success, Vec::new()));
    assert_eq!(
        stopped(&effects),
        Some(&Stop::AttemptSuperseded {
            pinned: named,
            found
        }),
        "attempt {found} is not the attempt {named} that was asked for: {effects:?}"
    );
    assert!(
        !effects
            .iter()
            .any(|effect| matches!(effect, Effect::Report(Progress::Pinned { .. }))),
        "nothing is pinned when the named attempt is not current: {effects:?}"
    );
}

#[rstest]
#[case::a_job_allowed_to_fail(
    CheckState::Success,
    vec![job("lint", CheckState::Failure), job("build", CheckState::Success)],
    Verdict::Satisfied
)]
#[case::a_run_that_failed_without_a_failed_job(
    CheckState::Failure,
    vec![job("build", CheckState::Success)],
    Verdict::Failed
)]
#[case::a_run_that_never_started(CheckState::Failure, Vec::new(), Verdict::Failed)]
fn the_verdict_follows_the_run_not_its_jobs(
    #[case] run_state: CheckState,
    #[case] jobs: Vec<CheckRecord>,
    #[case] expected: Verdict,
) {
    let read = || run_on(1, run_state, jobs.clone());
    let (mut state, effects) = started(None, read());
    let (ticket, _) = fetched(&effects);

    let effects = state.step(Input::Snapshot {
        ticket,
        snapshot: read(),
    });

    assert!(
        matches!(
            finished(&effects),
            Some(Outcome::Completed { verdict, .. }) if *verdict == expected
        ),
        "GitHub decides whether a run passed: {effects:?}"
    );
}

#[test]
fn a_pending_run_is_not_decided_by_finished_jobs() {
    let jobs = vec![job("build", CheckState::Failure)];
    let (_, effects) = started(None, run_on(1, CheckState::Pending, jobs));
    assert!(
        finished(&effects).is_none(),
        "a failed job does not end a run that GitHub has not concluded: {effects:?}"
    );
    assert_eq!(
        effects.last(),
        Some(&Effect::Wait(Cadence::Routine)),
        "the run is still watched"
    );
}

#[test]
fn job_changes_are_reported_while_the_run_is_pending() {
    let first = run_on(
        1,
        CheckState::Pending,
        vec![job("build", CheckState::Pending)],
    );
    let (mut state, _) = started(None, first);
    let (ticket, _) = fetched(&state.step(Input::TickElapsed));

    let effects = state.step(Input::Snapshot {
        ticket,
        snapshot: run_on(
            1,
            CheckState::Pending,
            vec![job("build", CheckState::Success)],
        ),
    });

    let changed: Vec<_> = effects
        .iter()
        .filter_map(|effect| match effect {
            Effect::Report(Progress::Checks { counts, changes }) => Some((
                counts.satisfied,
                changes
                    .iter()
                    .map(|change| change.name.as_str())
                    .collect::<Vec<_>>(),
            )),
            _ => None,
        })
        .collect();
    assert_eq!(
        changed,
        vec![(1, vec!["build"])],
        "progress describes the jobs, not the single run record: {effects:?}"
    );
}

/// The ticket of the request the reducer is waiting on, ticking first when
/// it is pausing between reads.
fn awaited_ticket(state: &mut WatchState, effects: &[Effect]) -> crate::watch::reducer::Ticket {
    if effects.last() == Some(&Effect::Wait(Cadence::Routine)) {
        return fetched(&state.step(Input::TickElapsed)).0;
    }
    fetched(effects).0
}

/// A run state, weighted towards the ones that keep an observation going.
fn run_state() -> impl Strategy<Value = CheckState> {
    prop_oneof![
        4 => Just(CheckState::Pending),
        3 => Just(CheckState::Success),
        1 => Just(CheckState::Failure),
    ]
}

proptest! {
    /// INV-attempt: whatever a run does, an observation ends as superseded
    /// at the first read of another attempt, and a verdict is only ever
    /// published for the attempt read first.
    #[test]
    fn an_observation_never_outlives_its_first_attempt(
        reads in prop::collection::vec((prop_oneof![5 => Just(1_u64), 1 => Just(2_u64)], run_state()), 1..12),
    ) {
        let pinned = reads.first().map_or(1, |(attempt, _)| *attempt);
        let mut state = WatchState::new(HeadPolicy::Pin(None));
        let mut effects = state.step(Input::Start);
        for (attempt, run_state) in reads {
            let ticket = awaited_ticket(&mut state, &effects);
            effects = state.step(Input::Snapshot {
                ticket,
                snapshot: run_on(attempt, run_state, Vec::new()),
            });
            if attempt != pinned {
                prop_assert_eq!(
                    stopped(&effects),
                    Some(&Stop::AttemptSuperseded { pinned, found: attempt }),
                    "attempt {} must end a watch pinned to {}", attempt, pinned
                );
                break;
            }
            if let Some(outcome) = finished(&effects) {
                let is_for_pinned_attempt = matches!(
                    outcome,
                    Outcome::Completed { snapshot, .. } if snapshot.attempt() == Some(pinned)
                );
                prop_assert!(is_for_pinned_attempt, "unexpected ending: {:?}", outcome);
                break;
            }
        }
    }
}
