//! Process tests for the shared App request allowance.

use serde_json::{Value, json};

use super::stub_github::{STUB_INSTALLATION_ID, STUB_TOKEN};
use super::support::{EmptyPage, Harness, comment_thread, empty_page, issue_body, read_file};
use super::watch_support::PR_URL;

/// Head the stub reports for the watch's pull request.
const HEAD: &str = "1111111111111111111111111111111111111111";
/// Issue URL used by the ledger tests.
const ISSUE_URL: &str = "https://github.com/leynos/example/issues/1";
/// Thread URL used by the ledger tests.
const THREAD_URL: &str = "https://github.com/leynos/example/pull/7#discussion_r123";

/// Read the shared ledger and its GraphQL remaining count.
fn ledger_remaining(harness: &Harness) -> (String, Option<Value>) {
    let path = harness
        .sandbox
        .home()
        .join(".local/state/vk/watch-ledger.json");
    let text = read_file(camino::Utf8Path::from_path(&path).expect("sandbox path is UTF-8"))
        .expect("shared ledger exists");
    let ledger: Value = serde_json::from_str(&text).expect("ledger is JSON");
    let authority = harness
        .github
        .origin()
        .trim_start_matches("http://")
        .to_owned();
    let key = format!("{authority}|6169914|{STUB_INSTALLATION_ID}|graphql");
    let remaining = ledger
        .pointer(&format!("/allowances/{key}/remaining"))
        .cloned();
    (text, remaining)
}

#[test]
fn commands_count_against_the_shared_allowance() {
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

    let issue = harness.run(&["issue", ISSUE_URL]);
    let pr = harness.run(&["pr", PR_URL]);
    let resolve = harness.run(&["resolve", THREAD_URL]);

    assert_eq!(
        (issue.code, pr.code, resolve.code),
        (0, 0, 0),
        "every command succeeds: {issue:?} {pr:?} {resolve:?}"
    );
    let (text, remaining) = ledger_remaining(&harness);
    assert_eq!(
        remaining,
        Some(json!(4996)),
        "issue, pr, and resolve all count against the shared allowance: {text}"
    );
    assert!(
        !text.contains(STUB_TOKEN) && !text.contains("leynos/example"),
        "the ledger stores no credential or repository: {text}"
    );
}

#[test]
fn watch_and_commands_share_one_allowance() {
    let harness = Harness::new();
    harness.github.grant_graphql(5000);
    harness
        .github
        .enqueue_checks(HEAD, &[("build", "COMPLETED", Some("SUCCESS"))]);

    let watch = harness.run(&["watch", PR_URL, "--json", "--timeout", "30s"]);
    harness.github.enqueue_graphql(&issue_body("One", "Body"));
    let issue = harness.run(&["issue", ISSUE_URL]);

    assert_eq!(watch.code, 0, "the watch satisfies its checks: {watch:?}");
    assert_eq!(issue.code, 0, "the issue is printed: {issue:?}");
    assert_eq!(
        harness.github.graphql_requests(),
        3,
        "the watch's candidate and verification reads and the issue read are sent"
    );
    let (text, remaining) = ledger_remaining(&harness);
    assert_eq!(
        remaining,
        Some(json!(4997)),
        "the watch and command spend from one allowance: {text}"
    );
}

#[test]
fn command_sends_nothing_when_watch_left_allowance_at_the_reserve() {
    let harness = Harness::new();
    harness.github.grant_graphql(1001);
    harness
        .github
        .enqueue_checks(HEAD, &[("build", "IN_PROGRESS", None)]);

    let watch = harness.run(&["watch", PR_URL, "--json", "--timeout", "3s"]);
    let before = harness.github.graphql_requests();
    let issue = harness.run(&["issue", ISSUE_URL]);

    assert_eq!(watch.code, 8, "the watch stops at the reserve: {watch:?}");
    assert_ne!(issue.code, 0, "the command is deferred: {issue:?}");
    assert!(
        issue.stderr.contains("shared request budget deferred"),
        "the failure names the shared budget: {}",
        issue.stderr
    );
    assert_eq!(
        harness.github.graphql_requests(),
        before,
        "the command sends no request while the ledger refuses admission"
    );
}

#[test]
fn watch_sends_nothing_when_command_left_allowance_at_the_reserve() {
    let harness = Harness::new();
    harness.github.grant_graphql(1001);
    harness.github.enqueue_graphql(&issue_body("One", "Body"));

    let issue = harness.run(&["issue", ISSUE_URL]);
    assert_eq!(issue.code, 0, "the issue is printed: {issue:?}");
    harness
        .github
        .enqueue_checks(HEAD, &[("build", "IN_PROGRESS", None)]);
    let before = harness.github.graphql_requests();
    let watch = harness.run(&["watch", PR_URL, "--json", "--timeout", "3s"]);

    assert_eq!(watch.code, 8, "the watch stops at the reserve: {watch:?}");
    let document = watch.stderr_document();
    assert_eq!(
        document.pointer("/last_observation/blocking"),
        Some(&json!("quota_reserve")),
        "the watch reports the shared reserve: {document}"
    );
    assert_eq!(
        harness.github.graphql_requests(),
        before,
        "the watch sends no checks read after the command consumed the allowance"
    );
}
