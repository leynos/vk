//! Property: a verdict rests only on verified, complete evidence.

use proptest::prelude::*;
use proptest::strategy::ValueTree;
use proptest::test_runner::{Config, TestCaseError, TestRunner};

use super::{HEAD, OTHER_HEAD, fetched, finished, snapshot};
use crate::watch::reducer::{
    Effect, FetchFailure, Input, Outcome, Purpose, Stop, Ticket, Verdict, WatchState,
};
use crate::watch::snapshot::{CheckState, Completeness, IncompleteReason, PrState, Snapshot};
use crate::watch::verdict::{Evaluation, evaluate};

/// How a generated response is addressed.
#[derive(Debug, Clone, Copy)]
enum Addressee {
    /// The request the driver is waiting for.
    Awaited,
    /// A ticket that is not outstanding.
    Stale,
}

/// One generated driver action.
#[derive(Debug, Clone)]
enum Action {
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
/// A verdict needs two consecutive reads that mean the same thing, which
/// independent states rarely produce. Most collections are therefore built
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
        proptest::collection::vec(satisfying(), 0..3).prop_map(move |mut states| {
            states.push(decisive.clone());
            states
        })
    };
    prop_oneof![
        5 => proptest::collection::vec(satisfying(), 1..4),
        4 => satisfying_plus(CheckState::Failure),
        2 => satisfying_plus(CheckState::Pending),
        1 => satisfying_plus(CheckState::Unknown),
        1 => Just(Vec::new()),
        3 => proptest::collection::vec(check_state(), 0..4),
    ]
}

/// Generate a snapshot: usually of `HEAD`, usually complete and open.
fn any_snapshot() -> impl Strategy<Value = Snapshot> {
    (
        prop_oneof![9 => Just(HEAD), 1 => Just(OTHER_HEAD)],
        check_states(),
        prop_oneof![
            12 => Just(Completeness::Complete),
            1 => Just(Completeness::Incomplete(IncompleteReason::InconsistentRead)),
            1 => Just(Completeness::Incomplete(IncompleteReason::CollectionLimit)),
        ],
        prop_oneof![12 => Just(PrState::Open), 1 => Just(PrState::Merged)],
    )
        .prop_map(|(head, states, completeness, pr_state)| Snapshot {
            pr_state,
            completeness,
            ..snapshot(head, &states)
        })
}

/// Generate one action; responses dominate so sequences make progress.
fn action() -> impl Strategy<Value = Action> {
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

/// Which material classes one sequence exercised.
#[derive(Debug, Default, Clone, Copy)]
struct Coverage {
    satisfied: u32,
    failed: u32,
    stale_discarded: u32,
    superseded: u32,
}

/// What the driver knows from effects alone.
#[derive(Debug, Default)]
struct DriverModel {
    /// Outstanding request, from the most recent `Fetch` effect.
    awaited: Option<(Ticket, Purpose)>,
    /// Head of the first snapshot delivered to an awaited request.
    pinned: Option<String>,
    /// Evaluation of the previous snapshot delivered to an awaited request,
    /// when it was complete.
    previous: Option<Evaluation>,
    /// Whether a `Finish` effect has been seen.
    is_finished: bool,
}

/// A ticket that can never be outstanding.
const NEVER_ISSUED: Ticket = Ticket(u64::MAX);

/// One step of a generated sequence, as the checks see it.
struct Step<'a> {
    /// Action the driver took.
    action: &'a Action,
    /// State before the step.
    before: &'a WatchState,
    /// State after the step.
    after: &'a WatchState,
    /// Effects the step produced.
    effects: &'a [Effect],
    /// Snapshot delivered to the awaited request, if any.
    delivered: Option<&'a Snapshot>,
}

impl Step<'_> {
    /// Whether the action answered a request that was not outstanding.
    const fn is_stale(&self) -> bool {
        matches!(
            self.action,
            Action::Respond(Addressee::Stale, _) | Action::Fail(Addressee::Stale, _)
        )
    }

    /// Whether the action answered the outstanding request.
    const fn answers_awaited(&self) -> bool {
        self.delivered.is_some() || matches!(self.action, Action::Fail(Addressee::Awaited, _))
    }

    /// Whether the step issued a request.
    fn issues_request(&self) -> bool {
        self.effects
            .iter()
            .any(|effect| matches!(effect, Effect::Fetch { .. }))
    }
}

/// Run `actions` and check every invariant, returning what was covered.
fn check_sequence(actions: Vec<Action>) -> Result<Coverage, TestCaseError> {
    let mut state = WatchState::new(None);
    let mut model = DriverModel::default();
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
        model.previous,
        Some(expected),
        "INV-complete: candidate was not proposed first"
    );
    match verdict {
        Verdict::Satisfied => coverage.satisfied += 1,
        Verdict::Failed => coverage.failed += 1,
    }
    Ok(())
}

impl DriverModel {
    /// Record what the driver learns from one step.
    fn advance(&mut self, step: &Step<'_>) -> Result<(), TestCaseError> {
        if step.answers_awaited() {
            self.awaited = None;
        }
        if let Some(delivered) = step.delivered {
            self.pinned
                .get_or_insert_with(|| delivered.head_sha.clone());
            self.previous = (delivered.completeness == Completeness::Complete)
                .then(|| evaluate(&delivered.checks));
        }
        if step.issues_request() {
            prop_assert!(
                self.awaited.is_none(),
                "a request was issued while one was outstanding"
            );
            self.awaited = Some(fetched(step.effects));
        }
        self.is_finished |= finished(step.effects).is_some();
        Ok(())
    }
}

/// Turn an action into an input, and report the snapshot it delivers to the
/// awaited request, if any.
fn resolve(action: &Action, model: &DriverModel) -> (Input, Option<Snapshot>) {
    let ticket_for = |addressee: Addressee| match (addressee, model.awaited) {
        (Addressee::Awaited, Some((ticket, _))) => ticket,
        _ => NEVER_ISSUED,
    };
    match action {
        Action::Start => (Input::Start, None),
        Action::Tick => (Input::TickElapsed, None),
        Action::Deadline => (Input::DeadlineExpired, None),
        Action::Cancel => (Input::Cancelled, None),
        Action::Respond(addressee, snapshot) => {
            let ticket = ticket_for(*addressee);
            let is_delivered = ticket != NEVER_ISSUED && !model.is_finished;
            (
                Input::Snapshot {
                    ticket,
                    snapshot: snapshot.clone(),
                },
                is_delivered.then(|| snapshot.clone()),
            )
        }
        Action::Fail(addressee, failure) => (
            Input::FetchFailed {
                ticket: ticket_for(*addressee),
                failure: *failure,
            },
            None,
        ),
    }
}

proptest! {
    #![proptest_config(Config::with_cases(512))]

    /// INV-complete, INV-generation, and INV-terminal over generated
    /// sequences of driver actions.
    #[test]
    fn verdicts_rest_only_on_verified_complete_evidence(
        actions in proptest::collection::vec(action(), 1..40)
    ) {
        check_sequence(actions)?;
    }
}

/// The property's assertions are conditional on reaching a verdict, a stale
/// response, or a superseded head. This shows the generator reaches each.
#[test]
fn generated_sequences_reach_every_material_class() {
    let mut runner = TestRunner::deterministic();
    let strategy = proptest::collection::vec(action(), 1..40);
    let mut total = Coverage::default();
    for _ in 0..2000 {
        let actions = strategy
            .new_tree(&mut runner)
            .expect("strategy generates a sequence")
            .current();
        let coverage = check_sequence(actions).expect("invariants hold");
        total.satisfied += coverage.satisfied;
        total.failed += coverage.failed;
        total.stale_discarded += coverage.stale_discarded;
        total.superseded += coverage.superseded;
    }
    assert!(
        total.satisfied > 20
            && total.failed > 20
            && total.stale_discarded > 20
            && total.superseded > 20,
        "generator must reach each class often enough to be meaningful: {total:?}"
    );
}
