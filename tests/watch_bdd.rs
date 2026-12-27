//! Behavioural tests for `vk watch`.
//!
//! The scenarios in `tests/features/watch.feature` and
//! `tests/features/watch_runs.feature` run the real binary in a sandbox and
//! assert on its exit code and streams.

use std::cell::RefCell;
use std::io::Error;

use rstest::fixture;
use rstest_bdd_macros::{given, scenario, then, when};

#[path = "support/watch/stub_github.rs"]
mod stub_github;
#[path = "support/watch/mod.rs"]
mod watch_support;
use watch_support::{PR_URL, field};

#[path = "watch_bdd/context.rs"]
mod context;
#[path = "watch_bdd/events.rs"]
mod events;
#[path = "watch_bdd/quota.rs"]
mod quota;
#[path = "watch_bdd/required.rs"]
mod required;
#[path = "watch_bdd/runs.rs"]
mod runs;
#[path = "watch_bdd/state.rs"]
mod state;
use state::World;

#[fixture]
fn world() -> Result<RefCell<World>, Error> {
    World::new().map(RefCell::new)
}

#[given("the environment variable {name:string} is {value:string}")]
fn environment_variable(world: &RefCell<World>, name: &str, value: &str) {
    world.borrow_mut().sandbox.set_env(name, value);
}

/// Head commit the stand-in reports unless a step names another.
const HEAD: &str = "1111111111111111111111111111111111111111";

#[given("GitHub reports a check that is pending and then succeeds")]
fn github_reports_pending_then_success(world: &RefCell<World>) -> std::io::Result<()> {
    let mut scenario = world.borrow_mut();
    let github = scenario.github()?;
    github.enqueue_checks(HEAD, &[("build", "IN_PROGRESS", None)]);
    github.enqueue_checks(HEAD, &[("build", "COMPLETED", Some("SUCCESS"))]);
    Ok(())
}

#[given("GitHub reports a failed check on the second page")]
fn github_reports_failure_on_second_page(world: &RefCell<World>) -> std::io::Result<()> {
    let mut scenario = world.borrow_mut();
    let github = scenario.github()?;
    // The routine read and its verification each fetch both pages.
    for _ in 0..2 {
        github.enqueue_page(
            HEAD,
            &[("build", "COMPLETED", Some("SUCCESS"))],
            Some("cursor-1"),
        );
        github.enqueue_checks(HEAD, &[("deploy-check", "COMPLETED", Some("FAILURE"))]);
    }
    Ok(())
}

#[given("GitHub reports a passing check at head {head:string}")]
fn github_reports_pass_at_head(world: &RefCell<World>, head: &str) -> std::io::Result<()> {
    let mut scenario = world.borrow_mut();
    scenario
        .github()?
        .enqueue_checks(head, &[("build", "COMPLETED", Some("SUCCESS"))]);
    Ok(())
}

#[given("GitHub reports a pending check and then a passing check at head {head:string}")]
fn github_reports_push_while_running(world: &RefCell<World>, head: &str) -> std::io::Result<()> {
    let mut scenario = world.borrow_mut();
    let github = scenario.github()?;
    github.enqueue_checks(HEAD, &[("build", "IN_PROGRESS", None)]);
    github.enqueue_checks(head, &[("build", "COMPLETED", Some("SUCCESS"))]);
    Ok(())
}

#[given("GitHub reports a check that never finishes")]
fn github_reports_endless_check(world: &RefCell<World>) -> std::io::Result<()> {
    let mut scenario = world.borrow_mut();
    scenario
        .github()?
        .enqueue_checks(HEAD, &[("build", "IN_PROGRESS", None)]);
    Ok(())
}

#[given("the GitHub App is not installed on the repository")]
fn app_is_not_installed(world: &RefCell<World>) -> std::io::Result<()> {
    world.borrow_mut().github()?.fail_installation_lookup(404);
    Ok(())
}

#[when("I run vk watch with {options:string}")]
fn run_watch(world: &RefCell<World>, options: &str) -> std::io::Result<()> {
    let arguments: Vec<&str> = ["watch", PR_URL]
        .into_iter()
        .chain(options.split_whitespace())
        .collect();
    world.borrow_mut().invoke(&arguments)
}

#[when("I run vk with {arguments:string}")]
fn run_vk(world: &RefCell<World>, arguments: &str) -> std::io::Result<()> {
    let argv: Vec<&str> = arguments.split_whitespace().collect();
    world.borrow_mut().invoke(&argv)
}

#[then("the exit code is {code:i32}")]
fn exit_code_is(world: &RefCell<World>, code: i32) {
    let scenario = world.borrow();
    let run = scenario.last_run();
    assert_eq!(run.code, code, "unexpected exit code: {run:?}");
}

#[then("stdout is empty")]
fn stdout_is_empty(world: &RefCell<World>) {
    let scenario = world.borrow();
    assert_eq!(scenario.last_run().stdout, "", "stdout must be empty");
}

#[then("stderr is empty")]
fn stderr_is_empty(world: &RefCell<World>) {
    let scenario = world.borrow();
    assert_eq!(scenario.last_run().stderr, "", "stderr must be empty");
}

#[then("stdout is one result document with verdict {verdict:string}")]
fn stdout_is_result(world: &RefCell<World>, verdict: &str) {
    let scenario = world.borrow();
    let document = scenario.last_run().stdout_document();
    assert_eq!(
        field(&document, "kind"),
        "vk.watch.result",
        "stdout must hold a result document: {document}"
    );
    assert_eq!(
        field(&document, "verdict"),
        verdict,
        "unexpected verdict: {document}"
    );
}

#[then("stdout is a stream of records ending with verdict {verdict:string}")]
fn stdout_is_stream_ending_with(world: &RefCell<World>, verdict: &str) {
    let scenario = world.borrow();
    let records = scenario.stdout_records();
    let results: Vec<_> = records
        .iter()
        .filter(|record| field(record, "kind") == "vk.watch.result")
        .collect();
    assert_eq!(results.len(), 1, "exactly one result record: {records:?}");
    assert!(
        records.len() > 1,
        "progress precedes the result: {records:?}"
    );
    let last = records.last().expect("the stream is not empty");
    assert_eq!(
        (field(last, "kind"), field(last, "verdict")),
        (
            &serde_json::json!("vk.watch.result"),
            &serde_json::json!(verdict)
        ),
        "the result is the last record: {last}"
    );
}

#[then("stdout is a stream of records with no result")]
fn stdout_is_stream_without_result(world: &RefCell<World>) {
    let scenario = world.borrow();
    let records = scenario.stdout_records();
    assert!(
        !records.is_empty()
            && records
                .iter()
                .all(|record| field(record, "kind") == "vk.watch.event"),
        "progress is present and nothing claims a verdict: {records:?}"
    );
}

#[then("the result is for head {head:string}")]
fn result_is_for_head(world: &RefCell<World>, head: &str) {
    let scenario = world.borrow();
    let document = scenario.last_run().stdout_document();
    assert_eq!(
        document.pointer("/target/head_sha"),
        Some(&serde_json::json!(head)),
        "the verdict must name the head it is for: {document}"
    );
}

#[then("no request to GitHub carries {secret:string}")]
fn no_request_carries(world: &RefCell<World>, secret: &str) {
    let scenario = world.borrow();
    let requests = scenario.started_github().requests();
    assert!(
        !requests.is_empty(),
        "the App credential path was attempted"
    );
    assert!(
        requests.iter().all(
            |request| !request.authorization.contains(secret) && !request.body.contains(secret)
        ),
        "a personal token must never be sent: {requests:?}"
    );
}

#[then("no checks were read")]
fn no_checks_were_read(world: &RefCell<World>) {
    let scenario = world.borrow();
    assert_eq!(
        scenario.started_github().graphql_requests(),
        0,
        "no GraphQL request may be made without an installation token"
    );
}

#[then("stderr is one diagnostic document with code {code:string}")]
fn stderr_is_diagnostic(world: &RefCell<World>, code: &str) {
    let scenario = world.borrow();
    let document = scenario.last_run().stderr_document();
    assert_eq!(
        field(&document, "kind"),
        "vk.watch.diagnostic",
        "stderr must hold a diagnostic document: {document}"
    );
    assert_eq!(
        field(&document, "code"),
        code,
        "unexpected diagnostic: {document}"
    );
}

#[then("the diagnostic accepts {value:string}")]
fn diagnostic_accepts(world: &RefCell<World>, value: &str) {
    let scenario = world.borrow();
    let document = scenario.last_run().stderr_document();
    let accepted = field(&document, "accepted")
        .as_array()
        .expect("diagnostic lists accepted values");
    assert!(
        accepted.iter().any(|item| item == value),
        "accepted values {accepted:?} must include {value}"
    );
}

#[then("stderr does not contain {text:string}")]
fn stderr_lacks(world: &RefCell<World>, text: &str) {
    let scenario = world.borrow();
    let stderr = &scenario.last_run().stderr;
    assert!(
        !stderr.contains(text),
        "stderr must not contain {text}: {stderr}"
    );
}

#[then("stderr starts with {prefix:string}")]
fn stderr_starts_with(world: &RefCell<World>, prefix: &str) {
    let scenario = world.borrow();
    let stderr = &scenario.last_run().stderr;
    assert!(
        stderr.starts_with(prefix),
        "stderr must start with {prefix:?}: {stderr}"
    );
}

#[scenario(
    path = "tests/features/watch.feature",
    name = "Invalid options are reported in machine framing"
)]
fn invalid_options_are_machine_framed(world: Result<RefCell<World>, Error>) -> Result<(), Error> {
    Ok(())
}

#[scenario(
    path = "tests/features/watch.feature",
    name = "An unsupported resource names the supported ones"
)]
fn unsupported_resource_names_supported_ones(
    world: Result<RefCell<World>, Error>,
) -> Result<(), Error> {
    Ok(())
}

#[scenario(
    path = "tests/features/watch.feature",
    name = "A personal token on the command line is refused"
)]
fn personal_token_is_refused(world: Result<RefCell<World>, Error>) -> Result<(), Error> {
    Ok(())
}

#[scenario(
    path = "tests/features/watch.feature",
    name = "Configuration cannot switch on machine framing"
)]
fn configuration_cannot_switch_framing(world: Result<RefCell<World>, Error>) -> Result<(), Error> {
    Ok(())
}

#[scenario(
    path = "tests/features/watch.feature",
    name = "Checks that pass are reported once, after verification"
)]
fn passing_checks_are_reported_once(world: Result<RefCell<World>, Error>) -> Result<(), Error> {
    Ok(())
}

#[scenario(
    path = "tests/features/watch.feature",
    name = "A failed check on a later page fails the verdict"
)]
fn late_page_failure_fails_the_verdict(world: Result<RefCell<World>, Error>) -> Result<(), Error> {
    Ok(())
}

#[scenario(
    path = "tests/features/watch.feature",
    name = "A passing check on another revision is not a pass"
)]
fn passing_check_on_another_revision_is_superseded(
    world: Result<RefCell<World>, Error>,
) -> Result<(), Error> {
    Ok(())
}

#[scenario(
    path = "tests/features/watch.feature",
    name = "A push ends a watch unless it was asked to follow"
)]
fn a_push_ends_a_pinned_watch(world: Result<RefCell<World>, Error>) -> Result<(), Error> {
    Ok(())
}

#[scenario(
    path = "tests/features/watch.feature",
    name = "A followed push is reported for the new revision"
)]
fn a_followed_push_is_reported(world: Result<RefCell<World>, Error>) -> Result<(), Error> {
    Ok(())
}

#[scenario(
    path = "tests/features/watch.feature",
    name = "A progress stream ends with the result"
)]
fn a_progress_stream_ends_with_the_result(
    world: Result<RefCell<World>, Error>,
) -> Result<(), Error> {
    Ok(())
}

#[scenario(
    path = "tests/features/watch.feature",
    name = "A progress stream that cannot conclude carries no result"
)]
fn an_inconclusive_stream_has_no_result(world: Result<RefCell<World>, Error>) -> Result<(), Error> {
    Ok(())
}

#[scenario(
    path = "tests/features/watch.feature",
    name = "A personal token is never used"
)]
fn personal_token_is_never_used(world: Result<RefCell<World>, Error>) -> Result<(), Error> {
    Ok(())
}

#[scenario(
    path = "tests/features/watch.feature",
    name = "The deadline ends a watch that cannot conclude"
)]
fn deadline_ends_an_inconclusive_watch(world: Result<RefCell<World>, Error>) -> Result<(), Error> {
    Ok(())
}
