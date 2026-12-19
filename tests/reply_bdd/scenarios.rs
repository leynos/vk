//! Bind the executable scenarios by name so reordering cannot change coverage.

use std::cell::RefCell;

use rstest_bdd_macros::scenario;

use super::{World, world};

#[scenario(
    path = "tests/features/reply.feature",
    name = "Answer a top-level bot comment"
)]
fn bot_comment(world: RefCell<World>) {
    drop(world);
}

#[scenario(
    path = "tests/features/reply.feature",
    name = "Answer a person without asking for a response"
)]
fn person_comment(world: RefCell<World>) {
    drop(world);
}

#[scenario(
    path = "tests/features/reply.feature",
    name = "Reply to a later review comment"
)]
fn nested_review(world: RefCell<World>) {
    drop(world);
}

#[scenario(
    path = "tests/features/reply.feature",
    name = "Protect the lifecycle identity"
)]
fn owner_identity(world: RefCell<World>) {
    drop(world);
}

#[scenario(path = "tests/features/reply.feature", name = "Respect a rate limit")]
fn rate_limit(world: RefCell<World>) {
    drop(world);
}

#[scenario(
    path = "tests/features/reply.feature",
    name = "Recover a stored write after a disconnect"
)]
fn recovered_write(world: RefCell<World>) {
    drop(world);
}

#[scenario(
    path = "tests/features/reply.feature",
    name = "Remain uncertain after an empty reconciliation"
)]
fn unknown_write(world: RefCell<World>) {
    drop(world);
}

#[scenario(
    path = "tests/features/reply.feature",
    name = "Prefer the original over an echo"
)]
fn echo_and_original(world: RefCell<World>) {
    drop(world);
}

#[scenario(
    path = "tests/features/reply.feature",
    name = "Reject a match in the wrong thread"
)]
fn misplaced_reply(world: RefCell<World>) {
    drop(world);
}

#[scenario(
    path = "tests/features/reply.feature",
    name = "Fail verification when the stored body differs"
)]
fn altered_read_back(world: RefCell<World>) {
    drop(world);
}

#[scenario(
    path = "tests/features/reply.feature",
    name = "Never follow a redirect to another origin"
)]
fn cross_origin(world: RefCell<World>) {
    drop(world);
}

#[cfg(unix)]
#[scenario(
    path = "tests/features/reply.feature",
    name = "Look up the trusted account in an isolated child"
)]
fn trusted_lookup(world: RefCell<World>) {
    drop(world);
}

#[cfg(unix)]
#[scenario(
    path = "tests/features/reply.feature",
    name = "Refuse a failed trusted account lookup"
)]
fn failed_lookup(world: RefCell<World>) {
    drop(world);
}

#[scenario(
    path = "tests/features/reply.feature",
    name = "Preview with a caller-supplied tracking ID"
)]
fn preview(world: RefCell<World>) {
    drop(world);
}

#[scenario(
    path = "tests/features/reply.feature",
    name = "Merge selected preferences without trusting selected credentials"
)]
fn selected_preferences(world: RefCell<World>) {
    drop(world);
}

#[scenario(
    path = "tests/features/reply.feature",
    name = "Reject the wrong pull request number"
)]
fn wrong_number(world: RefCell<World>) {
    drop(world);
}

#[scenario(
    path = "tests/features/reply.feature",
    name = "Report a vanished target even after a successful read"
)]
fn post_missing(world: RefCell<World>) {
    drop(world);
}

#[scenario(
    path = "tests/features/reply.feature",
    name = "Read preferences and trusted settings from the default file"
)]
fn default_preferences(world: RefCell<World>) {
    drop(world);
}

#[scenario(
    path = "tests/features/reply.feature",
    name = "Stop before posting when the discussion cannot be listed"
)]
fn incomplete_listing(world: RefCell<World>) {
    drop(world);
}

#[scenario(
    path = "tests/features/reply.feature",
    name = "Reject a verified body returned under another root"
)]
fn misplaced_read_back(world: RefCell<World>) {
    drop(world);
}

#[scenario(
    path = "tests/features/reply.feature",
    name = "Preserve uncertainty at the deadline after dispatch"
)]
fn stalled_post(world: RefCell<World>) {
    drop(world);
}

#[scenario(
    path = "tests/features/reply.feature",
    name = "Require a timestamp on the verified reply"
)]
fn missing_timestamp(world: RefCell<World>) {
    drop(world);
}
