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

#[rstest]
#[case::after_reset(true)]
#[case::without_reset_header(false)]
#[tokio::test]
async fn the_last_graphql_cost_survives_pruning(state_home: TempDir, #[case] after_reset: bool) {
    let clock = FakeClock::new();
    let first = budget(&state_home, &clock);
    let mut report = reporting(60);
    report.points = Some(6);
    if !after_reset {
        report.reset_at = None;
    }
    answered(&first, GRAPHQL, &report).await;
    if after_reset {
        clock.advance(Duration::from_secs(3600));
    }

    let second = budget(&state_home, &clock);
    let reservation = admitted(&second, GRAPHQL).await;
    let cost = second
        .store()
        .update(|ledger| {
            ledger
                .allowances
                .get(&second.key(GRAPHQL))
                .and_then(|allowance| allowance.leases.first())
                .map(|lease| lease.cost)
        })
        .expect("read the reserved cost");
    assert_eq!(
        cost,
        Some(6),
        "a new probe must retain the last reported cost"
    );
    second.settle(reservation, None);
}

#[rstest]
#[tokio::test]
async fn a_late_graphql_report_charges_only_the_unreserved_difference(state_home: TempDir) {
    let clock = FakeClock::new();
    let first = budget(&state_home, &clock);
    answered(
        &first,
        GRAPHQL,
        &RateReport {
            points: Some(6),
            ..reporting(60)
        },
    )
    .await;
    let reservation = admitted(&first, GRAPHQL).await;
    clock.advance(Duration::from_secs(46));

    let second = budget(&state_home, &clock);
    let balance = second
        .store()
        .update(|ledger| {
            ledger.prune(clock.now());
            ledger
                .allowances
                .get(&second.key(GRAPHQL))
                .and_then(|allowance| allowance.remaining)
        })
        .expect("retire the expired lease");
    assert_eq!(balance, Some(54), "expiry charges the six-point estimate");
    first.settle(
        reservation,
        Some(&RateReport {
            points: Some(10),
            ..reporting(60)
        }),
    );
    let balance = second
        .store()
        .update(|ledger| {
            ledger
                .allowances
                .get(&second.key(GRAPHQL))
                .and_then(|allowance| allowance.remaining)
        })
        .expect("read the settled balance");
    assert_eq!(
        balance,
        Some(50),
        "settlement charges the four-point difference"
    );
}

#[rstest]
#[tokio::test]
async fn expired_probe_without_a_balance_cannot_claim_a_prior_charge(state_home: TempDir) {
    let clock = FakeClock::new();
    let first = budget(&state_home, &clock);
    let probe = admitted(&first, GRAPHQL).await;
    clock.advance(Duration::from_secs(46));
    let second = budget(&state_home, &clock);
    answered(&second, GRAPHQL, &reporting(56)).await;
    first.settle(
        probe,
        Some(&RateReport {
            points: Some(6),
            ..RateReport::default()
        }),
    );
    let balance = second
        .store()
        .update(|ledger| {
            ledger
                .allowances
                .get(&second.key(GRAPHQL))
                .and_then(|a| a.remaining)
        })
        .expect("read the probe balance");
    assert_eq!(
        balance,
        Some(50),
        "the expired probe paid nothing before the allowance was known"
    );
}

#[rstest]
#[tokio::test]
async fn an_expired_lease_crossing_reset_pays_its_full_reported_cost(state_home: TempDir) {
    let clock = FakeClock::new();
    let first = budget(&state_home, &clock);
    answered(&first, GRAPHQL, &reporting(60)).await;
    let old_window = admitted(&first, GRAPHQL).await;
    clock.advance(Duration::from_secs(3601));

    let second = budget(&state_home, &clock);
    answered(
        &second,
        GRAPHQL,
        &RateReport {
            reset_at: DateTime::<Utc>::from_timestamp(7200, 0),
            ..reporting(56)
        },
    )
    .await;
    first.settle(
        old_window,
        Some(&RateReport {
            points: Some(6),
            ..RateReport::default()
        }),
    );
    let balance = second
        .store()
        .update(|ledger| {
            ledger
                .allowances
                .get(&second.key(GRAPHQL))
                .and_then(|allowance| allowance.remaining)
        })
        .expect("read the new window balance");
    assert_eq!(
        balance,
        Some(50),
        "the old estimate was cleared at reset, so all six points are charged"
    );
}

#[rstest]
#[case::clock_reset(26, true)]
#[case::server_reset(10, true)]
#[case::lost_response(26, false)]
#[tokio::test]
async fn live_reservations_survive_a_reset(
    state_home: TempDir,
    #[case] elapsed: u64,
    #[case] reported: bool,
) {
    let clock = FakeClock::new();
    let first = budget(&state_home, &clock);
    let second = budget(&state_home, &clock);
    answered(
        &first,
        GRAPHQL,
        &RateReport {
            points: Some(6),
            ..reporting(80)
        },
    )
    .await;
    clock.advance(Duration::from_secs(3575));
    let pending = admitted(&first, GRAPHQL).await;
    let observer = admitted(&second, GRAPHQL).await;
    clock.advance(Duration::from_secs(elapsed));

    // A second request already in flight is first to report the new window.
    second.settle(
        observer,
        Some(&RateReport {
            reset_at: DateTime::<Utc>::from_timestamp(7200, 0),
            ..reporting(56)
        }),
    );
    let refused = deferral(&second, GRAPHQL).await;
    let response = RateReport {
        points: Some(6),
        ..RateReport::default()
    };
    first.settle(pending, reported.then_some(&response));
    let balance = second
        .store()
        .update(|ledger| {
            ledger
                .allowances
                .get(&second.key(GRAPHQL))
                .and_then(|allowance| allowance.remaining)
        })
        .expect("read the new window balance");
    assert_eq!(
        balance,
        Some(50),
        "charge the reported or reserved cost once"
    );
    assert_eq!(
        refused,
        Some(DeferralReason::Reserve),
        "the live request still holds six points"
    );
}
