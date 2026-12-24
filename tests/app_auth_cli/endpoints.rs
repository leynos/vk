//! Process tests for keeping App credentials on the validated host origin.

use serde_json::json;

use super::stub_github::StubGitHub;
use super::support::{
    Harness, assert_graphql_used_installation_token, assert_no_app_secrets, assert_scope,
    issue_body,
};

/// Issue URL used by the endpoint-isolation test.
const ISSUE_URL: &str = "https://github.com/leynos/example/issues/42";

#[test]
fn app_mode_ignores_endpoint_overrides_and_competing_personal_tokens() {
    let mut harness = Harness::new();
    let decoy = StubGitHub::start();
    let decoy_origin = decoy.origin();
    harness
        .sandbox
        .set_env("GITHUB_GRAPHQL_URL", &format!("{decoy_origin}/graphql"));
    harness.sandbox.set_env("GITHUB_API_URL", &decoy_origin);
    harness
        .sandbox
        .set_env("GITHUB_TOKEN", "ghp_competingPersonalToken");
    harness
        .sandbox
        .set_env("VK_GITHUB_TOKEN", "ghp_competingPersonalToken");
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
