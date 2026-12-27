//! Steps and scenarios for the request allowance watches share.
//!
//! The scenarios in `tests/features/watch_quota.feature` run the binary more
//! than once in one sandbox, so the invocations share a ledger as separate
//! processes on one host do.

use std::cell::RefCell;
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::Duration;

use cap_std::ambient_authority;
use cap_std::fs::Dir;
use rstest_bdd_macros::{given, scenario, then, when};

use super::state::World;
use super::watch_support::{WatchRun, field};
use super::{PR_URL, world};

#[given("GitHub has {points:u32} points of its GraphQL allowance left")]
fn github_has_points_left(world: &RefCell<World>, points: u32) -> std::io::Result<()> {
    // The default reserve is 1000 points, so 1001 pays for one read.
    world.borrow_mut().github()?.grant_graphql(points);
    Ok(())
}

#[given("GitHub refuses the next checks read for {seconds:u32} seconds")]
fn github_refuses_next_read(world: &RefCell<World>, seconds: u32) -> std::io::Result<()> {
    world.borrow_mut().github()?.limit_next_graphql(seconds);
    Ok(())
}

#[given("GitHub leaves every checks read unanswered")]
fn github_leaves_reads_unanswered(world: &RefCell<World>) -> std::io::Result<()> {
    world.borrow_mut().github()?.hold_graphql();
    Ok(())
}

/// Start a watch with a distant deadline, wait until the stub says its read
/// has arrived, and interrupt it. Nothing here waits on a deadline: the
/// bound only ends a run in which the read is never sent.
#[when("I interrupt vk watch once GitHub is holding its read")]
fn interrupt_watch_once_read_is_held(world: &RefCell<World>) -> std::io::Result<()> {
    let mut scenario = world.borrow_mut();
    let mut watch = Reaped(Some(
        scenario
            .sandbox
            .command(&["watch", PR_URL, "--json", "--timeout", "10m"])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?,
    ));
    let is_held = (0..12_000).any(|_| {
        let is_held = scenario.started_github().graphql_in_flight() > 0;
        if !is_held {
            thread::sleep(Duration::from_millis(5));
        }
        is_held
    });
    assert!(is_held, "vk never sent its read");
    let pid = watch.0.as_ref().map(Child::id).expect("the watch is held");
    let interrupted = Command::new("kill")
        .args(["-INT", &pid.to_string()])
        .status()?;
    assert!(interrupted.success(), "the interrupt is delivered");
    let output = watch
        .0
        .take()
        .expect("the watch is still held")
        .wait_with_output()?;
    scenario.run = Some(WatchRun::from_output(output));
    Ok(())
}

/// Kills and reaps a watch that a failed step leaves running, which dropping
/// a `Child` alone does not do.
struct Reaped(Option<Child>);

impl Drop for Reaped {
    fn drop(&mut self) {
        if let Some(child) = self.0.as_mut() {
            // Nothing can be done here about a process that is already gone.
            drop(child.kill());
            drop(child.wait());
        }
    }
}

#[given("the quota ledger is damaged")]
fn quota_ledger_is_damaged(world: &RefCell<World>) -> std::io::Result<()> {
    let scenario = world.borrow();
    let directory = scenario.sandbox.home().join(".local/state/vk");
    Dir::create_ambient_dir_all(&directory, ambient_authority())?;
    Dir::open_ambient_dir(&directory, ambient_authority())?
        .write("watch-ledger.json", "not a ledger")
}

#[then("the watch timed out blocked on {reason:string}")]
fn timed_out_blocked_on(world: &RefCell<World>, reason: &str) {
    let scenario = world.borrow();
    let run = scenario.last_run();
    assert_eq!(run.stdout, "", "a timeout is not a result: {run:?}");
    let document = run.stderr_document();
    assert_eq!(
        (
            field(&document, "code").as_str(),
            document
                .pointer("/last_observation/blocking")
                .and_then(serde_json::Value::as_str),
        ),
        (Some("timeout"), Some(reason)),
        "the timeout names what held the watch back: {document}"
    );
}

#[then("GitHub received {count:usize} checks read")]
fn github_received_checks_reads(world: &RefCell<World>, count: usize) {
    let scenario = world.borrow();
    let github = scenario.started_github();
    assert_eq!(
        github.graphql_requests(),
        count,
        "unexpected number of checks reads: {:?}",
        github.requests()
    );
}

#[then("GitHub is left holding {count:usize} checks read")]
fn github_is_left_holding_reads(world: &RefCell<World>, count: usize) {
    let scenario = world.borrow();
    assert_eq!(
        scenario.started_github().graphql_in_flight(),
        count,
        "the read the watch abandoned was its only one"
    );
}

#[then("GitHub received no requests")]
fn github_received_nothing(world: &RefCell<World>) {
    let scenario = world.borrow();
    let requests = scenario.started_github().requests();
    assert!(
        requests.is_empty(),
        "nothing may be sent without a ledger: {requests:?}"
    );
}

#[scenario(
    path = "tests/features/watch_quota.feature",
    name = "Reads stop when the allowance is down to its reserve"
)]
fn reads_stop_at_the_reserve(
    world: Result<RefCell<World>, std::io::Error>,
) -> Result<(), std::io::Error> {
    Ok(())
}

#[scenario(
    path = "tests/features/watch_quota.feature",
    name = "A second watch does not spend what the first found exhausted"
)]
fn a_second_watch_shares_the_reserve(
    world: Result<RefCell<World>, std::io::Error>,
) -> Result<(), std::io::Error> {
    Ok(())
}

#[scenario(
    path = "tests/features/watch_quota.feature",
    name = "A second watch honours a pause the first was told about"
)]
fn a_second_watch_honours_a_pause(
    world: Result<RefCell<World>, std::io::Error>,
) -> Result<(), std::io::Error> {
    Ok(())
}

#[scenario(
    path = "tests/features/watch_quota.feature",
    name = "A damaged ledger stops every request"
)]
fn a_damaged_ledger_stops_every_request(
    world: Result<RefCell<World>, std::io::Error>,
) -> Result<(), std::io::Error> {
    Ok(())
}

// The interrupt is a signal, which only a Unix host can send.
#[cfg(unix)]
#[scenario(
    path = "tests/features/watch_quota.feature",
    name = "An interrupt ends a watch whose read GitHub never answers"
)]
fn an_interrupt_ends_a_watch_with_an_unanswered_read(
    world: Result<RefCell<World>, std::io::Error>,
) -> Result<(), std::io::Error> {
    Ok(())
}
