//! Classify GitHub's check and status vocabulary.
//!
//! GitHub accepts `success`, `neutral`, and `skipped` as satisfying a
//! required check. Every other documented conclusion fails it. A value this
//! program does not know is never guessed at: it becomes `Unknown`, which
//! can never contribute to a passing verdict.

use super::model::{CheckState, PrState};

/// Classify a check run from its status and conclusion.
pub(super) fn check_run_state(status: &str, conclusion: Option<&str>) -> CheckState {
    match status {
        "QUEUED" | "IN_PROGRESS" | "PENDING" | "REQUESTED" | "WAITING" => CheckState::Pending,
        "COMPLETED" => conclusion_state(conclusion),
        _ => CheckState::Unknown,
    }
}

/// Classify the conclusion of a completed check run.
fn conclusion_state(conclusion: Option<&str>) -> CheckState {
    match conclusion {
        Some("SUCCESS") => CheckState::Success,
        Some("NEUTRAL") => CheckState::Neutral,
        Some("SKIPPED") => CheckState::Skipped,
        Some(
            "FAILURE" | "CANCELLED" | "TIMED_OUT" | "ACTION_REQUIRED" | "STARTUP_FAILURE" | "STALE",
        ) => CheckState::Failure,
        _ => CheckState::Unknown,
    }
}

/// Classify a commit status context from its state.
pub(super) fn status_state(state: &str) -> CheckState {
    match state {
        "SUCCESS" => CheckState::Success,
        "PENDING" | "EXPECTED" => CheckState::Pending,
        "FAILURE" | "ERROR" => CheckState::Failure,
        _ => CheckState::Unknown,
    }
}

/// Classify a pull request state.
pub(super) fn pr_state(state: &str) -> Option<PrState> {
    match state {
        "OPEN" => Some(PrState::Open),
        "CLOSED" => Some(PrState::Closed),
        "MERGED" => Some(PrState::Merged),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    //! Tests for vocabulary classification.

    use super::{check_run_state, pr_state, status_state};
    use crate::watch::snapshot::{CheckState, PrState};
    use rstest::rstest;

    #[rstest]
    #[case("QUEUED", None, CheckState::Pending)]
    #[case("IN_PROGRESS", None, CheckState::Pending)]
    #[case("PENDING", None, CheckState::Pending)]
    #[case("REQUESTED", None, CheckState::Pending)]
    #[case("WAITING", None, CheckState::Pending)]
    #[case("COMPLETED", Some("SUCCESS"), CheckState::Success)]
    #[case("COMPLETED", Some("NEUTRAL"), CheckState::Neutral)]
    #[case("COMPLETED", Some("SKIPPED"), CheckState::Skipped)]
    #[case("COMPLETED", Some("FAILURE"), CheckState::Failure)]
    #[case("COMPLETED", Some("CANCELLED"), CheckState::Failure)]
    #[case("COMPLETED", Some("TIMED_OUT"), CheckState::Failure)]
    #[case("COMPLETED", Some("ACTION_REQUIRED"), CheckState::Failure)]
    #[case("COMPLETED", Some("STARTUP_FAILURE"), CheckState::Failure)]
    #[case("COMPLETED", Some("STALE"), CheckState::Failure)]
    #[case::completed_without_conclusion("COMPLETED", None, CheckState::Unknown)]
    #[case::new_conclusion("COMPLETED", Some("QUARANTINED"), CheckState::Unknown)]
    #[case::new_status("PAUSED", None, CheckState::Unknown)]
    #[case::pending_ignores_conclusion("IN_PROGRESS", Some("SUCCESS"), CheckState::Pending)]
    fn classifies_check_runs(
        #[case] status: &str,
        #[case] conclusion: Option<&str>,
        #[case] expected: CheckState,
    ) {
        assert_eq!(
            check_run_state(status, conclusion),
            expected,
            "unexpected state for status {status} and conclusion {conclusion:?}"
        );
    }

    #[rstest]
    #[case("SUCCESS", CheckState::Success)]
    #[case("PENDING", CheckState::Pending)]
    #[case("EXPECTED", CheckState::Pending)]
    #[case("FAILURE", CheckState::Failure)]
    #[case("ERROR", CheckState::Failure)]
    #[case::new_state("MAYBE", CheckState::Unknown)]
    fn classifies_statuses(#[case] state: &str, #[case] expected: CheckState) {
        assert_eq!(
            status_state(state),
            expected,
            "unexpected state for {state}"
        );
    }

    #[rstest]
    #[case("OPEN", Some(PrState::Open))]
    #[case("CLOSED", Some(PrState::Closed))]
    #[case("MERGED", Some(PrState::Merged))]
    #[case("DRAFTED", None)]
    fn classifies_pull_request_states(#[case] state: &str, #[case] expected: Option<PrState>) {
        assert_eq!(pr_state(state), expected, "unexpected state for {state}");
    }
}
