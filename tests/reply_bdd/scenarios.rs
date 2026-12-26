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

#[scenario(
    path = "tests/features/reply.feature",
    name = "Preview a pool account without writing"
)]
fn pool_preview(world: RefCell<World>) {
    drop(world);
}

#[scenario(
    path = "tests/features/reply.feature",
    name = "Preview the first pool account without writing"
)]
fn pool_preview_first(world: RefCell<World>) {
    drop(world);
}

#[scenario(
    path = "tests/features/reply.feature",
    name = "Post as the first pool account"
)]
fn pool_post_first(world: RefCell<World>) {
    drop(world);
}

#[scenario(
    path = "tests/features/reply.feature",
    name = "Post as the second pool account"
)]
fn pool_post_second(world: RefCell<World>) {
    drop(world);
}

#[scenario(
    path = "tests/features/reply.feature",
    name = "Select the sole entry in a single-entry token pool"
)]
fn single_entry_pool(world: RefCell<World>) {
    drop(world);
}

#[scenario(
    path = "tests/features/reply.feature",
    name = "Require explicit selection for a multi-entry pool"
)]
fn selection_required(world: RefCell<World>) {
    drop(world);
}

#[scenario(
    path = "tests/features/reply.feature",
    name = "Ignore a project-selected pool credential"
)]
fn project_selected_credential(world: RefCell<World>) {
    drop(world);
}

#[scenario(
    path = "tests/features/reply.feature",
    name = "Ignore an environment-selected project file for pool selection"
)]
fn environment_selected_config(world: RefCell<World>) {
    drop(world);
}

#[scenario(
    path = "tests/features/reply.feature",
    name = "Host pool selection ignores project configuration"
)]
fn pool_ignores_project_configuration(world: RefCell<World>) {
    drop(world);
}

#[scenario(
    path = "tests/features/reply.feature",
    name = "Host pool selection ignores an environment-selected project file"
)]
fn pool_ignores_environment_selected_configuration(world: RefCell<World>) {
    drop(world);
}

#[scenario(
    path = "tests/features/reply.feature",
    name = "Refuse the lifecycle account without trying another pool entry"
)]
fn pool_lifecycle_account(world: RefCell<World>) {
    drop(world);
}

#[scenario(
    path = "tests/features/reply.feature",
    name = "Never switch credential after a refused preflight"
)]
fn pool_refused_preflight(world: RefCell<World>) {
    drop(world);
}

#[scenario(
    path = "tests/features/reply.feature",
    name = "Never retry a rate-limited write with another pool entry"
)]
fn pool_rate_limit(world: RefCell<World>) {
    drop(world);
}

#[scenario(
    path = "tests/features/reply.feature",
    name = "Never retry a refused write with another pool entry"
)]
fn pool_refused_write(world: RefCell<World>) {
    drop(world);
}

#[scenario(
    path = "tests/features/reply.feature",
    name = "Recover a pool write after a disconnect"
)]
fn pool_recovered_write(world: RefCell<World>) {
    drop(world);
}

#[scenario(
    path = "tests/features/reply.feature",
    name = "Reject a copied body from another account during reconciliation"
)]
fn pool_copied_body(world: RefCell<World>) {
    drop(world);
}

#[scenario(
    path = "tests/features/reply.feature",
    name = "Keep an ambiguous pool write unknown without switching"
)]
fn pool_unknown_write(world: RefCell<World>) {
    drop(world);
}

#[scenario(
    path = "tests/features/reply.feature",
    name = "Reuse an earlier reply from another identity in a pool"
)]
fn pool_cross_invocation_duplicate(world: RefCell<World>) {
    drop(world);
}

#[scenario(
    path = "tests/features/reply.feature",
    name = "Refuse a different comment returned by GitHub"
)]
fn different_comment(world: RefCell<World>) {
    drop(world);
}
