//! Pick the observed checks that answer a set of requirements.
//!
//! GitHub requires a check by name, and optionally by the app that must
//! report it. Every check run and commit status of that name counts: when a
//! check and a status share a required name, both are required. A check run
//! from another app than the one named is not evidence at all.

use super::Requirement;
use crate::watch::snapshot::{CheckKind, CheckRecord, CheckState};

/// How one observed record relates to the requirements.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Relation {
    /// No requirement asks for it.
    Unrelated,
    /// A requirement asks for it.
    Required,
    /// A requirement asks for its name from a named app, and the app that
    /// reported the record cannot be told.
    Unverifiable,
}

/// How `record` relates to `requirement`.
fn relation(requirement: &Requirement, record: &CheckRecord) -> Relation {
    let is_candidate = matches!(record.kind, CheckKind::CheckRun | CheckKind::Status);
    if !is_candidate || record.name != requirement.context {
        return Relation::Unrelated;
    }
    match (requirement.app_id, record.kind, record.app_id) {
        (None, _, _) => Relation::Required,
        (Some(bound), CheckKind::CheckRun, Some(app)) if app == bound => Relation::Required,
        (Some(_), CheckKind::CheckRun, Some(_)) => Relation::Unrelated,
        // A status does not say which app set it, and a check run may come
        // without its app. Neither can be shown to satisfy the binding.
        (Some(_), _, _) => Relation::Unverifiable,
    }
}

/// The strongest relation `record` has to any of `requirements`.
fn strongest(requirements: &[Requirement], record: &CheckRecord) -> Relation {
    if record.kind == CheckKind::Unreadable {
        // A context that could not be read might be a required one.
        return Relation::Unverifiable;
    }
    requirements
        .iter()
        .map(|requirement| relation(requirement, record))
        .max()
        .unwrap_or(Relation::Unrelated)
}

/// The record for a requirement nothing has reported.
fn expected(requirement: &Requirement) -> CheckRecord {
    CheckRecord {
        name: requirement.context.clone(),
        kind: CheckKind::Expected,
        state: CheckState::Pending,
        url: None,
        app: None,
        app_id: requirement.app_id,
        is_required: Some(true),
    }
}

/// Select from `observed` the evidence for `requirements`.
///
/// The result holds every observed record a requirement asks for or GitHub
/// itself marks as required, in the order observed, then one pending [`CheckKind::Expected`] record for each
/// requirement nothing answers. A record whose reporter cannot be told when
/// the requirement names one is kept with an unknown state, which blocks a
/// passing verdict.
///
/// # Examples
///
/// ```ignore
/// let requirements = [Requirement { context: "build".to_owned(), app_id: None }];
/// let selected = select(&requirements, &[]);
/// assert_eq!(selected[0].kind, CheckKind::Expected);
/// ```
pub(crate) fn select(requirements: &[Requirement], observed: &[CheckRecord]) -> Vec<CheckRecord> {
    let related = observed
        .iter()
        .filter_map(|record| match strongest(requirements, record) {
            // GitHub's own marking corroborates the policy that was read: a
            // check it calls required belongs to the evidence even when no
            // requirement that was found names it.
            Relation::Unrelated if record.is_required == Some(true) => Some(record.clone()),
            Relation::Unrelated => None,
            Relation::Required => Some(CheckRecord {
                is_required: Some(true),
                ..record.clone()
            }),
            Relation::Unverifiable => Some(CheckRecord {
                state: CheckState::Unknown,
                ..record.clone()
            }),
        });
    let is_unanswered = |requirement: &&Requirement| {
        observed
            .iter()
            .all(|record| relation(requirement, record) == Relation::Unrelated)
    };
    let missing = requirements.iter().filter(is_unanswered).map(expected);
    related.chain(missing).collect()
}

#[cfg(test)]
mod tests {
    //! Tests for matching observed checks to requirements.

    use rstest::rstest;

    use super::{Requirement, select};
    use crate::watch::snapshot::{CheckKind, CheckRecord, CheckState, INACCESSIBLE_CHECK};
    use crate::watch::verdict::{Evaluation, evaluate};

    /// A requirement for `context`, bound to `app_id` when given.
    fn requirement(context: &str, app_id: Option<u64>) -> Requirement {
        Requirement {
            context: context.to_owned(),
            app_id,
        }
    }

    /// An observed record.
    fn observed(
        name: &str,
        kind: CheckKind,
        state: CheckState,
        app_id: Option<u64>,
    ) -> CheckRecord {
        CheckRecord {
            name: name.to_owned(),
            kind,
            state,
            url: None,
            app: None,
            app_id,
            is_required: None,
        }
    }

    /// A check run of `state` reported by app 15368.
    fn run(name: &str, state: CheckState) -> CheckRecord {
        observed(name, CheckKind::CheckRun, state, Some(15368))
    }

    /// A commit status of `state`.
    fn status(name: &str, state: CheckState) -> CheckRecord {
        observed(name, CheckKind::Status, state, None)
    }

    /// The names, kinds and states selected.
    fn summary(selected: &[CheckRecord]) -> Vec<(&str, CheckKind, CheckState)> {
        selected
            .iter()
            .map(|record| (record.name.as_str(), record.kind, record.state))
            .collect()
    }

    #[test]
    fn a_requirement_nothing_reported_is_pending_evidence() {
        let requirements = [requirement("build", None), requirement("lint", None)];
        let selected = select(&requirements, &[run("build", CheckState::Success)]);
        assert_eq!(
            summary(&selected),
            vec![
                ("build", CheckKind::CheckRun, CheckState::Success),
                ("lint", CheckKind::Expected, CheckState::Pending),
            ],
            "the missing requirement stands beside the one that reported"
        );
        assert_eq!(
            evaluate(&selected),
            Evaluation::Pending,
            "a missing required check is never success"
        );
    }

    #[test]
    fn checks_nothing_requires_are_left_out() {
        let requirements = [requirement("build", None)];
        let all = [
            run("build", CheckState::Success),
            run("optional", CheckState::Failure),
        ];
        let selected = select(&requirements, &all);
        assert_eq!(
            summary(&selected),
            vec![("build", CheckKind::CheckRun, CheckState::Success)],
            "a failing check that is not required does not count"
        );
        assert_eq!(
            evaluate(&selected),
            Evaluation::Satisfied,
            "only required checks decide"
        );
    }

    #[rstest]
    #[case::skipped(CheckState::Skipped)]
    #[case::neutral(CheckState::Neutral)]
    fn a_skipped_or_neutral_required_check_satisfies(#[case] state: CheckState) {
        let selected = select(&[requirement("build", None)], &[run("build", state)]);
        assert_eq!(
            evaluate(&selected),
            Evaluation::Satisfied,
            "GitHub accepts {state:?} for a required check"
        );
    }

    #[test]
    fn a_check_and_a_status_of_one_name_are_both_required() {
        let all = [
            run("build", CheckState::Success),
            status("build", CheckState::Failure),
        ];
        let selected = select(&[requirement("build", None)], &all);
        assert_eq!(
            selected.len(),
            2,
            "both records answer the name: {selected:?}"
        );
        assert_eq!(
            evaluate(&selected),
            Evaluation::Failed,
            "one failing record of a required name fails it"
        );
    }

    #[test]
    fn a_check_run_from_another_app_does_not_answer_a_bound_requirement() {
        let all = [observed(
            "build",
            CheckKind::CheckRun,
            CheckState::Success,
            Some(99),
        )];
        let selected = select(&[requirement("build", Some(15368))], &all);
        assert_eq!(
            summary(&selected),
            vec![("build", CheckKind::Expected, CheckState::Pending)],
            "another app's check of the same name is not the required one"
        );
    }

    #[test]
    fn a_check_run_from_the_bound_app_answers_the_requirement() {
        let all = [
            run("build", CheckState::Success),
            observed("build", CheckKind::CheckRun, CheckState::Failure, Some(99)),
        ];
        let selected = select(&[requirement("build", Some(15368))], &all);
        assert_eq!(
            summary(&selected),
            vec![("build", CheckKind::CheckRun, CheckState::Success)],
            "only the bound app's run counts"
        );
    }

    #[rstest]
    #[case::status(status("build", CheckState::Success))]
    #[case::run_without_app(observed("build", CheckKind::CheckRun, CheckState::Success, None))]
    fn a_reporter_that_cannot_be_told_never_satisfies_a_bound_requirement(
        #[case] record: CheckRecord,
    ) {
        let selected = select(&[requirement("build", Some(15368))], &[record]);
        assert_eq!(
            summary(&selected)
                .iter()
                .map(|(_, _, state)| *state)
                .collect::<Vec<_>>(),
            vec![CheckState::Unknown],
            "the record is kept, with a state that blocks success"
        );
        assert_eq!(
            evaluate(&selected),
            Evaluation::Unclassifiable,
            "the watch must not report success it cannot verify"
        );
    }

    #[rstest]
    #[case::unreadable(CheckKind::Unreadable, CheckState::Unknown, Evaluation::Unclassifiable)]
    #[case::readable_namesake(CheckKind::Status, CheckState::Failure, Evaluation::Satisfied)]
    fn only_a_context_that_could_not_be_read_blocks_success(
        #[case] kind: CheckKind,
        #[case] state: CheckState,
        #[case] expected: Evaluation,
    ) {
        let all = [
            run("build", CheckState::Success),
            observed(INACCESSIBLE_CHECK, kind, state, None),
        ];
        let selected = select(&[requirement("build", None)], &all);
        assert_eq!(
            evaluate(&selected),
            expected,
            "an unreadable context might be a required one; an optional check that merely shares its label is not"
        );
    }

    #[test]
    fn job_records_are_never_required_evidence() {
        let all = [observed("build", CheckKind::Job, CheckState::Success, None)];
        let selected = select(&[requirement("build", None)], &all);
        assert_eq!(
            summary(&selected),
            vec![("build", CheckKind::Expected, CheckState::Pending)],
            "only check runs and statuses answer a requirement"
        );
    }

    #[test]
    fn a_check_github_marks_required_is_kept_though_no_requirement_names_it() {
        let marked = CheckRecord {
            is_required: Some(true),
            ..run("deploy-gate", CheckState::Failure)
        };
        let all = [
            run("build", CheckState::Success),
            run("optional", CheckState::Failure),
            marked,
        ];
        let selected = select(&[requirement("build", None)], &all);
        assert_eq!(
            summary(&selected),
            vec![
                ("build", CheckKind::CheckRun, CheckState::Success),
                ("deploy-gate", CheckKind::CheckRun, CheckState::Failure),
            ],
            "a policy that was read short cannot hide a check GitHub requires"
        );
        assert!(
            selected
                .iter()
                .all(|record| record.is_required == Some(true)),
            "everything selected is marked required: {selected:?}"
        );
    }
}
