//! Contract tests for known rules and bounded unsupported-rule diagnostics.

use super::{FakeHttp, FetchFailure, PolicyLoss, json, not_protected, read_branch, rstest};

#[rstest]
#[case::branch_name_pattern("branch_name_pattern")]
#[case::committer_email_pattern("committer_email_pattern")]
#[case::commit_author_email_pattern("commit_author_email_pattern")]
#[case::commit_message_pattern("commit_message_pattern")]
#[case::copilot_code_review("copilot_code_review")]
#[case::creation("creation")]
#[case::deletion("deletion")]
#[case::file_extension_restriction("file_extension_restriction")]
#[case::file_path_restriction("file_path_restriction")]
#[case::lock_branch("lock_branch")]
#[case::max_file_path_length("max_file_path_length")]
#[case::max_file_size("max_file_size")]
#[case::max_ref_updates("max_ref_updates")]
#[case::merge_queue("merge_queue")]
#[case::merge_queue_locked_ref("merge_queue_locked_ref")]
#[case::non_fast_forward("non_fast_forward")]
#[case::pull_request("pull_request")]
#[case::required_deployments("required_deployments")]
#[case::required_linear_history("required_linear_history")]
#[case::required_review_thread_resolution("required_review_thread_resolution")]
#[case::required_signatures("required_signatures")]
#[case::tag_name_pattern("tag_name_pattern")]
#[case::update("update")]
#[tokio::test]
async fn known_non_check_rules_contribute_no_requirements(#[case] kind: &str) {
    let http = FakeHttp::default();
    http.reply(200, &json!([{ "type": kind }]));
    http.reply(404, &not_protected());

    let outcome = read_branch(&http, "main").await;

    assert_eq!(
        outcome.result,
        Ok(Vec::new()),
        "known rule {kind} names no checks"
    );
}

#[rstest]
#[case::maximum(64, false)]
#[case::too_long(65, true)]
#[case::empty(0, true)]
#[tokio::test]
async fn unsupported_rule_identifiers_are_bounded(#[case] length: usize, #[case] fallback: bool) {
    let kind = "x".repeat(length);
    let http = FakeHttp::default();
    http.reply(200, &json!([{ "type": kind }]));

    let outcome = read_branch(&http, "main").await;
    let expected = if fallback { "unrecognized" } else { &kind };

    assert_eq!(
        outcome.result,
        Err(FetchFailure::Requirements(PolicyLoss::UnsupportedRule(
            expected.into()
        ))),
        "unsupported identifier of {length} bytes uses the bounded diagnostic"
    );
}
