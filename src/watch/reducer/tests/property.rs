//! Property: a verdict rests only on verified, complete evidence.

mod generate;
mod model;

use proptest::prelude::*;
use proptest::strategy::ValueTree;
use proptest::test_runner::{Config, TestCaseError, TestRunner};

use super::finished;
use crate::watch::reducer::{
    Effect, HeadPolicy, Outcome, Progress, Purpose, Stop, Verdict, WatchState,
};
use crate::watch::snapshot::Completeness;
use crate::watch::verdict::{Evaluation, evaluate};
use generate::{Action, action};
use model::{DriverModel, Step, resolve};

/// Which material classes one sequence exercised.
#[derive(Debug, Default, Clone, Copy)]
struct Coverage {
    satisfied: u32,
    failed: u32,
    stale_discarded: u32,
    superseded: u32,
    /// Verdicts published after the observation followed a moved head.
    followed: u32,
    /// Verifications that found a different base and were not published.
    rebased: u32,
}

/// Run `actions` under one head policy and check every invariant, returning
/// what was covered.
fn check_sequence(follows_head: bool, actions: Vec<Action>) -> Result<Coverage, TestCaseError> {
    let policy = if follows_head {
        HeadPolicy::Follow
    } else {
        HeadPolicy::Pin(None)
    };
    let mut state = WatchState::new(policy);
    let mut model = DriverModel {
        follows_head,
        ..DriverModel::default()
    };
    let mut coverage = Coverage::default();
    for action in actions {
        let before = state.clone();
        let (input, delivered) = resolve(&action, &model);
        let effects = state.step(input);
        let step = Step {
            action: &action,
            before: &before,
            after: &state,
            effects: &effects,
            delivered: delivered.as_ref(),
        };
        check_quiescence(&step, &model, &mut coverage)?;
        check_verdict(&step, &model, &mut coverage)?;
        check_revision(&step, &model, &mut coverage)?;
        model.advance(&step)?;
    }
    Ok(coverage)
}

/// INV-terminal and INV-generation: finished observations and stale
/// responses cause nothing.
fn check_quiescence(
    step: &Step<'_>,
    model: &DriverModel,
    coverage: &mut Coverage,
) -> Result<(), TestCaseError> {
    if model.is_finished {
        prop_assert!(
            step.effects.is_empty(),
            "INV-terminal: {:?} after finish",
            step.effects
        );
    }
    if step.is_stale() {
        prop_assert!(
            step.effects.is_empty(),
            "INV-generation: stale response had effects"
        );
        prop_assert_eq!(
            step.after,
            step.before,
            "INV-generation: stale response changed state"
        );
        coverage.stale_discarded += 1;
    }
    let fetches = step
        .effects
        .iter()
        .filter(|effect| matches!(effect, Effect::Fetch { .. }))
        .count();
    prop_assert!(
        fetches <= 1,
        "at most one request per step: {:?}",
        step.effects
    );
    Ok(())
}

/// INV-complete: a verdict rests on a complete verification snapshot of the
/// pinned head that agrees with the candidate proposed by the previous read.
fn check_verdict(
    step: &Step<'_>,
    model: &DriverModel,
    coverage: &mut Coverage,
) -> Result<(), TestCaseError> {
    let outcome = finished(step.effects);
    if matches!(outcome, Some(Outcome::Stopped(Stop::Superseded { .. }))) {
        coverage.superseded += 1;
    }
    let Some(Outcome::Completed { verdict, snapshot }) = outcome else {
        return Ok(());
    };
    prop_assert_eq!(
        Some(&**snapshot),
        step.delivered,
        "INV-complete: verdict rests on the delivered snapshot"
    );
    prop_assert_eq!(
        model.awaited.map(|(_, purpose)| purpose),
        Some(Purpose::Verification),
        "INV-complete: not a verification"
    );
    prop_assert_eq!(
        snapshot.completeness,
        Completeness::Complete,
        "INV-complete: partial evidence"
    );
    prop_assert_eq!(
        Some(&snapshot.head_sha),
        model.pinned.as_ref(),
        "INV-complete: wrong head"
    );
    let expected = match verdict {
        Verdict::Satisfied => Evaluation::Satisfied,
        Verdict::Failed => Evaluation::Failed,
    };
    prop_assert_eq!(
        evaluate(&snapshot.checks),
        expected,
        "INV-complete: evidence disagrees"
    );
    prop_assert_eq!(
        model.previous.clone(),
        Some((snapshot.head_sha.clone(), snapshot.base.clone(), expected)),
        "INV-complete: this head and base did not propose the candidate first"
    );
    match verdict {
        Verdict::Satisfied => coverage.satisfied += 1,
        Verdict::Failed => coverage.failed += 1,
    }
    if model.head_moves > 0 {
        coverage.followed += 1;
    }
    Ok(())
}

/// INV-revision: a moved head ends a pinned observation and is reported by
/// a following one, and a verification that finds another base publishes
/// nothing.
fn check_revision(
    step: &Step<'_>,
    model: &DriverModel,
    coverage: &mut Coverage,
) -> Result<(), TestCaseError> {
    let Some(delivered) = step.delivered else {
        return Ok(());
    };
    let is_moved = model
        .pinned
        .as_ref()
        .is_some_and(|pinned| *pinned != delivered.head_sha);
    let reports_move = step
        .effects
        .iter()
        .any(|effect| matches!(effect, Effect::Report(Progress::HeadChanged { .. })));
    prop_assert_eq!(
        reports_move,
        is_moved && model.follows_head,
        "INV-revision: a move is reported exactly when it is followed"
    );
    if is_moved && !model.follows_head {
        prop_assert!(
            matches!(
                finished(step.effects),
                Some(Outcome::Stopped(Stop::Superseded { .. }))
            ),
            "INV-revision: a pinned observation ends when the head moves"
        );
    }
    let is_verification = model.awaited.map(|(_, purpose)| purpose) == Some(Purpose::Verification);
    let has_other_base = model
        .previous
        .as_ref()
        .is_some_and(|(head, base, _)| *head == delivered.head_sha && *base != delivered.base);
    if is_verification && has_other_base {
        prop_assert!(
            !matches!(finished(step.effects), Some(Outcome::Completed { .. })),
            "INV-revision: a verdict straddled a base change"
        );
        coverage.rebased += 1;
    }
    Ok(())
}

proptest! {
    #![proptest_config(Config::with_cases(512))]

    /// INV-complete, INV-generation, and INV-terminal over generated
    /// sequences of driver actions.
    #[test]
    fn verdicts_rest_only_on_verified_complete_evidence(
        follows_head in any::<bool>(),
        actions in proptest::collection::vec(action(), 1..40)
    ) {
        check_sequence(follows_head, actions)?;
    }
}

impl Coverage {
    /// Add what another sequence covered.
    const fn add(&mut self, other: Self) {
        self.satisfied += other.satisfied;
        self.failed += other.failed;
        self.stale_discarded += other.stale_discarded;
        self.superseded += other.superseded;
        self.followed += other.followed;
        self.rebased += other.rebased;
    }

    /// The smallest count among the classes every policy can reach.
    fn rarest(self) -> u32 {
        [self.satisfied, self.failed, self.stale_discarded]
            .into_iter()
            .min()
            .unwrap_or(0)
    }
}

/// Run 2,000 deterministic sequences under one policy and total the cover.
fn cover(follows_head: bool) -> Coverage {
    let mut runner = TestRunner::deterministic();
    let strategy = proptest::collection::vec(action(), 1..40);
    let mut total = Coverage::default();
    for _ in 0..2000 {
        let actions = strategy
            .new_tree(&mut runner)
            .expect("strategy generates a sequence")
            .current();
        total.add(check_sequence(follows_head, actions).expect("invariants hold"));
    }
    total
}

/// The property's assertions are conditional on reaching a verdict, a stale
/// response, a moved head, or a changed base. This shows the generator
/// reaches each under the policy where it matters.
#[test]
fn generated_sequences_reach_every_material_class() {
    let pinned = cover(false);
    let following = cover(true);
    assert!(
        pinned.rarest() > 20 && pinned.superseded > 20 && pinned.rebased > 20,
        "pinned sequences must reach each class often enough: {pinned:?} {following:?}"
    );
    assert_eq!(pinned.followed, 0, "a pinned observation never follows");
    assert!(
        following.rarest() > 20 && following.followed > 20 && following.rebased > 20,
        "following sequences must reach each class often enough: {following:?}"
    );
    assert_eq!(
        following.superseded, 0,
        "a following observation is never superseded"
    );
}
