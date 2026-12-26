//! Reconciliation across independent processes.
use super::*;

#[rstest]
#[tokio::test]
async fn actual_cost_is_charged_and_reserved_by_the_next_process(state_home: TempDir) {
    let clock = FakeClock::new();
    let first = budget(&state_home, &clock);
    answered(&first, GRAPHQL, &reporting(60)).await;
    answered(
        &first,
        GRAPHQL,
        &RateReport {
            points: Some(6),
            ..reporting(60)
        },
    )
    .await;
    let balance = first
        .store()
        .update(|ledger| {
            ledger
                .allowances
                .get(&first.key(GRAPHQL))
                .and_then(|a| a.remaining)
        })
        .expect("read balance");
    assert_eq!(
        balance,
        Some(54),
        "a stale remaining header cannot hide a six-point charge"
    );
    let second = budget(&state_home, &clock);
    assert_eq!(
        deferral(&second, GRAPHQL).await,
        Some(DeferralReason::Reserve),
        "six points would cross the 50 point reserve"
    );
}
