//! Decide what a set of checks establishes.
//!
//! This is the `all_observed` selection: every discovered check and status
//! for the revision. GitHub accepts `success`, `neutral`, and `skipped` as
//! satisfying a check. The evaluation deliberately waits for every check to
//! become terminal before reporting a failure, so the failed list is whole.

use super::snapshot::{CheckRecord, Counts};

/// What a complete set of checks establishes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Evaluation {
    /// Nothing can be concluded yet: no checks exist, or some are running.
    Pending,
    /// Every check is terminal and satisfying.
    Satisfied,
    /// Every check is terminal and at least one did not satisfy.
    Failed,
    /// Every check is terminal, none failed, and at least one has a
    /// conclusion that cannot be classified.
    Unclassifiable,
}

/// Evaluate the `all_observed` selection over `checks`.
///
/// An empty set is pending: a workflow may not have reported yet, and an
/// absence of evidence must never read as success.
///
/// # Examples
///
/// ```ignore
/// assert_eq!(evaluate(&[]), Evaluation::Pending);
/// ```
pub(crate) fn evaluate(checks: &[CheckRecord]) -> Evaluation {
    let counts = Counts::of(checks);
    if counts.total() == 0 || counts.pending > 0 {
        Evaluation::Pending
    } else if counts.failed > 0 {
        Evaluation::Failed
    } else if counts.unknown > 0 {
        Evaluation::Unclassifiable
    } else {
        Evaluation::Satisfied
    }
}

#[cfg(test)]
mod tests {
    //! Tests for the `all_observed` evaluation.

    use super::{Evaluation, evaluate};
    use crate::watch::snapshot::{CheckKind, CheckRecord, CheckState};
    use rstest::rstest;

    /// Build one check per state.
    fn checks(states: &[CheckState]) -> Vec<CheckRecord> {
        states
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
            .collect()
    }

    use CheckState::{Failure, Neutral, Pending, Skipped, Success, Unknown};

    #[rstest]
    #[case::no_checks(&[], Evaluation::Pending)]
    #[case::all_success(&[Success, Success], Evaluation::Satisfied)]
    #[case::neutral_and_skipped_satisfy(&[Success, Neutral, Skipped], Evaluation::Satisfied)]
    #[case::only_skipped(&[Skipped], Evaluation::Satisfied)]
    #[case::one_pending(&[Success, Pending], Evaluation::Pending)]
    #[case::failure_waits_for_pending(&[Failure, Pending], Evaluation::Pending)]
    #[case::one_failure(&[Success, Failure], Evaluation::Failed)]
    #[case::failure_outranks_unknown(&[Failure, Unknown], Evaluation::Failed)]
    #[case::unknown_blocks_success(&[Success, Unknown], Evaluation::Unclassifiable)]
    #[case::unknown_waits_for_pending(&[Unknown, Pending], Evaluation::Pending)]
    fn evaluates_all_observed(#[case] states: &[CheckState], #[case] expected: Evaluation) {
        assert_eq!(
            evaluate(&checks(states)),
            expected,
            "unexpected evaluation for {states:?}"
        );
    }
}
