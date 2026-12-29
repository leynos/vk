//! Behavioural coverage for request construction failures.

use super::{World, world};
use rstest_bdd_macros::{given, scenario, then};
use std::cell::RefCell;

#[given("GitHub issues a token with an invalid header value")]
fn invalid_token(world: &RefCell<World>) {
    world.borrow_mut().github().issue_invalid_header_token();
}

#[then("the local diagnostic describes request construction")]
fn local_diagnostic(world: &RefCell<World>) {
    let world = world.borrow();
    let diagnostic = world.last_run().stderr_document();
    assert_eq!(
        super::field(&diagnostic, "message"),
        "vk could not build the request",
        "the failure is local"
    );
}

#[scenario(
    path = "tests/features/watch.feature",
    name = "A malformed installation token is a local failure"
)]
fn malformed_token(world: RefCell<World>) {
    drop(world);
}
