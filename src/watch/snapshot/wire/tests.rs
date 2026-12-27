//! Verify that completed response metadata survives a failed watch body read.

use super::*;
use http::header::RETRY_AFTER;
use rstest::rstest;

#[rstest]
#[case::server_wait(503, true, FetchFailure::Transient)]
#[case::secondary_limit(403, true, FetchFailure::Transient)]
#[case::bare_limit(429, false, FetchFailure::Transient)]
#[case::unauthorized(401, false, FetchFailure::Protocol)]
fn post_header_failure_uses_status_and_limit_headers(
    #[case] status: u16,
    #[case] has_retry_after: bool,
    #[case] expected: FetchFailure,
) {
    let mut headers = http::HeaderMap::new();
    if has_retry_after {
        headers.insert(RETRY_AFTER, http::HeaderValue::from_static("5"));
    }
    let response = ResponseMetadata {
        status,
        headers,
        observed: std::time::UNIX_EPOCH,
    };
    let failure = GraphQlTransportError::with_response(FetchFailure::Protocol, response);

    assert_eq!(
        classify_failure(SingleAttemptError::Transport(failure)),
        expected,
        "post-header failure classification changed for HTTP {status}"
    );
}
