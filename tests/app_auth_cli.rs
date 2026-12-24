//! Process-level tests for App authentication in `pr`, `issue`, and `resolve`.
//!
//! Each test runs the real binary in an isolated sandbox against a loopback
//! GitHub stand-in. The sandbox clears the environment, so no personal token
//! is present and no request can reach GitHub.

use rstest::rstest;
use serde_json::{Value, json};

#[expect(
    dead_code,
    reason = "shared watch test support; this suite uses a subset"
)]
#[path = "support/watch/stub_github.rs"]
mod stub_github;
#[path = "app_auth_cli/support.rs"]
mod support;
#[expect(
    dead_code,
    reason = "shared watch test support; this suite uses a subset"
)]
#[path = "support/watch/mod.rs"]
mod watch_support;

use stub_github::{STUB_INSTALLATION_ID, STUB_TOKEN};
use support::{
    EmptyPage, Harness, assert_graphql_used_installation_token, assert_no_app_secrets,
    assert_resolve_mutation_sent, assert_scope, branch_pr, comment_thread, empty_page,
    init_git_checkout, issue_body, read_file,
};
use watch_support::PR_URL;

#[rstest]
fn issue_uses_app_token_with_only_issue_permissions() {
    let harness = Harness::new();
    harness
        .github
        .enqueue_graphql(&issue_body("App issue", "Issue body"));

    let run = harness.run(&["issue", "https://github.com/leynos/example/issues/42"]);

    assert_eq!(run.code, 0, "the issue is printed: {run:?}");
    assert!(run.stdout.contains("App issue"), "stdout: {}", run.stdout);
    assert_eq!(run.stderr, "", "no warning or error is written");
    assert_scope(&harness, &json!({ "metadata": "read", "issues": "read" }));
    assert_graphql_used_installation_token(&harness);
    assert_no_app_secrets(&run.stdout);
    assert_no_app_secrets(&run.stderr);
}

#[rstest]
fn pr_empty_state_uses_only_read_permissions() {
    let harness = Harness::new();
    harness
        .github
        .enqueue_graphql(&empty_page(EmptyPage::Threads));
    harness
        .github
        .enqueue_graphql(&empty_page(EmptyPage::Reviews));

    let run = harness.run(&["pr", PR_URL]);

    assert_eq!(run.code, 0, "the PR output renders: {run:?}");
    assert!(run.stdout.contains("No unresolved comments."), "{run:?}");
    assert_eq!(run.stderr, "", "no warning or error is written");
    assert_scope(
        &harness,
        &json!({ "metadata": "read", "pull_requests": "read" }),
    );
    assert_graphql_used_installation_token(&harness);
}

#[rstest]
fn pr_renders_review_threads_and_reviews_through_the_app_token() {
    let harness = Harness::new();
    harness.github.enqueue_graphql(&json!({
        "data": {"repository": {"pullRequest": {"reviewThreads": {
            "nodes": [{
                "id": "t1",
                "isResolved": false,
                "isOutdated": false,
                "comments": {
                    "nodes": [{
                        "body": "App-visible review comment",
                        "diffHunk": "@@ -1 +1 @@\n-old\n+new\n",
                        "originalPosition": null,
                        "position": null,
                        "path": "file.rs",
                        "url": "https://github.com/leynos/example/pull/7#discussion_r1",
                        "author": {"login": "alice"}
                    }],
                    "pageInfo": {"hasNextPage": false, "endCursor": null}
                }
            }],
            "pageInfo": {"hasNextPage": false, "endCursor": null}
        }}}}
    }));
    harness.github.enqueue_graphql(&json!({
        "data": {"repository": {"pullRequest": {"reviews": {
            "nodes": [],
            "pageInfo": {"hasNextPage": false, "endCursor": null}
        }}}}
    }));

    let run = harness.run(&["pr", PR_URL]);

    assert_eq!(run.code, 0, "the PR renders: {run:?}");
    assert!(
        run.stdout.contains("App-visible review comment"),
        "thread body is printed: {}",
        run.stdout
    );
    assert!(
        run.stdout.contains("code review") && run.stdout.contains("end of code review"),
        "banner framing is preserved: {}",
        run.stdout
    );
    assert_scope(
        &harness,
        &json!({ "metadata": "read", "pull_requests": "read" }),
    );
    assert_graphql_used_installation_token(&harness);
}

#[rstest]
fn pr_branch_lookup_uses_the_same_read_only_scope() {
    let harness = Harness::new();
    init_git_checkout(&harness.sandbox);
    harness.github.enqueue_graphql(&branch_pr(7));
    harness
        .github
        .enqueue_graphql(&empty_page(EmptyPage::Threads));
    harness
        .github
        .enqueue_graphql(&empty_page(EmptyPage::Reviews));

    let run = harness.run(&["pr"]);

    assert_eq!(run.code, 0, "the branch lookup finds the PR: {run:?}");
    assert!(run.stdout.contains("No unresolved comments."), "{run:?}");
    assert_scope(
        &harness,
        &json!({ "metadata": "read", "pull_requests": "read" }),
    );
    let requests = harness.github.requests();
    let first_graphql = requests
        .iter()
        .find(|request| request.path == "/graphql")
        .expect("branch lookup hits GraphQL");
    let body: Value = serde_json::from_str(&first_graphql.body).expect("GraphQL body");
    assert_eq!(
        body.get("operationName"),
        Some(&json!("PrForBranchQuery")),
        "the first request looks up the branch's PR"
    );
}

#[rstest]
fn resolve_uses_app_token_and_never_posts_a_reply() {
    let harness = Harness::new();
    harness.github.enqueue_graphql(&comment_thread());
    harness
        .github
        .enqueue_graphql(&json!({"data": {"resolveReviewThread": {"clientMutationId": null}}}));

    let run = harness.run(&[
        "resolve",
        "https://github.com/leynos/example/pull/7#discussion_r123",
    ]);

    assert_eq!(run.code, 0, "the thread resolves: {run:?}");
    assert_eq!(run.stderr, "", "no warning or error is written");
    assert_scope(
        &harness,
        &json!({ "metadata": "read", "pull_requests": "write" }),
    );
    assert_graphql_used_installation_token(&harness);
    assert_resolve_mutation_sent(&harness, "PRRT_1");
    assert!(
        harness
            .github
            .requests()
            .iter()
            .all(|request| !request.path.ends_with("/replies")),
        "the App path never uses the REST reply helper"
    );
}

#[rstest]
fn resolve_refuses_message_before_any_request_under_the_app() {
    let harness = Harness::new();

    let run = harness.run(&[
        "resolve",
        "https://github.com/leynos/example/pull/7#discussion_r123",
        "--message",
        "Thanks!",
    ]);

    assert_ne!(run.code, 0, "the reply is refused: {run:?}");
    assert!(
        run.stderr.contains("GitHub App") && run.stderr.contains("--message"),
        "the error explains the App reply restriction: {}",
        run.stderr
    );
    assert!(
        harness.github.requests().is_empty(),
        "the refusal happens before any credential or request: {:?}",
        harness.github.requests()
    );
}

#[rstest]
fn explicit_cli_token_still_selects_the_personal_path_on_an_app_host() {
    let mut harness = Harness::new();
    let origin = harness.github.origin();
    harness
        .sandbox
        .set_env("GITHUB_GRAPHQL_URL", &format!("{origin}/graphql"));
    harness.sandbox.set_env("GITHUB_API_URL", &origin);

    let run = harness.run(&[
        "--github-token",
        "ghp_personalTokenExample",
        "issue",
        "https://github.com/leynos/example/issues/42",
    ]);

    assert_ne!(run.code, 0, "the fake personal token is refused: {run:?}");
    let requests = harness.github.requests();
    assert!(
        requests.iter().any(|request| request.path == "/graphql"
            && request.authorization == "Bearer ghp_personalTokenExample"),
        "the explicit personal token reaches GraphQL directly: {requests:?}"
    );
    assert!(
        requests
            .iter()
            .all(|request| !request.path.ends_with("/access_tokens")
                && !request.path.ends_with("/installation")),
        "the App credential endpoints are not used: {requests:?}"
    );
}

#[rstest]
fn app_not_installed_names_the_cause_and_does_not_fall_back() {
    let mut harness = Harness::new();
    harness
        .sandbox
        .set_env("GITHUB_TOKEN", "ghp_personalTokenExample");
    harness
        .sandbox
        .set_env("VK_GITHUB_TOKEN", "ghp_personalTokenExample");
    harness.github.fail_installation_lookup(404);

    let run = harness.run(&["issue", "https://github.com/leynos/example/issues/42"]);

    assert_ne!(run.code, 0, "the App failure is reported: {run:?}");
    assert!(
        run.stderr.contains("not installed") && run.stderr.contains("leynos/example"),
        "the error names the missing installation: {}",
        run.stderr
    );
    assert!(
        !run.stderr.contains("personalTokenExample"),
        "the error must not expose the personal token: {}",
        run.stderr
    );
    assert_no_app_secrets(&run.stderr);
    let requests = harness.github.requests();
    assert_eq!(
        requests.len(),
        1,
        "only the installation lookup is attempted: {requests:?}"
    );
    assert!(
        requests
            .iter()
            .all(|request| !request.authorization.contains("personalTokenExample")),
        "no personal token is used as a fallback: {requests:?}"
    );
    assert_eq!(harness.github.graphql_requests(), 0, "nothing is read");
}

#[rstest]
fn withheld_permission_names_the_grant_and_does_not_fall_back() {
    let mut harness = Harness::new();
    harness
        .sandbox
        .set_env("GITHUB_TOKEN", "ghp_personalTokenExample");
    harness
        .github
        .with_policy(|policy| policy.withhold_permission("issues"));

    let run = harness.run(&["issue", "https://github.com/leynos/example/issues/42"]);

    assert_ne!(run.code, 0, "the permission refusal is reported: {run:?}");
    assert!(
        run.stderr
            .contains("cannot grant the permissions requested")
            && run.stderr.contains("issues:read"),
        "the error names the refused permission: {}",
        run.stderr
    );
    assert!(
        !run.stderr.contains("personalTokenExample"),
        "the error must not expose the personal token: {}",
        run.stderr
    );
    assert_no_app_secrets(&run.stderr);
    assert_eq!(
        harness.github.graphql_requests(),
        0,
        "no GraphQL request is made without a grant"
    );
    assert!(
        harness
            .github
            .requests()
            .iter()
            .all(|request| !request.authorization.contains("personalTokenExample")),
        "no personal token is used as a fallback"
    );
}

#[rstest]
fn transcript_and_output_never_contain_the_key_or_token() {
    let mut harness = Harness::new();
    harness.sandbox.set_env("RUST_LOG", "vk=debug");
    harness
        .github
        .enqueue_graphql(&empty_page(EmptyPage::Threads));
    harness
        .github
        .enqueue_graphql(&empty_page(EmptyPage::Reviews));
    let transcript = harness.sandbox.home().join("graphql.jsonl");
    let transcript_arg = transcript.to_str().expect("transcript path is UTF-8");

    let run = harness.run(&["--transcript", transcript_arg, "pr", PR_URL]);

    assert_eq!(run.code, 0, "the transcript run succeeds: {run:?}");
    assert!(
        !run.stderr.is_empty(),
        "debug logging is enabled for this credential check"
    );
    let recorded = read_file(&transcript).expect("transcript is written");
    assert_no_app_secrets(&recorded);
    assert_no_app_secrets(&run.stdout);
    assert_no_app_secrets(&run.stderr);
}

#[rstest]
fn ledger_records_allowance_spent_by_commands() {
    let harness = Harness::new();
    harness.github.grant_graphql(5000);
    harness.github.enqueue_graphql(&issue_body("One", "Body"));
    harness
        .github
        .enqueue_graphql(&empty_page(EmptyPage::Threads));
    harness.github.enqueue_graphql(&comment_thread());
    harness
        .github
        .enqueue_graphql(&json!({"data": {"resolveReviewThread": {"clientMutationId": null}}}));

    let issue = harness.run(&["issue", "https://github.com/leynos/example/issues/1"]);
    let pr = harness.run(&["pr", PR_URL]);
    let resolve = harness.run(&[
        "resolve",
        "https://github.com/leynos/example/pull/7#discussion_r123",
    ]);

    assert_eq!(
        (issue.code, pr.code, resolve.code),
        (0, 0, 0),
        "every command succeeds: {issue:?} {pr:?} {resolve:?}"
    );
    let ledger_path = harness
        .sandbox
        .home()
        .join(".local/state/vk/watch-ledger.json");
    let text = read_file(&ledger_path).expect("shared ledger exists");
    let ledger: Value = serde_json::from_str(&text).expect("ledger is JSON");
    let authority = harness
        .github
        .origin()
        .trim_start_matches("http://")
        .to_owned();
    let key = format!("{authority}|6169914|{STUB_INSTALLATION_ID}|graphql");
    assert_eq!(
        ledger.pointer(&format!("/allowances/{key}/remaining")),
        Some(&json!(4996)),
        "issue, pr, and resolve all count against the shared allowance: {text}"
    );
    assert!(
        !text.contains(STUB_TOKEN) && !text.contains("leynos/example"),
        "the ledger stores no credential or repository: {text}"
    );
}
