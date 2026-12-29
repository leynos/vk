//! Process diagnostics for locally unrepresentable GraphQL requests.

use super::{Harness, harness};
use rstest::rstest;

#[rstest]
fn oversized_pull_number_fails_before_graphql(harness: Harness) {
    let run = harness.sandbox.run(&[
        "watch",
        "https://github.com/leynos/example/pull/18446744073709551615",
        "--json",
    ]);
    assert_eq!(
        run.code, 5,
        "local request construction has exit class five"
    );
    assert!(
        run.stdout.is_empty(),
        "local failure has no result document"
    );
    let diagnostic = run.stderr_document();
    assert_eq!(
        super::field(&diagnostic, "code"),
        "unexpected_response",
        "retain the machine code"
    );
    assert_eq!(
        super::field(&diagnostic, "message"),
        "vk could not build the request",
        "attribute construction locally"
    );
    assert_eq!(
        harness.github.graphql_requests(),
        0,
        "conversion fails before any GraphQL request"
    );
}

#[rstest]
fn human_local_request_diagnostic(harness: Harness) {
    let run = harness.sandbox.run(&[
        "watch",
        "https://github.com/leynos/example/pull/18446744073709551615",
    ]);
    assert_eq!(
        run.code, 5,
        "local request construction has exit class five"
    );
    insta::assert_snapshot!(run.stderr, @r"vk watch: vk could not build the request [observation_unavailable/unexpected_response]");
    assert_eq!(
        harness.github.graphql_requests(),
        0,
        "no GraphQL request is constructed"
    );
}

#[rstest]
fn malformed_token_fails_before_graphql(harness: Harness) {
    harness.github.issue_invalid_header_token();
    let run = harness.watch(&["--json"]);
    assert_eq!(
        run.code, 5,
        "malformed header construction has exit class five"
    );
    let diagnostic = run.stderr_document();
    assert_eq!(
        super::field(&diagnostic, "code"),
        "unexpected_response",
        "retain the machine code"
    );
    assert_eq!(
        super::field(&diagnostic, "message"),
        "vk could not build the request",
        "attribute construction locally"
    );
    assert_eq!(
        harness.github.graphql_requests(),
        0,
        "header validation fails before GraphQL traffic"
    );
    assert!(
        !run.stderr.contains("invalid\ntoken"),
        "token stays private"
    );
}
