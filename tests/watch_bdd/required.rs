//! Steps and scenarios for a watch of the checks a branch requires.

use std::cell::RefCell;

use rstest_bdd_macros::{given, scenario, then};

use super::state::World;
use super::stub_github::PolicyScript;
use super::watch_support::field;
use super::{HEAD, world};

#[given("the base branch requires the check {context:string} by a ruleset")]
fn branch_requires_by_ruleset(world: &RefCell<World>, context: &str) -> std::io::Result<()> {
    world
        .borrow_mut()
        .github()?
        .with_policy(|policy| policy.require_by_ruleset(context));
    Ok(())
}

#[given("the base branch requires the check {context:string} by branch protection")]
fn branch_requires_by_protection(world: &RefCell<World>, context: &str) -> std::io::Result<()> {
    world
        .borrow_mut()
        .github()?
        .with_policy(|policy| policy.require_by_protection(context));
    Ok(())
}

#[given("the GitHub App may not read branch protection")]
fn app_may_not_read_protection(world: &RefCell<World>) -> std::io::Result<()> {
    world
        .borrow_mut()
        .github()?
        .with_policy(PolicyScript::withhold_administration);
    Ok(())
}

#[given("GitHub refuses to show branch protection")]
fn github_refuses_protection(world: &RefCell<World>) -> std::io::Result<()> {
    world
        .borrow_mut()
        .github()?
        .with_policy(PolicyScript::refuse_protection);
    Ok(())
}

#[given("GitHub reports that {passed:string} passed and {failed:string} failed")]
fn github_reports_a_pass_and_a_failure(
    world: &RefCell<World>,
    passed: &str,
    failed: &str,
) -> std::io::Result<()> {
    world.borrow_mut().github()?.enqueue_checks(
        HEAD,
        &[
            (passed, "COMPLETED", Some("SUCCESS")),
            (failed, "COMPLETED", Some("FAILURE")),
        ],
    );
    Ok(())
}

#[then("the result selects {selection:string} checks")]
fn result_selects(world: &RefCell<World>, selection: &str) {
    let scenario = world.borrow();
    let document = scenario.last_run().stdout_document();
    assert_eq!(
        field(&document, "selection"),
        selection,
        "unexpected selection: {document}"
    );
}

#[scenario(
    path = "tests/features/watch_required.feature",
    name = "A failing check that is not required does not fail the watch"
)]
fn a_failing_optional_check_does_not_fail_the_watch(
    world: Result<RefCell<World>, std::io::Error>,
) -> Result<(), std::io::Error> {
    Ok(())
}

#[scenario(
    path = "tests/features/watch_required.feature",
    name = "Without --required every observed check counts"
)]
fn without_required_every_observed_check_counts(
    world: Result<RefCell<World>, std::io::Error>,
) -> Result<(), std::io::Error> {
    Ok(())
}

#[scenario(
    path = "tests/features/watch_required.feature",
    name = "A required check that never reports is not success"
)]
fn a_required_check_that_never_reports_is_not_success(
    world: Result<RefCell<World>, std::io::Error>,
) -> Result<(), std::io::Error> {
    Ok(())
}

#[scenario(
    path = "tests/features/watch_required.feature",
    name = "A branch that requires nothing gives no verdict"
)]
fn a_branch_that_requires_nothing_gives_no_verdict(
    world: Result<RefCell<World>, std::io::Error>,
) -> Result<(), std::io::Error> {
    Ok(())
}

#[scenario(
    path = "tests/features/watch_required.feature",
    name = "Branch protection that cannot be read gives no verdict"
)]
fn unreadable_branch_protection_gives_no_verdict(
    world: Result<RefCell<World>, std::io::Error>,
) -> Result<(), std::io::Error> {
    Ok(())
}

#[scenario(
    path = "tests/features/watch_required.feature",
    name = "A ruleset is not the whole policy"
)]
fn a_ruleset_is_not_the_whole_policy(
    world: Result<RefCell<World>, std::io::Error>,
) -> Result<(), std::io::Error> {
    Ok(())
}
