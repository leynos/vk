//! Check that adapter deadlines and recovery windows use their own time sources.

use super::*;
use std::time::UNIX_EPOCH;

#[tokio::test(start_paused = true)]
async fn deadline_uses_injected_monotonic_time() {
    let clock = Clock {
        now: || Instant::now() + Duration::from_secs(7),
        wall: || UNIX_EPOCH,
    };
    let expected = Instant::now() + Duration::from_secs(10);
    let deadline = clock
        .request_deadline(Duration::from_secs(3))
        .expect("short timeout");
    assert_eq!(
        deadline, expected,
        "deadline must use the injected time base"
    );
}

#[test]
fn recovery_listing_uses_server_time_with_one_minute_overlap() {
    let mut headers = http::HeaderMap::new();
    headers.insert(
        http::header::DATE,
        http::HeaderValue::from_static("Sat, 12 Dec 2026 10:11:12 GMT"),
    );
    let anchor = server_time(&headers).expect("valid HTTP date");
    assert_eq!(
        listing_since(Listing::Recent(anchor)),
        "&since=2026-12-12T10:10:12Z",
        "reconciliation overlaps the server anchor by sixty seconds"
    );
    assert_eq!(
        listing_since(Listing::All),
        "",
        "duplicate search needs every page"
    );
}

#[test]
fn invalid_server_time_cannot_anchor_reconciliation() {
    let mut headers = http::HeaderMap::new();
    headers.insert(
        http::header::DATE,
        http::HeaderValue::from_static("invalid-date"),
    );
    assert_eq!(
        server_time(&headers),
        None,
        "an invalid date must not fall back to a local clock"
    );
}
