//! Steps and scenarios for watching an Actions workflow run.
//!
//! The scenarios in `tests/features/watch_runs.feature` share the steps of
//! the pull request scenarios for running `vk` and reading its streams.

use std::cell::RefCell;

use rstest_bdd_macros::{given, scenario, then};

use super::state::World;
use super::stub_github::{RunState, StubGitHub};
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

/// Queue a run still going on `running_attempt` and then passing on
/// `finished_attempt`; the two differ when the run is re-run while watched.
fn enqueue_running_then_passing(github: &StubGitHub, running_attempt: u64, finished_attempt: u64) {
    github.enqueue_run(
        &run_state(running_attempt, "in_progress", None),
        &[("build", "in_progress", None)],
    );
    github.enqueue_run(
        &run_state(finished_attempt, "completed", Some("success")),
        &[("build", "completed", Some("success"))],
    );
}

#[given("GitHub reports a workflow run on attempt {attempt:u64} that is running and then passes")]
fn github_reports_run_that_passes(world: &RefCell<World>, attempt: u64) -> std::io::Result<()> {
    enqueue_running_then_passing(world.borrow_mut().github()?, attempt, attempt);
    Ok(())
}

#[given("GitHub reports a workflow run on attempt {attempt:u64} that fails")]
fn github_reports_run_that_fails(world: &RefCell<World>, attempt: u64) -> std::io::Result<()> {
    let mut scenario = world.borrow_mut();
    scenario.github()?.enqueue_run(
        &run_state(attempt, "completed", Some("failure")),
        &[("build", "completed", Some("failure"))],
    );
    Ok(())
}

#[given("GitHub reports a workflow run that is re-run while it is watched")]
fn github_reports_rerun(world: &RefCell<World>) -> std::io::Result<()> {
    enqueue_running_then_passing(world.borrow_mut().github()?, 1, 2);
    Ok(())
}

#[then("the result is for attempt {attempt:u64} of workflow run {run_id:string}")]
fn result_is_for_attempt(world: &RefCell<World>, attempt: u64, run_id: &str) {
    let scenario = world.borrow();
    let document = scenario.last_run().stdout_document();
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
fn a_passing_run_is_reported_with_its_attempt(
    world: Result<RefCell<World>, std::io::Error>,
) -> Result<(), std::io::Error> {
    Ok(())
}

#[scenario(
    path = "tests/features/watch_runs.feature",
    name = "A workflow run that fails exits with one"
)]
fn a_failing_run_exits_with_one(
    world: Result<RefCell<World>, std::io::Error>,
) -> Result<(), std::io::Error> {
    Ok(())
}

#[scenario(
    path = "tests/features/watch_runs.feature",
    name = "A re-run ends the watch instead of being followed"
)]
fn a_rerun_ends_the_watch(
    world: Result<RefCell<World>, std::io::Error>,
) -> Result<(), std::io::Error> {
    Ok(())
}

#[scenario(
    path = "tests/features/watch_runs.feature",
    name = "An attempt that is no longer current is not answered by a later one"
)]
fn a_stale_attempt_is_not_answered_by_a_later_one(
    world: Result<RefCell<World>, std::io::Error>,
) -> Result<(), std::io::Error> {
    Ok(())
}

#[scenario(
    path = "tests/features/watch_runs.feature",
    name = "Pull request options are refused for a workflow run"
)]
fn pull_request_options_are_refused_for_a_run(
    world: Result<RefCell<World>, std::io::Error>,
) -> Result<(), std::io::Error> {
    Ok(())
}
