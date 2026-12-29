//! Exercise HTTP-date pauses through the real file-backed budget ledger.

use std::time::Duration;

use chrono::{DateTime, Utc};
use http::{Response, StatusCode};
use hyper::body::Bytes;
use rstest::rstest;
use tempfile::TempDir;

use super::{REST, admitted, budget, state_home};
use crate::watch::budget::{Budget, Deferral, DeferralReason, Pause, rate_report};
use crate::watch::clock::fake::FakeClock;

#[rstest]
#[tokio::test]
async fn date_form_retry_after_sets_the_injected_ledger_deadline(state_home: TempDir) {
    let clock = FakeClock::new();
    clock.advance(Duration::from_secs(60));
    let budget = budget(&state_home, &clock);
    let reservation = admitted(&budget, REST).await;
    let response = Response::builder()
        .status(StatusCode::TOO_MANY_REQUESTS)
        .header("retry-after", "Thu, 01 Jan 1970 00:02:00 GMT")
        .body(Bytes::new())
        .expect("valid HTTP-date refusal");
    let report = rate_report(&response, budget.observed_at());
    assert_eq!(
        report.pause,
        Some(Pause::For(Duration::from_secs(60))),
        "the date hint must become a relative pause using the injected clock"
    );
    budget.settle(reservation, Some(&report));
    assert_eq!(
        budget.reserve(REST).await,
        Err(Deferral {
            reason: DeferralReason::Cooldown,
            until: DateTime::<Utc>::from_timestamp(120, 0),
        }),
        "the real ledger must retain the HTTP-date cooldown at epoch plus 120 seconds"
    );
}
