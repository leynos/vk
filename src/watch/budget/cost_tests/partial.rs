//! Preserve conservative cost accounting for incomplete rate reports.

use super::*;

#[rstest]
#[case::without_reset(false)]
#[case::without_remaining(true)]
#[tokio::test]
async fn a_partial_report_retains_its_cost(state_home: TempDir, #[case] has_reset: bool) {
    let clock = FakeClock::new();
    let first = budget(&state_home, &clock);
    let partial = RateReport {
        points: Some(6),
        reset_at: has_reset.then_some(DateTime::<Utc>::UNIX_EPOCH + chrono::Duration::hours(1)),
        remaining: (!has_reset).then_some(80),
        ..RateReport::default()
    };
    answered(&first, GRAPHQL, &partial).await;
    let second = budget(&state_home, &clock);
    answered(&second, GRAPHQL, &reporting(56)).await;
    let refused = deferral(&second, GRAPHQL).await;
    assert_eq!(
        refused,
        Some(DeferralReason::Reserve),
        "a stale balance must cover the earlier six-point cost"
    );
}
