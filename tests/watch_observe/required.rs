//! Process-level tests for `vk watch --required`.
//!
//! The stand-in's base branch requires nothing until a test gives it a
//! policy, through a ruleset, classic branch protection, or both.

use insta::assert_snapshot;
use rstest::rstest;
use serde_json::{Value, json};

use super::watch_support::field;
use super::{HEAD, Harness, harness, without_timestamp};

/// A deadline for watches that should end at once. Without it a watch that
/// wrongly kept waiting would hold its test for the default 45 minutes.
const BOUND: &str = "10s";
/// Path of the request that mints an installation token.
const TOKEN_PATH_END: &str = "/access_tokens";

/// How many times the rules of the base branch were read.
fn policy_reads(harness: &Harness) -> usize {
    harness
        .github
        .requests()
        .iter()
        .filter(|request| request.path.contains("/rules/branches/main"))
        .count()
}

/// The permissions the watch asked its token to carry.
fn requested_permissions(harness: &Harness) -> Value {
    let requests = harness.github.requests();
    let exchange = requests
        .iter()
        .find(|request| request.path.ends_with(TOKEN_PATH_END))
        .expect("a token was asked for");
    let body: Value = serde_json::from_str(&exchange.body).expect("the request body is JSON");
    body.pointer("/permissions")
        .cloned()
        .expect("the request names its permissions")
}

/// Report `build` as passed and `optional` as failed.
fn build_passes_and_an_optional_check_fails(harness: &Harness) {
    harness.github.enqueue_checks(
        HEAD,
        &[
            ("build", "COMPLETED", Some("SUCCESS")),
            ("optional", "COMPLETED", Some("FAILURE")),
        ],
    );
}

#[rstest]
fn a_failing_check_that_is_not_required_does_not_fail_the_watch(harness: Harness) {
    harness
        .github
        .with_policy(|policy| policy.require_by_ruleset("build"));
    build_passes_and_an_optional_check_fails(&harness);

    let run = harness.watch(&["--required", "--json", "--timeout", BOUND]);

    assert_eq!(run.code, 0, "the required check passed: {run:?}");
    let document = run.stdout_document();
    assert_eq!(
        (
            document.pointer("/selection"),
            document.pointer("/requirements_complete"),
            document.pointer("/counts/failed"),
        ),
        (
            Some(&json!("required")),
            Some(&json!(true)),
            Some(&json!(0))
        ),
        "the verdict is over the required checks only: {document}"
    );
    assert_eq!(
        policy_reads(&harness),
        2,
        "the policy is read for the candidate and again for its verification"
    );
    assert_snapshot!("watch_required_result", without_timestamp(document));
}

#[rstest]
fn the_same_checks_fail_a_watch_of_everything_observed(harness: Harness) {
    harness
        .github
        .with_policy(|policy| policy.require_by_ruleset("build"));
    build_passes_and_an_optional_check_fails(&harness);

    let run = harness.watch(&["--json"]);

    assert_eq!(
        run.code, 1,
        "without --required every check counts: {run:?}"
    );
    assert_eq!(policy_reads(&harness), 0, "and no policy is read");
    let document = run.stdout_document();
    assert_eq!(
        (
            document.pointer("/counts/failed_required"),
            document.pointer("/check_items/items/0/name"),
            document.pointer("/check_items/items/0/required"),
            document.pointer("/check_items/items/1/required"),
            document.pointer("/target/state"),
        ),
        (
            Some(&json!(0)),
            Some(&json!("optional")),
            Some(&json!(false)),
            Some(&json!(true)),
            Some(&json!("open")),
        ),
        "the result says the failure is not a required one: {document}"
    );
}

#[rstest]
#[case::only_optional_checks_failed(
    &[],
    1,
    "None of the failed checks is required to merge"
)]
#[case::the_verdict_is_over_required_checks(
    &["--required", "--timeout", BOUND],
    0,
    "1 satisfied, 0 failed, 0 pending (required checks;"
)]
fn a_human_reader_is_told_what_the_verdict_covers(
    harness: Harness,
    #[case] arguments: &[&str],
    #[case] exit_code: i32,
    #[case] sentence: &str,
) {
    harness
        .github
        .with_policy(|policy| policy.require_by_ruleset("build"));
    build_passes_and_an_optional_check_fails(&harness);

    let run = harness.watch(arguments);

    assert_eq!(run.code, exit_code, "unexpected exit code: {run:?}");
    assert!(
        run.stdout.contains(sentence),
        "the summary says what the verdict covers: {}",
        run.stdout
    );
}

#[rstest]
fn a_required_failure_under_classic_protection_fails_the_verdict(harness: Harness) {
    harness
        .github
        .with_policy(|policy| policy.require_by_protection("build"));
    harness
        .github
        .enqueue_checks(HEAD, &[("build", "COMPLETED", Some("FAILURE"))]);

    let run = harness.watch(&["--required", "--json", "--timeout", BOUND]);

    assert_eq!(run.code, 1, "a failed required check fails: {run:?}");
    let document = run.stdout_document();
    assert_eq!(
        field(&document, "verdict"),
        "failed",
        "unexpected: {document}"
    );
}

#[rstest]
fn a_required_check_that_never_reports_is_never_success(harness: Harness) {
    harness.github.with_policy(|policy| {
        policy.require_by_ruleset("build");
        policy.require_by_protection("deploy");
    });
    harness
        .github
        .enqueue_checks(HEAD, &[("build", "COMPLETED", Some("SUCCESS"))]);

    let run = harness.watch(&["--required", "--json", "--timeout", "3s"]);

    assert_eq!(
        run.code, 8,
        "the missing check keeps the watch waiting: {run:?}"
    );
    assert_eq!(run.stdout, "", "a timeout is not a result");
    let document = run.stderr_document();
    assert_eq!(
        (
            document.pointer("/last_observation/blocking"),
            document.pointer("/last_observation/counts/pending"),
            document.pointer("/last_observation/counts/satisfied"),
        ),
        (
            Some(&json!("checks_pending")),
            Some(&json!(1)),
            Some(&json!(1))
        ),
        "the missing requirement is counted as pending: {document}"
    );
}

#[rstest]
fn a_branch_that_requires_nothing_gives_no_verdict(harness: Harness) {
    harness
        .github
        .enqueue_checks(HEAD, &[("build", "COMPLETED", Some("SUCCESS"))]);

    let run = harness.watch(&["--required", "--json", "--timeout", BOUND]);

    assert_eq!(run.code, 5, "no policy is not success: {run:?}");
    assert_eq!(run.stdout, "", "there is nothing to decide");
    let document = run.stderr_document();
    assert_eq!(
        field(&document, "code"),
        "no_required_checks",
        "unexpected diagnostic: {document}"
    );
}

#[rstest]
fn an_installation_without_the_permission_gives_no_verdict(harness: Harness) {
    harness.github.with_policy(|policy| {
        policy.require_by_ruleset("build");
        policy.withhold_administration();
    });
    harness
        .github
        .enqueue_checks(HEAD, &[("build", "COMPLETED", Some("SUCCESS"))]);

    let run = harness.watch(&["--required", "--json", "--timeout", BOUND]);

    assert_eq!(run.code, 5, "an unreadable policy is not success: {run:?}");
    assert_eq!(run.stdout, "", "there is no verdict");
    let document = run.stderr_document();
    assert_eq!(
        field(&document, "code"),
        "requirements_unavailable",
        "unexpected diagnostic: {document}"
    );
    assert!(
        field(&document, "message")
            .as_str()
            .is_some_and(|message| message.contains("branch_protection_inaccessible")),
        "the reason is stable and named: {document}"
    );
    assert_eq!(harness.github.graphql_requests(), 0, "no checks are read");
}

#[rstest]
fn protection_that_refuses_the_token_gives_no_verdict(harness: Harness) {
    harness.github.with_policy(|policy| {
        policy.require_by_ruleset("build");
        policy.refuse_protection();
    });
    harness
        .github
        .enqueue_checks(HEAD, &[("build", "COMPLETED", Some("SUCCESS"))]);

    let run = harness.watch(&["--required", "--json", "--timeout", BOUND]);

    assert_eq!(
        run.code, 5,
        "the ruleset alone is not the whole policy: {run:?}"
    );
    assert_eq!(run.stdout, "", "there is no verdict");
    assert_eq!(
        field(&run.stderr_document(), "code"),
        "requirements_unavailable",
        "unexpected diagnostic: {run:?}"
    );
}

#[rstest]
#[case::required(&["--required", "--json", "--timeout", BOUND], true)]
#[case::all_observed(&["--json"], false)]
fn only_a_watch_of_required_checks_asks_to_read_branch_protection(
    harness: Harness,
    #[case] options: &[&str],
    #[case] asks_for_administration: bool,
) {
    harness
        .github
        .with_policy(|policy| policy.require_by_ruleset("build"));
    harness
        .github
        .enqueue_checks(HEAD, &[("build", "COMPLETED", Some("SUCCESS"))]);

    let run = harness.watch(options);

    assert_eq!(run.code, 0, "the watch passes: {run:?}");
    let permissions = requested_permissions(&harness);
    assert_eq!(
        permissions.pointer("/administration") == Some(&json!("read")),
        asks_for_administration,
        "unexpected permissions: {permissions}"
    );
    assert!(
        permissions
            .as_object()
            .is_some_and(|all| all.values().all(|level| level == "read")),
        "every permission is read-only: {permissions}"
    );
}

#[rstest]
#[case::future("future_check", "future_check")]
#[case::scanning("code_scanning", "code_scanning")]
#[case::unsafe_name("private\u{1b}text", "unrecognized")]
fn unsupported_rules_prevent_a_passing_verdict(
    harness: Harness,
    #[case] rule: &str,
    #[case] safe_name: &str,
) {
    harness.github.with_policy(|policy| {
        policy.require_by_ruleset("build");
        policy.extra_rule = Some(rule.to_owned());
    });
    harness
        .github
        .enqueue_checks(HEAD, &[("build", "COMPLETED", Some("SUCCESS"))]);
    let run = harness.watch(&["--required", "--json", "--timeout", BOUND]);
    assert_eq!(
        run.code, 5,
        "an unsupported rule must prevent success: {run:?}"
    );
    assert!(
        run.stdout.is_empty(),
        "a partial policy cannot yield a verdict"
    );
    let document = run.stderr_document();
    assert_eq!(
        field(&document, "code"),
        "requirements_unavailable",
        "unexpected failure"
    );
    let message = field(&document, "message")
        .as_str()
        .expect("diagnostic message");
    assert!(
        message.contains("unsupported_rule") && message.contains(safe_name),
        "expected the safe rule name and reason in {message:?}"
    );
    assert!(
        !message.contains("private"),
        "unsafe rule text was disclosed"
    );
}
