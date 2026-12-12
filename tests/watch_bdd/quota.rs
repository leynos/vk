//! Steps and scenarios for the request allowance watches share.
//!
//! The scenarios in `tests/features/watch_quota.feature` run the binary more
//! than once in one sandbox, so the invocations share a ledger as separate
//! processes on one host do.

use std::cell::RefCell;

use cap_std::ambient_authority;
use cap_std::fs::Dir;
use rstest_bdd_macros::{given, scenario, then};

use super::state::World;
use super::watch_support::field;
use super::world;

#[given("GitHub has {points:u32} points of its GraphQL allowance left")]
fn github_has_points_left(world: &RefCell<World>, points: u32) {
    // The default reserve is 1000 points, so 1001 pays for one read.
    world.borrow_mut().github().grant_graphql(points);
}

#[given("GitHub refuses the next checks read for {seconds:u32} seconds")]
fn github_refuses_next_read(world: &RefCell<World>, seconds: u32) {
    world.borrow_mut().github().limit_next_graphql(seconds);
}

#[given("GitHub leaves every checks read unanswered")]
fn github_leaves_reads_unanswered(world: &RefCell<World>) {
    world.borrow_mut().github().hold_graphql();
}

#[given("the quota ledger is damaged")]
fn quota_ledger_is_damaged(world: &RefCell<World>) {
    let world = world.borrow();
    let directory = world.sandbox.home().join(".local/state/vk");
    Dir::create_ambient_dir_all(&directory, ambient_authority()).expect("create state directory");
    Dir::open_ambient_dir(&directory, ambient_authority())
        .expect("open state directory")
        .write("watch-ledger.json", "not a ledger")
        .expect("write a damaged ledger");
}

#[then("the watch timed out blocked on {reason:string}")]
fn timed_out_blocked_on(world: &RefCell<World>, reason: &str) {
    let world = world.borrow();
    let run = world.last_run();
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
    let world = world.borrow();
    let github = world.started_github();
    assert_eq!(
        github.graphql_requests(),
        count,
        "unexpected number of checks reads: {:?}",
        github.requests()
    );
}

#[then("GitHub is left holding {count:usize} checks read")]
fn github_is_left_holding_reads(world: &RefCell<World>, count: usize) {
    let world = world.borrow();
    assert_eq!(
        world.started_github().graphql_in_flight(),
        count,
        "the watch gave up on its read instead of sending it again"
    );
}

#[then("GitHub received no requests")]
fn github_received_nothing(world: &RefCell<World>) {
    let world = world.borrow();
    let requests = world.started_github().requests();
    assert!(
        requests.is_empty(),
        "nothing may be sent without a ledger: {requests:?}"
    );
}

#[scenario(
    path = "tests/features/watch_quota.feature",
    name = "Reads stop when the allowance is down to its reserve"
)]
fn reads_stop_at_the_reserve(world: RefCell<World>) {
    drop(world);
}

#[scenario(
    path = "tests/features/watch_quota.feature",
    name = "A second watch does not spend what the first found exhausted"
)]
fn a_second_watch_shares_the_reserve(world: RefCell<World>) {
    drop(world);
}

#[scenario(
    path = "tests/features/watch_quota.feature",
    name = "A second watch honours a pause the first was told about"
)]
fn a_second_watch_honours_a_pause(world: RefCell<World>) {
    drop(world);
}

#[scenario(
    path = "tests/features/watch_quota.feature",
    name = "A damaged ledger stops every request"
)]
fn a_damaged_ledger_stops_every_request(world: RefCell<World>) {
    drop(world);
}

#[scenario(
    path = "tests/features/watch_quota.feature",
    name = "A read GitHub never answers does not outlast the deadline"
)]
fn an_unanswered_read_does_not_outlast_the_deadline(world: RefCell<World>) {
    drop(world);
}
