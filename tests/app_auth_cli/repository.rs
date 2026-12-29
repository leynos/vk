//! Process tests for explicit repository validation in App commands.

use super::support::{Harness, init_git_checkout};

/// Assert an invalid `--repo` is rejected before any GitHub request.
fn assert_rejected_before_request(arguments: &[&str]) {
    let harness = Harness::new();
    init_git_checkout(&harness.sandbox);

    let run = harness.run(arguments);

    assert_ne!(run.code, 0, "the invalid repository is rejected: {run:?}");
    assert!(
        run.stderr.contains("invalid reference"),
        "the error reports the invalid reference: {}",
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

/// Malformed fragments fail before discovery outside a Git checkout.
#[rstest::rstest]
#[case(false)]
#[case(true)]
fn malformed_fragment_precedes_git_discovery(#[case] personal: bool) {
    let harness = Harness::new();
    let arguments = if personal {
        vec![
            "--github-token",
            "ghp_personalTokenExample",
            "pr",
            "#discussion_rabc",
        ]
    } else {
        vec!["pr", "#discussion_rabc"]
    };
    let run = harness.run(&arguments);
    assert_ne!(run.code, 0, "malformed fragment must fail: {run:?}");
    assert!(
        run.stderr.contains("invalid reference"),
        "fragment validation must precede Git discovery: {run:?}"
    );
    assert!(
        harness.github.requests().is_empty(),
        "invalid fragment must cause no requests"
    );
}
