//! Construction tests for the run evidence role invariant.

use proptest::prelude::*;
use rstest::rstest;

use super::{
    Base, CheckKind, CheckRecord, CheckState, Completeness, Evidence, PrState, RunEvidenceError,
    Snapshot,
};

/// One record whose role is supplied by the test.
fn record(kind: CheckKind) -> CheckRecord {
    CheckRecord {
        name: kind.as_str().to_owned(),
        kind,
        state: CheckState::Success,
        url: None,
        app: None,
        app_id: None,
        is_required: None,
    }
}

const KINDS: [CheckKind; 6] = [
    CheckKind::CheckRun,
    CheckKind::Status,
    CheckKind::WorkflowRun,
    CheckKind::Job,
    CheckKind::Expected,
    CheckKind::Unreadable,
];

#[test]
fn every_record_kind_has_exactly_one_permitted_run_role() {
    for kind in KINDS {
        assert_eq!(
            Evidence::run(1, record(kind), vec![]).is_ok(),
            kind == CheckKind::WorkflowRun,
            "only workflow runs can decide: {kind:?}"
        );
        assert_eq!(
            Evidence::run(1, record(CheckKind::WorkflowRun), vec![record(kind)]).is_ok(),
            kind == CheckKind::Job,
            "only jobs can be displayed: {kind:?}"
        );
    }
}

proptest! {
    #[test]
    fn an_invalid_job_at_any_position_is_rejected(
        prefix_length in 0usize..40,
        suffix_length in 0usize..40,
        invalid_kind in prop::sample::select(KINDS.into_iter().filter(|kind| *kind != CheckKind::Job).collect::<Vec<_>>()),
    ) {
        let mut jobs = vec![record(CheckKind::Job); prefix_length];
        jobs.push(record(invalid_kind));
        jobs.extend(vec![record(CheckKind::Job); suffix_length]);
        prop_assert_eq!(
            Evidence::run(1, record(CheckKind::WorkflowRun), jobs),
            Err(RunEvidenceError::WrongJobKind)
        );
    }
}

#[rstest]
#[case::job_as_verdict(CheckKind::Job, None, RunEvidenceError::WrongRunKind)]
#[case::check_as_verdict(CheckKind::CheckRun, None, RunEvidenceError::WrongRunKind)]
#[case::check_as_job(
    CheckKind::WorkflowRun,
    Some(CheckKind::CheckRun),
    RunEvidenceError::WrongJobKind
)]
#[case::run_as_job(
    CheckKind::WorkflowRun,
    Some(CheckKind::WorkflowRun),
    RunEvidenceError::WrongJobKind
)]
fn rejects_records_in_the_wrong_run_role(
    #[case] run_kind: CheckKind,
    #[case] job_kind: Option<CheckKind>,
    #[case] expected: RunEvidenceError,
) {
    let jobs = job_kind.into_iter().map(record).collect();

    let error = Evidence::run(3, record(run_kind), jobs)
        .expect_err("a misplaced record must not construct run evidence");

    assert_eq!(error, expected, "the invalid record role is named");
}

#[test]
fn a_workflow_run_with_jobs_keeps_distinct_verdict_and_display_records() {
    let evidence = Evidence::run(
        3,
        record(CheckKind::WorkflowRun),
        vec![record(CheckKind::Job)],
    )
    .expect("a workflow run and its job have the right roles");
    let snapshot = Snapshot {
        head_sha: "a".repeat(40),
        base: Base::default(),
        pr_state: PrState::Open,
        evidence,
        requirements: None,
        completeness: Completeness::Complete,
        observed_at: chrono::DateTime::<chrono::Utc>::UNIX_EPOCH,
    };

    assert_eq!(snapshot.attempt(), Some(3), "the attempt is retained");
    assert_eq!(
        snapshot.run_state(),
        Some(CheckState::Success),
        "the run supplies the verdict"
    );
    assert_eq!(
        snapshot.checks().first().map(|record| record.kind),
        Some(CheckKind::WorkflowRun),
        "only the run is evaluated"
    );
    assert_eq!(
        snapshot.reported().first().map(|record| record.kind),
        Some(CheckKind::Job),
        "the job is displayed"
    );
}
