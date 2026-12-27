//! Expired lease accounting across reported and local quota resets.

use super::*;

#[rstest]
#[case::graphql_reported_cost((GRAPHQL, Some(6), Some(6), 80, 56, 46))]
#[case::graphql_missing_cost((GRAPHQL, Some(6), None, 80, 56, 46))]
#[case::rest_missing_cost((REST, None, None, 102, 101, 46))]
#[case::graphql_after_local_reset((GRAPHQL, Some(6), None, 80, 56, 3601))]
#[case::rest_after_local_reset((REST, None, None, 102, 101, 3601))]
#[tokio::test]
async fn expired_old_window_charge_does_not_pay_a_new_window_report(
    state_home: TempDir,
    #[case] scenario: (Bucket, Option<u32>, Option<u32>, u32, u32, u64),
) {
    let (bucket, estimate, reported_cost, old_remaining, new_remaining, elapsed) = scenario;
    let clock = FakeClock::new();
    let first = budget(&state_home, &clock);
    answered(
        &first,
        bucket,
        &RateReport {
            points: estimate,
            ..reporting(old_remaining)
        },
    )
    .await;
    let pending = admitted(&first, bucket).await;
    clock.advance(Duration::from_secs(elapsed));
    first
        .store()
        .update(|ledger| ledger.prune(clock.now()))
        .expect("refresh the old window before a delayed response");
    first
        .settle(
            pending,
            Some(&RateReport {
                points: reported_cost,
                reset_at: DateTime::<Utc>::from_timestamp(7200, 0),
                ..RateReport::default()
            }),
        )
        .await;
    let second = budget(&state_home, &clock);
    answered(
        &second,
        bucket,
        &RateReport {
            reset_at: DateTime::<Utc>::from_timestamp(7200, 0),
            ..reporting(new_remaining)
        },
    )
    .await;
    assert_eq!(
        deferral(&second, bucket).await,
        Some(DeferralReason::Reserve),
        "old-window payment cannot cover a missing new-window cost"
    );
}

#[rstest]
#[case::graphql((GRAPHQL, Some(6), 80, 74))]
#[case::rest((REST, None, 102, 101))]
#[tokio::test]
async fn stale_earlier_reset_does_not_recharge_an_expired_lease(
    state_home: TempDir,
    #[case] scenario: (Bucket, Option<u32>, u32, u32),
) {
    let (bucket, estimate, initial_remaining, expected_remaining) = scenario;
    let clock = FakeClock::new();
    let first = budget(&state_home, &clock);
    answered(
        &first,
        bucket,
        &RateReport {
            points: estimate,
            ..reporting(initial_remaining)
        },
    )
    .await;
    let pending = admitted(&first, bucket).await;
    clock.advance(Duration::from_secs(46));
    first
        .settle(
            pending,
            Some(&RateReport {
                reset_at: DateTime::<Utc>::from_timestamp(1800, 0),
                ..RateReport::default()
            }),
        )
        .await;
    let remaining = first
        .store()
        .update(|ledger| {
            ledger
                .allowances
                .get(&first.key(bucket))
                .and_then(|allowance| allowance.remaining)
        })
        .expect("read old-window balance");
    assert_eq!(
        remaining,
        Some(expected_remaining),
        "stale earlier reset cannot charge an expired lease twice"
    );
}
