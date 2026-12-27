//! A failed mutation must distinguish a posted reply from a missing reply target.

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
    assert_eq!(
        message.contains("reply posted"),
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
