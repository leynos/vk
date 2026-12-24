//! Process tests for keeping App credentials on the validated host origin.

use serde_json::json;

use super::stub_github::StubGitHub;
use super::support::{
    Harness, assert_graphql_used_installation_token, assert_no_app_secrets, assert_scope,
    issue_body,
};

/// Issue URL used by the endpoint-isolation tests.
const ISSUE_URL: &str = "https://github.com/leynos/example/issues/42";
/// Competing personal token supplied through both environment variables.
const COMPETING_TOKEN: &str = "ghp_competingPersonalToken";

/// Build a harness whose environment points at a second listener and supplies
/// competing personal credentials.
fn isolated_harness() -> (Harness, StubGitHub) {
    let mut harness = Harness::new();
    let decoy = StubGitHub::start();
    let decoy_origin = decoy.origin();
    harness
        .sandbox
        .set_env("GITHUB_GRAPHQL_URL", &format!("{decoy_origin}/graphql"));
    harness.sandbox.set_env("GITHUB_API_URL", &decoy_origin);
    harness.sandbox.set_env("GITHUB_TOKEN", COMPETING_TOKEN);
    harness.sandbox.set_env("VK_GITHUB_TOKEN", COMPETING_TOKEN);
    (harness, decoy)
}

#[test]
fn app_mode_ignores_endpoint_overrides_and_competing_personal_tokens() {
    let (harness, decoy) = isolated_harness();
    harness
        .github
        .enqueue_graphql(&issue_body("Isolated issue", "Issue body"));

    let run = harness.run(&["issue", ISSUE_URL]);

    assert_eq!(run.code, 0, "the App issue path succeeds: {run:?}");
    assert!(
        run.stdout.contains("Isolated issue"),
        "the issue is printed: {}",
        run.stdout
    );
    assert_scope(&harness, &json!({ "metadata": "read", "issues": "read" }));
    assert_graphql_used_installation_token(&harness);
    assert_no_app_secrets(&harness, &run.stdout);
    assert_no_app_secrets(&harness, &run.stderr);
    assert!(
        decoy.requests().is_empty(),
        "the environment-selected endpoint receives no request: {:?}",
        decoy.requests()
    );
}

#[test]
fn app_failure_does_not_redirect_to_endpoint_overrides_or_personal_tokens() {
    let (harness, decoy) = isolated_harness();
    harness.github.fail_installation_lookup(404);

    let run = harness.run(&["issue", ISSUE_URL]);

    assert_ne!(run.code, 0, "the App failure is reported: {run:?}");
    assert!(
        run.stderr.contains("not installed") && run.stderr.contains("leynos/example"),
        "the error names the missing installation: {}",
        run.stderr
    );
    assert!(
        !run.stderr.contains(COMPETING_TOKEN),
        "the error must not expose the personal token: {}",
        run.stderr
    );
    assert_no_app_secrets(&harness, &run.stderr);
    let requests = harness.github.requests();
    assert_eq!(
        requests.len(),
        1,
        "only the installation lookup is attempted: {requests:?}"
    );
    assert!(
        requests
            .iter()
            .all(|request| !request.authorization.contains(COMPETING_TOKEN)),
        "no personal token is used as a fallback: {requests:?}"
    );
    assert_eq!(harness.github.graphql_requests(), 0, "nothing is read");
    assert!(
        decoy.requests().is_empty(),
        "the environment-selected endpoint receives no request: {:?}",
        decoy.requests()
    );
}
