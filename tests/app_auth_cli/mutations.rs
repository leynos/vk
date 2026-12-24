//! Process tests for ambiguous App mutation outcomes.

use serde_json::json;

use super::support::{
    Harness, assert_no_app_secrets, assert_resolve_mutation_sent, comment_thread,
};

/// Thread URL used by the resolve mutation tests.
const THREAD_URL: &str = "https://github.com/leynos/example/pull/7#discussion_r123";

#[test]
fn resolve_null_mutation_payload_is_uncertain_without_retry() {
    let harness = Harness::new();
    harness.github.enqueue_graphql(&comment_thread());
    harness
        .github
        .enqueue_graphql(&json!({"data": {"resolveReviewThread": null}}));

    let run = harness.run(&["resolve", THREAD_URL]);

    assert_ne!(
        run.code, 0,
        "a null mutation payload is not success: {run:?}"
    );
    assert!(
        run.stderr.contains("mutation")
            && run
                .stderr
                .contains("check the review thread before retrying"),
        "the error reports an uncertain mutation outcome: {}",
        run.stderr
    );
    assert_no_app_secrets(&harness, &run.stderr);
    assert_resolve_mutation_sent(&harness, "PRRT_1");
    assert_eq!(
        harness.github.graphql_requests(),
        2,
        "only the thread lookup and one mutation are sent"
    );
    assert!(
        harness
            .github
            .requests()
            .iter()
            .all(|request| !request.path.ends_with("/replies")),
        "the App path never posts a reply"
    );
}
