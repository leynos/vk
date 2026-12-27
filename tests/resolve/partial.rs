//! Exercise parameterised failures after a REST reply attempt in `vk resolve`.
//!
//! Cover posted, missing and null-payload outcomes through the parent
//! `tests/resolve.rs` harness, reusing its `ScriptReplies` and `run_script`.
//! Check reporting after mutation failure, with a non-zero exit and exactly one
//! reply request. Report a posted reply only when the server returns CREATED.

use hyper::StatusCode;
use rstest::rstest;

const ERROR: &str = r#"{"errors":[{"message":"cannot resolve"}]}"#;
const NULL_PAYLOAD: &str = r#"{"data":{"resolveReviewThread":null}}"#;

#[rstest]
#[case::posted(StatusCode::CREATED, true, ERROR, "cannot resolve")]
#[case::missing(StatusCode::NOT_FOUND, false, ERROR, "cannot resolve")]
#[case::null_payload(StatusCode::CREATED, true, NULL_PAYLOAD, "missing resolveReviewThread")]
#[tokio::test]
async fn resolution_failure_reports_only_acknowledged_replies(
    #[case] status: StatusCode,
    #[case] posted: bool,
    #[case] mutation_response: &'static str,
    #[case] cause: &str,
) {
    let replies = super::ScriptReplies {
        rest_status: status,
        retry_each_query: false,
        mutation_response,
    };
    let (calls, _, stderr, exit) = super::run_script(replies, "", Vec::new(), None).await;
    assert!(!exit.success(), "resolution failed but command succeeded");
    let message = String::from_utf8_lossy(&stderr);
    assert!(message.contains(cause), "missing cause: {message}");
    let recovery = concat!(
        "reply posted but resolution unconfirmed. ",
        "Check the thread before retrying without --message"
    );
    assert_eq!(
        message.contains(recovery),
        posted,
        "incorrect write state: {message}"
    );
    assert_eq!(
        calls
            .iter()
            .filter(|call| call.ends_with("/replies"))
            .count(),
        1,
        "never post again after a failed mutation"
    );
}
