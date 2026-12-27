//! Classify real HTTP failures at the executable boundary, including ambiguous writes.

use rstest::rstest;
use serde_json::json;

use super::sandbox;

/// The same response can mean different things before and after dispatch.
#[derive(Clone, Copy)]
enum Phase {
    /// Identity lookup is the very first request.
    Preflight,
    /// The target exists and the command has sent one POST.
    Post,
}

impl Phase {
    /// Stub script prefix for the selected route.
    fn prefix(self) -> &'static str {
        match self {
            Self::Preflight => "preflight",
            Self::Post => "post",
        }
    }

    /// Expected writes, reads and reconciliation in their exact order.
    fn routes(self, ambiguous: bool) -> Vec<&'static str> {
        let mut routes = vec!["GET /user"];
        if matches!(self, Self::Post) {
            routes.push("GET /repos/acme/widgets/issues/comments/4002");
            routes.push("POST /repos/acme/widgets/issues/123/comments");
        }
        if ambiguous {
            routes.push("GET /repos/acme/widgets/issues/123/comments");
        }
        routes
    }
}

#[rstest]
#[case::unauthenticated(Phase::Preflight, "401", (3, "authentication_failed"))]
#[case::write_unauthenticated(Phase::Post, "401", (3, "authentication_failed"))]
#[case::forbidden(Phase::Preflight, "403", (3, "permission_denied"))]
#[case::write_forbidden(Phase::Post, "403", (3, "permission_denied"))]
#[case::primary_limit(Phase::Preflight, "403 remaining", (6, "rate_limited"))]
#[case::write_primary_limit(Phase::Post, "403 remaining", (6, "rate_limited"))]
#[case::secondary_limit(Phase::Preflight, "403 message", (6, "rate_limited"))]
#[case::write_secondary_limit(Phase::Post, "403 message", (6, "rate_limited"))]
#[case::too_many_requests(Phase::Preflight, "429", (6, "rate_limited"))]
#[case::write_too_many_requests(Phase::Post, "429", (6, "rate_limited"))]
#[case::stalled_refusal(Phase::Post, "401 stalled", (3, "authentication_failed"))]
#[case::preflight_stalled_forbidden(Phase::Preflight, "403 stalled", (3, "permission_denied"))]
#[case::stalled_forbidden(Phase::Post, "403 stalled", (3, "permission_denied"))]
#[case::dropped_preflight(Phase::Preflight, "200 truncated", (7, "response_read_failed"))]
#[case::truncated_forbidden(Phase::Post, "403 truncated", (3, "permission_denied"))]
#[case::gone(Phase::Post, "410", (4, "target_gone"))]
#[case::validation(Phase::Post, "422", (1, "rejected"))]
#[case::unavailable_before_write(Phase::Preflight, "503", (7, "server_error"))]
#[case::unavailable_after_write(Phase::Post, "503", (5, "write_outcome_unknown"))]
#[case::see_other(Phase::Post, "303", (5, "write_outcome_unknown"))]
#[case::gateway_timeout(Phase::Post, "504", (5, "write_outcome_unknown"))]
fn status_depends_on_dispatch(
    #[case] phase: Phase,
    #[case] response: &str,
    #[case] expected: (i32, &str),
) -> std::io::Result<()> {
    let (exit, code) = expected;
    let case = format!("{} status {response}", phase.prefix());
    let result = sandbox::run(&case, "issuecomment-4002", false)?;
    let ambiguous = exit == 5;
    let state = if ambiguous { "unknown" } else { "not_posted" };
    assert_eq!(
        result.record.routes,
        phase.routes(ambiguous),
        "unexpected requests for {case}"
    );
    assert_eq!(result.code, exit, "unexpected process status for {case}");
    let document = result.document;
    assert!(!result.redirected, "never send credentials to Location");
    if ambiguous {
        assert!(
            document
                .get("tracking_id")
                .is_some_and(serde_json::Value::is_string),
            "unknown outcomes need a recovery ID"
        );
    }
    assert_eq!(
        document.get("code"),
        Some(&json!(code)),
        "wrong reason for {case}"
    );
    assert_eq!(
        document.get("write_state"),
        Some(&json!(state)),
        "wrong write state for {case}"
    );
    assert_eq!(
        document.get("retryable"),
        Some(&json!(exit == 6)),
        "wrong retry advice for {case}"
    );
    assert!(
        !document.to_string().contains("fixture-detail"),
        "upstream prose must stay private for {case}"
    );
    Ok(())
}

#[test]
fn stalled_created_body_keeps_posted_state() -> std::io::Result<()> {
    let result = sandbox::run("post status 201 stalled", "issuecomment-4002", false)?;
    assert_eq!(
        result.record.routes,
        Phase::Post.routes(false),
        "201 must never cause a second write or reconciliation"
    );
    assert_eq!(result.code, 5, "incomplete body prevents verification");
    assert_eq!(
        result.document.get("write_state"),
        Some(&json!("posted")),
        "201 proves the write landed"
    );
    Ok(())
}

#[rstest]
#[case("preflight status 403 stalled limit")]
#[case("preflight status 429 stalled limit")]
fn rate_limit_headers_precede_a_stalled_body(#[case] case: &str) -> std::io::Result<()> {
    let result = sandbox::run(case, "issuecomment-4002", false)?;
    assert_eq!(
        result.record.routes,
        ["GET /user"],
        "rate limit stops preflight"
    );
    assert_eq!(result.code, 6, "the headers establish a rate limit");
    assert_eq!(
        result.document.get("retry_after_seconds"),
        Some(&json!(60)),
        "keep the server's retry delay"
    );
    Ok(())
}

#[rstest]
#[case(Phase::Post, "429 primary")]
#[case(Phase::Preflight, "403 invalid delay")]
#[case(Phase::Post, "403 invalid delay")]
fn primary_limit_keeps_reset_without_reposting(
    #[case] phase: Phase,
    #[case] signal: &str,
) -> std::io::Result<()> {
    let script = format!("{} status {signal}", phase.prefix());
    let result = sandbox::run(&script, "issuecomment-4002", false)?;
    assert_eq!(
        result.record.routes,
        phase.routes(false),
        "no extra write after a refusal"
    );
    assert_eq!(result.code, 6, "an expired reset is still a refusal");
    assert_eq!(
        result.document.get("retry_after_seconds"),
        Some(&json!(0)),
        "a past primary reset gives a known zero delay"
    );
    Ok(())
}
