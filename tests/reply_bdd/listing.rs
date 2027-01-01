//! Validate duplicate searches and recovery against a real HTTP peer.

use super::sandbox;
use rstest::rstest;
use serde_json::{Value, json};

#[rstest]
#[case("listing full", 20, 0)]
#[case("listing overflow", 20, 5)]
#[case("listing null body", 1, 5)]
fn complete_listings_only(
    #[case] case: &str,
    #[case] pages: usize,
    #[case] exit: i32,
) -> std::io::Result<()> {
    let result = sandbox::run(case, "issuecomment-4002", true)?;
    assert_eq!(
        result.code, exit,
        "unexpected status for {case}: {}",
        result.document
    );
    assert_eq!(
        result.record.routes.len(),
        2 + pages,
        "only preflight and listing reads"
    );
    assert!(
        result
            .record
            .routes
            .iter()
            .all(|route| route.starts_with("GET ")),
        "a retry must not duplicate the original"
    );
    assert!(
        !result.redirected,
        "a Link destination cannot select an origin"
    );
    if exit == 0 {
        assert_eq!(
            result.document.get("deduplicated"),
            Some(&json!(true)),
            "find the original on page twenty"
        );
    } else {
        assert_eq!(
            result.document.get("code"),
            Some(&json!("duplicate_check_incomplete")),
            "an incomplete search must stop dispatch"
        );
    }
    Ok(())
}

#[rstest]
#[case("ACME/widgets/pull/123#issuecomment-6001", true)]
#[case("acme/widgets/pull/124#issuecomment-6001", false)]
#[case("acme/widgets/pull/123#issuecomment-6002", false)]
fn recovery_link_matches_the_write(#[case] path: &str, #[case] valid: bool) -> std::io::Result<()> {
    let url = format!("https://github.com/{path}");
    let result = sandbox::run(&format!("recovery {url}"), "issuecomment-4002", false)?;
    assert_eq!(result.code, 5, "a malformed 201 is unverified");
    assert_eq!(
        result.document.get("write_state"),
        Some(&json!("posted")),
        "201 acknowledges the write"
    );
    assert_eq!(
        result.document.get("reply_url").and_then(Value::as_str),
        valid.then_some(url.as_str()),
        "only show a link tied to this write"
    );
    Ok(())
}

#[test]
fn oversized_request_timeout_fails_before_network_access() -> std::io::Result<()> {
    let result = sandbox::run("overflowing timeout", "issuecomment-4002", false)?;
    assert_eq!(result.code, 2, "overflow is a usage failure");
    assert_eq!(
        result.document.get("code"),
        Some(&json!("invalid_timeout")),
        "explain the bad deadline"
    );
    assert!(
        result.record.routes.is_empty(),
        "reject overflow before any request"
    );
    Ok(())
}

#[rstest]
#[case("another pull")]
#[case("inconsistent owner")]
fn successful_post_on_another_pull_is_unverified(#[case] scenario: &str) -> std::io::Result<()> {
    let result = sandbox::run(scenario, "issuecomment-4002", false)?;
    assert_eq!(result.code, 5, "a different pull cannot confirm the reply");
    assert_eq!(
        result.document.get("code"),
        Some(&json!("post_response_invalid")),
        "reject foreign ownership"
    );
    assert_eq!(
        result.document.get("write_state"),
        Some(&json!("posted")),
        "preserve 201 acknowledgement"
    );
    assert!(
        result
            .document
            .get("reply_url")
            .and_then(Value::as_str)
            .is_none(),
        "do not display a foreign link"
    );
    assert_eq!(
        result
            .record
            .routes
            .iter()
            .filter(|route| route.starts_with("POST "))
            .count(),
        1,
        "never repeat the write"
    );
    Ok(())
}

/// A failed verification cannot erase the permalink confirmed by the POST.
#[test]
fn failed_read_back_keeps_accepted_url() -> std::io::Result<()> {
    let result = sandbox::run("a missing server timestamp", "issuecomment-4002", false)?;
    assert_eq!(result.code, 5, "the reply must be unverified");
    assert_eq!(
        result.document.get("code"),
        Some(&json!("read_back_failed")),
        "the POST must have succeeded before verification failed"
    );
    assert_eq!(
        result.document.get("reply_url"),
        Some(&json!(
            "https://github.com/acme/widgets/pull/123#issuecomment-6001"
        )),
        "the accepted reply must remain discoverable"
    );
    Ok(())
}

/// A 201 acknowledges the write even when its complete body is not JSON.
#[test]
fn acceptance_that_is_not_json_is_posted_without_a_link() -> std::io::Result<()> {
    let result = sandbox::run("an acceptance that is not JSON", "issuecomment-4002", false)?;
    assert_eq!(result.code, 5, "an unreadable acceptance is unverified");
    assert_eq!(
        result.document.get("code"),
        Some(&json!("post_response_invalid")),
        "name the response, not the request, as the fault"
    );
    assert_eq!(
        result.document.get("write_state"),
        Some(&json!("posted")),
        "the status alone proves that the reply exists"
    );
    assert!(
        result
            .document
            .get("reply_url")
            .and_then(Value::as_str)
            .is_none(),
        "no link can be read from the body"
    );
    assert_eq!(
        result.record.routes.last().map(String::as_str),
        Some("POST /repos/acme/widgets/issues/123/comments"),
        "the write is the last request: {:?}",
        result.record.routes
    );
    assert_eq!(
        result
            .record
            .routes
            .iter()
            .filter(|route| route.starts_with("POST "))
            .count(),
        1,
        "never repeat the write"
    );
    Ok(())
}
