//! A failed mutation must distinguish a posted reply from a missing reply target.

use hyper::StatusCode;
use rstest::rstest;

#[rstest]
#[case::posted(StatusCode::CREATED, true)]
#[case::missing(StatusCode::NOT_FOUND, false)]
#[tokio::test]
async fn resolution_failure_reports_only_acknowledged_replies(
    #[case] status: StatusCode,
    #[case] posted: bool,
) {
    let replies = super::ScriptReplies {
        rest_status: status,
        mutation_response: r#"{"errors":[{"message":"cannot resolve"}]}"#,
    };
    let (calls, _, stderr, exit) = super::run_script(replies, "", Vec::new(), None).await;
    assert!(!exit.success(), "resolution failed but command succeeded");
    let message = String::from_utf8_lossy(&stderr);
    assert!(
        message.contains("cannot resolve"),
        "missing cause: {message}"
    );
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
