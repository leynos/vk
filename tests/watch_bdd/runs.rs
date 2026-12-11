//! Steps and scenarios for watching an Actions workflow run.
//!
//! The scenarios in `tests/features/watch_runs.feature` share the steps of
//! the pull request scenarios for running `vk` and reading its streams.

use std::cell::RefCell;

use rstest_bdd_macros::{given, scenario, then};

use super::state::World;
use super::stub_github::{RunState, stdout_document};
use super::{HEAD, world};

/// The run on `attempt` in the given status and conclusion.
fn run_state<'a>(attempt: u64, status: &'a str, conclusion: Option<&'a str>) -> RunState<'a> {
    RunState {
        head: HEAD,
        attempt,
        status,
        conclusion,
    }
}

#[given("GitHub reports a workflow run on attempt {attempt:u64} that is running and then passes")]
fn github_reports_run_that_passes(world: &RefCell<World>, attempt: u64) {
    let mut world = world.borrow_mut();
    let github = world.github();
    github.enqueue_run(
        &run_state(attempt, "in_progress", None),
        &[("build", "in_progress", None)],
    );
    github.enqueue_run(
        &run_state(attempt, "completed", Some("success")),
        &[("build", "completed", Some("success"))],
    );
}

#[given("GitHub reports a workflow run on attempt {attempt:u64} that fails")]
fn github_reports_run_that_fails(world: &RefCell<World>, attempt: u64) {
    let mut world = world.borrow_mut();
    world.github().enqueue_run(
        &run_state(attempt, "completed", Some("failure")),
        &[("build", "completed", Some("failure"))],
    );
}

#[given("GitHub reports a workflow run that is re-run while it is watched")]
fn github_reports_rerun(world: &RefCell<World>) {
    let mut world = world.borrow_mut();
    let github = world.github();
    github.enqueue_run(
        &run_state(1, "in_progress", None),
        &[("build", "in_progress", None)],
    );
    github.enqueue_run(
        &run_state(2, "completed", Some("success")),
        &[("build", "completed", Some("success"))],
    );
}

#[then("the result is for attempt {attempt:u64} of workflow run {run_id:string}")]
fn result_is_for_attempt(world: &RefCell<World>, attempt: u64, run_id: &str) {
    let world = world.borrow();
    let document = stdout_document(world.last_run());
    assert_eq!(
        (
            document.pointer("/target/type"),
            document.pointer("/target/run_id"),
            document.pointer("/target/attempt"),
        ),
        (
            Some(&serde_json::json!("workflow_run")),
            Some(&serde_json::json!(run_id)),
            Some(&serde_json::json!(attempt)),
        ),
        "the verdict must name the run and attempt it is for: {document}"
    );
}

#[scenario(
    path = "tests/features/watch_runs.feature",
    name = "A workflow run that passes is reported with its attempt"
)]
fn a_passing_run_is_reported_with_its_attempt(world: RefCell<World>) {
    drop(world);
}

#[scenario(
    path = "tests/features/watch_runs.feature",
    name = "A workflow run that fails exits with one"
)]
fn a_failing_run_exits_with_one(world: RefCell<World>) {
    drop(world);
}

#[scenario(
    path = "tests/features/watch_runs.feature",
    name = "A re-run ends the watch instead of being followed"
)]
fn a_rerun_ends_the_watch(world: RefCell<World>) {
    drop(world);
}

#[scenario(
    path = "tests/features/watch_runs.feature",
    name = "An attempt that is no longer current is not answered by a later one"
)]
fn a_stale_attempt_is_not_answered_by_a_later_one(world: RefCell<World>) {
    drop(world);
}

#[scenario(
    path = "tests/features/watch_runs.feature",
    name = "Pull request options are refused for a workflow run"
)]
fn pull_request_options_are_refused_for_a_run(world: RefCell<World>) {
    drop(world);
}
