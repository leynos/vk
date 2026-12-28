//! What changed between two reads of one revision's checks.
//!
//! Checks are matched by reporting mechanism and name. GitHub allows several
//! checks to share both, so the position among same-named checks completes
//! the key; a check is never matched to one of another kind or name.

use std::collections::HashMap;

use super::model::{CheckKind, CheckRecord, CheckState};

/// One check whose state differs between two reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CheckChange {
    /// Check-run name or status context.
    pub(crate) name: String,
    /// Reporting mechanism.
    pub(crate) kind: CheckKind,
    /// State in the earlier read; `None` when the check is new.
    pub(crate) from: Option<CheckState>,
    /// State in the later read; `None` when the check is gone.
    pub(crate) to: Option<CheckState>,
}

/// Mechanism, name and reporting app: what two reads of one check have in
/// common. Two apps may report under one name, in an order that may change.
type Identity<'a> = (&'static str, &'a str, Option<u64>);

/// The identity of `check`.
const fn identity(check: &CheckRecord) -> Identity<'_> {
    (check.kind.as_str(), check.name.as_str(), check.app_id)
}

/// Group the states of `checks` by identity, in the order they appear.
fn states_by_identity(checks: &[CheckRecord]) -> HashMap<Identity<'_>, Vec<&CheckState>> {
    let mut grouped: HashMap<Identity<'_>, Vec<&CheckState>> = HashMap::new();
    for check in checks {
        grouped
            .entry(identity(check))
            .or_default()
            .push(&check.state);
    }
    grouped
}

/// Pair each check with its position among the checks that share its
/// identity.
fn with_ordinals(checks: &[CheckRecord]) -> impl Iterator<Item = (&CheckRecord, usize)> {
    let mut seen: HashMap<Identity<'_>, usize> = HashMap::new();
    checks.iter().map(move |check| {
        let ordinal = seen.entry(identity(check)).or_default();
        let position = *ordinal;
        *ordinal += 1;
        (check, position)
    })
}

/// List the checks whose state differs between `before` and `after`.
///
/// Changed and new checks come first, in the order of `after`; checks that
/// are gone follow, in the order of `before`.
///
/// # Examples
///
/// ```ignore
/// let changes = check_changes(&[pending("build")], &[passed("build")]);
/// assert_eq!(changes.len(), 1);
/// ```
pub(crate) fn check_changes(before: &[CheckRecord], after: &[CheckRecord]) -> Vec<CheckChange> {
    let earlier = states_by_identity(before);
    let later = states_by_identity(after);
    let state_at = |grouped: &HashMap<Identity<'_>, Vec<&CheckState>>,
                    check: &CheckRecord,
                    position: usize| {
        grouped
            .get(&identity(check))
            .and_then(|states| states.get(position))
            .map(|state| *(*state))
    };
    let changed = with_ordinals(after).filter_map(|(check, position)| {
        let from = state_at(&earlier, check, position);
        (from.as_ref() != Some(&check.state)).then(|| CheckChange {
            name: check.name.clone(),
            kind: check.kind,
            from,
            to: Some(check.state),
        })
    });
    let gone = with_ordinals(before)
        .filter(|(check, position)| state_at(&later, check, *position).is_none())
        .map(|(check, _)| CheckChange {
            name: check.name.clone(),
            kind: check.kind,
            from: Some(check.state),
            to: None,
        });
    changed.chain(gone).collect()
}

#[cfg(test)]
mod tests {
    //! Tests for comparing two reads of a revision's checks.

    use std::collections::HashMap;

    use proptest::prelude::*;
    use rstest::rstest;

    use super::{CheckChange, check_changes};
    use crate::watch::snapshot::{CheckKind, CheckRecord, CheckState};

    /// A check of `kind` named `name` in `state`.
    fn check(kind: CheckKind, name: &str, state: CheckState) -> CheckRecord {
        CheckRecord {
            name: name.to_owned(),
            kind,
            state,
            url: None,
            app: None,
            app_id: None,
            is_required: None,
        }
    }

    /// A check run named `name` in `state`.
    fn run(name: &str, state: CheckState) -> CheckRecord {
        check(CheckKind::CheckRun, name, state)
    }

    /// A check run named `name` reported by the app `app_id`.
    fn from_app(name: &str, app_id: u64, state: CheckState) -> CheckRecord {
        CheckRecord {
            app_id: Some(app_id),
            ..run(name, state)
        }
    }

    /// A change of the check run `name`.
    fn change(name: &str, from: Option<CheckState>, to: Option<CheckState>) -> CheckChange {
        CheckChange {
            name: name.to_owned(),
            kind: CheckKind::CheckRun,
            from,
            to,
        }
    }

    #[rstest]
    #[case::finished(
        vec![run("build", CheckState::Pending)],
        vec![run("build", CheckState::Success)],
        vec![change("build", Some(CheckState::Pending), Some(CheckState::Success))]
    )]
    #[case::appeared(
        vec![],
        vec![run("build", CheckState::Pending)],
        vec![change("build", None, Some(CheckState::Pending))]
    )]
    #[case::vanished(
        vec![run("build", CheckState::Failure)],
        vec![],
        vec![change("build", Some(CheckState::Failure), None)]
    )]
    #[case::reordered(
        vec![run("a", CheckState::Success), run("b", CheckState::Pending)],
        vec![run("b", CheckState::Pending), run("a", CheckState::Success)],
        vec![]
    )]
    #[case::namesakes_from_two_apps_reordered(
        vec![from_app("test", 1, CheckState::Pending), from_app("test", 2, CheckState::Success)],
        vec![from_app("test", 2, CheckState::Success), from_app("test", 1, CheckState::Pending)],
        vec![]
    )]
    #[case::one_of_two_namesakes(
        vec![run("test", CheckState::Pending), run("test", CheckState::Pending)],
        vec![run("test", CheckState::Pending), run("test", CheckState::Failure)],
        vec![change("test", Some(CheckState::Pending), Some(CheckState::Failure))]
    )]
    fn reports_exactly_the_checks_that_differ(
        #[case] before: Vec<CheckRecord>,
        #[case] after: Vec<CheckRecord>,
        #[case] expected: Vec<CheckChange>,
    ) {
        assert_eq!(
            check_changes(&before, &after),
            expected,
            "unexpected changes from {before:?} to {after:?}"
        );
    }

    #[test]
    fn a_status_and_a_check_run_with_one_name_are_different_checks() {
        let before = vec![run("ci", CheckState::Success)];
        let after = vec![
            run("ci", CheckState::Success),
            check(CheckKind::Status, "ci", CheckState::Failure),
        ];
        assert_eq!(
            check_changes(&before, &after),
            vec![CheckChange {
                name: "ci".to_owned(),
                kind: CheckKind::Status,
                from: None,
                to: Some(CheckState::Failure),
            }],
            "the failing status is new; the passing check run is unchanged"
        );
    }

    /// Generate a small collection with repeated names and both kinds.
    fn checks() -> impl Strategy<Value = Vec<CheckRecord>> {
        let state = prop_oneof![
            Just(CheckState::Pending),
            Just(CheckState::Success),
            Just(CheckState::Failure),
        ];
        let kind = prop_oneof![Just(CheckKind::CheckRun), Just(CheckKind::Status)];
        let name = prop_oneof![Just("a"), Just("b"), Just("c")];
        proptest::collection::vec(
            (kind, name, state).prop_map(|(record_kind, record_name, record_state)| {
                check(record_kind, record_name, record_state)
            }),
            0..8,
        )
    }

    /// Count the checks of each identity.
    fn sizes(checks: &[CheckRecord]) -> HashMap<(&'static str, &str), usize> {
        let mut sizes = HashMap::new();
        for check in checks {
            *sizes
                .entry((check.kind.as_str(), check.name.as_str()))
                .or_default() += 1;
        }
        sizes
    }

    /// Total by which the identities of `larger` outnumber those of `smaller`.
    fn excess(larger: &[CheckRecord], smaller: &[CheckRecord]) -> usize {
        let fewer = sizes(smaller);
        sizes(larger)
            .into_iter()
            .map(|(identity, count)| {
                count.saturating_sub(fewer.get(&identity).copied().unwrap_or(0))
            })
            .sum()
    }

    proptest! {
        /// A read never differs from itself; every reported change changes
        /// something; and new and gone checks account exactly for the
        /// difference in how many checks each identity has.
        #[test]
        fn changes_account_for_every_difference(before in checks(), after in checks()) {
            prop_assert!(
                check_changes(&after, &after).is_empty(),
                "a read does not differ from itself"
            );
            let changes = check_changes(&before, &after);
            prop_assert!(
                changes.iter().all(|change| change.from != change.to),
                "a change must change something: {changes:?}"
            );
            let appeared = changes.iter().filter(|change| change.from.is_none()).count();
            let vanished = changes.iter().filter(|change| change.to.is_none()).count();
            prop_assert_eq!(appeared, excess(&after, &before), "every extra check is new");
            prop_assert_eq!(vanished, excess(&before, &after), "every missing check is gone");
        }
    }
}
