//! Process tests for refusing App replies before loading credentials.

use rstest::rstest;

use super::support::{Harness, assert_no_app_secrets};
use super::watch_support::PR_URL;

/// Assert that `run` refused the App reply before any request was made.
fn assert_refused_without_request(harness: &Harness, run: &super::watch_support::WatchRun) {
    assert_ne!(run.code, 0, "the reply is refused: {run:?}");
    assert!(
        run.stderr.contains("GitHub App") && run.stderr.contains("--message"),
        "the error explains the App reply restriction: {}",
        run.stderr
    );
    assert_no_app_secrets(harness, &run.stderr);
    assert!(
        harness.github.requests().is_empty(),
        "the refusal happens before any credential or request: {:?}",
        harness.github.requests()
    );
}

#[rstest]
#[case::empty("--message", "")]
#[case::whitespace("-m", "   ")]
#[case::text("--message", "Thanks!")]
fn resolve_refuses_cli_message_of_any_value_before_any_request(
    #[case] flag: &str,
    #[case] message: &str,
) {
    let harness = Harness::new();
    let reference = format!("{PR_URL}#discussion_r123");

    let run = harness.run(&["resolve", &reference, flag, message]);

    assert_refused_without_request(&harness, &run);
}

#[rstest]
#[case::empty("")]
#[case::text("configured reply")]
#[case::whitespace("   ")]
fn resolve_refuses_configured_message_before_any_request(#[case] message: &str) {
    let mut harness = Harness::new();
    harness.sandbox.set_env("VK_CMDS_RESOLVE_MESSAGE", message);
    let reference = format!("{PR_URL}#discussion_r123");

    let run = harness.run(&["resolve", &reference]);

    assert_refused_without_request(&harness, &run);
}
