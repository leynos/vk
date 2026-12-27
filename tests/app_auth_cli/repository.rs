//! Process tests for explicit repository validation in App commands.

use super::support::{Harness, init_git_checkout};

/// Assert an invalid `--repo` is rejected before any GitHub request.
fn assert_rejected_before_request(arguments: &[&str]) {
    let harness = Harness::new();
    init_git_checkout(&harness.sandbox);

    let run = harness.run(arguments);

    assert_eq!(
        run.code, 2,
        "the invalid repository is a usage error: {run:?}"
    );
    assert!(
        run.stderr.contains("invalid repository in --repo"),
        "the error names the malformed option: {}",
        run.stderr
    );
    assert!(
        harness.github.requests().is_empty(),
        "no App request is sent: {:?}",
        harness.github.requests()
    );
}

#[test]
fn issue_with_invalid_explicit_repo_does_not_fall_back() {
    assert_rejected_before_request(&["--repo", "leynos/example?x", "issue", "42"]);
}

#[test]
fn branch_pr_with_invalid_explicit_repo_does_not_fall_back() {
    assert_rejected_before_request(&["--repo", "leynos/example?x", "pr"]);
}
